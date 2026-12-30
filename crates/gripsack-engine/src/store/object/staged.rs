//! Spec: docs/spec/store.md
//!
//! A private directory not yet visible as an object: how one is made,
//! hoisted and removed.

use super::unseal;
use crate::port::{Fs, Name, ObjectKind};
use crate::store::{Area, Home, PRIVATE};
use std::io;

/// A private directory under `staging/`, or beside the objects of one
/// root ([`stage_beside`]), not yet visible as an object.
#[derive(Debug)]
pub struct Staged<D> {
    pub(super) name: Name,
    pub(super) root: D,
    /// The root it was made in, when not `staging/`.
    pub(super) beside: Option<Area>,
}

/// The directory a staged tree's name is in.
pub(super) fn parent<'a, D>(staged: &Staged<D>, home: &'a Home<D>) -> &'a D {
    match staged.beside {
        Some(area) => home.root(area),
        None => &home.staging,
    }
}

/// The names [`stage_beside`] gives start with this, which no object's does.
pub(super) const BESIDE: &str = ".staged-";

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

/// A fresh, empty directory under `staging/`: the first free number, taken
/// by an exclusive `mkdir`, so two fetches never share one.
pub fn stage<F: Fs>(home: &Home<F::Dir>, fs: &F) -> io::Result<Staged<F::Dir>> {
    for number in 0..=u64::MAX {
        let name = Name::new(number.to_string())?;
        match fs.create_dir(&home.staging, &name, PRIVATE) {
            Ok(()) => {
                let root = fs.open_dir(&home.staging, &name)?;
                fs.set_dir_mode(&root, PRIVATE)?;
                return Ok(Staged {
                    name,
                    root,
                    beside: None,
                });
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::other("staging/ has no free name"))
}

/// [`stage`], but in the root of `area` itself, under a name no object has:
/// what came out of `$HOME` is published by a rename within one directory,
/// which a power loss cannot leave under two names, and never passes
/// through `staging/` (`DEP-18`). What a crash leaves is swept like
/// `staging/` ([`sweep`](super::sweep())).
///
/// # Errors
///
/// What the port refuses.
pub fn stage_beside<F: Fs>(home: &Home<F::Dir>, area: Area, fs: &F) -> io::Result<Staged<F::Dir>> {
    let dir = home.root(area);
    for number in 0..=u64::MAX {
        let name = Name::new(format!("{BESIDE}{number}"))?;
        match fs.create_dir(dir, &name, PRIVATE) {
            Ok(()) => {
                let root = fs.open_dir(dir, &name)?;
                fs.set_dir_mode(&root, PRIVATE)?;
                return Ok(Staged {
                    name,
                    root,
                    beside: Some(area),
                });
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::other("the root has no free name to stage in"))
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
                return Ok(Staged {
                    name,
                    root,
                    beside: None,
                });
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
        .and_then(|()| fs.remove_tree(parent(&staged, home), &staged.name))
        .ok();
}
