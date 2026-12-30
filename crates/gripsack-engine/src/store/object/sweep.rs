//! Spec: docs/spec/store.md
//!
//! What a killed process left under `staging/` and beside the objects, and
//! how it is removed.

use super::staged::BESIDE;
use crate::port::{Fs, Name, ObjectId, ObjectKind};
use crate::store::{Area, Home, PRIVATE};
use std::collections::BTreeSet;
use std::io;

/// What a killed process may have left: the names of `staging/`, and the
/// [`stage_beside`](super::stage_beside) names of the two roots.
fn left<F: Fs>(home: &Home<F::Dir>, fs: &F) -> io::Result<Vec<(Option<Area>, Name)>> {
    let mut out: Vec<(Option<Area>, Name)> = fs
        .read_dir(&home.staging)?
        .into_iter()
        .map(|name| (None, name))
        .collect();
    for area in [Area::Shared, Area::Private] {
        for name in fs.read_dir(home.root(area))? {
            if name.as_os_str().to_string_lossy().starts_with(BESIDE) {
                out.push((Some(area), name));
            }
        }
    }
    Ok(out)
}

/// Whether a killed process left anything for [`sweep`].
///
/// # Errors
///
/// What the port refuses.
pub fn leftovers<F: Fs>(home: &Home<F::Dir>, fs: &F) -> io::Result<bool> {
    Ok(!left(home, fs)?.is_empty())
}

/// Worker bound for parallel `staging/` sweep removals (`#860`).
const SWEEP_WORKERS: usize = 8;

/// Remove what killed processes left under `staging/` and beside the
/// objects, and what `gc` moved there, synced. The caller holds the store
/// lock exclusively, so no process is staging. A name of `staging/` that is
/// also an object's, or an entry's of one of `kept` (`generations/` and
/// `envs/`), is that object, generation or environment and is left alone:
/// a power loss can keep both names of a rename between two directories,
/// `generations/N` or `envs/DIGEST` being made or `gc` moving one out. So
/// is a `.staged-N` name that is also an object's: a tree staged beside
/// `private/` and published to `store/` (#769).
/// Recovery and `gc` both empty `staging/` with this.
///
/// # Errors
///
/// What the port refuses.
pub fn sweep<F: Fs>(home: &Home<F::Dir>, fs: &F, kept: &[&F::Dir]) -> io::Result<()> {
    let objects = named_objects(home, fs, kept)?;
    let found = left(home, fs)?;
    sync_touched(home, fs, &found)?;
    let (unique_remove, duplicate_remove) = removable(home, fs, found, &objects)?;
    if unique_remove.is_empty() && duplicate_remove.is_empty() {
        return Ok(());
    }

    let remove_one = |item: &Doomed| remove(home, fs, item);
    if unique_remove.len() < 2 {
        for item in &unique_remove {
            remove_one(item)?;
        }
    } else {
        let width = SWEEP_WORKERS.min(unique_remove.len());
        let part = unique_remove.len().div_ceil(width);
        std::thread::scope(|scope| {
            let workers: Vec<_> = unique_remove
                .chunks(part)
                .map(|chunk| scope.spawn(move || chunk.iter().try_for_each(remove_one)))
                .collect();
            let mut result = Ok(());
            for worker in workers {
                let removed = worker
                    .join()
                    .map_err(|_| io::Error::other("a sweep worker panicked"))?;
                if result.is_ok() {
                    result = removed;
                }
            }
            result
        })?;
    }
    for item in &duplicate_remove {
        remove_one(item)?;
    }
    sync_removed(
        home,
        fs,
        unique_remove.iter().chain(duplicate_remove.iter()),
    )
}

/// What the two roots and `kept` name, by inode: none of it is debris.
fn named_objects<F: Fs>(
    home: &Home<F::Dir>,
    fs: &F,
    kept: &[&F::Dir],
) -> io::Result<BTreeSet<ObjectId>> {
    let mut objects = BTreeSet::new();
    for root in [home.root(Area::Shared), home.root(Area::Private)]
        .into_iter()
        .chain(kept.iter().copied())
    {
        for name in fs.read_dir(root)? {
            // A staged name is not an object; the object it may also be
            // is found under its own name.
            if name
                .as_os_str()
                .as_encoded_bytes()
                .starts_with(BESIDE.as_bytes())
            {
                continue;
            }
            objects.insert(fs.metadata(root, &name)?.object);
        }
    }
    Ok(objects)
}

/// A killed repair may have exchanged a beside slot but not yet synced its
/// parent. Pin each touched root once before dismantling any old inode.
fn sync_touched<F: Fs>(
    home: &Home<F::Dir>,
    fs: &F,
    found: &[(Option<Area>, Name)],
) -> io::Result<()> {
    let mut pre_sync = Vec::new();
    if found.iter().any(|(area, _)| *area == Some(Area::Shared)) {
        pre_sync.push(home.root(Area::Shared));
    }
    if found.iter().any(|(area, _)| *area == Some(Area::Private)) {
        pre_sync.push(home.root(Area::Private));
    }
    if !pre_sync.is_empty() {
        fs.sync_dirs(&pre_sync)?;
    }
    Ok(())
}

/// One entry to remove: the root it is beside (`staging/` when none), its
/// name, and whether it is a directory.
type Doomed = (Option<Area>, Name, bool);

/// The directory an entry of [`left`] is in.
fn holding<D>(home: &Home<D>, area: Option<Area>) -> &D {
    match area {
        Some(area) => home.root(area),
        None => &home.staging,
    }
}

/// Of what was left, what is no object: each inode once, then the other
/// names of those inodes.
fn removable<F: Fs>(
    home: &Home<F::Dir>,
    fs: &F,
    found: Vec<(Option<Area>, Name)>,
    objects: &BTreeSet<ObjectId>,
) -> io::Result<(Vec<Doomed>, Vec<Doomed>)> {
    let mut unique_remove: Vec<Doomed> = Vec::new();
    let mut duplicate_remove: Vec<Doomed> = Vec::new();
    let mut seen_inodes = BTreeSet::new();
    for (area, name) in found {
        let meta = fs.metadata(holding(home, area), &name)?;
        if objects.contains(&meta.object) {
            continue;
        }
        let item = (area, name, meta.kind == ObjectKind::Dir);
        if seen_inodes.insert(meta.object) {
            unique_remove.push(item);
        } else {
            // A power loss during a cross-directory rename can leave two
            // names in `staging/` pointing to the same directory inode.
            // Dismantle duplicates sequentially after the parallel pass so
            // two workers never race on the same directory children.
            duplicate_remove.push(item);
        }
    }
    Ok((unique_remove, duplicate_remove))
}

fn remove<F: Fs>(home: &Home<F::Dir>, fs: &F, (area, name, is_dir): &Doomed) -> io::Result<()> {
    let dir = holding(home, *area);
    if *is_dir {
        let child = fs.open_dir(dir, name)?;
        fs.set_dir_mode(&child, PRIVATE)?;
        unseal(fs, &child)?;
        fs.remove_tree(dir, name)
    } else {
        fs.unlink(dir, name)
    }
}

/// Sync each directory something was removed from.
fn sync_removed<'a, F: Fs>(
    home: &Home<F::Dir>,
    fs: &F,
    mut all_removed: impl Iterator<Item = &'a Doomed> + Clone,
) -> io::Result<()> {
    let mut post_sync = Vec::new();
    if all_removed.clone().any(|(area, _, _)| area.is_none()) {
        post_sync.push(&home.staging);
    }
    if all_removed
        .clone()
        .any(|(area, _, _)| *area == Some(Area::Shared))
    {
        post_sync.push(home.root(Area::Shared));
    }
    if all_removed.any(|(area, _, _)| *area == Some(Area::Private)) {
        post_sync.push(home.root(Area::Private));
    }
    fs.sync_dirs(&post_sync)
}

/// Give the owner back the write bit of every directory below `dir`: an
/// entry is removed only from a directory its owner may write.
///
/// # Errors
///
/// What the port refuses.
pub fn unseal<F: Fs>(fs: &F, dir: &F::Dir) -> io::Result<()> {
    for name in fs.read_dir(dir)? {
        if fs.metadata(dir, &name)?.kind == ObjectKind::Dir {
            let child = fs.open_dir(dir, &name)?;
            fs.set_dir_mode(&child, PRIVATE)?;
            unseal(fs, &child)?;
        }
    }
    Ok(())
}
