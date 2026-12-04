//! Spec: docs/spec/store.md
//!
//! Name admission and the one directory capability every write goes through.
//!
//! Paths in an archive are strings; what the unpacker can *name* is a single
//! `Name` relative to a directory it holds. Existing ancestors must be real
//! directories (`Storage::open_dir` refuses to follow a symlink), so no archive
//! link can redirect a later write, and nothing can address a parent.

use super::UnpackError;
use crate::port::{Name, ObjectKind, Permissions, Storage};
use std::io;
use std::path::{Component, Path, PathBuf};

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

/// The payload root: one directory capability on a `Storage`.
pub(super) struct Root<'a, S: Storage> {
    storage: &'a S,
    dir: &'a S::Dir,
}

impl<'a, S: Storage> Root<'a, S> {
    pub(super) fn new(storage: &'a S, dir: &'a S::Dir) -> Self {
        Self { storage, dir }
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
        let mut held: Option<S::Dir> = None;
        for part in ancestors {
            let name = component_name(relative, part)?;
            let current = held.as_ref().unwrap_or(self.dir);
            let next = self.real_dir(current, &name, relative, create)?;
            held = Some(next);
        }
        let current = held.as_ref().unwrap_or(self.dir);
        then(current, &component_name(relative, last)?)
    }

    fn real_dir(
        &self,
        parent: &S::Dir,
        name: &Name,
        relative: &Path,
        create: bool,
    ) -> Result<S::Dir, UnpackError> {
        match self.storage.metadata(parent, name) {
            Ok(meta) if meta.kind == ObjectKind::Dir => {}
            Ok(_) => {
                return Err(violation(
                    relative,
                    "payload ancestor is not a real directory",
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound && create => {
                self.storage
                    .create_dir(parent, name, Permissions::new(0o755))?;
            }
            Err(error) => return Err(error.into()),
        }
        Ok(self.storage.open_dir(parent, name)?)
    }

    /// Existing parents must be actual directories; missing ones are created.
    pub(super) fn directories(&self, relative: &Path) -> Result<(), UnpackError> {
        if relative.as_os_str().is_empty() {
            return Ok(());
        }
        self.with_parent(relative, true, |parent, name| {
            self.real_dir(parent, name, relative, true).map(|_| ())
        })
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
