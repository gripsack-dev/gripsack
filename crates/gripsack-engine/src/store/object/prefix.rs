//! Spec: docs/spec/store.md
//!
//! Prefix-only barrier interpreter. Ids are private stage-relative paths;
//! retaining one FD per file would exceed RLIMIT_NOFILE. Until publication
//! no other writer populates this stage, and package roots pin source inodes.
use super::{Aliases, EXECUTABLE, FILE, close};
use crate::port::{Fs, Name, ObjectKind};
use crate::store::{Sha256, StoreError, tree};
use gripsack_kernel::prefix::{self, Arrival, Command, Forest, Steps};
use std::io;
use std::path::PathBuf;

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

fn parent<F: Fs>(fs: &F, root: &F::Dir, names: &[Name]) -> io::Result<Option<F::Dir>> {
    let mut held = None;
    for name in names {
        held = Some(fs.open_dir(held.as_ref().unwrap_or(root), name)?);
    }
    Ok(held)
}

pub(super) fn seal<F: Fs>(fs: &F, root: &F::Dir, aliases: &Aliases) -> Result<Sha256, StoreError> {
    let digest = tree::digest(fs, root)?;
    let mut paths = Vec::new();
    let tree = observe(fs, root, &mut Vec::new(), &mut paths, aliases)?;
    let mut work = vec![prefix::plan(&tree, true)];
    while let Some(step) = work.pop() {
        match step {
            Steps::None => (),
            Steps::Then(left, right) => {
                work.push(*right);
                work.push(*left);
            }
            Steps::One(Command::SyncRoot) => fs.sync_dir(root)?,
            Steps::One(Command::Publish) => return Ok(digest), // permits the existing Sealed → place protocol
            Steps::One(command @ (Command::CloseDirectory(id) | Command::HardenFile(id))) => {
                let (name, dirs) = paths
                    .get(id)
                    .and_then(|p| p.split_last())
                    .ok_or_else(|| io::Error::other("missing prefix plan entry"))?;
                let held = parent(fs, root, dirs)?;
                let dir = held.as_ref().unwrap_or(root);
                if matches!(command, Command::CloseDirectory(_)) {
                    close(fs, &fs.open_dir(dir, name)?)?;
                } else {
                    let (file, meta) = fs.open_file_with_metadata(dir, name)?;
                    fs.set_mode(
                        &file,
                        if meta.permissions.bits() & 0o111 != 0 {
                            EXECUTABLE
                        } else {
                            FILE
                        },
                    )?;
                    fs.sync_file(&file)?;
                }
            }
        }
    }
    Err(io::Error::other("prefix seal plan did not permit publication").into())
}
