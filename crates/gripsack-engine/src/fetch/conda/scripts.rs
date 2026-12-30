//! Spec: docs/spec/store.md
//!
//! Which files of a Conda package are scripts that 0.63 ran and 1.0 does not
//! (D-0033): activation and deactivation scripts, and the post-link script.
//! They stay in the prefix as files. A tool whose solve has such a package
//! is locked with `W0308`, which names the packages and these paths (#525).

use crate::port::{FsRead, Name, ObjectKind};
use std::io;

/// The directories whose files a Conda activation sources.
const ACTIVATION: [&str; 2] = ["etc/conda/activate.d", "etc/conda/deactivate.d"];
/// Where a package keeps its link scripts, as `.NAME-post-link.sh`.
const LINK_SCRIPTS: &str = "bin";
const POST_LINK: &str = "-post-link.sh";

/// Whether the file at `path`, relative to the package's root and with `/`
/// between its parts, is a script that is not run.
pub fn is_script(path: &str) -> bool {
    let activation = ACTIVATION.iter().any(|directory| {
        path.strip_prefix(directory)
            .and_then(|rest| rest.strip_prefix('/'))
            .is_some_and(|rest| !rest.is_empty())
    });
    let post_link = path
        .strip_prefix(LINK_SCRIPTS)
        .and_then(|rest| rest.strip_prefix("/."))
        .and_then(|rest| rest.strip_suffix(POST_LINK))
        .is_some_and(|name| !name.is_empty() && !name.contains('/'));
    activation || post_link
}

/// Those of `paths` that [`is_script`] names, sorted.
#[tauten::pure]
pub fn scripts<'a>(paths: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut found: Vec<String> = paths
        .into_iter()
        .filter(|path| is_script(path))
        .map(str::to_owned)
        .collect();
    found.sort();
    found.dedup();
    found
}

/// The directory `path` below `root`; none when a part is missing or is not
/// a real directory.
fn descend<F: FsRead>(fs: &F, root: &F::Dir, path: &str) -> io::Result<Option<F::Dir>> {
    let mut held: Option<F::Dir> = None;
    for part in path.split('/') {
        let name = Name::new(part)?;
        let parent = held.as_ref().unwrap_or(root);
        match fs.metadata(parent, &name) {
            Ok(found) if found.kind == ObjectKind::Dir => {}
            Ok(_) => return Ok(None),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        }
        held = Some(fs.open_dir(parent, &name)?);
    }
    Ok(held)
}

/// The scripts of the extracted package at `root`, sorted. Only the three
/// directories that can hold one are listed; no file is opened.
pub fn package_scripts<F: FsRead>(fs: &F, root: &F::Dir) -> io::Result<Vec<String>> {
    let mut paths = Vec::new();
    for directory in ACTIVATION.into_iter().chain([LINK_SCRIPTS]) {
        let Some(dir) = descend(fs, root, directory)? else {
            continue;
        };
        for name in fs.read_dir(&dir)? {
            let directory_entry = fs.metadata(&dir, &name)?.kind == ObjectKind::Dir;
            if let Some(name) = name.as_os_str().to_str()
                && !directory_entry
            {
                paths.push(format!("{directory}/{name}"));
            }
        }
    }
    Ok(scripts(paths.iter().map(String::as_str)))
}

/// Positive evidence of identical scripts across different archive pins. The
/// former package need not still exist. Never follow a package link to read
/// its target: even the same link text does not certify its target's bytes.
/// File bytes are only compared; they are not decoded or interpreted.
fn same_package_scripts<F: FsRead>(
    fs: &F,
    old: &F::Dir,
    new: &F::Dir,
    paths: &[String],
) -> io::Result<bool> {
    if package_scripts(fs, old)? != paths {
        return Ok(false);
    }
    for path in paths {
        let Some((dir, leaf)) = path.rsplit_once('/') else {
            return Ok(false);
        };
        let name = Name::new(leaf)?;
        let (Some(a), Some(b)) = (descend(fs, old, dir)?, descend(fs, new, dir)?) else {
            return Ok(false);
        };
        let before = fs.metadata(&a, &name)?;
        let after = fs.metadata(&b, &name)?;
        if before.kind != ObjectKind::File
            || after.kind != ObjectKind::File
            || before.permissions != after.permissions
            || before.len != after.len
        {
            return Ok(false);
        }
        if fs.read(&a, &name)? != fs.read(&b, &name)? {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(super) fn identical<F: FsRead>(
    fs: &F,
    store: &F::Dir,
    prior: &Name,
    new: &F::Dir,
    paths: &[String],
) -> bool {
    fs.open_dir(store, prior)
        .and_then(|old| same_package_scripts(fs, &old, new, paths))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::port::{Fs, MemFs, Permissions};

    #[test]
    fn activation_deactivation_and_post_link_scripts_are_named() {
        for path in [
            "etc/conda/activate.d/gdb.sh",
            "etc/conda/activate.d/libarrow_activate.csh",
            "etc/conda/deactivate.d/gdb.sh",
            "bin/.clang-post-link.sh",
        ] {
            assert!(is_script(path), "{path}");
        }
        for path in [
            "etc/conda/activate.d",
            "etc/conda/activate.d/",
            "etc/conda/activate.dx/gdb.sh",
            "share/etc/conda/activate.d/gdb.sh",
            "etc/conda/env_vars.d/x.json",
            "bin/clang",
            "bin/.-post-link.sh",
            "bin/.clang-pre-unlink.sh",
            "bin/sub/.clang-post-link.sh",
            "lib/.clang-post-link.sh",
        ] {
            assert!(!is_script(path), "{path}");
        }
    }

    #[test]
    fn scripts_are_sorted_and_named_once() {
        assert_eq!(
            scripts([
                "etc/conda/deactivate.d/b.sh",
                "bin/tool",
                "etc/conda/activate.d/b.sh",
                "etc/conda/activate.d/b.sh",
            ]),
            ["etc/conda/activate.d/b.sh", "etc/conda/deactivate.d/b.sh"]
        );
    }

    fn file(fs: &MemFs, path: &str) {
        let mut dir = fs.root().unwrap();
        let mut parts: Vec<&str> = path.split('/').collect();
        let last = Name::new(parts.pop().unwrap()).unwrap();
        for part in parts {
            let name = Name::new(part).unwrap();
            match fs.create_dir(&dir, &name, Permissions::new(0o755)) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => panic!("{error}"),
            }
            dir = fs.open_dir(&dir, &name).unwrap();
        }
        fs.create_file(&dir, &last, Permissions::new(0o644))
            .unwrap();
    }

    #[test]
    fn an_extracted_package_is_asked_without_opening_a_file() {
        let fs = MemFs::new();
        for path in [
            "bin/gdb",
            "bin/.gdb-post-link.sh",
            "etc/conda/activate.d/gdb.sh",
            "etc/conda/activate.d/nested/deep.sh",
            "info/index.json",
        ] {
            file(&fs, path);
        }
        let root = fs.root().unwrap();
        assert_eq!(
            package_scripts(&fs, &root).unwrap(),
            ["bin/.gdb-post-link.sh", "etc/conda/activate.d/gdb.sh"]
        );

        let plain = MemFs::new();
        file(&plain, "bin/jq");
        file(&plain, "etc");
        assert!(
            package_scripts(&plain, &plain.root().unwrap())
                .unwrap()
                .is_empty()
        );
    }
}
