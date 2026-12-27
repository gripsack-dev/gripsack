//! Spec: docs/spec/architecture.md
//!
//! One filesystem image: an inode table. `MemFs` keeps two — the volatile
//! image every operation sees and the durable image a power loss starts
//! from — plus the updates in between.
use crate::port::{Name, Permissions};
use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;

pub(super) type Ino = u64;
pub(super) const ROOT: Ino = 1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Node {
    File {
        data: Vec<u8>,
        permissions: Permissions,
    },
    Dir {
        entries: BTreeMap<Name, Ino>,
        permissions: Permissions,
        /// rmdir'd in this image: no new entries may be created in it.
        removed: bool,
    },
    /// The target is written with the inode (a fast symlink), so it is never
    /// torn; only the entry naming it needs a barrier.
    Symlink { target: PathBuf },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Image {
    pub(super) nodes: BTreeMap<Ino, Node>,
}

impl Image {
    pub(super) fn empty() -> Self {
        let mut nodes = BTreeMap::new();
        nodes.insert(
            ROOT,
            Node::Dir {
                entries: BTreeMap::new(),
                permissions: Permissions::new(0o755),
                removed: false,
            },
        );
        Self { nodes }
    }

    pub(super) fn node(&self, ino: Ino) -> Option<&Node> {
        self.nodes.get(&ino)
    }

    pub(super) fn entries(&self, dir: Ino) -> Option<&BTreeMap<Name, Ino>> {
        match self.nodes.get(&dir) {
            Some(Node::Dir { entries, .. }) => Some(entries),
            _ => None,
        }
    }

    pub(super) fn lookup(&self, dir: Ino, name: &Name) -> Option<Ino> {
        self.entries(dir)
            .and_then(|entries| entries.get(name).copied())
    }

    pub(super) fn entries_mut(&mut self, dir: Ino) -> &mut BTreeMap<Name, Ino> {
        match self.nodes.get_mut(&dir) {
            Some(Node::Dir { entries, .. }) => entries,
            _ => unreachable!("updates name only directory inodes as parents"),
        }
    }

    /// Number of live directory entries naming `target` in this image.
    pub(super) fn links(&self, target: Ino) -> u64 {
        self.nodes
            .values()
            .filter_map(|node| match node {
                Node::Dir {
                    entries,
                    removed: false,
                    ..
                } => Some(entries.values().filter(|&&ino| ino == target).count() as u64),
                _ => None,
            })
            .sum()
    }
}

/// One update that reaches the durable image only through a barrier (S2)
/// or by surviving a power loss (S3). Updates are idempotent state
/// assignments, so any subset applies in trace order without failing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Update {
    /// Set (`Some`) or remove (`None`) one directory entry.
    Entry {
        dir: Ino,
        name: Name,
        target: Option<Ino>,
    },
    /// Rename within one directory: one update, so it is atomic (S1).
    Rename {
        dir: Ino,
        from: Name,
        /// Absent if a later durable external binding superseded this leg.
        to: Option<Name>,
        ino: Ino,
    },
    /// Exchange within one directory: one update, so it is atomic (S1).
    /// Each side is the name and the inode it holds afterwards; a side is
    /// absent if a later durable external binding superseded it.
    Swap {
        dir: Ino,
        first: (Name, Ino),
        second: (Name, Ino),
    },
    /// Bytes at an offset; a gap reads as zeros (a torn write).
    Data {
        ino: Ino,
        offset: u64,
        bytes: Vec<u8>,
    },
    Mode {
        ino: Ino,
        permissions: Permissions,
    },
}

impl fmt::Display for Update {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Update::Entry {
                dir,
                name,
                target: Some(ino),
            } => write!(f, "set {name:?} in ino {dir} to ino {ino}"),
            Update::Entry {
                dir,
                name,
                target: None,
            } => write!(f, "remove {name:?} in ino {dir}"),
            Update::Rename {
                dir,
                from,
                to: Some(to),
                ..
            } => write!(f, "rename {from:?} to {to:?} in ino {dir}"),
            Update::Rename {
                dir,
                from,
                to: None,
                ..
            } => write!(f, "remove {from:?} in ino {dir}"),
            Update::Swap { dir, first, second } => {
                write!(f, "exchange {:?} and {:?} in ino {dir}", first.0, second.0)
            }
            Update::Data { ino, offset, bytes } => {
                write!(f, "{} byte(s) at {offset} of ino {ino}", bytes.len())
            }
            Update::Mode { ino, permissions } => write!(f, "mode {permissions} of ino {ino}"),
        }
    }
}

/// What a barrier covers (S2).
#[derive(Debug, Clone, Copy)]
pub(super) enum Barrier {
    /// `fsync(file)`: the inode's bytes and mode.
    File(Ino),
    /// `fsync(dir)`: the directory's entries and mode.
    Dir(Ino),
}

impl Update {
    /// Mask just this binding in an older update. Keep any remaining leg
    /// in place so it retains its survival choice, order and trace index.
    pub(super) fn retain_after_replacement(&mut self, parent: Ino, name: &Name) -> bool {
        match self {
            Update::Entry { dir, name: at, .. } => *dir != parent || at != name,
            Update::Rename { dir, from, to, ino } if *dir == parent => {
                if from == name {
                    let Some(destination) = to.take() else {
                        return false;
                    };
                    *self = Update::Entry {
                        dir: parent,
                        name: destination,
                        target: Some(*ino),
                    };
                } else if to.as_ref() == Some(name) {
                    *to = None;
                }
                true
            }
            Update::Swap { dir, first, second } if *dir == parent => {
                let kept = if first.0 == *name {
                    Some(second.clone())
                } else if second.0 == *name {
                    Some(first.clone())
                } else {
                    None
                };
                if let Some((kept, ino)) = kept {
                    *self = Update::Entry {
                        dir: parent,
                        name: kept,
                        target: Some(ino),
                    };
                }
                true
            }
            _ => true,
        }
    }

    pub(super) fn covered_by(&self, barrier: Barrier) -> bool {
        match (self, barrier) {
            (Update::Data { ino, .. } | Update::Mode { ino, .. }, Barrier::File(file)) => {
                *ino == file
            }
            (
                Update::Entry { dir, .. }
                | Update::Rename { dir, .. }
                | Update::Swap { dir, .. }
                | Update::Mode { ino: dir, .. },
                Barrier::Dir(barrier),
            ) => *dir == barrier,
            _ => false,
        }
    }

    pub(super) fn apply(&self, image: &mut Image) {
        match self {
            Update::Entry { dir, name, target } => {
                let entries = image.entries_mut(*dir);
                match target {
                    Some(ino) => {
                        entries.insert(name.clone(), *ino);
                    }
                    None => {
                        entries.remove(name);
                    }
                }
            }
            Update::Rename { dir, from, to, ino } => {
                let entries = image.entries_mut(*dir);
                if let Some(to) = to {
                    entries.insert(to.clone(), *ino);
                }
                if entries.get(from) == Some(ino) {
                    entries.remove(from);
                }
            }
            Update::Swap { dir, first, second } => {
                let entries = image.entries_mut(*dir);
                entries.insert(first.0.clone(), first.1);
                entries.insert(second.0.clone(), second.1);
            }
            Update::Data { ino, offset, bytes } => {
                if let Some(Node::File { data, .. }) = image.nodes.get_mut(ino) {
                    let start = usize::try_from(*offset).expect("in-memory offsets fit usize");
                    let end = start + bytes.len();
                    if data.len() < end {
                        data.resize(end, 0);
                    }
                    data[start..end].copy_from_slice(bytes);
                }
            }
            Update::Mode { ino, permissions } => {
                if let Some(Node::File { permissions: p, .. } | Node::Dir { permissions: p, .. }) =
                    image.nodes.get_mut(ino)
                {
                    *p = *permissions;
                }
            }
        }
    }
}
