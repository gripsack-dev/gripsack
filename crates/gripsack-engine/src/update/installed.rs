//! Spec: docs/spec/cli.md
//!
//! The installed binary: where it is, and whether it is still the file seen.

use super::LINKS;
use crate::port::{FsRead, Metadata, Name, ObjectId, ObjectKind};
use crate::workspace::reach;
use sha2::{Digest, Sha256};
use std::ffi::{OsStr, OsString};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// The installed binary: its directory, pinned, and its name there. Reached
/// from the root with every link followed, the install link included, so the
/// file that is replaced is the link's target and not the link.
pub struct Installed<D> {
    pub(super) dir: D,
    parent: PathBuf,
    /// The directory's identity, to see it moved: none for the root.
    identity: Option<ObjectId>,
    pub(super) name: Name,
}

/// The parent of `path` and its last name.
fn split(path: &Path) -> io::Result<(&Path, Name)> {
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => Ok((parent, Name::new(name)?)),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the executable has no name",
        )),
    }
}

/// The identity of the directory reached last, seen from the one above it.
fn identity<F: FsRead>(fs: &F, dirs: &[F::Dir], names: &[Name]) -> io::Result<Option<ObjectId>> {
    match (dirs.iter().rev().nth(1), names.last()) {
        (Some(above), Some(name)) => Ok(Some(fs.metadata(above, name)?.object)),
        _ => Ok(None),
    }
}

/// The name Linux gives a replaced binary, `NAME (deleted)`, without the
/// suffix.
#[tauten::pure]
fn deleted(name: &Name) -> Option<&OsStr> {
    name.as_os_str()
        .as_bytes()
        .strip_suffix(b" (deleted)")
        .filter(|kept| !kept.is_empty())
        .map(OsStr::from_bytes)
}

impl<D> Installed<D> {
    /// Find the binary `exe` names: `std::env::current_exe` of the running
    /// one. Linux spells a replaced binary `PATH (deleted)`; that suffix is
    /// dropped only when no file has the name with it.
    pub fn find<F: FsRead<Dir = D>>(fs: &F, exe: &Path) -> io::Result<Self> {
        let mut path = exe.to_owned();
        let mut links = 0_usize;
        loop {
            let (parent, name) = split(&path)?;
            let reached = reach(fs, parent)?;
            let parent = reached.path();
            let identity = identity(fs, &reached.dirs, &reached.names)?;
            let Some(dir) = reached.dirs.into_iter().next_back() else {
                return Err(io::ErrorKind::NotADirectory.into());
            };
            let metadata = match fs.metadata(&dir, &name) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    let Some(kept) = deleted(&name) else {
                        return Err(error);
                    };
                    path = parent.join(kept);
                    continue;
                }
                found => found?,
            };
            match metadata.kind {
                ObjectKind::File => {
                    return Ok(Self {
                        dir,
                        parent,
                        identity,
                        name,
                    });
                }
                ObjectKind::Symlink => {
                    links = links.saturating_add(1);
                    if links > LINKS {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidInput,
                            "too many links to follow",
                        ));
                    }
                    path = parent.join(fs.read_link(&dir, &name)?);
                }
                ObjectKind::Dir | ObjectKind::Other => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "the executable is not a regular file",
                    ));
                }
            }
        }
    }

    /// Its path, without a link in it.
    pub fn path(&self) -> PathBuf {
        self.parent.join(self.name.as_path())
    }

    /// The directory it is in.
    pub fn parent(&self) -> &Path {
        &self.parent
    }

    /// The lock that one self-update at a time holds, a file beside the
    /// binary. It is never removed: a waiter must lock the same file.
    pub fn lock_name(&self) -> io::Result<Name> {
        let digest = hex::encode(Sha256::digest(self.name.as_os_str().as_bytes()));
        Ok(Name::new(format!(".grip-self-update-{digest}.flock"))?)
    }

    /// The name the new binary is written under before it is renamed.
    pub(super) fn staged(&self) -> io::Result<Name> {
        let mut name = OsString::from(".");
        name.push(self.name.as_os_str());
        name.push(".self-update");
        Ok(Name::new(name)?)
    }

    /// The directory is still the one its path reaches from the root.
    fn check_parent<F: FsRead<Dir = D>>(&self, fs: &F) -> io::Result<()> {
        let reached = reach(fs, &self.parent)?;
        let identity = identity(fs, &reached.dirs, &reached.names)?;
        if reached.path() != self.parent || identity != self.identity {
            return Err(io::Error::other(
                "executable parent changed during self-update",
            ));
        }
        Ok(())
    }

    /// The installed file as it is now.
    pub fn snapshot<F: FsRead<Dir = D>>(&self, fs: &F) -> io::Result<Metadata> {
        self.check_parent(fs)?;
        let metadata = fs.metadata(&self.dir, &self.name)?;
        if metadata.kind != ObjectKind::File {
            return Err(io::Error::other(
                "installed executable is no longer a regular file",
            ));
        }
        Ok(metadata)
    }

    /// The installed file is still `seen`.
    pub(super) fn unchanged<F: FsRead<Dir = D>>(&self, fs: &F, seen: &Metadata) -> io::Result<()> {
        if self.snapshot(fs)? != *seen {
            return Err(io::Error::other(
                "installed executable changed outside the self-update lock; retry",
            ));
        }
        Ok(())
    }
}
