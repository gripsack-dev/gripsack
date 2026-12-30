//! Spec: docs/spec/deploy.md
//!
//! What `home_plan` reads of the workspace.

use super::locate::located;
use crate::port::{FsRead, Name, ObjectKind};
use crate::workspace;
use gripsack_manifest::home::{self, Leaf, WholeSource, WorkspaceListing};
use gripsack_manifest::model::Manifest;
use gripsack_manifest::names::RelPath;
use std::io;
use std::path::Path;

fn path_bytes(path: &str) -> Vec<u8> {
    path.as_bytes().to_vec()
}

/// Every file and link below `dir`, whose path from the workspace is
/// `prefix`.
fn walk<F: FsRead>(
    fs: &F,
    dir: &F::Dir,
    prefix: &str,
    listing: &mut WorkspaceListing,
) -> io::Result<()> {
    for name in fs.read_dir(dir)? {
        let Some(text) = name.as_os_str().to_str() else {
            continue;
        };
        let path = format!("{prefix}/{text}");
        let meta = fs.metadata(dir, &name)?;
        match meta.kind {
            ObjectKind::Dir => walk(fs, &fs.open_dir(dir, &name)?, &path, listing)?,
            ObjectKind::File => listing.leaf(
                path_bytes(&path),
                Leaf::File {
                    executable: meta.permissions.bits() & 0o111 != 0,
                },
            ),
            ObjectKind::Symlink => listing.leaf(path_bytes(&path), Leaf::Link),
            ObjectKind::Other => {}
        }
    }
    Ok(())
}

/// What `home_plan` reads of the workspace at `workspace`.
///
/// # Errors
///
/// What the port refuses; a path that is not there is not listed.
pub fn listing<F: FsRead>(
    fs: &F,
    workspace: &Path,
    manifest: &Manifest,
) -> io::Result<WorkspaceListing> {
    let mut listing = WorkspaceListing::new();
    let mut reached = workspace::reach(fs, workspace)?;
    let root = reached
        .dirs
        .pop()
        .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
    for name in fs.read_dir(&root)? {
        let Some(text) = name.as_os_str().to_str() else {
            continue;
        };
        let home = text == home::HOME_TREE;
        let layer = text.starts_with("home.");
        if !(home || layer) || fs.metadata(&root, &name)?.kind != ObjectKind::Dir {
            continue;
        }
        if layer {
            listing.home_dir(path_bytes(text));
        }
        walk(fs, &fs.open_dir(&root, &name)?, text, &mut listing)?;
    }
    let wanted = home::wanted(manifest);
    for tree in &wanted.trees {
        let path = workspace.join(tree.as_str());
        if let Some((dir, name, kind)) = located(fs, &path)? {
            match kind {
                ObjectKind::Dir => {
                    walk(fs, &fs.open_dir(&dir, &name)?, tree.as_str(), &mut listing)?;
                }
                ObjectKind::File => {
                    let meta = fs.metadata(&dir, &name)?;
                    listing.leaf(
                        path_bytes(tree.as_str()),
                        Leaf::File {
                            executable: meta.permissions.bits() & 0o111 != 0,
                        },
                    );
                }
                ObjectKind::Symlink => listing.leaf(path_bytes(tree.as_str()), Leaf::Link),
                ObjectKind::Other => {}
            }
        }
    }
    for tree in &wanted.whole_trees {
        if let Some(kind) = classify_whole_source(fs, &root, tree)? {
            listing.whole_source(tree, kind);
        }
    }
    for script in &wanted.scripts {
        let path = workspace.join(script.as_str());
        if let Some((dir, name, ObjectKind::File)) = located(fs, &path)? {
            let bytes = fs.read(&dir, &name)?;
            let line = bytes
                .split(|byte| *byte == b'\n')
                .next()
                .unwrap_or_default();
            listing.script(script, line.to_vec());
        }
    }
    Ok(listing)
}

/// Classify the workspace path of a `{ link = "dir/", whole = true }` rule
/// without following symlink ancestors (#612).
fn classify_whole_source<F: FsRead>(
    fs: &F,
    workspace_root: &F::Dir,
    rel: &RelPath,
) -> io::Result<Option<WholeSource>> {
    let parts: Vec<&str> = rel.as_str().split('/').collect();
    let Some((leaf, parents)) = parts.split_last() else {
        return Ok(None);
    };
    let mut current: Option<F::Dir> = None;
    for part in parents {
        let parent = current.as_ref().unwrap_or(workspace_root);
        let name = Name::new(part)?;
        match fs.metadata(parent, &name) {
            Ok(meta) => match meta.kind {
                ObjectKind::Dir => current = Some(fs.open_dir(parent, &name)?),
                ObjectKind::Symlink => return Ok(Some(WholeSource::Symlink)),
                ObjectKind::File | ObjectKind::Other => return Ok(None),
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        }
    }
    let parent = current.as_ref().unwrap_or(workspace_root);
    let name = Name::new(leaf)?;
    match fs.metadata(parent, &name) {
        Ok(meta) => Ok(Some(match meta.kind {
            ObjectKind::Dir => WholeSource::Directory,
            ObjectKind::File => WholeSource::File,
            ObjectKind::Symlink => WholeSource::Symlink,
            ObjectKind::Other => WholeSource::Other,
        })),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}
