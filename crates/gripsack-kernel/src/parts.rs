//! Spec: docs/spec/select.md
//!
//! A `url:` tool made of parts (#633): where each part's entries go in the
//! one tree, and when two part paths cannot share it. The engine unpacks
//! each part by the tree rule and places entry `k` of part `i` at the part's
//! path followed by the entry's path; this module only decides.
//!
//! Proved (proofs/Kernel/Parts.lean): the placements are every entry of
//! every part, each once (`TREE-6`); they are refused exactly when two part
//! paths clash (`TREE-8`); and neither depends on the order of the parts
//! (`TREE-7`). Under paths that do not clash, two placements of different
//! parts are never one path.

use alloc::vec::Vec;

/// One part: its path in the tool's tree, as components, and how many
/// entries its download unpacked to. A bare file is one entry, at the
/// part's path itself.
pub struct Part {
    pub path: Vec<Vec<u8>>,
    pub entries: usize,
}

/// The tree, as `(part, entry)` placements, or the first two parts, in
/// the order given, whose paths clash.
pub enum Assembled {
    Tree(Vec<(usize, usize)>),
    Clash(usize, usize),
}

/// A byte with ASCII letters lowered: the case a filesystem may fold.
pub fn fold(byte: u8) -> u8 {
    if between(byte, b'A', b'Z') {
        byte + 32
    } else {
        byte
    }
}

/// `low <= byte <= high`.
fn between(byte: u8, low: u8, high: u8) -> bool {
    byte >= low && byte <= high
}

/// `a` and `b` are one name when ASCII case is ignored.
pub fn same_folded(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if fold(a[i]) != fold(b[i]) {
            return false;
        }
        i += 1;
    }
    true
}

/// Every component of `a` is the matching component of `b`, case ignored:
/// `a` is `b` or a directory above it.
pub fn leads(a: &[Vec<u8>], b: &[Vec<u8>]) -> bool {
    if a.len() > b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if !same_folded(&a[i], &b[i]) {
            return false;
        }
        i += 1;
    }
    true
}

/// Two part paths cannot share a tree: one is the other, lies inside it,
/// or is it when case is ignored.
pub fn clash(a: &[Vec<u8>], b: &[Vec<u8>]) -> bool {
    leads(a, b) || leads(b, a)
}

/// The first part after `i` whose path clashes with part `i`'s.
fn clashing_after(items: &[Part], i: usize) -> Option<usize> {
    let mut j = i + 1;
    while j < items.len() {
        if clash(&items[i].path, &items[j].path) {
            return Some(j);
        }
        j += 1;
    }
    None
}

/// The first pair of parts, `i < j`, whose paths clash.
pub fn clashing(items: &[Part]) -> Option<(usize, usize)> {
    let mut i = 0;
    while i < items.len() {
        if let Some(j) = clashing_after(items, i) {
            return Some((i, j));
        }
        i += 1;
    }
    None
}

/// The placements of part `i`, after `out`.
fn place(out: &mut Vec<(usize, usize)>, i: usize, entries: usize) {
    let mut k = 0;
    while k < entries {
        out.push((i, k));
        k += 1;
    }
}

/// The one tree of `items`: each part's entries under its path, part by
/// part, or the first clash.
pub fn assemble(items: &[Part]) -> Assembled {
    if let Some((i, j)) = clashing(items) {
        return Assembled::Clash(i, j);
    }
    let mut out = Vec::new();
    let mut i = 0;
    while i < items.len() {
        place(&mut out, i, items[i].entries);
        i += 1;
    }
    Assembled::Tree(out)
}
