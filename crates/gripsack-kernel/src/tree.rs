//! Spec: docs/spec/select.md
//!
//! Archive root and commands: `strip` and `commands` over entry paths and
//! kinds. The engine classifies each entry from its bytes; this module only
//! decides.
//!
//! Proved (proofs/Kernel/Tree.lean): `strip` is 1 exactly under one shared
//! top-level directory (`TREE-1`), a command is a program or a script
//! (`TREE-2`), and all commands come from the first tier that has any
//! (`TREE-3`).
use crate::retention::same_bytes;
use alloc::vec::Vec;

/// What an entry is, from its mode, `#!` and ELF header.
pub enum Kind {
    Dir,
    Program,
    Script,
    Library,
    Other,
}

/// One archive entry: its path components and its kind.
pub struct Entry {
    pub path: Vec<Vec<u8>>,
    pub kind: Kind,
}

/// Where commands are looked for, in this order.
pub enum Tier {
    Bin,
    Root,
    UsrBin,
}

/// Every entry lies under `top`, and one of them lies below it.
fn rooted(entries: &[Entry], top: &[u8]) -> bool {
    let mut below = false;
    let mut i = 0;
    while i < entries.len() {
        let path = &entries[i].path;
        if path.is_empty() {
            return false;
        }
        if !same_bytes(&path[0], top) {
            return false;
        }
        if path.len() > 1 {
            below = true;
        }
        i += 1;
    }
    below
}

/// How many leading directories to drop: 1 when every entry lies under one
/// top-level directory, 0 otherwise (a single top-level file included).
pub fn strip(entries: &[Entry]) -> usize {
    if entries.is_empty() {
        return 0;
    }
    let first = &entries[0].path;
    if first.is_empty() {
        return 0;
    }
    if rooted(entries, &first[0]) { 1 } else { 0 }
}

/// A file that can be run. A `Library` is not.
pub fn executable(kind: &Kind) -> bool {
    match kind {
        Kind::Program | Kind::Script => true,
        Kind::Dir | Kind::Library | Kind::Other => false,
    }
}

/// `path`, after dropping `strip` components, lies directly in `tier`.
pub fn placed(path: &[Vec<u8>], strip: usize, tier: &Tier) -> bool {
    let n = path.len();
    match tier {
        Tier::Root => n >= 1 && n - 1 == strip,
        Tier::Bin => n >= 2 && n - 2 == strip && same_bytes(&path[strip], b"bin"),
        Tier::UsrBin => {
            n >= 3
                && n - 3 == strip
                && same_bytes(&path[strip], b"usr")
                && same_bytes(&path[strip + 1], b"bin")
        }
    }
}

/// An executable directly in `tier`.
pub fn member(entry: &Entry, strip: usize, tier: &Tier) -> bool {
    executable(&entry.kind) && placed(&entry.path, strip, tier)
}

/// The executables directly in `tier`, ascending.
fn tier(entries: &[Entry], strip: usize, tier: &Tier) -> Vec<usize> {
    let mut out: Vec<usize> = Vec::new();
    let mut i = 0;
    while i < entries.len() {
        if member(&entries[i], strip, tier) {
            out.push(i);
        }
        i += 1;
    }
    out
}

/// The commands of a tree: the executables of the first tier that has any.
pub fn commands(entries: &[Entry], strip: usize) -> Vec<usize> {
    let bin = tier(entries, strip, &Tier::Bin);
    if !bin.is_empty() {
        return bin;
    }
    let root = tier(entries, strip, &Tier::Root);
    if !root.is_empty() {
        return root;
    }
    tier(entries, strip, &Tier::UsrBin)
}
