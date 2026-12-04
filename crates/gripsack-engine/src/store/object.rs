//! Spec: docs/spec/store.md
//!
//! Staging, sealing and publishing a tree. The three steps are three types,
//! so nothing reaches `store/` or `private/` that was not hashed here
//! (`STORE-1`): [`stage`] gives a private directory under `staging/`,
//! [`seal`] names it by its digest, fixes its modes and syncs it, and
//! [`publish`] renames it to `DIGEST` under the root of its [`Area`]. A
//! crash leaves debris in `staging/`, never a partial object.
//!
//! The root of an object is the one directory that gets its `0555` after it
//! has its name: a directory moves to another parent only while its owner
//! may write it. [`present`] finishes a root a crash left in between.

use super::tree;
use super::{Area, Home, PRIVATE, Sha256, StoreError};
use crate::port::{Fs, FsRead, Name, ObjectKind, Permissions};
use std::io;

const FILE: Permissions = Permissions::new(0o444);
const EXECUTABLE: Permissions = Permissions::new(0o555);
const DIRECTORY: Permissions = Permissions::new(0o555);

/// A private directory under `staging/`, not yet visible as an object.
#[derive(Debug)]
pub struct Staged<D> {
    name: Name,
    root: D,
}

impl<D> Staged<D> {
    /// The directory to fill.
    pub fn root(&self) -> &D {
        &self.root
    }

    /// Its name under `staging/`, for a program given its path, or what is
    /// renamed somewhere other than `store/`: a prepared environment.
    pub fn name(&self) -> &Name {
        &self.name
    }
}

/// A [`Staged`] whose digest was computed and whose content is read-only and
/// durable. Only [`seal`] builds one.
#[derive(Debug)]
pub struct Sealed<D> {
    staged: Staged<D>,
    digest: Sha256,
}

impl<D> Sealed<D> {
    pub fn digest(&self) -> Sha256 {
        self.digest
    }
}

/// A fresh, empty directory under `staging/`: the first free number, taken
/// by an exclusive `mkdir`, so two fetches never share one.
pub fn stage<F: Fs>(home: &Home<F::Dir>, fs: &F) -> io::Result<Staged<F::Dir>> {
    for number in 0..=u64::MAX {
        let name = Name::new(number.to_string())?;
        match fs.create_dir(&home.staging, &name, PRIVATE) {
            Ok(()) => {
                let root = fs.open_dir(&home.staging, &name)?;
                fs.set_dir_mode(&root, PRIVATE)?;
                return Ok(Staged { name, root });
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::other("staging/ has no free name"))
}

/// Make the one directory a staged tree consists of the staged tree: the
/// `strip = 1` of an archive whose entries all lie under one top-level
/// directory (docs/spec/select.md). The directory moves to a free name of
/// `staging/` in one rename, and what staged it is removed. A tree that is
/// not one directory is refused and removed.
pub fn hoist<F: Fs>(
    staged: Staged<F::Dir>,
    home: &Home<F::Dir>,
    fs: &F,
) -> io::Result<Staged<F::Dir>> {
    match hoisted(&staged, home, fs) {
        Ok(inner) => {
            abandon(staged, home, fs);
            Ok(inner)
        }
        Err(error) => {
            abandon(staged, home, fs);
            Err(error)
        }
    }
}

fn hoisted<F: Fs>(
    staged: &Staged<F::Dir>,
    home: &Home<F::Dir>,
    fs: &F,
) -> io::Result<Staged<F::Dir>> {
    let not_one = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "the tree is not one top-level directory, so one cannot be stripped",
        )
    };
    let names = fs.read_dir(&staged.root)?;
    let [top] = names.as_slice() else {
        return Err(not_one());
    };
    if fs.metadata(&staged.root, top)?.kind != ObjectKind::Dir {
        return Err(not_one());
    }
    // A directory moves to another parent only while its owner may write it.
    fs.set_dir_mode(&fs.open_dir(&staged.root, top)?, PRIVATE)?;
    for number in 0..=u64::MAX {
        let name = Name::new(number.to_string())?;
        match fs.rename_noreplace(&staged.root, top, &home.staging, &name) {
            Ok(()) => {
                let root = fs.open_dir(&home.staging, &name)?;
                return Ok(Staged { name, root });
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::other("staging/ has no free name"))
}

/// Remove a staged tree. What cannot be removed stays in `staging/` like
/// what a crash leaves, and gc removes it.
pub fn abandon<F: Fs>(staged: Staged<F::Dir>, home: &Home<F::Dir>, fs: &F) {
    unseal(fs, &staged.root)
        .and_then(|()| fs.remove_tree(&home.staging, &staged.name))
        .ok();
}

/// Give the owner back the write bit of every directory below `dir`: an
/// entry is removed only from a directory its owner may write.
fn unseal<F: Fs>(fs: &F, dir: &F::Dir) -> io::Result<()> {
    for name in fs.read_dir(dir)? {
        if fs.metadata(dir, &name)?.kind == ObjectKind::Dir {
            let child = fs.open_dir(dir, &name)?;
            fs.set_dir_mode(&child, PRIVATE)?;
            unseal(fs, &child)?;
        }
    }
    Ok(())
}

/// Compute the tree digest, which must be `expected` when the lock has one
/// (`E0302`), then make the tree what the store keeps: every file `0444` or
/// `0555` by its kind, every directory below the root `0555`, all of it
/// synced. A tree that is refused is removed.
pub fn seal<F: Fs>(
    staged: Staged<F::Dir>,
    expected: Option<&Sha256>,
    home: &Home<F::Dir>,
    fs: &F,
) -> Result<Sealed<F::Dir>, StoreError> {
    match sealed(&staged.root, expected, fs) {
        Ok(digest) => Ok(Sealed { staged, digest }),
        Err(error) => {
            abandon(staged, home, fs);
            Err(error)
        }
    }
}

fn sealed<F: Fs>(root: &F::Dir, expected: Option<&Sha256>, fs: &F) -> Result<Sha256, StoreError> {
    let actual = tree::digest(fs, root)?;
    if let Some(&expected) = expected
        && expected != actual
    {
        return Err(StoreError::TreeDigest { expected, actual });
    }
    harden(fs, root)?;
    fs.sync_dir(root)?;
    Ok(actual)
}

/// Exact modes, then the barrier, children first: a mode is on disk before
/// the object has its name.
fn harden<F: Fs>(fs: &F, dir: &F::Dir) -> io::Result<()> {
    for name in fs.read_dir(dir)? {
        match fs.metadata(dir, &name)?.kind {
            ObjectKind::File => {
                let (file, meta) = fs.open_file_with_metadata(dir, &name)?;
                let executable = meta.permissions.bits() & 0o111 != 0;
                fs.set_mode(&file, if executable { EXECUTABLE } else { FILE })?;
                fs.sync_file(&file)?;
            }
            ObjectKind::Dir => {
                let child = fs.open_dir(dir, &name)?;
                harden(fs, &child)?;
                close(fs, &child)?;
            }
            // A link has no mode of its own; `tree::digest` refused the rest.
            ObjectKind::Symlink | ObjectKind::Other => {}
        }
    }
    Ok(())
}

fn close<F: Fs>(fs: &F, dir: &F::Dir) -> io::Result<()> {
    fs.set_dir_mode(dir, DIRECTORY)?;
    fs.sync_dir(dir)
}

/// Give the sealed tree its name, `DIGEST` under the root of `area`, in one
/// rename. When the name is taken, someone published the same object:
/// theirs is kept as it is and the staged copy is removed.
pub fn publish<F: Fs>(
    sealed: Sealed<F::Dir>,
    area: Area,
    home: &Home<F::Dir>,
    fs: &F,
) -> Result<Sha256, StoreError> {
    let Sealed { staged, digest } = sealed;
    place(staged, &digest, area, home, fs)?;
    Ok(digest)
}

/// The SHA-256 of bytes that were hashed in this process. Only
/// [`Hashed::of`] builds one, so a Package object cannot be named by a
/// digest somebody merely stated (`STORE-1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hashed(Sha256);

impl Hashed {
    pub fn of(bytes: &[u8]) -> Self {
        Self(Sha256::of(bytes))
    }

    pub fn digest(&self) -> Sha256 {
        self.0
    }
}

/// Publish a sealed tree as the Package object of the Conda archive it was
/// extracted from: `store/ARCHIVE`, named by the digest of the archive and
/// not by its tree (D-0007). A package is part of a tool, so it is shared. Returns the tree digest, which whoever refers
/// to the package records beside its name: it is what `doctor --store`
/// compares the object with.
pub fn publish_package<F: Fs>(
    sealed: Sealed<F::Dir>,
    archive: &Hashed,
    home: &Home<F::Dir>,
    fs: &F,
) -> Result<Sha256, StoreError> {
    let Sealed { staged, digest } = sealed;
    place(staged, &archive.digest(), Area::Shared, home, fs)?;
    Ok(digest)
}

/// Publish a sealed tree as the Conda prefix `name`, the digest of its
/// packages (`fetch::conda::prefix::prefix_digest`): a prefix embeds its own
/// path, so it is named by its inputs and not by its tree (D-0007). Every
/// file in it was hashed in this process or is a package's, which was.
pub fn publish_prefix<F: Fs>(
    sealed: Sealed<F::Dir>,
    name: &Sha256,
    home: &Home<F::Dir>,
    fs: &F,
) -> Result<(), StoreError> {
    let Sealed { staged, .. } = sealed;
    place(staged, name, Area::Shared, home, fs)
}

/// Whether the object `name` holds the tree `tree`: [`verify`] for an
/// object that is not named by its tree.
pub fn verify_package<F: FsRead>(
    name: &Sha256,
    tree: &Sha256,
    home: &Home<F::Dir>,
    fs: &F,
) -> io::Result<bool> {
    let root = fs.open_dir(&home.store, &name.name()?)?;
    Ok(tree::digest(fs, &root)? == *tree)
}

/// The rename that makes a staged tree the object `name`.
fn place<F: Fs>(
    staged: Staged<F::Dir>,
    name: &Sha256,
    area: Area,
    home: &Home<F::Dir>,
    fs: &F,
) -> Result<(), StoreError> {
    let digest = name;
    let root = home.root(area);
    match fs.rename_noreplace(&home.staging, &staged.name, root, &digest.name()?) {
        Ok(()) => {
            fs.sync_dir(root)?;
            close(fs, &staged.root)?;
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            abandon(staged, home, fs);
            present(digest, area, home, fs)?;
        }
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

/// Whether the root of `area` holds `digest`. An object whose root a crash
/// left writable, between its rename and its `0555`, gets it here.
pub fn present<F: Fs>(
    digest: &Sha256,
    area: Area,
    home: &Home<F::Dir>,
    fs: &F,
) -> io::Result<bool> {
    let name = digest.name()?;
    let root = home.root(area);
    match fs.metadata(root, &name) {
        Ok(found) => {
            if found.permissions != DIRECTORY {
                close(fs, &fs.open_dir(root, &name)?)?;
            }
            Ok(true)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// Whether the object `digest` of `area` still hashes to its name
/// (`doctor --store`).
pub fn verify<F: FsRead>(
    digest: &Sha256,
    area: Area,
    home: &Home<F::Dir>,
    fs: &F,
) -> io::Result<bool> {
    let root = fs.open_dir(home.root(area), &digest.name()?)?;
    Ok(tree::digest(fs, &root)? == *digest)
}

/// Store one file as the tree of one entry, `store/DIGEST/NAME` or
/// `private/DIGEST/NAME` by `area`: `name` is the final component of where
/// it is deployed, and its kind is executable exactly when `source` has an
/// execute bit.
pub fn put_file<F: Fs>(
    name: &Name,
    bytes: &[u8],
    source: Permissions,
    area: Area,
    home: &Home<F::Dir>,
    fs: &F,
) -> Result<Sha256, StoreError> {
    let staged = stage(home, fs)?;
    if let Err(error) = write_one(fs, &staged.root, name, bytes, source) {
        abandon(staged, home, fs);
        return Err(error.into());
    }
    publish(seal(staged, None, home, fs)?, area, home, fs)
}

fn write_one<F: Fs>(
    fs: &F,
    dir: &F::Dir,
    name: &Name,
    bytes: &[u8],
    source: Permissions,
) -> io::Result<()> {
    let mut file = fs.create_file(dir, name, Permissions::new(0o600))?;
    fs.write(&mut file, bytes)?;
    // What `seal` reads the kind from; the umask has no say.
    let executable = source.bits() & 0o111 != 0;
    fs.set_mode(
        &file,
        if executable {
            PRIVATE
        } else {
            Permissions::new(0o600)
        },
    )
}
