//! Spec: docs/spec/store.md
//!
//! A Conda tool's prefix, built from its Package objects (D-0007). The
//! prefix is named before it is built, by [`prefix_digest`] of its
//! packages, because its files embed its own path, `store/DIGEST`. Each file
//! of a package is a second name of the package's file (a hard link), so
//! two prefixes that share a package share its bytes (`STORE-9`); where the
//! filesystem refuses a hard link, it is copied. A file the package lists
//! with a placeholder is always copied and rewritten for the prefix
//! ([`super::relocate`]). A `noarch: python` package is laid out for the
//! solve's Python: `site-packages/` under `lib/pythonX.Y/`, `python-scripts/`
//! in `bin/`, and a script in `bin/` for each entry point.
//!
//! The prefix records its packages in [`RECORD`]: each archive's digest and
//! the digest of its tree, which is what gc follows from a prefix to its
//! packages and what `doctor --store` checks a package against. The record
//! is part of the prefix, so it is as immutable as the prefix.
//!
//! Nothing of a package's `info/` reaches the prefix, and no script is run.

use super::relocate::{self, HAS_PREFIX, PATHS_JSON, Placeholder, RelocateError, Rewrites};
use crate::fetch::unpack::{LinkNode, UnpackError, validate_prefix_symlink};
use crate::port::{Fs, FsRead, Name, ObjectKind, Permissions};
use crate::store::object::{self, Staged};
use crate::store::{Area, Home, Sha256, StoreError, tree};
use gripsack_manifest::names;
use serde::Deserialize;
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

/// Where a prefix records its packages, one line each: the archive's
/// SHA-256, a space, the SHA-256 of its tree.
pub const RECORD: &str = "conda-meta/gripsack-packages";
/// Where a prefix records its own sealed tree digest (excluding this path),
/// so `doctor --store` can verify the prefix (`#709`, `STORE-24`).
pub const TREE_RECORD: &str = "conda-meta/gripsack-tree";
/// Where a package says how it is linked: `noarch` and its entry points.
const LINK_JSON: &str = "info/link.json";

const DIRECTORY: Permissions = Permissions::new(0o700);
const FILE: Permissions = Permissions::new(0o600);
const EXECUTABLE: Permissions = Permissions::new(0o700);

#[derive(Debug, thiserror::Error)]
pub enum PrefixError {
    #[error(
        "package `{package}` links {path:?} to {target:?}: {reason} in the assembled prefix (packages: {packages})"
    )]
    InvalidLink {
        package: String,
        path: PathBuf,
        target: PathBuf,
        reason: &'static str,
        packages: String,
    },
    #[error("package {archive}: {source}")]
    Relocate {
        archive: Sha256,
        #[source]
        source: RelocateError,
    },
    #[error("package {archive} is `noarch: python`, and the solve has no `python`")]
    NoPython { archive: Sha256 },
    #[error("package {archive}: `{LINK_JSON}` cannot be read: {message}")]
    Link { archive: Sha256, message: String },
    #[error("package {archive}: the path {path:?} is not text")]
    Path { archive: Sha256, path: String },
    #[error(transparent)]
    Store(#[from] StoreError),
}

impl PrefixError {
    /// The diagnostic's code in docs/spec/cli.md.
    pub fn code(&self) -> Option<&'static str> {
        match self {
            Self::InvalidLink { .. } => Some("E0303"),
            Self::Relocate { .. }
            | Self::NoPython { .. }
            | Self::Link { .. }
            | Self::Path { .. } => Some("E0307"),
            Self::Store(error) => error.code(),
        }
    }
}

impl From<crate::port::InvalidName> for PrefixError {
    fn from(error: crate::port::InvalidName) -> Self {
        Self::Store(io::Error::from(error).into())
    }
}

impl From<io::Error> for PrefixError {
    fn from(error: io::Error) -> Self {
        Self::Store(error.into())
    }
}

/// The name of the prefix of a solve with these archives (D-0007).
#[tauten::pure]
pub fn prefix_digest<'a>(archives: impl IntoIterator<Item = &'a Sha256>) -> Sha256 {
    let named: Vec<names::Sha256> = archives
        .into_iter()
        .map(|archive| names::Sha256::from_bytes(*archive.as_bytes()))
        .collect();
    Sha256::from_bytes(*gripsack_manifest::resolve::prefix_digest(&named).as_bytes())
}

/// One package of a prefix: its archive's digest, which names its object,
/// and its tree digest when it is known (the call that published it
/// returned it); otherwise it is computed from the object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Part<'a> {
    pub name: &'a str,
    pub archive: Sha256,
    pub tree: Option<Sha256>,
}

/// What building a prefix may use.
#[derive(Debug)]
pub struct PrefixCaps<'a, F: Fs> {
    pub fs: &'a F,
    pub home: &'a Home<F::Dir>,
    /// The absolute path of `store/`: a rewritten file holds
    /// `STORE/DIGEST`, the prefix's final path.
    pub store: &'a Path,
}

#[derive(Deserialize)]
struct LinkJson {
    #[serde(default)]
    noarch: Option<Noarch>,
}

#[derive(Deserialize)]
struct Noarch {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    entry_points: Vec<String>,
}

/// How one package is laid out.
struct Layout {
    rewrites: Rewrites,
    /// `lib/pythonX.Y` for a `noarch: python` package.
    python: Option<String>,
    entry_points: Vec<String>,
}

fn read_optional<F: FsRead>(fs: &F, root: &F::Dir, path: &str) -> io::Result<Option<Vec<u8>>> {
    let mut parts: Vec<&str> = path.split('/').collect();
    let Some(last) = parts.pop() else {
        return Ok(None);
    };
    let mut dir = None;
    for part in parts {
        let parent = dir.as_ref().unwrap_or(root);
        match fs.open_dir(parent, &Name::new(part)?) {
            Ok(next) => dir = Some(next),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        }
    }
    match fs.read(dir.as_ref().unwrap_or(root), &Name::new(last)?) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn layout<F: FsRead>(
    fs: &F,
    root: &F::Dir,
    archive: Sha256,
    python: Option<&str>,
) -> Result<Layout, PrefixError> {
    let relocate = |source| PrefixError::Relocate { archive, source };
    let rewrites = match read_optional(fs, root, PATHS_JSON)? {
        Some(json) => relocate::from_paths_json(&json).map_err(relocate)?,
        None => match read_optional(fs, root, HAS_PREFIX)? {
            Some(text) => {
                relocate::from_has_prefix(&String::from_utf8_lossy(&text)).map_err(relocate)?
            }
            None => Rewrites::new(),
        },
    };
    let link: Option<LinkJson> = read_optional(fs, root, LINK_JSON)?
        .map(|json| serde_json::from_slice(&json))
        .transpose()
        .map_err(|error| PrefixError::Link {
            archive,
            message: error.to_string(),
        })?;
    let noarch = link
        .and_then(|link| link.noarch)
        .filter(|noarch| noarch.kind == "python");
    Ok(match noarch {
        None => Layout {
            rewrites,
            python: None,
            entry_points: Vec::new(),
        },
        Some(noarch) => Layout {
            rewrites,
            python: Some(format!(
                "lib/python{}",
                python.ok_or(PrefixError::NoPython { archive })?
            )),
            entry_points: noarch.entry_points,
        },
    })
}

/// Where a package's file goes in the prefix.
#[cfg(test)]
fn placed(path: &str, layout: &Layout) -> String {
    if let Some(lib) = &layout.python {
        if let Some(rest) = path.strip_prefix("site-packages/") {
            return format!("{lib}/site-packages/{rest}");
        }
        if let Some(rest) = path.strip_prefix("python-scripts/") {
            return format!("bin/{rest}");
        }
    }
    path.to_owned()
}

/// Ensure `name` is a directory under `parent`, creating it or replacing a
/// non-directory left by an earlier package (`#860`).
fn ensure_child_dir<F: Fs>(fs: &F, parent: &F::Dir, name: &Name) -> io::Result<F::Dir> {
    match fs.open_dir(parent, name) {
        Ok(dir) => Ok(dir),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            fs.create_dir(parent, name, DIRECTORY)?;
            fs.open_dir(parent, name)
        }
        Err(_) => {
            match fs.metadata(parent, name) {
                Ok(found) if found.kind == ObjectKind::Dir => {}
                Ok(_) => {
                    fs.unlink(parent, name)?;
                    fs.create_dir(parent, name, DIRECTORY)?;
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    fs.create_dir(parent, name, DIRECTORY)?;
                }
                Err(error) => return Err(error),
            }
            fs.open_dir(parent, name)
        }
    }
}

/// The directory `parts` below `root`, made when missing. Something else in
/// the way, which an earlier package left, is replaced.
fn made<F: Fs>(fs: &F, root: &F::Dir, parts: &[&str]) -> io::Result<Option<F::Dir>> {
    let mut dir: Option<F::Dir> = None;
    for part in parts {
        let name = Name::new(*part)?;
        let parent = dir.as_ref().unwrap_or(root);
        let next = ensure_child_dir(fs, parent, &name)?;
        dir = Some(next);
    }
    Ok(dir)
}

/// Make room for `name` in `dir`: a later package's file replaces an
/// earlier one's, as a Conda install does.
fn vacate<F: Fs>(fs: &F, dir: &F::Dir, name: &Name) -> io::Result<()> {
    match fs.metadata(dir, name) {
        Ok(found) if found.kind == ObjectKind::Dir => fs.remove_tree(dir, name),
        Ok(_) => fs.unlink(dir, name),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn write_new<F: Fs>(
    fs: &F,
    dir: &F::Dir,
    name: &Name,
    bytes: &[u8],
    executable: bool,
) -> io::Result<()> {
    let mut file = match fs.create_file(dir, name, FILE) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            vacate(fs, dir, name)?;
            fs.create_file(dir, name, FILE)?
        }
        Err(error) => return Err(error),
    };
    fs.write(&mut file, bytes)?;
    // Non-executable files were already created with `FILE` (0600, zero
    // execute bits under any umask), and `seal_prefix` sets every file's
    // final `0444`/`0555` mode before syncing.
    if executable {
        fs.set_mode(&file, EXECUTABLE)?;
    }
    Ok(())
}

/// Split `path` into its directories and its name.
fn split(path: &str) -> (Vec<&str>, &str) {
    let mut parts: Vec<&str> = path.split('/').collect();
    let last = parts.pop().unwrap_or_default();
    (parts, last)
}

/// Lay one package into the staged prefix.
#[derive(Default)]
struct StageFacts<'a> {
    links: BTreeMap<String, &'a str>,
    aliases: object::Aliases,
}

/// Walk `(from_dir, to_dir)` side-by-side holding open directory handles,
/// calling `vacate` only on `AlreadyExists` (`#860`).
#[expect(
    clippy::too_many_arguments,
    reason = "recursive side-by-side package-to-prefix directory walk"
)]
fn lay_dir<'a, F: Fs>(
    fs: &F,
    staged_root: &F::Dir,
    from_dir: &F::Dir,
    to_dir: &F::Dir,
    from_prefix: &str,
    to_prefix: &str,
    layout: &Layout,
    prefix: &[u8],
    part: &Part<'a>,
    facts: &mut StageFacts<'a>,
) -> Result<(), PrefixError> {
    let archive = part.archive;
    for name in fs.read_dir(from_dir)? {
        let text = name.as_os_str().to_str().ok_or_else(|| PrefixError::Path {
            archive,
            path: format!("{from_prefix}{}", name.as_path().display()),
        })?;
        let from_path = format!("{from_prefix}{text}");
        if from_path == "info" {
            continue;
        }
        let meta = fs.metadata(from_dir, &name)?;
        match meta.kind {
            ObjectKind::Dir => {
                let child_from = fs.open_dir(from_dir, &name)?;
                // Handle `noarch: python` top-level directory remapping once
                // at depth 0, then walk every nested level directly by FD.
                let (child_to, next_to_prefix) = if from_prefix.is_empty()
                    && let Some(lib) = &layout.python
                {
                    if text == "site-packages" {
                        let dest = format!("{lib}/site-packages");
                        let parts: Vec<&str> = dest.split('/').collect();
                        let dir = made(fs, staged_root, &parts)?.ok_or_else(|| {
                            io::Error::new(io::ErrorKind::InvalidInput, "empty noarch target")
                        })?;
                        (dir, format!("{dest}/"))
                    } else if text == "python-scripts" {
                        let dir = ensure_child_dir(fs, staged_root, &Name::new("bin")?)?;
                        (dir, String::from("bin/"))
                    } else {
                        let dir = ensure_child_dir(fs, to_dir, &name)?;
                        (dir, format!("{to_prefix}{text}/"))
                    }
                } else {
                    let dir = ensure_child_dir(fs, to_dir, &name)?;
                    (dir, format!("{to_prefix}{text}/"))
                };
                if !facts.aliases.is_empty() {
                    let dir_key = next_to_prefix.trim_end_matches('/');
                    facts.aliases.remove(Path::new(dir_key));
                }
                lay_dir(
                    fs,
                    staged_root,
                    &child_from,
                    &child_to,
                    &format!("{from_path}/"),
                    &next_to_prefix,
                    layout,
                    prefix,
                    part,
                    facts,
                )?;
            }
            ObjectKind::Symlink => {
                let target = format!("{to_prefix}{text}");
                if !facts.aliases.is_empty() {
                    facts.aliases.remove(Path::new(&target));
                }
                let link_target = fs.read_link(from_dir, &name)?;
                match fs.symlink(to_dir, &name, &link_target) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                        vacate(fs, to_dir, &name)?;
                        fs.symlink(to_dir, &name, &link_target)?;
                    }
                    Err(error) => return Err(error.into()),
                }
                facts.links.insert(target, part.name);
            }
            ObjectKind::File => {
                let target = format!("{to_prefix}{text}");
                if !facts.aliases.is_empty() {
                    facts.aliases.remove(Path::new(&target));
                }
                let rule: Option<&Placeholder> = layout.rewrites.get(&from_path);
                match rule {
                    Some(rule) => {
                        let (file, file_meta) = fs.open_file_with_metadata(from_dir, &name)?;
                        let bytes = fs.read_file(&file)?;
                        let rewritten = relocate::rewrite(&bytes, rule, prefix)
                            .map_err(|source| PrefixError::Relocate { archive, source })?;
                        let executable = file_meta.permissions.bits() & 0o111 != 0;
                        write_new(fs, to_dir, &name, &rewritten, executable)?;
                    }
                    None => {
                        let witness = if fs.prefix_link_admitted(staged_root, from_dir, to_dir) {
                            Some((
                                meta.object,
                                meta.permissions,
                                matches!(meta.permissions.bits(), 0o444 | 0o555),
                            ))
                        } else {
                            None
                        };
                        let linked = if matches!(witness, Some((_, _, false))) {
                            false
                        } else {
                            match fs.hard_link(from_dir, &name, to_dir, &name) {
                                Ok(()) => true,
                                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                                    vacate(fs, to_dir, &name)?;
                                    fs.hard_link(from_dir, &name, to_dir, &name).is_ok()
                                }
                                Err(_) => false,
                            }
                        };
                        if !linked {
                            let (file, file_meta) = fs.open_file_with_metadata(from_dir, &name)?;
                            let executable = file_meta.permissions.bits() & 0o111 != 0;
                            write_new(fs, to_dir, &name, &fs.read_file(&file)?, executable)?;
                        } else if let Some((object, mode, true)) = witness {
                            facts.aliases.insert(target.into(), (object, mode));
                        }
                    }
                }
            }
            ObjectKind::Other => {}
        }
    }
    Ok(())
}

fn lay<'a, F: Fs>(
    caps: &PrefixCaps<'_, F>,
    staged: &F::Dir,
    package: &F::Dir,
    layout: &Layout,
    prefix: &[u8],
    part: &Part<'a>,
    facts: &mut StageFacts<'a>,
) -> Result<(), PrefixError> {
    let fs = caps.fs;
    lay_dir(
        fs, staged, package, staged, "", "", layout, prefix, part, facts,
    )?;
    if layout.python.is_some() && !layout.entry_points.is_empty() {
        let bin = ensure_child_dir(fs, staged, &Name::new("bin")?)?;
        for entry in &layout.entry_points {
            let Some((command, target)) = entry.split_once('=') else {
                continue;
            };
            let Some((module, function)) = target.trim().split_once(':') else {
                continue;
            };
            let (command, module, function) = (command.trim(), module.trim(), function.trim());
            let python = format!("{}/bin/python", String::from_utf8_lossy(prefix));
            let script = format!(
                "#!{python}\n# -*- coding: utf-8 -*-\nimport re\nimport sys\nfrom {module} import {function}\nif __name__ == '__main__':\n    sys.argv[0] = re.sub(r'(-script\\.pyw?|\\.exe)?$', '', sys.argv[0])\n    sys.exit({function}())\n"
            );
            let name = Name::new(command)?;
            if !facts.aliases.is_empty() {
                facts.aliases.remove(&Path::new("bin").join(command));
            }
            write_new(fs, &bin, &name, script.as_bytes(), true)?;
        }
    }
    Ok(())
}

/// Stage and seal the prefix of a solve whose packages are `parts` without
/// publishing it (`#709`, `STORE-24`). The returned `Sealed` holds the tree
/// digest of the assembled prefix (excluding [`TREE_RECORD`]), which is also
/// written into [`TREE_RECORD`] before sealing.
pub fn stage_candidate<F: Fs>(
    parts: &[Part<'_>],
    python: Option<&str>,
    caps: &PrefixCaps<'_, F>,
) -> Result<object::Sealed<F::Dir>, PrefixError> {
    let digest = prefix_digest(parts.iter().map(|part| &part.archive));
    let staged = object::stage(caps.home, caps.fs)?;
    let mut facts = StageFacts::default();
    let tree_digest = match fill(&staged, parts, python, &digest, caps, &mut facts) {
        Ok(tree_digest) => tree_digest,
        Err(error) => {
            object::abandon(staged, caps.home, caps.fs);
            return Err(error);
        }
    };
    Ok(object::seal_prefix(
        staged,
        tree_digest,
        &facts.aliases,
        caps.home,
        caps.fs,
    )?)
}

/// The prefix of a solve whose packages are `parts`, built in `staging/`
/// and published as `store/DIGEST` unless the store holds it. `python` is
/// the `X.Y` of the solve's `python`, for `noarch: python` packages.
/// Every package must already be an object of the store.
///
/// # Errors
///
/// `E0307` for a package that cannot be laid out (a rewrite that does not
/// fit, a `noarch: python` package without Python); the store's errors.
pub fn build<F: Fs>(
    parts: &[Part<'_>],
    python: Option<&str>,
    caps: &PrefixCaps<'_, F>,
) -> Result<Sha256, PrefixError> {
    let digest = prefix_digest(parts.iter().map(|part| &part.archive));
    if object::present(&digest, Area::Shared, caps.home, caps.fs)? {
        return Ok(digest);
    }
    let sealed = stage_candidate(parts, python, caps)?;
    object::publish_prefix(sealed, &digest, caps.home, caps.fs)?;
    Ok(digest)
}

fn fill<'a, F: Fs>(
    staged: &Staged<F::Dir>,
    parts: &[Part<'a>],
    python: Option<&str>,
    digest: &Sha256,
    caps: &PrefixCaps<'_, F>,
    facts: &mut StageFacts<'a>,
) -> Result<Sha256, PrefixError> {
    let fs = caps.fs;
    let prefix = caps.store.join(digest.to_string());
    let prefix = prefix.as_os_str().as_encoded_bytes();
    let mut record = BTreeMap::new();
    let mut opened_packages = Vec::with_capacity(parts.len());
    let mut missing_digests = Vec::new();
    for (idx, part) in parts.iter().enumerate() {
        let package = fs.open_dir(caps.home.store(), &part.archive.name()?)?;
        if let Some(tree) = part.tree {
            record.insert(part.archive, tree);
        } else {
            missing_digests.push((idx, part.archive));
        }
        opened_packages.push(package);
    }
    // Hash any uncached packages in parallel across scoped workers (#860).
    if missing_digests.len() < 2 {
        for (idx, archive) in missing_digests {
            if let Some(package) = opened_packages.get(idx) {
                record.insert(archive, tree::digest(fs, package)?);
            }
        }
    } else {
        let computed: Vec<(Sha256, io::Result<Sha256>)> = std::thread::scope(|scope| {
            let workers: Vec<_> = missing_digests
                .iter()
                .filter_map(|&(idx, archive)| {
                    let package = opened_packages.get(idx)?;
                    Some((archive, scope.spawn(move || tree::digest(fs, package))))
                })
                .collect();
            workers
                .into_iter()
                .map(|(archive, handle)| {
                    let res = handle
                        .join()
                        .unwrap_or_else(|_| Err(io::Error::other("package hash worker panicked")));
                    (archive, res)
                })
                .collect()
        });
        for (archive, res) in computed {
            record.insert(archive, res?);
        }
    }
    for (part, package) in parts.iter().zip(&opened_packages) {
        let layout = layout(fs, package, part.archive, python)?;
        lay(caps, staged.root(), package, &layout, prefix, part, facts)?;
    }
    facts.aliases.remove(Path::new(RECORD));
    let (dirs, last) = split(RECORD);
    let dir = made(fs, staged.root(), &dirs)?;
    let dir = dir.as_ref().unwrap_or(staged.root());
    let text: String = record
        .iter()
        .map(|(archive, tree)| format!("{archive} {tree}\n"))
        .collect();
    let name = Name::new(last)?;
    write_new(fs, dir, &name, text.as_bytes(), false)?;
    validate_links(fs, staged.root(), std::mem::take(&mut facts.links), parts)?;
    // Record the sealed tree digest (excluding `conda-meta/gripsack-tree`
    // itself) before sealing so `doctor --store` can verify the prefix (#709).
    facts.aliases.remove(Path::new(TREE_RECORD));
    let (tree_dirs, tree_last) = split(TREE_RECORD);
    let tree_dir = made(fs, staged.root(), &tree_dirs)?;
    let tree_dir = tree_dir.as_ref().unwrap_or(staged.root());
    let tree_name = Name::new(tree_last)?;
    let tree_digest = tree::digest_excluding(fs, staged.root(), TREE_RECORD.as_bytes())?;
    write_new(
        fs,
        tree_dir,
        &tree_name,
        format!("{tree_digest}\n").as_bytes(),
        false,
    )?;
    Ok(tree_digest)
}

/// Look up a resolved path component-wise without following any link. A later
/// package may have replaced an entire subtree containing an earlier link.
fn node<F: FsRead>(fs: &F, root: &F::Dir, path: &Path) -> io::Result<Option<LinkNode<'static>>> {
    let mut dir = None;
    let mut parts = path.iter().peekable();
    while let Some(part) = parts.next() {
        let name = Name::new(part)?;
        let parent = dir.as_ref().unwrap_or(root);
        let kind = match fs.metadata(parent, &name) {
            Ok(metadata) => metadata.kind,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        if parts.peek().is_none() {
            return Ok(Some(match kind {
                ObjectKind::Dir => LinkNode::Directory,
                ObjectKind::Symlink => LinkNode::Symlink(Cow::Owned(fs.read_link(parent, &name)?)),
                ObjectKind::File | ObjectKind::Other => LinkNode::File,
            }));
        }
        if kind != ObjectKind::Dir {
            return Ok(None);
        }
        dir = Some(fs.open_dir(parent, &name)?);
    }
    Ok(Some(LinkNode::Directory))
}

fn validate_links<F: FsRead>(
    fs: &F,
    root: &F::Dir,
    links: BTreeMap<String, &str>,
    parts: &[Part<'_>],
) -> Result<(), PrefixError> {
    for (path, owner) in links {
        let path = Path::new(&path);
        let Some(LinkNode::Symlink(target)) = node(fs, root, path)? else {
            continue; // Overwritten by a later package or a generated file.
        };
        match validate_prefix_symlink(path, &target, |p| Ok(node(fs, root, p)?)) {
            Ok(()) => {}
            Err(UnpackError::UnsafeArchive { reason, .. }) => {
                return Err(PrefixError::InvalidLink {
                    package: owner.to_owned(),
                    path: path.to_owned(),
                    target: target.into_owned(),
                    reason,
                    packages: parts.iter().map(|p| p.name).collect::<Vec<_>>().join(", "),
                });
            }
            Err(error) => return Err(StoreError::from(error).into()),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noarch_python_files_move_under_the_solves_python() {
        let layout = Layout {
            rewrites: Rewrites::new(),
            python: Some("lib/python3.13".into()),
            entry_points: Vec::new(),
        };
        assert_eq!(
            placed("site-packages/pkg/__init__.py", &layout),
            "lib/python3.13/site-packages/pkg/__init__.py"
        );
        assert_eq!(placed("python-scripts/tool", &layout), "bin/tool");
        assert_eq!(placed("share/x", &layout), "share/x");
    }

    #[test]
    fn the_prefix_is_named_by_its_set_of_archives() {
        let (a, b) = (Sha256::of(b"a"), Sha256::of(b"b"));
        assert_eq!(prefix_digest([&a, &b]), prefix_digest([&b, &a, &a]));
        assert_ne!(prefix_digest([&a]), prefix_digest([&a, &b]));
    }
}
