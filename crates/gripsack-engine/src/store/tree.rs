//! Spec: docs/spec/store.md
//!
//! The tree digest: the one identity of a tree, for what is in the store and
//! for what is observed in `$HOME` (D-0030). It covers every name, each
//! entry's kind, a file's bytes and a link's target, and nothing else: no
//! order, time, owner or permission bit but "some execute bit is set".
//!
//! SHA-256 over the tag and then the entries in byte order of their paths.
//! An entry is its kind byte, its path, and what the kind adds: the SHA-256
//! of a file's bytes, a link's target, nothing for an empty directory. A
//! path and a target are written as their length, eight bytes little-endian
//! as in a Nix archive, and their bytes.

use super::Sha256;
use crate::port::{FsRead, ObjectKind};
use sha2::Digest as _;
use std::io;

/// Keeps a tree digest from ever equalling the digest of a file's bytes.
pub const TAG: &[u8] = b"gripsack-tree-v1\0";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Node {
    /// Executable when any of the three execute bits is set.
    File {
        executable: bool,
        content: Sha256,
    },
    Link {
        target: Vec<u8>,
    },
    /// A directory with nothing below it; the others are implied by paths.
    EmptyDir,
}

/// One entry of a tree: its path from the root, components joined by `/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub path: Vec<u8>,
    pub node: Node,
}

/// The digest of the tree with these entries, in whatever order they come.
// claim: STORE-7
#[tauten::pure]
pub fn digest_of(mut entries: Vec<Entry>) -> Sha256 {
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    let mut hasher = sha2::Sha256::new();
    hasher.update(TAG);
    for entry in &entries {
        let kind = match entry.node {
            Node::File {
                executable: false, ..
            } => b'f',
            Node::File {
                executable: true, ..
            } => b'x',
            Node::Link { .. } => b'l',
            Node::EmptyDir => b'd',
        };
        hasher.update([kind]);
        sized(&mut hasher, &entry.path);
        match &entry.node {
            Node::File { content, .. } => hasher.update(content.as_bytes()),
            Node::Link { target } => sized(&mut hasher, target),
            Node::EmptyDir => {}
        }
    }
    Sha256::from_bytes(hasher.finalize().into())
}

fn sized(hasher: &mut sha2::Sha256, bytes: &[u8]) {
    hasher.update((bytes.len() as u64).to_le_bytes());
    hasher.update(bytes);
}

/// The digest of the tree below `dir`.
pub fn digest<F: FsRead>(fs: &F, dir: &F::Dir) -> io::Result<Sha256> {
    Ok(digest_of(entries(fs, dir)?))
}

/// The digest of the tree below `dir`, leaving out `exclude` (for example
/// `b"conda-meta/gripsack-tree"` when recording or verifying a Conda prefix, `#709`).
pub fn digest_excluding<F: FsRead>(fs: &F, dir: &F::Dir, exclude: &[u8]) -> io::Result<Sha256> {
    let mut found = entries(fs, dir)?;
    found.retain(|entry| entry.path.as_slice() != exclude);
    Ok(digest_of(found))
}

/// Every entry below `dir`. No link is followed. A socket, a device or a
/// FIFO is not part of any tree and is an error.
pub fn entries<F: FsRead>(fs: &F, dir: &F::Dir) -> io::Result<Vec<Entry>> {
    let mut found = Vec::new();
    walk(fs, dir, &[], &mut found)?;
    Ok(found)
}

fn walk<F: FsRead>(fs: &F, dir: &F::Dir, prefix: &[u8], found: &mut Vec<Entry>) -> io::Result<()> {
    for name in fs.read_dir(dir)? {
        let mut path = prefix.to_vec();
        if !path.is_empty() {
            path.push(b'/');
        }
        path.extend_from_slice(name.as_os_str().as_encoded_bytes());
        let node = match fs.metadata(dir, &name)?.kind {
            ObjectKind::File => {
                let (file, meta) = fs.open_file_with_metadata(dir, &name)?;
                Node::File {
                    executable: meta.permissions.bits() & 0o111 != 0,
                    content: Sha256::of_file(fs, &file)?,
                }
            }
            ObjectKind::Symlink => Node::Link {
                target: fs
                    .read_link(dir, &name)?
                    .into_os_string()
                    .into_encoded_bytes(),
            },
            ObjectKind::Dir => {
                let before = found.len();
                walk(fs, &fs.open_dir(dir, &name)?, &path, found)?;
                if found.len() != before {
                    continue;
                }
                Node::EmptyDir
            }
            ObjectKind::Other => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("{name:?} is neither a file, a link nor a directory"),
                ));
            }
        };
        found.push(Entry { path, node });
    }
    Ok(())
}
