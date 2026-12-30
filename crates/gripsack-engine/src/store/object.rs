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

mod prefix;

/// Successful admitted links in this stage only, keyed by destination.
pub(crate) type Aliases =
    std::collections::BTreeMap<std::path::PathBuf, (crate::port::ObjectId, Permissions)>;

use super::tree;
use super::{Area, Home, PRIVATE, Sha256, StoreError};
use crate::fs_exec::{self, Slots};
use crate::port::{Fs, FsRead, Locks, Name, ObjectKind, Permissions};
use gripsack_kernel::{fs_plan, ids::Digest, repair};
use std::io;

/// Where a prefix records its packages, one line each: the archive's
/// SHA-256, a space, the SHA-256 of its tree.
pub const RECORD: &str = "conda-meta/gripsack-packages";
/// Where a prefix records its own sealed tree digest (excluding this path),
/// so `doctor --store` can verify the prefix (`#709`, `STORE-24`).
pub const TREE_RECORD: &str = "conda-meta/gripsack-tree";

const FILE: Permissions = Permissions::new(0o444);
const EXECUTABLE: Permissions = Permissions::new(0o555);
const DIRECTORY: Permissions = Permissions::new(0o555);

/// A private directory under `staging/`, or beside the objects of one
/// root ([`stage_beside`]), not yet visible as an object.
#[derive(Debug)]
pub struct Staged<D> {
    name: Name,
    root: D,
    /// The root it was made in, when not `staging/`.
    beside: Option<Area>,
}

/// The directory a staged tree's name is in.
fn parent<'a, D>(staged: &Staged<D>, home: &'a Home<D>) -> &'a D {
    match staged.beside {
        Some(area) => home.root(area),
        None => &home.staging,
    }
}

/// The names [`stage_beside`] gives start with this, which no object's does.
const BESIDE: &str = ".staged-";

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
/// durable. Only [`seal`] builds one. Linear completion (`TAU-R006`, `#856`):
/// every `Sealed` value must be published, exchanged, or explicitly abandoned.
#[tauten::must_finish]
#[derive(Debug)]
pub struct Sealed<D> {
    staged: Staged<D>,
    digest: Sha256,
}

impl<D> Sealed<D> {
    pub fn digest(&self) -> Sha256 {
        self.digest
    }

    pub(crate) fn into_staged(self) -> Staged<D> {
        self.staged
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
/// `staging/` ([`sweep`]).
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

/// One part of a tool made of parts, unpacked and stripped in its own
/// staged tree: where it goes in the assembled tree, as components, and
/// whether it is one bare file (placed at the path itself) or a tree
/// (placed as the directory at the path).
pub struct PartTree<D> {
    pub staged: Staged<D>,
    pub path: Vec<Name>,
    pub bare: bool,
}

/// The one staged tree of a tool made of parts (docs/spec/store.md): each
/// part's tree, or its bare file, renamed into a fresh staged tree at its
/// path, within `staging/`. The caller has had `parts::assemble` refuse
/// paths that clash, so no rename replaces anything; one that would is
/// refused (`rename_noreplace`). Every part is consumed: moved in, or
/// abandoned with the assembled tree on the first error. Nothing is
/// published here.
///
/// # Errors
///
/// What the port refuses; a bare part whose tree is not one file.
pub fn assemble<F: Fs>(
    parts: Vec<PartTree<F::Dir>>,
    home: &Home<F::Dir>,
    fs: &F,
) -> io::Result<Staged<F::Dir>> {
    let out = match stage(home, fs) {
        Ok(out) => out,
        Err(error) => {
            parts
                .into_iter()
                .for_each(|part| abandon(part.staged, home, fs));
            return Err(error);
        }
    };
    let mut parts = parts.into_iter();
    while let Some(part) = parts.next() {
        if let Err(error) = place_part(part, &out, home, fs) {
            parts.for_each(|part| abandon(part.staged, home, fs));
            abandon(out, home, fs);
            return Err(error);
        }
    }
    Ok(out)
}

/// One part into `out` at its path; the part's staged tree is consumed.
fn place_part<F: Fs>(
    part: PartTree<F::Dir>,
    out: &Staged<F::Dir>,
    home: &Home<F::Dir>,
    fs: &F,
) -> io::Result<()> {
    let Some((last, above)) = part.path.split_last() else {
        abandon(part.staged, home, fs);
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a part has an empty path",
        ));
    };
    // The assembled root, reopened by name so the walk owns its handle.
    let mut dir = match fs.open_dir(self::parent(out, home), &out.name) {
        Ok(dir) => dir,
        Err(error) => {
            abandon(part.staged, home, fs);
            return Err(error);
        }
    };
    for component in above {
        let next = match fs.create_dir(&dir, component, PRIVATE) {
            Ok(()) => fs.open_dir(&dir, component),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                fs.open_dir(&dir, component)
            }
            Err(error) => Err(error),
        };
        dir = match next {
            Ok(dir) => dir,
            Err(error) => {
                abandon(part.staged, home, fs);
                return Err(error);
            }
        };
    }
    if part.bare {
        let names = match fs.read_dir(&part.staged.root) {
            Ok(names) => names,
            Err(error) => {
                abandon(part.staged, home, fs);
                return Err(error);
            }
        };
        let moved = match names.as_slice() {
            [file] => fs.rename_noreplace(&part.staged.root, file, &dir, last),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "a bare part did not unpack to one file",
            )),
        };
        abandon(part.staged, home, fs);
        moved
    } else {
        // A directory moves to another parent only while its owner may
        // write it; sealing sets the modes of everything below the root.
        let moved = fs.set_dir_mode(&part.staged.root, PRIVATE).and_then(|()| {
            fs.rename_noreplace(
                self::parent(&part.staged, home),
                &part.staged.name,
                &dir,
                last,
            )
        });
        if moved.is_err() {
            abandon(part.staged, home, fs);
        }
        moved
    }
}

/// Remove a staged tree. What cannot be removed stays in `staging/` like
/// what a crash leaves, and gc removes it.
pub fn abandon<F: Fs>(staged: Staged<F::Dir>, home: &Home<F::Dir>, fs: &F) {
    unseal(fs, &staged.root)
        .and_then(|()| fs.remove_tree(parent(&staged, home), &staged.name))
        .ok();
}

/// What a killed process may have left: the names of `staging/`, and the
/// [`stage_beside`] names of the two roots.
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
    let mut objects = std::collections::BTreeSet::new();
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
    let found = left(home, fs)?;
    // A killed repair may have exchanged a beside slot but not yet synced its
    // parent. Pin each touched root once before dismantling any old inode.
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

    let mut unique_remove: Vec<(Option<Area>, Name, bool)> = Vec::new();
    let mut duplicate_remove: Vec<(Option<Area>, Name, bool)> = Vec::new();
    let mut seen_inodes = std::collections::BTreeSet::new();
    for (area, name) in found {
        let dir = match area {
            Some(area) => home.root(area),
            None => &home.staging,
        };
        let meta = fs.metadata(dir, &name)?;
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
    if unique_remove.is_empty() && duplicate_remove.is_empty() {
        return Ok(());
    }

    let remove_one = |(area, name, is_dir): &(Option<Area>, Name, bool)| -> io::Result<()> {
        let dir = match area {
            Some(area) => home.root(*area),
            None => &home.staging,
        };
        if *is_dir {
            let child = fs.open_dir(dir, name)?;
            fs.set_dir_mode(&child, PRIVATE)?;
            unseal(fs, &child)?;
            fs.remove_tree(dir, name)
        } else {
            fs.unlink(dir, name)
        }
    };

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

    let mut all_removed = unique_remove.iter().chain(duplicate_remove.iter());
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
    let result = sealed(&staged.root, expected, fs);
    finish_seal(staged, result, home, fs)
}

/// Harden a staged tree (`fchmod` + `sync_files` + `sync_dirs` + root sync)
/// and verify its precomputed tree digest without yet constructing [`Sealed`]
/// or publishing it (`#860`). The coordinator finishes with [`seal_hardened`]
/// in plan order (or [`abandon`] if an earlier step failed).
pub(crate) fn harden_staged<F: Fs>(
    staged: Staged<F::Dir>,
    actual: Sha256,
    expected: Option<&Sha256>,
    home: &Home<F::Dir>,
    fs: &F,
) -> Result<(Staged<F::Dir>, Sha256), StoreError> {
    if let Some(&expected) = expected
        && expected != actual
    {
        abandon(staged, home, fs);
        return Err(StoreError::TreeDigest {
            expected,
            actual,
            via: None,
        });
    }
    if let Err(error) = harden(fs, &staged.root).and_then(|()| fs.sync_dir(&staged.root)) {
        abandon(staged, home, fs);
        return Err(error.into());
    }
    Ok((staged, actual))
}

/// Promote a staged tree already hardened and digest-checked by
/// [`harden_staged`] into a [`Sealed`] ready for immediate publication (`#860`).
pub(crate) fn seal_hardened<D>(staged: Staged<D>, digest: Sha256) -> Sealed<D> {
    Sealed { staged, digest }
}

/// [`seal`], using a tree digest computed in-flight while unpacking so files
/// are not re-read from disk to hash them (`#860`).
pub(crate) fn seal_with_digest<F: Fs>(
    staged: Staged<F::Dir>,
    actual: Sha256,
    expected: Option<&Sha256>,
    home: &Home<F::Dir>,
    fs: &F,
) -> Result<Sealed<F::Dir>, StoreError> {
    let (staged, digest) = harden_staged(staged, actual, expected, home, fs)?;
    Ok(seal_hardened(staged, digest))
}

/// Harden a staged Conda prefix whose content tree digest (excluding
/// `conda-meta/gripsack-tree`) was computed into `tree_digest` (`#709`).
/// When no package links are admitted, hardens directly; otherwise interprets
/// the proved prefix barrier plan over the final stage.
pub(crate) fn seal_prefix<F: Fs>(
    staged: Staged<F::Dir>,
    tree_digest: Sha256,
    aliases: &Aliases,
    home: &Home<F::Dir>,
    fs: &F,
) -> Result<Sealed<F::Dir>, StoreError> {
    let result = if aliases.is_empty() {
        (|| -> Result<Sha256, StoreError> {
            harden(fs, &staged.root)?;
            fs.sync_dir(&staged.root)?;
            Ok(tree_digest)
        })()
    } else {
        prefix::seal(fs, &staged.root, tree_digest, aliases)
    };
    finish_seal(staged, result, home, fs)
}

fn finish_seal<F: Fs>(
    staged: Staged<F::Dir>,
    result: Result<Sha256, StoreError>,
    home: &Home<F::Dir>,
    fs: &F,
) -> Result<Sealed<F::Dir>, StoreError> {
    match result {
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
        return Err(StoreError::TreeDigest {
            expected,
            actual,
            via: None,
        });
    }
    harden(fs, root)?;
    fs.sync_dir(root)?;
    Ok(actual)
}

/// Files whose barriers [`harden`] takes together: a bound on the
/// descriptors it holds open.
const SYNC_BATCH: usize = 256;

/// Exact modes, then the barrier, children first: a mode is on disk before
/// the object has its name. Both files (`Fs::sync_files`, #770) and interior
/// directories (`Fs::sync_dirs`, #860) are synced in depth-ordered batches
/// before `harden` returns, so before the caller's barrier of the root and
/// before the rename.
fn harden<F: Fs>(fs: &F, dir: &F::Dir) -> io::Result<()> {
    let file_limit = fs.sync_batch_limit().clamp(1, SYNC_BATCH);
    let dir_limit = if fs.sync_batch_limit() <= 2 {
        1
    } else {
        fs.sync_batch_limit().min(SYNC_BATCH)
    };
    let mut files = Vec::new();
    let mut dirs_by_depth: Vec<Vec<F::Dir>> = Vec::new();
    let mut dirs_count = 0usize;
    harden_into(
        fs,
        dir,
        0,
        file_limit,
        dir_limit,
        &mut files,
        &mut dirs_by_depth,
        &mut dirs_count,
    )?;
    if !files.is_empty() {
        fs.sync_files(&files)?;
    }
    flush_harden_dirs(fs, &mut dirs_by_depth, &mut dirs_count)
}

fn flush_harden_dirs<F: Fs>(
    fs: &F,
    dirs_by_depth: &mut [Vec<F::Dir>],
    dirs_count: &mut usize,
) -> io::Result<()> {
    for bucket in dirs_by_depth.iter_mut().rev() {
        if bucket.is_empty() {
            continue;
        }
        let refs: Vec<&F::Dir> = bucket.iter().collect();
        fs.sync_dirs(&refs)?;
        bucket.clear();
    }
    *dirs_count = 0;
    Ok(())
}

#[expect(
    clippy::too_many_arguments,
    reason = "bounded recursive directory traversal passing shared file/dir sync batches"
)]
fn harden_into<F: Fs>(
    fs: &F,
    dir: &F::Dir,
    depth: usize,
    file_limit: usize,
    dir_limit: usize,
    files: &mut Vec<F::File>,
    dirs_by_depth: &mut Vec<Vec<F::Dir>>,
    dirs_count: &mut usize,
) -> io::Result<()> {
    for name in fs.read_dir(dir)? {
        match fs.metadata(dir, &name)?.kind {
            ObjectKind::File => {
                let (file, meta) = fs.open_file_with_metadata(dir, &name)?;
                let executable = meta.permissions.bits() & 0o111 != 0;
                fs.set_mode(&file, if executable { EXECUTABLE } else { FILE })?;
                files.push(file);
                if files.len() >= file_limit {
                    fs.sync_files(files)?;
                    files.clear();
                }
            }
            ObjectKind::Dir => {
                let child = fs.open_dir(dir, &name)?;
                harden_into(
                    fs,
                    &child,
                    depth.saturating_add(1),
                    file_limit,
                    dir_limit,
                    files,
                    dirs_by_depth,
                    dirs_count,
                )?;
                fs.set_dir_mode(&child, DIRECTORY)?;
                if dir_limit <= 1 {
                    fs.sync_dir(&child)?;
                } else {
                    if dirs_by_depth.len() <= depth {
                        dirs_by_depth.resize_with(depth.saturating_add(1), Vec::new);
                    }
                    if let Some(bucket) = dirs_by_depth.get_mut(depth) {
                        bucket.push(child);
                        *dirs_count = dirs_count.saturating_add(1);
                    }
                    if *dirs_count >= dir_limit {
                        if !files.is_empty() {
                            fs.sync_files(files)?;
                            files.clear();
                        }
                        flush_harden_dirs(fs, dirs_by_depth, dirs_count)?;
                    }
                }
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

/// Seal a tree staged beside the root it will be named in, its own root
/// included: every mode exact and synced, the root `0555`, then one sync of
/// the root (RFC 2026-12-11-apply-barriers, step 3; #649). The tree is
/// complete and closed on disk before it has its name.
///
/// # Errors
///
/// What the port refuses; the staged tree is removed.
pub fn seal_closed<F: Fs>(
    staged: Staged<F::Dir>,
    home: &Home<F::Dir>,
    fs: &F,
) -> Result<Sealed<F::Dir>, StoreError> {
    let result = (|| -> Result<Sha256, StoreError> {
        let digest = tree::digest(fs, &staged.root)?;
        harden(fs, &staged.root)?;
        Ok(digest)
    })();
    finish_seal(staged, result, home, fs)
}

/// Name a tree [`seal_closed`] sealed beside the root of `area`: close the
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
    for (staged, area, _) in &items {
        if staged.beside != Some(*area) {
            for (item, _, _) in items {
                abandon(item, home, fs);
            }
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a tree is named only in the root it was staged beside",
            )
            .into());
        }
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
            // Loop 0 (`SetDirMode 0o555`) and Loop 1 (`SyncDir`) ran before
            // Loop 2 (`RenameNoReplace`), so every staged dir is already closed
            // and synced. Finish any staged dir still at its `.staged-N` name.
            let mut result: Result<(), StoreError> = Ok(());
            for (staged, area, digest) in items {
                let root = home.root(area);
                if fs.metadata(root, &staged.name).is_err() {
                    continue;
                }
                let target = match digest.name() {
                    Ok(name) => name,
                    Err(err) => {
                        let _ = fs.set_dir_mode(&staged.root, PRIVATE);
                        abandon(staged, home, fs);
                        if result.is_ok() {
                            result = Err(err.into());
                        }
                        continue;
                    }
                };
                match fs.rename_noreplace(root, &staged.name, root, &target) {
                    Ok(()) => {}
                    Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                        let _ = fs.set_dir_mode(&staged.root, PRIVATE);
                        abandon(staged, home, fs);
                        if let Err(err) = present(&digest, area, home, fs)
                            && result.is_ok()
                        {
                            result = Err(err.into());
                        }
                    }
                    Err(err) => {
                        let _ = fs.set_dir_mode(&staged.root, PRIVATE);
                        abandon(staged, home, fs);
                        if result.is_ok() {
                            result = Err(err.into());
                        }
                    }
                }
            }
            if sync_roots {
                fs.sync_dirs(&[home.store(), home.private()])?;
            }
            result
        }
        Err(error) => {
            for (staged, area, _) in items {
                if fs.metadata(home.root(area), &staged.name).is_ok() {
                    let _ = fs.set_dir_mode(&staged.root, PRIVATE);
                    abandon(staged, home, fs);
                }
            }
            Err(error.into())
        }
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

/// The store lock held exclusively for the entire repair, including re-admission.
/// The caller acquires the lifecycle lock first.
pub struct RepairGuard<G> {
    _exclusive: G,
}

pub fn repair_guard<L: Locks>(locks: &L) -> io::Result<RepairGuard<L::Guard>> {
    Ok(RepairGuard {
        _exclusive: locks.exclusive(&Name::new(super::STORE_LOCK)?)?,
    })
}

impl<G> RepairGuard<G> {
    /// Exchange a known corrupt tree only with a sealed candidate of exactly
    /// the requested identity. No unlink-first or non-atomic fallback. The
    /// old tree under the sibling name is now ordinary sweepable debris.
    pub fn replace<F: Fs>(
        &self,
        expected: Sha256,
        candidate: Option<Sealed<F::Dir>>,
        area: Area,
        home: &Home<F::Dir>,
        fs: &F,
    ) -> Result<bool, StoreError> {
        self.replace_named(expected, expected, candidate, area, home, fs)
    }

    /// Exchange the store entry named `target` only when `candidate`'s sealed
    /// tree digest equals `expected` (`STORE-15`, `#709`). For content-addressed
    /// trees `target == expected`; for an input-addressed Conda prefix `target`
    /// is the prefix digest and `expected` is the tree digest recorded in
    /// `conda-meta/gripsack-tree`.
    pub fn replace_named<F: Fs>(
        &self,
        target: Sha256,
        expected: Sha256,
        candidate: Option<Sealed<F::Dir>>,
        area: Area,
        home: &Home<F::Dir>,
        fs: &F,
    ) -> Result<bool, StoreError> {
        let digest = |sha: Sha256| Digest::from_bytes(*sha.as_bytes());
        let facts = repair::RepairFacts {
            is_private: false,
            is_theirs: false,
            is_leased: false,
            is_deployed: true,
            expected: digest(expected),
            candidate: candidate.as_ref().map(|tree| digest(tree.digest)),
        };
        match (repair::classify(&facts), candidate) {
            (repair::RepairDisposition::ExchangeVerified, Some(sealed)) => {
                let root = home.root(area);
                let staged = sealed.staged;
                let sibling = if staged.beside == Some(area) {
                    staged.name.clone()
                } else {
                    let reserved = stage_beside(home, area, fs)?;
                    let from = parent(&staged, home);
                    fs.rename(from, &staged.name, root, &reserved.name)?;
                    fs.sync_dir(root)?;
                    fs.sync_dir(from)?;
                    reserved.name
                };
                let target_name = target.name()?;
                let mut slots = Slots::new();
                let root_slot = slots.push_dir(root)?;
                let cand_slot = slots.push_dir(&staged.root)?;
                let sibling_slot = slots.push_name(sibling)?;
                let target_slot = slots.push_name(target_name)?;
                let ops =
                    fs_plan::repair_exchange_plan(root_slot, cand_slot, sibling_slot, target_slot);
                fs_exec::run(fs, &ops, &[root_slot], &mut slots)?;
                Ok(true)
            }
            (
                repair::RepairDisposition::CannotExchange(repair::ExchangeRefusal::WrongTree),
                Some(sealed),
            ) => {
                let actual = sealed.digest;
                abandon(sealed.staged, home, fs);
                Err(StoreError::TreeDigest {
                    expected,
                    actual,
                    via: None,
                })
            }
            (
                repair::RepairDisposition::CannotExchange(repair::ExchangeRefusal::Unavailable),
                None,
            ) => Ok(false),
            (
                repair::RepairDisposition::ExchangeVerified
                | repair::RepairDisposition::CannotExchange(repair::ExchangeRefusal::WrongTree)
                | repair::RepairDisposition::KeepTheirs
                | repair::RepairDisposition::DeferHeldRoot
                | repair::RepairDisposition::Retire,
                None,
            ) => Err(StoreError::Internal("inconsistent repair decision".into())),
            (
                repair::RepairDisposition::CannotExchange(repair::ExchangeRefusal::Unavailable)
                | repair::RepairDisposition::KeepTheirs
                | repair::RepairDisposition::DeferHeldRoot
                | repair::RepairDisposition::Retire,
                Some(sealed),
            ) => {
                abandon(sealed.into_staged(), home, fs);
                Err(StoreError::Internal("inconsistent repair decision".into()))
            }
        }
    }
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

    /// Stream-hash an open file in bounded chunks without reading the archive
    /// whole into RAM (`#860`).
    pub fn of_file<F: FsRead>(fs: &F, file: &F::File) -> io::Result<Self> {
        Ok(Self(Sha256::of_file(fs, file)?))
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

/// What the root of `area` holds under the name `digest`, for
/// `admission::decide` (#650): a directory there is that object, nothing is
/// a miss, and anything else is an error. Nothing is changed.
///
/// # Errors
///
/// What the port refuses, and `InvalidData` for a name that is not a
/// directory.
pub fn lookup<F: Fs>(
    digest: &Sha256,
    area: Area,
    home: &Home<F::Dir>,
    fs: &F,
) -> io::Result<gripsack_kernel::admission::Lookup> {
    use gripsack_kernel::admission::Lookup;
    match fs.metadata(home.root(area), &digest.name()?) {
        Ok(found) if found.kind == ObjectKind::Dir => Ok(Lookup::Held {
            private: area == Area::Private,
            digest: gripsack_kernel::Digest::from_bytes(*digest.as_bytes()),
        }),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{digest} in the store is not a directory"),
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Lookup::Miss),
        Err(error) => Err(error),
    }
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
