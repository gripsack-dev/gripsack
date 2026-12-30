//! Spec: docs/spec/store.md
//!
//! Publication of many beside-staged trees under one set of barriers.

use super::{Staged, abandon, present};
use crate::fs_exec::{self, Slots};
use crate::port::Fs;
use crate::store::{Area, Home, PRIVATE, Sha256, StoreError};
use gripsack_kernel::fs_plan;
use std::io;

/// Publish a batch of beside-staged single-entry trees whose files have
/// already been mode-fixed and synced (`#860`): closes every staged root
/// `0o555`, syncs all staged roots in one `Fs::sync_dirs` round, renames all
/// into `store/` / `private/`, and syncs `sync_roots` once via the proved
/// Ring 0 `fs_plan::publish_beside_batch_plan`.
///
/// On a rare `AlreadyExists` race (a concurrent process published one of the
/// same digests), finishes the remaining staged trees individually and syncs
/// both roots.
pub(crate) fn publish_beside_batch<F: Fs>(
    items: Vec<(Staged<F::Dir>, Area, Sha256)>,
    home: &Home<F::Dir>,
    fs: &F,
    sync_roots: bool,
) -> Result<(), StoreError> {
    if items.is_empty() {
        if sync_roots {
            fs.sync_dirs(&[home.store(), home.private()])?;
        }
        return Ok(());
    }
    if items
        .iter()
        .any(|(staged, area, _)| staged.beside != Some(*area))
    {
        for (item, _, _) in items {
            abandon(item, home, fs);
        }
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a tree is named only in the root it was staged beside",
        )
        .into());
    }
    let mut slots = Slots::new();
    let store_slot = slots.push_dir(home.store())?;
    let private_slot = slots.push_dir(home.private())?;
    let mut plan_items = Vec::with_capacity(items.len());
    for (staged, area, digest) in &items {
        let root_slot = match area {
            Area::Shared => store_slot,
            Area::Private => private_slot,
        };
        let staged_slot = slots.push_dir(&staged.root)?;
        let staged_name = slots.push_name(staged.name.clone())?;
        let target_name = slots.push_name(digest.name()?)?;
        plan_items.push(fs_plan::PublishBesideItem {
            root_dir: root_slot,
            staged_dir: staged_slot,
            staged_name,
            target_name,
        });
    }
    let root_sync_slots: Vec<fs_plan::DirSlot> = if sync_roots {
        vec![store_slot, private_slot]
    } else {
        Vec::new()
    };
    let ops = fs_plan::publish_beside_batch_plan(&plan_items, &root_sync_slots);
    match fs_exec::run(fs, &ops, &[store_slot, private_slot], &mut slots) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            finish_each(items, home, fs, sync_roots)
        }
        Err(error) => {
            for (staged, area, _) in items {
                if fs.metadata(home.root(area), &staged.name).is_ok() {
                    discard(staged, home, fs);
                }
            }
            Err(error.into())
        }
    }
}

/// The batch met a taken name. Loop 0 (`SetDirMode 0o555`) and Loop 1
/// (`SyncDir`) ran before Loop 2 (`RenameNoReplace`), so every staged dir is
/// already closed and synced. Finish any staged dir still at its `.staged-N`
/// name, and report the first failure.
fn finish_each<F: Fs>(
    items: Vec<(Staged<F::Dir>, Area, Sha256)>,
    home: &Home<F::Dir>,
    fs: &F,
    sync_roots: bool,
) -> Result<(), StoreError> {
    let mut result: Result<(), StoreError> = Ok(());
    for (staged, area, digest) in items {
        if fs.metadata(home.root(area), &staged.name).is_err() {
            continue;
        }
        let finished = finish_one(staged, area, &digest, home, fs);
        if result.is_ok() {
            result = finished;
        }
    }
    if sync_roots {
        fs.sync_dirs(&[home.store(), home.private()])?;
    }
    result
}

fn finish_one<F: Fs>(
    staged: Staged<F::Dir>,
    area: Area,
    digest: &Sha256,
    home: &Home<F::Dir>,
    fs: &F,
) -> Result<(), StoreError> {
    let root = home.root(area);
    let target = match digest.name() {
        Ok(name) => name,
        Err(err) => {
            discard(staged, home, fs);
            return Err(err.into());
        }
    };
    match fs.rename_noreplace(root, &staged.name, root, &target) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
            discard(staged, home, fs);
            present(digest, area, home, fs)?;
            Ok(())
        }
        Err(err) => {
            discard(staged, home, fs);
            Err(err.into())
        }
    }
}

/// Reopen a closed staged root and remove it.
fn discard<F: Fs>(staged: Staged<F::Dir>, home: &Home<F::Dir>, fs: &F) {
    let _ = fs.set_dir_mode(&staged.root, PRIVATE);
    abandon(staged, home, fs);
}
