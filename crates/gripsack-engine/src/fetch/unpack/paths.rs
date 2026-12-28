//! Spec: docs/spec/store.md
//!
//! Name admission and the one directory capability every write goes through.
//!
//! Paths in an archive are strings; what the unpacker can *name* is a single
//! `Name` relative to a directory it holds. Existing ancestors must be real
//! directories (`FsRead::open_dir` refuses to follow a symlink), so no archive
//! link can redirect a later write, and nothing can address a parent.

use super::UnpackError;
use crate::port::{Fs, Name, ObjectKind, Permissions};
use crate::store::Sha256;
use crate::store::tree::{Entry, Node};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;

/// Cap open directory descriptors cached by [`Root`] so large archives stay
/// well below `ulimit -n` (`#860`).
const MAX_CACHED_DIRS: usize = 256;

/// Records unpacked entries in-flight so `seal_with_digest` can compute the
/// exact `store::tree::digest_of` without re-reading extracted files from disk
/// (`#860`).
#[derive(Default)]
pub(super) struct TreeRecorder {
    entries: BTreeMap<Vec<u8>, Node>,
    dirs: BTreeSet<Vec<u8>>,
    non_empty_dirs: BTreeSet<Vec<u8>>,
}

fn encode_rel(path: &Path) -> Vec<u8> {
    let mut out = Vec::new();
    for part in path.components() {
        if let Component::Normal(name) = part {
            if !out.is_empty() {
                out.push(b'/');
            }
            out.extend_from_slice(name.as_encoded_bytes());
        }
    }
    out
}

impl TreeRecorder {
    fn mark_ancestors(&mut self, path: &[u8]) {
        let mut rest = path;
        while let Some(pos) = rest.iter().rposition(|&b| b == b'/') {
            if let Some(parent) = rest.get(..pos) {
                if !self.non_empty_dirs.insert(parent.to_vec()) {
                    break;
                }
                rest = parent;
            } else {
                break;
            }
        }
    }

    pub(super) fn record_dir(&mut self, relative: &Path) {
        let key = encode_rel(relative);
        if key.is_empty() {
            return;
        }
        self.mark_ancestors(&key);
        self.dirs.insert(key);
    }

    pub(super) fn record_file(&mut self, relative: &Path, executable: bool, content: Sha256) {
        let key = encode_rel(relative);
        if key.is_empty() {
            return;
        }
        self.mark_ancestors(&key);
        self.entries.insert(
            key,
            Node::File {
                executable,
                content,
            },
        );
    }

    pub(super) fn record_symlink(&mut self, relative: &Path, target: &Path) {
        let key = encode_rel(relative);
        if key.is_empty() {
            return;
        }
        self.mark_ancestors(&key);
        self.entries.insert(
            key,
            Node::Link {
                target: target.as_os_str().as_encoded_bytes().to_vec(),
            },
        );
    }

    pub(super) fn file_node(&self, relative: &Path) -> Option<(bool, Sha256)> {
        let key = encode_rel(relative);
        match self.entries.get(&key) {
            Some(Node::File {
                executable,
                content,
            }) => Some((*executable, *content)),
            _ => None,
        }
    }

    pub(super) fn into_entries(self) -> Vec<Entry> {
        let mut out = Vec::with_capacity(self.entries.len() + self.dirs.len());
        for (path, node) in self.entries {
            out.push(Entry { path, node });
        }
        for dir in self.dirs {
            if !self.non_empty_dirs.contains(&dir) {
                out.push(Entry {
                    path: dir,
                    node: Node::EmptyDir,
                });
            }
        }
        out
    }
}

/// Strip one leading directory component from in-flight recorded entries
/// (`strip = 1`). Returns `None` if entries do not share one top-level dir.
pub(crate) fn strip_one(entries: Vec<Entry>) -> Option<Vec<Entry>> {
    if entries.is_empty() {
        return None;
    }
    if entries.len() == 1
        && let Some(only) = entries.first()
        && only.node == Node::EmptyDir
        && !only.path.contains(&b'/')
    {
        return Some(Vec::new());
    }
    let mut top: Option<Vec<u8>> = None;
    let mut stripped = Vec::with_capacity(entries.len());
    for entry in entries {
        let slash = entry.path.iter().position(|&b| b == b'/')?;
        let head = entry.path.get(..slash)?;
        let rest = entry.path.get(slash.saturating_add(1)..)?;
        if rest.is_empty() {
            return None;
        }
        match &top {
            Some(existing) if existing.as_slice() == head => {}
            Some(_) => return None,
            None => top = Some(head.to_vec()),
        }
        stripped.push(Entry {
            path: rest.to_vec(),
            node: entry.node,
        });
    }
    Some(stripped)
}

pub(super) fn violation(path: &Path, reason: &'static str) -> UnpackError {
    UnpackError::UnsafeArchive {
        entry: path.to_owned(),
        reason,
    }
}

pub(super) fn relative(path: &Path) -> Result<PathBuf, UnpackError> {
    if path.as_os_str().len() > 4096 {
        return Err(violation(path, "name is too long"));
    }
    let mut normalized = PathBuf::new();
    for part in path.components() {
        match part {
            Component::Normal(name) => normalized.push(name),
            Component::CurDir => {}
            Component::ParentDir => return Err(violation(path, "escapes via ..")),
            _ => return Err(violation(path, "is absolute, outside the payload")),
        }
    }
    Ok(normalized)
}

pub(super) fn link_target(path: &Path, target: &Path, hard: bool) -> Result<PathBuf, UnpackError> {
    if target.as_os_str().len() > 4096 {
        return Err(violation(path, "link target is too long"));
    }
    let mut resolved = if hard {
        PathBuf::new()
    } else {
        path.parent().unwrap_or(Path::new("")).to_owned()
    };
    for part in target.components() {
        match part {
            Component::Normal(name) => resolved.push(name),
            Component::CurDir => {}
            Component::ParentDir if resolved.pop() => {}
            Component::ParentDir => return Err(violation(path, "link target escapes the payload")),
            _ => return Err(violation(path, "link target is absolute")),
        }
    }
    Ok(resolved)
}

fn component_name(path: &Path, part: &std::ffi::OsStr) -> Result<Name, UnpackError> {
    Name::new(part).map_err(|_| violation(path, "name is not a single directory entry"))
}

/// The payload root: one directory capability on an `Fs`, with a bounded
/// cache of verified open ancestor directory handles (`#860`).
pub(super) struct Root<'a, S: Fs> {
    storage: &'a S,
    dir: &'a S::Dir,
    cache: RefCell<BTreeMap<PathBuf, Rc<S::Dir>>>,
}

impl<'a, S: Fs> Root<'a, S> {
    pub(super) fn new(storage: &'a S, dir: &'a S::Dir) -> Self {
        Self {
            storage,
            dir,
            cache: RefCell::new(BTreeMap::new()),
        }
    }

    pub(super) fn storage(&self) -> &'a S {
        self.storage
    }

    /// Open (and with `create`, make) every ancestor of `relative`, then run `then`
    /// with the last directory and the final name. Every ancestor must be a real
    /// directory: an existing symlink or file is a violation.
    fn with_parent<T>(
        &self,
        relative: &Path,
        create: bool,
        then: impl FnOnce(&S::Dir, &Name) -> Result<T, UnpackError>,
    ) -> Result<T, UnpackError> {
        let parts: Vec<_> = relative
            .components()
            .map(|part| match part {
                Component::Normal(name) => Ok(name),
                _ => Err(violation(relative, "path is not relative and normalized")),
            })
            .collect::<Result<_, _>>()?;
        let Some((last, ancestors)) = parts.split_last() else {
            return Err(violation(relative, "entry does not name a payload child"));
        };
        if ancestors.is_empty() {
            return then(self.dir, &component_name(relative, last)?);
        }
        let parent_dir = self.ensure_ancestors(ancestors, relative, create)?;
        then(&parent_dir, &component_name(relative, last)?)
    }

    fn ensure_ancestors(
        &self,
        ancestors: &[&std::ffi::OsStr],
        relative: &Path,
        create: bool,
    ) -> Result<Rc<S::Dir>, UnpackError> {
        let mut full = PathBuf::new();
        for part in ancestors {
            full.push(part);
        }
        if let Some(hit) = self.cache.borrow().get(&full).cloned() {
            return Ok(hit);
        }
        let mut prefix = PathBuf::new();
        let mut held: Option<Rc<S::Dir>> = None;
        for part in ancestors {
            prefix.push(part);
            if let Some(hit) = self.cache.borrow().get(&prefix).cloned() {
                held = Some(hit);
                continue;
            }
            let name = component_name(relative, part)?;
            let current = held.as_deref().unwrap_or(self.dir);
            let next = Rc::new(self.real_dir(current, &name, relative, create)?);
            let mut cache = self.cache.borrow_mut();
            if cache.len() >= MAX_CACHED_DIRS {
                cache.clear();
            }
            cache.insert(prefix.clone(), Rc::clone(&next));
            held = Some(next);
        }
        held.ok_or_else(|| violation(relative, "entry does not name a payload child"))
    }

    fn real_dir(
        &self,
        parent: &S::Dir,
        name: &Name,
        relative: &Path,
        create: bool,
    ) -> Result<S::Dir, UnpackError> {
        match self.storage.open_dir(parent, name) {
            Ok(dir) => Ok(dir),
            Err(error) if error.kind() == io::ErrorKind::NotFound && create => {
                self.storage
                    .create_dir(parent, name, Permissions::new(0o755))?;
                Ok(self.storage.open_dir(parent, name)?)
            }
            Err(error) => {
                if let Ok(meta) = self.storage.metadata(parent, name)
                    && meta.kind != ObjectKind::Dir
                {
                    return Err(violation(
                        relative,
                        "payload ancestor is not a real directory",
                    ));
                }
                Err(error.into())
            }
        }
    }

    /// Existing parents must be actual directories; missing ones are created.
    pub(super) fn directories(&self, relative: &Path) -> Result<(), UnpackError> {
        if relative.as_os_str().is_empty() {
            return Ok(());
        }
        let parts: Vec<_> = relative
            .components()
            .map(|part| match part {
                Component::Normal(name) => Ok(name),
                _ => Err(violation(relative, "path is not relative and normalized")),
            })
            .collect::<Result<_, _>>()?;
        if parts.is_empty() {
            return Ok(());
        }
        self.ensure_ancestors(&parts, relative, true).map(|_| ())
    }

    pub(super) fn file(&self, relative: &Path) -> Result<S::File, UnpackError> {
        self.with_parent(relative, true, |parent, name| {
            match self
                .storage
                .create_file(parent, name, Permissions::new(0o600))
            {
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Err(violation(
                    relative,
                    "payload file would replace an existing name",
                )),
                result => result.map_err(UnpackError::from),
            }
        })
    }

    pub(super) fn symlink(&self, relative: &Path, target: &Path) -> Result<(), UnpackError> {
        self.with_parent(relative, true, |parent, name| {
            match self.storage.symlink(parent, name, target) {
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Err(violation(
                    relative,
                    "payload link would replace an existing name",
                )),
                result => result.map_err(UnpackError::from),
            }
        })
    }

    /// Try to hard-link an already unpacked regular file at `target` to `relative`.
    /// Returns `Ok(true)` if linked, `Ok(false)` if the filesystem refused hard
    /// links (so the caller can fall back to copying bytes), or `Err` on a
    /// conflict/violation.
    pub(super) fn hard_link(&self, target: &Path, relative: &Path) -> Result<bool, UnpackError> {
        self.with_parent(target, false, |src_dir, src_name| {
            self.with_parent(relative, true, |dst_dir, dst_name| {
                match self.storage.hard_link(src_dir, src_name, dst_dir, dst_name) {
                    Ok(()) => Ok(true),
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Err(violation(
                        relative,
                        "payload file would replace an existing name",
                    )),
                    Err(_) => Ok(false),
                }
            })
        })
    }

    /// The bytes and permission bits of an already unpacked regular file.
    pub(super) fn contents(&self, relative: &Path) -> Result<(Vec<u8>, Permissions), UnpackError> {
        self.with_parent(relative, false, |parent, name| {
            let meta = self.storage.metadata(parent, name)?;
            if meta.kind != ObjectKind::File {
                return Err(violation(
                    relative,
                    "hard link does not target a regular payload file",
                ));
            }
            Ok((self.storage.read(parent, name)?, meta.permissions))
        })
    }
}
