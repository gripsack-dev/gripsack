//! Spec: docs/spec/store.md
//!
//! Prefix-only barrier interpreter. Ids are private stage-relative paths;
//! retaining one FD per file would exceed RLIMIT_NOFILE. Until publication
//! no other writer populates this stage, and package roots pin source inodes.
use super::{Aliases, DIRECTORY, EXECUTABLE, FILE};
use crate::port::{Fs, Name, ObjectKind};
use crate::store::{Sha256, StoreError};
use gripsack_kernel::prefix::{self, Arrival, Command, Forest, Steps};
use std::collections::HashMap;
use std::io;
use std::path::PathBuf;

/// Maximum open parent directory descriptors held during prefix sealing (`#863`).
const DIR_CACHE_LIMIT: usize = 256;

fn siblings(mut nodes: Vec<Forest>) -> Forest {
    // Pair adjacent subtrees so stack depth does not grow with directory width.
    while nodes.len() > 1 {
        let mut next = Vec::new();
        let mut level = nodes.into_iter();
        while let Some(left) = level.next() {
            next.push(match level.next() {
                Some(right) => Forest::Join(Box::new(left), Box::new(right)),
                None => left,
            });
        }
        nodes = next;
    }
    nodes.pop().unwrap_or(Forest::Empty)
}

fn observe<F: Fs>(
    fs: &F,
    dir: &F::Dir,
    path: &mut Vec<Name>,
    table: &mut Vec<Vec<Name>>,
    aliases: &Aliases,
) -> io::Result<Forest> {
    let mut children = Vec::new();
    for name in fs.read_dir(dir)? {
        path.push(name.clone());
        let id = table.len();
        table.push(path.clone());
        let child = match fs.metadata(dir, &name)?.kind {
            ObjectKind::File => {
                let (_file, meta) = fs.open_file_with_metadata(dir, &name)?;
                let final_mode = if meta.permissions.bits() & 0o111 != 0 {
                    EXECUTABLE
                } else {
                    FILE
                };
                let target: PathBuf = path.iter().map(Name::as_os_str).collect();
                let arrival = if let Some(&(id, mode)) = aliases.get(&target)
                    && id == meta.object
                {
                    if meta.permissions != mode || meta.permissions != final_mode {
                        return Err(io::Error::other(
                            "sealed Package mode changed while linking the prefix",
                        ));
                    }
                    Arrival::SealedAlias
                } else {
                    // No provenance is safe for rewrites, copies, generated
                    // records and entry points alike: all owe a file sync.
                    Arrival::Unknown
                };
                Forest::File(id, arrival)
            }
            ObjectKind::Dir => Forest::Directory(
                id,
                Box::new(observe(
                    fs,
                    &fs.open_dir(dir, &name)?,
                    path,
                    table,
                    aliases,
                )?),
            ),
            ObjectKind::Symlink => Forest::Link,
            ObjectKind::Other => {
                return Err(io::Error::other("unexpected prefix entry after validation"));
            }
        };
        path.pop();
        children.push(child);
    }
    Ok(siblings(children))
}

fn cached_parent<'a, F: Fs>(
    fs: &F,
    root: &'a F::Dir,
    names: &[Name],
    cache: &'a mut HashMap<Vec<Name>, F::Dir>,
) -> io::Result<&'a F::Dir> {
    if names.is_empty() {
        return Ok(root);
    }
    if cache.contains_key(names) {
        return cache
            .get(names)
            .ok_or_else(|| io::Error::other("dir cache entry disappeared"));
    }
    if cache.len() >= DIR_CACHE_LIMIT {
        cache.clear();
    }
    let mut prefix: Vec<Name> = Vec::with_capacity(names.len());
    for name in names {
        let mut next = prefix.clone();
        next.push(name.clone());
        if !cache.contains_key(&next) {
            let parent_dir = if prefix.is_empty() {
                root
            } else {
                cache
                    .get(&prefix)
                    .ok_or_else(|| io::Error::other("dir cache prefix missing"))?
            };
            let opened = fs.open_dir(parent_dir, name)?;
            cache.insert(next.clone(), opened);
        }
        prefix = next;
    }
    cache
        .get(names)
        .ok_or_else(|| io::Error::other("dir cache entry missing after insert"))
}

fn flush_files<F: Fs>(fs: &F, pending: &mut Vec<F::File>) -> io::Result<()> {
    if pending.is_empty() {
        return Ok(());
    }
    fs.sync_files(pending)?;
    pending.clear();
    Ok(())
}

fn flush_dirs<F: Fs>(fs: &F, pending: &mut Vec<F::Dir>) -> io::Result<()> {
    if pending.is_empty() {
        return Ok(());
    }
    let refs: Vec<&F::Dir> = pending.iter().collect();
    fs.sync_dirs(&refs)?;
    pending.clear();
    Ok(())
}

pub(super) fn seal<F: Fs>(fs: &F, root: &F::Dir, aliases: &Aliases) -> Result<Sha256, StoreError> {
    let mut paths = Vec::new();
    let tree = observe(fs, root, &mut Vec::new(), &mut paths, aliases)?;
    let batch_limit = fs.sync_batch_limit().max(1);
    let mut dir_cache: HashMap<Vec<Name>, F::Dir> = HashMap::new();
    let mut pending_files: Vec<F::File> = Vec::new();
    let mut pending_dirs: Vec<F::Dir> = Vec::new();
    let mut work = vec![prefix::plan(&tree, true)];
    while let Some(step) = work.pop() {
        match step {
            Steps::None => (),
            Steps::Then(left, right) => {
                work.push(*right);
                work.push(*left);
            }
            Steps::One(Command::SyncRoot) => {
                flush_files(fs, &mut pending_files)?;
                flush_dirs(fs, &mut pending_dirs)?;
                dir_cache.clear();
                fs.sync_dir(root)?;
            }
            Steps::One(Command::Publish) => {
                flush_files(fs, &mut pending_files)?;
                flush_dirs(fs, &mut pending_dirs)?;
                return Ok(Sha256::from_bytes([0u8; 32])); // permits the existing Sealed → place protocol
            }
            Steps::One(Command::HardenFile(id)) => {
                flush_dirs(fs, &mut pending_dirs)?;
                let (name, dirs) = paths
                    .get(id)
                    .and_then(|p| p.split_last())
                    .ok_or_else(|| StoreError::Internal("missing prefix plan entry".into()))?;
                let dir = cached_parent(fs, root, dirs, &mut dir_cache)?;
                let (file, meta) = fs.open_file_with_metadata(dir, name)?;
                fs.set_mode(
                    &file,
                    if meta.permissions.bits() & 0o111 != 0 {
                        EXECUTABLE
                    } else {
                        FILE
                    },
                )?;
                pending_files.push(file);
                if pending_files.len() >= batch_limit {
                    flush_files(fs, &mut pending_files)?;
                }
            }
            Steps::One(Command::CloseDirectory(id)) => {
                flush_files(fs, &mut pending_files)?;
                let full_path = paths
                    .get(id)
                    .ok_or_else(|| StoreError::Internal("missing prefix plan entry".into()))?;
                let (name, dirs) = full_path
                    .split_last()
                    .ok_or_else(|| StoreError::Internal("missing prefix plan entry".into()))?;
                let target_dir = if let Some(cached) = dir_cache.remove(full_path) {
                    cached
                } else {
                    let parent_dir = cached_parent(fs, root, dirs, &mut dir_cache)?;
                    fs.open_dir(parent_dir, name)?
                };
                fs.set_dir_mode(&target_dir, DIRECTORY)?;
                pending_dirs.push(target_dir);
                if pending_dirs.len() >= batch_limit {
                    flush_dirs(fs, &mut pending_dirs)?;
                }
            }
        }
    }
    Err(StoreError::Internal(
        "prefix seal plan did not permit publication".into(),
    ))
}
