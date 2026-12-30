//! Spec: docs/spec/store.md
//!
//! The rename that gives a sealed tree its name.

use super::staged::parent;
use super::{Hashed, Sealed, Staged, abandon, present};
use crate::fs_exec::{self, Slots};
use crate::port::Fs;
use crate::store::{Area, Home, PRIVATE, Sha256, StoreError};
use gripsack_kernel::fs_plan;
use std::io;

/// Name a tree [`seal_closed`](super::seal_closed) sealed beside the root of `area`: close the
/// staged root `0555`, sync it, and rename within that root via
/// `fs_plan::publish_beside_plan` + `fs_exec::run` (#649, #843). The caller
/// syncs the root once after its last name and before anything names the
/// object. When the name is taken, the staged copy is removed and the object
/// there is [`present`]'s.
///
/// # Errors
///
/// What the port refuses, and `InvalidInput` for a tree not staged beside
/// `area`.
pub fn name_beside<F: Fs>(
    sealed: Sealed<F::Dir>,
    area: Area,
    home: &Home<F::Dir>,
    fs: &F,
) -> Result<Sha256, StoreError> {
    let Sealed { staged, digest } = sealed;
    if staged.beside != Some(area) {
        abandon(staged, home, fs);
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a tree is named only in the root it was staged beside",
        )
        .into());
    }
    let root = home.root(area);
    let target = digest.name()?;
    let mut slots = Slots::new();
    let root_slot = slots.push_dir(root)?;
    let staged_slot = slots.push_dir(&staged.root)?;
    let staged_name = slots.push_name(staged.name.clone())?;
    let target_name = slots.push_name(target)?;
    let ops = fs_plan::publish_beside_plan(root_slot, staged_slot, staged_name, target_name, false);
    match fs_exec::run(fs, &ops, &[root_slot], &mut slots) {
        Ok(()) => Ok(digest),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            fs.set_dir_mode(&staged.root, PRIVATE)?;
            abandon(staged, home, fs);
            present(&digest, area, home, fs)?;
            Ok(digest)
        }
        Err(error) => Err(error.into()),
    }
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

/// The rename that makes a staged tree the object `name`, lowered to
/// `fs_plan` + `fs_exec::run` (`#843`).
fn place<F: Fs>(
    staged: Staged<F::Dir>,
    name: &Sha256,
    area: Area,
    home: &Home<F::Dir>,
    fs: &F,
) -> Result<(), StoreError> {
    let digest = name;
    let root = home.root(area);
    let from = parent(&staged, home);
    let target = digest.name()?;
    let mut slots = Slots::new();
    let staged_slot = slots.push_dir(&staged.root)?;
    let root_slot = slots.push_dir(root)?;
    let staged_name = slots.push_name(staged.name.clone())?;
    let target_name = slots.push_name(target)?;
    let ops = if staged.beside == Some(area) {
        fs_plan::publish_beside_plan(root_slot, staged_slot, staged_name, target_name, true)
    } else {
        let from_slot = slots.push_dir(from)?;
        fs_plan::publish_cross_dir_plan(from_slot, staged_slot, staged_name, root_slot, target_name)
    };
    match fs_exec::run(fs, &ops, &[root_slot], &mut slots) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            if staged.beside == Some(area) {
                fs.set_dir_mode(&staged.root, PRIVATE)?;
            }
            abandon(staged, home, fs);
            present(digest, area, home, fs)?;
            Ok(())
        }
        Err(error) => Err(error.into()),
    }
}
