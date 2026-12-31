//! Spec: docs/spec/gc.md
//!
//! From what a root or a generation says to the digests it keeps: paths,
//! prepared environments and Conda prefix records.

use super::{Dirs, digest, name};
use crate::deploy::generation::Generation;
use crate::gc::GcError;
use crate::port::{FsRead, Name, ObjectKind};
use crate::store::object::RECORD;
use crate::store::{Area, Sha256};
use gripsack_kernel::Digest;
use std::collections::BTreeSet;
use std::io;
use std::path::{Component, Path, PathBuf};

/// Every digest a path names as `store/HEX` or `private/HEX`, at any depth.
pub fn named_in(path: &str) -> Vec<Sha256> {
    let parts: Vec<&str> = Path::new(path)
        .components()
        .filter_map(|component| match component {
            Component::Normal(part) => part.to_str(),
            Component::RootDir
            | Component::CurDir
            | Component::ParentDir
            | Component::Prefix(_) => None,
        })
        .collect();
    parts
        .windows(2)
        .filter_map(|pair| match pair {
            [root, hex] if *root == "store" || *root == "private" => Sha256::from_hex(hex),
            _ => None,
        })
        .collect()
}

/// Every prepared environment digest named as `envs/HEX` in a `PATH` value
/// (read from `/proc/*/environ`, `#326`).
pub fn named_envs_in_path(path_value: &str) -> Vec<Sha256> {
    let mut found = Vec::new();
    for entry in path_value.split(':').filter(|entry| !entry.is_empty()) {
        let parts: Vec<&str> = Path::new(entry)
            .components()
            .filter_map(|component| match component {
                Component::Normal(part) => part.to_str(),
                Component::RootDir
                | Component::CurDir
                | Component::ParentDir
                | Component::Prefix(_) => None,
            })
            .collect();
        for pair in parts.windows(2) {
            if let ["envs", hex] = pair
                && let Some(sha) = Sha256::from_hex(hex)
            {
                found.push(sha);
            }
        }
    }
    found
}

/// Prepared environments (`envs/HEX`) currently present on the `PATH` of any
/// readable live process in `/proc/*/environ` (`#326`).
///
/// Walks `/proc` through `FsRead` alone (zero ambient filesystem access).
/// Missing `/proc`, unreadable processes (`EACCES`/`EPERM`), or processes that
/// exit mid-scan (`ENOENT`/`ESRCH`) are skipped silently.
pub fn live_proc_envs<F: FsRead>(fs: &F) -> BTreeSet<Sha256> {
    let mut found = BTreeSet::new();
    let Ok(root) = fs.root() else {
        return found;
    };
    let Ok(proc_name) = Name::new("proc") else {
        return found;
    };
    let Ok(proc_dir) = fs.open_dir(&root, &proc_name) else {
        return found;
    };
    let Ok(entries) = fs.read_dir(&proc_dir) else {
        return found;
    };
    let Ok(environ_name) = Name::new("environ") else {
        return found;
    };
    for entry in entries {
        let is_pid = entry
            .as_os_str()
            .as_encoded_bytes()
            .iter()
            .all(u8::is_ascii_digit);
        if !is_pid {
            continue;
        }
        let Ok(pid_dir) = fs.open_dir(&proc_dir, &entry) else {
            continue;
        };
        let Ok(bytes) = fs.read(&pid_dir, &environ_name) else {
            continue;
        };
        for item in bytes.split(|byte| *byte == 0) {
            if let Some(value) = item.strip_prefix(b"PATH=") {
                found.extend(named_envs_in_path(&String::from_utf8_lossy(value)));
            }
        }
    }
    found
}

/// What a generation names: as an entry (its objects, the sources of its
/// links and blocks, its tools' trees, its hooks' scripts and programs and
/// what their variables name), and as displaced.
pub fn pins(generation: &Generation) -> (Vec<Sha256>, Vec<Sha256>) {
    let mut entries = Vec::new();
    let mut displaced = Vec::new();
    for slot in &generation.slots {
        entries.extend(slot.content());
        if let Some(source) = &slot.source {
            entries.extend(named_in(source));
        }
        if let Some(kept) = slot.displaced {
            displaced.push(kept.object);
        }
    }
    entries.extend(generation.tools.iter().filter_map(|(_, tree)| *tree));
    for hook in &generation.hooks {
        entries.extend(named_in(&hook.script));
        entries.extend(named_in(&hook.program));
        for (_, value) in &hook.env {
            entries.extend(named_in(value));
        }
    }
    (entries, displaced)
}

pub(super) fn unreadable(path: PathBuf, why: impl ToString) -> GcError {
    GcError::Root {
        path,
        why: why.to_string(),
    }
}

/// Every digest the links below `dir` resolve into.
fn linked<F: FsRead>(fs: &F, dir: &F::Dir, out: &mut BTreeSet<Sha256>) -> io::Result<()> {
    for entry in fs.read_dir(dir)? {
        match fs.metadata(dir, &entry)?.kind {
            ObjectKind::Symlink => {
                let target = fs.read_link(dir, &entry)?;
                out.extend(named_in(&target.to_string_lossy()));
            }
            ObjectKind::Dir => linked(fs, &fs.open_dir(dir, &entry)?, out)?,
            ObjectKind::File | ObjectKind::Other => {}
        }
    }
    Ok(())
}

/// What the prepared environment `envs/HEX` keeps: the trees its links
/// resolve into. One that is not there keeps nothing: it is derived, and
/// the next `sync` makes it again.
pub(super) fn environment<F: FsRead>(
    fs: &F,
    dirs: &Dirs<F::Dir>,
    env: &Sha256,
    out: &mut BTreeSet<Sha256>,
) -> Result<(), GcError> {
    let at = dirs.path.join("envs").join(env.to_string());
    let Some(envs) = &dirs.envs else {
        return Ok(());
    };
    let dir = match fs.open_dir(envs, &env.name()?) {
        Ok(dir) => dir,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(unreadable(at, error)),
    };
    linked(fs, &dir, out).map_err(|error| unreadable(at, error))
}

/// The record a Conda prefix keeps of its packages, if `object` is one.
fn prefix_record<F: FsRead>(fs: &F, object: &F::Dir) -> io::Result<Option<Vec<u8>>> {
    let mut dir = None;
    let (parents, leaf) = RECORD.rsplit_once('/').unwrap_or(("", RECORD));
    for part in parents.split('/').filter(|part| !part.is_empty()) {
        let parent = dir.as_ref().unwrap_or(object);
        match fs.metadata(parent, &name(part)?) {
            Ok(found) if found.kind == ObjectKind::Dir => {
                dir = Some(fs.open_dir(parent, &name(part)?)?);
            }
            Ok(_) => return Ok(None),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        }
    }
    match fs.read(dir.as_ref().unwrap_or(object), &name(leaf)?) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// What a live object depends on: the packages a Conda prefix records,
/// `ARCHIVE TREE` per line, both kept.
pub(super) fn dependencies<F: FsRead>(
    fs: &F,
    dirs: &Dirs<F::Dir>,
    object: &Sha256,
    out: &mut BTreeSet<Sha256>,
) -> Result<(), GcError> {
    for (area, root_name) in [(Area::Shared, "store"), (Area::Private, "private")] {
        let Some(root) = dirs.root(area) else {
            continue;
        };
        let at = dirs
            .path
            .join(root_name)
            .join(object.to_string())
            .join(RECORD);
        let dir = match fs.open_dir(root, &object.name()?) {
            Ok(dir) => dir,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(unreadable(at, error)),
        };
        let Some(bytes) = prefix_record(fs, &dir).map_err(|error| unreadable(at.clone(), error))?
        else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes);
        for line in text.lines().filter(|line| !line.trim().is_empty()) {
            let mut digests = line.split_whitespace().map(Sha256::from_hex);
            match (digests.next(), digests.next(), digests.next()) {
                (Some(Some(archive)), Some(Some(tree)), None) => {
                    out.insert(archive);
                    out.insert(tree);
                }
                _ => return Err(unreadable(at, "a line is not `ARCHIVE TREE`")),
            }
        }
    }
    Ok(())
}

/// `digests` with what each of them depends on, as the kernel's digests.
pub(super) fn closed<F: FsRead>(
    fs: &F,
    dirs: &Dirs<F::Dir>,
    digests: impl IntoIterator<Item = Sha256>,
) -> Result<Vec<Digest>, GcError> {
    let named: BTreeSet<Sha256> = digests.into_iter().collect();
    let mut all = named.clone();
    for object in &named {
        dependencies(fs, dirs, object, &mut all)?;
    }
    Ok(all.iter().map(digest).collect())
}
