//! Spec: docs/spec/deploy.md
//!
//! Publishing objects into `store/` and `private/`.

use super::super::DeployError;
use super::super::generation;
use super::super::observe::{Bits, Place, one};
use super::publish::{Body, EXTERNAL_KIND, Publish, WholeEntry, WholeEntryKind};
use super::{FILE, PRIVATE};
use crate::port::{Fs, Name, ObjectKind, Permissions};
use crate::progress::Task;
use crate::store::tree::Node;
use crate::store::{Area, Home, Sha256, object};
use gripsack_kernel::admission::{self, Admit};
use gripsack_kernel::deploy::{self as kernel, Kept, Live};
use std::collections::BTreeMap;
use std::io;
use std::path::Path;

/// Store what stands at a destination, under `private/`, as the tree of one
/// entry named by the destination.
pub(super) fn take<F: Fs>(
    fs: &F,
    home: &Home<F::Dir>,
    dir: &F::Dir,
    place: &Place,
    bits: Bits,
    live: &Live,
) -> Result<Kept, DeployError> {
    let meta = fs.metadata(dir, &place.name)?;
    let (body, meta) = match meta.kind {
        ObjectKind::Symlink => (
            Body::Link {
                target: fs.read_link(dir, &place.name)?,
            },
            meta,
        ),
        ObjectKind::File => {
            let (file, meta) = fs.open_file_with_metadata(dir, &place.name)?;
            (
                Body::File {
                    bytes: fs.read_file(&file)?,
                    executable: meta.permissions.bits() & 0o111 != 0,
                },
                meta,
            )
        }
        ObjectKind::Dir | ObjectKind::Other => {
            return Err(DeployError::NotAFile(
                place.path.to_string_lossy().into_owned(),
            ));
        }
    };
    let perm = u16::try_from(meta.permissions.bits() & 0o7777).unwrap_or(0);
    let publish = Publish {
        area: Area::Private,
        name: place.name.clone(),
        body,
    };
    let (observed, compared) = match (&publish.body, bits) {
        (Body::File { bytes, .. }, Bits::Entry { exec, private }) => (
            one(
                &place.name,
                Node::File {
                    executable: exec,
                    content: Sha256::of(bytes),
                },
            ),
            kernel::bits(exec, private),
        ),
        _ => (publish.digest(), perm),
    };
    if !kernel::exactly(
        &Kept {
            object: generation::digest(&observed),
            perm: compared,
        },
        live,
    ) {
        return Err(io::Error::other(format!(
            "{} changed while staging take-over",
            place.path.display()
        ))
        .into());
    }
    Ok(Kept {
        object: generation::digest(&put(fs, home, &publish, publish.digest())?),
        perm,
    })
}

/// Publish an object of one entry, unless the store already holds it: its
/// digest, from the bytes the planner read, is looked up first, and a held
/// object is named without staging it again (#650, `STORE-20`).
fn put<F: Fs>(
    fs: &F,
    home: &Home<F::Dir>,
    publish: &Publish,
    digest: Sha256,
) -> Result<Sha256, DeployError> {
    let found = object::lookup(&digest, publish.area, home, fs)?;
    let private = publish.area == Area::Private;
    if let Admit::Reuse = admission::decide(private, &generation::digest(&digest), &found) {
        object::present(&digest, publish.area, home, fs)?;
        return Ok(digest);
    }
    let staged = write_source(fs, home, publish)?;
    let sealed = object::seal_closed(staged, home, fs)?;
    Ok(object::name_beside(sealed, publish.area, home, fs)?)
}

/// Stage and seal the workspace payload, leaving its published name alone.
pub fn seal_source<F: Fs>(
    fs: &F,
    home: &Home<F::Dir>,
    publish: &Publish,
) -> Result<object::Sealed<F::Dir>, DeployError> {
    let staged = write_source(fs, home, publish)?;
    Ok(object::seal(staged, None, home, fs)?)
}

/// Write the workspace payload into a tree staged beside the root of its
/// area, where it will be named (#649).
fn write_source<F: Fs>(
    fs: &F,
    home: &Home<F::Dir>,
    publish: &Publish,
) -> Result<object::Staged<F::Dir>, DeployError> {
    let staged = object::stage_beside(home, publish.area, fs)?;
    let written = match &publish.body {
        Body::External { target } => {
            let write = |name: &str, bytes: &[u8]| -> io::Result<()> {
                let mut file = fs.create_file(staged.root(), &Name::new(name)?, FILE)?;
                fs.write(&mut file, bytes)?;
                fs.set_mode(&file, FILE)
            };
            write("kind", EXTERNAL_KIND).and_then(|()| write("target", target.as_bytes()))
        }
        Body::Link { target } => fs.symlink(staged.root(), &publish.name, target),
        Body::File { bytes, executable } => fs
            .create_file(staged.root(), &publish.name, FILE)
            .and_then(|mut file| {
                fs.write(&mut file, bytes)?;
                fs.set_mode(&file, if *executable { PRIVATE } else { FILE })
            }),
        Body::Tree { entries, .. } => write_whole_entries(fs, staged.root(), entries),
    };
    if let Err(error) = written {
        object::abandon(staged, home, fs);
        return Err(error.into());
    }
    Ok(staged)
}

/// Maximum beside-staged objects published in one batched barrier round (`#860`).
const ADMIT_BATCH: usize = 256;
const STORE_FILE: Permissions = Permissions::new(0o444);
const STORE_EXEC: Permissions = Permissions::new(0o555);

/// Publish every staged object of `publish` into `store/` and `private/` and
/// sync both roots (`STORE-21`, `#575`, `#860`).
///
/// Computes each object's digest once, skips already-present objects, stages
/// all missing objects in bounded batches, batch-syncs their files via
/// `Fs::sync_files`, and closes + syncs + renames + root-syncs each batch via
/// the proved Ring 0 `fs_plan::publish_beside_batch_plan` + `Fs::sync_dirs`.
pub(super) fn admit_planned<F: Fs>(
    fs: &F,
    home: &Home<F::Dir>,
    publish: &[Publish],
    task: &Task<'_>,
) -> Result<(), DeployError> {
    let mut admitted = task.tally();
    let mut seen = std::collections::BTreeSet::new();
    let mut missing: Vec<(&Publish, Sha256)> = Vec::new();
    for (unit, item) in (0u32..).zip(publish) {
        let maybe_missing = admitted.during("deploy admit", Some(unit), || {
            unpublished(fs, home, item, &mut seen)
        })?;
        if let Some(digest) = maybe_missing {
            missing.push((item, digest));
        }
    }

    let mut missing_trees: Vec<(Sha256, &[WholeEntry])> = Vec::new();
    let mut missing_flat: Vec<(&Publish, Sha256)> = Vec::new();
    for (item, digest) in missing {
        match &item.body {
            Body::Tree { entries, .. } => missing_trees.push((digest, entries.as_slice())),
            Body::File { .. } | Body::Link { .. } | Body::External { .. } => {
                missing_flat.push((item, digest));
            }
        }
    }

    for (digest, entries) in &missing_trees {
        admitted.during("deploy admit", None, || -> Result<(), DeployError> {
            admit_whole_tree(fs, home, *digest, entries)
        })?;
    }

    if missing_flat.is_empty() {
        // An object that was already there need not be durable yet.
        admitted.during("deploy admit", None, || -> io::Result<()> {
            fs.sync_dirs(&[home.store(), home.private()])
        })?;
        admitted.finish();
        return Ok(());
    }

    let batch_size = fs.sync_batch_limit().clamp(1, ADMIT_BATCH);
    let chunks: Vec<&[(&Publish, Sha256)]> = missing_flat.chunks(batch_size).collect();
    let last_chunk = chunks.len().saturating_sub(1);
    for (chunk_idx, chunk) in chunks.into_iter().enumerate() {
        admitted.during("deploy admit", None, || {
            admit_batch(fs, home, chunk, chunk_idx == last_chunk)
        })?;
    }
    admitted.finish();
    Ok(())
}

/// The digest of `item`, when it has to be staged: not one already `seen`,
/// and not held by the store.
fn unpublished<F: Fs>(
    fs: &F,
    home: &Home<F::Dir>,
    item: &Publish,
    seen: &mut std::collections::BTreeSet<(bool, Sha256)>,
) -> Result<Option<Sha256>, DeployError> {
    let digest = item.digest();
    let private = item.area == Area::Private;
    if !seen.insert((private, digest)) {
        return Ok(None);
    }
    let found = object::lookup(&digest, item.area, home, fs)?;
    if let Admit::Reuse = admission::decide(private, &generation::digest(&digest), &found) {
        object::present(&digest, item.area, home, fs)?;
        return Ok(None);
    }
    Ok(Some(digest))
}

/// Objects staged and not yet named.
type Batch<D> = Vec<(object::Staged<D>, Area, Sha256)>;

fn abandon_batch<F: Fs>(fs: &F, home: &Home<F::Dir>, batch: Batch<F::Dir>) {
    for (staged, _, _) in batch {
        object::abandon(staged, home, fs);
    }
}

/// Stage one batch, sync its files and publish it. A failure abandons what
/// the batch staged.
fn admit_batch<F: Fs>(
    fs: &F,
    home: &Home<F::Dir>,
    chunk: &[(&Publish, Sha256)],
    last: bool,
) -> Result<(), DeployError> {
    let mut staged_batch: Batch<F::Dir> = Vec::with_capacity(chunk.len());
    let mut files_to_sync: Vec<F::File> = Vec::with_capacity(chunk.len());
    for &(item, digest) in chunk {
        match stage_one(fs, home, item, &mut files_to_sync) {
            Ok(staged) => staged_batch.push((staged, item.area, digest)),
            Err(error) => {
                abandon_batch(fs, home, staged_batch);
                return Err(error.into());
            }
        }
    }
    if !files_to_sync.is_empty()
        && let Err(error) = fs.sync_files(&files_to_sync)
    {
        abandon_batch(fs, home, staged_batch);
        return Err(error.into());
    }
    drop(files_to_sync);
    object::publish_beside_batch(staged_batch, home, fs, last)?;
    Ok(())
}

/// Stage `item` beside its area's root, leaving its files to be synced in
/// `files_to_sync` (synced at once where the batch limit is two or less). A
/// failure abandons what was staged.
fn stage_one<F: Fs>(
    fs: &F,
    home: &Home<F::Dir>,
    item: &Publish,
    files_to_sync: &mut Vec<F::File>,
) -> io::Result<object::Staged<F::Dir>> {
    let staged = object::stage_beside(home, item.area, fs)?;
    let mut written = write_body(fs, staged.root(), item, files_to_sync);
    if written.is_ok() && fs.sync_batch_limit() <= 2 && !files_to_sync.is_empty() {
        written = fs.sync_files(files_to_sync).map(|()| files_to_sync.clear());
    }
    match written {
        Ok(()) => Ok(staged),
        Err(error) => {
            object::abandon(staged, home, fs);
            Err(error)
        }
    }
}

/// Write the body of a flat object into `root`, with the store's modes.
fn write_body<F: Fs>(
    fs: &F,
    root: &F::Dir,
    item: &Publish,
    files_to_sync: &mut Vec<F::File>,
) -> io::Result<()> {
    match &item.body {
        Body::External { target } => {
            let write_one = |name: &str, bytes: &[u8]| -> io::Result<F::File> {
                let mut file = fs.create_file(root, &Name::new(name)?, FILE)?;
                fs.write(&mut file, bytes)?;
                fs.set_mode(&file, STORE_FILE)?;
                Ok(file)
            };
            write_one("kind", EXTERNAL_KIND).and_then(|f1| {
                write_one("target", target.as_bytes()).map(|f2| {
                    files_to_sync.push(f1);
                    files_to_sync.push(f2);
                })
            })
        }
        Body::Link { target } => fs.symlink(root, &item.name, target),
        Body::File { bytes, executable } => {
            fs.create_file(root, &item.name, FILE).and_then(|mut file| {
                fs.write(&mut file, bytes)?;
                fs.set_mode(&file, if *executable { STORE_EXEC } else { STORE_FILE })?;
                files_to_sync.push(file);
                Ok(())
            })
        }
        Body::Tree { .. } => Ok(()),
    }
}

/// Populate `root` with the filtered files, symlinks, and empty directories of
/// a whole-directory source tree (#612).
fn write_whole_entries<F: Fs>(fs: &F, root: &F::Dir, entries: &[WholeEntry]) -> io::Result<()> {
    let mut dirs: BTreeMap<String, F::Dir> = BTreeMap::new();
    for entry in entries {
        let parts: Vec<&str> = entry.rel.split('/').collect();
        let Some((leaf, parents)) = parts.split_last() else {
            continue;
        };
        let parent = staged_parent(fs, root, &mut dirs, parents)?;
        let leaf_name = Name::new(leaf)?;
        match &entry.kind {
            WholeEntryKind::EmptyDir => private_dir(fs, parent, &leaf_name)?,
            WholeEntryKind::File { bytes, executable } => {
                let mut file = fs.create_file(parent, &leaf_name, FILE)?;
                fs.write(&mut file, bytes)?;
                fs.set_mode(&file, if *executable { STORE_EXEC } else { STORE_FILE })?;
            }
            WholeEntryKind::Link { target } => {
                fs.symlink(parent, &leaf_name, Path::new(target.as_str()))?;
            }
        }
    }
    Ok(())
}

/// The directory `parents` below `root`, made and held in `dirs`.
fn staged_parent<'a, F: Fs>(
    fs: &F,
    root: &'a F::Dir,
    dirs: &'a mut BTreeMap<String, F::Dir>,
    parents: &[&str],
) -> io::Result<&'a F::Dir> {
    let missing = || io::Error::other("missing staged parent dir");
    let mut cur_path = String::new();
    for part in parents {
        let next_path = if cur_path.is_empty() {
            (*part).to_owned()
        } else {
            format!("{cur_path}/{part}")
        };
        if !dirs.contains_key(&next_path) {
            let parent = if cur_path.is_empty() {
                root
            } else {
                dirs.get(&cur_path).ok_or_else(missing)?
            };
            let name = Name::new(part)?;
            private_dir(fs, parent, &name)?;
            let opened = fs.open_dir(parent, &name)?;
            dirs.insert(next_path.clone(), opened);
        }
        cur_path = next_path;
    }
    if cur_path.is_empty() {
        Ok(root)
    } else {
        dirs.get(&cur_path).ok_or_else(missing)
    }
}

/// The private directory `name` of `parent`, unless it is there.
fn private_dir<F: Fs>(fs: &F, parent: &F::Dir, name: &Name) -> io::Result<()> {
    match fs.create_dir(parent, name, PRIVATE) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(err) => Err(err),
    }
}

/// Materialize a filtered whole-directory tree under `staging/`, seal it with
/// verified `tree::digest == expected`, and publish it into `store/DIGEST` (#612).
fn admit_whole_tree<F: Fs>(
    fs: &F,
    home: &Home<F::Dir>,
    expected: Sha256,
    entries: &[WholeEntry],
) -> Result<(), DeployError> {
    let staged = object::stage(home, fs)?;
    if let Err(error) = write_whole_entries(fs, staged.root(), entries) {
        object::abandon(staged, home, fs);
        return Err(error.into());
    }
    let sealed = object::seal(staged, Some(&expected), home, fs)?;
    object::publish(sealed, Area::Shared, home, fs)?;
    Ok(())
}
