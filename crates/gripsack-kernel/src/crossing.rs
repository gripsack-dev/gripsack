//! Spec: docs/spec/deploy.md
//!
//! Paths above and below each other. Nothing is below a file or a link, so
//! when a path that leaves crosses one that comes, the first has to be gone:
//! `crosses` finds the two, `clears` decides whether the first makes way, and
//! `needed` says whether a directory still has a destination below it.
//!
//! Proved (proofs/Kernel/Crossing.lean): a path let through as clear is empty
//! after converge has left it (`DEP-52`), and a directory is needed exactly
//! while a destination is below it (`DEP-63`).
use crate::deploy::{Action, Entry, Live, Mode, decide};
use alloc::vec::Vec;

/// ASCII case-fold one byte: `A..=Z` maps to `a..=z`.
fn fold_ascii(b: u8) -> u8 {
    if b >= b'A' {
        if b <= b'Z' { b + 32 } else { b }
    } else {
        b
    }
}

/// Whether `root` is a strict slash-bounded ancestor of `child`, ASCII case ignored.
///
/// For example, `~/cfg/plugin` is a strict ancestor of `~/cfg/plugin/a` and
/// `~/CFG/Plugin/a/b`, but not of `~/cfg/plugin` itself or `~/cfg/plugin2`.
fn is_strict_ancestor(root: &[u8], child: &[u8]) -> bool {
    if root.is_empty() || root.len() >= child.len() {
        return false;
    }
    if child[root.len()] != b'/' {
        return false;
    }
    let mut i = 0;
    while i < root.len() {
        if fold_ascii(root[i]) != fold_ascii(child[i]) {
            return false;
        }
        i += 1;
    }
    true
}

/// claim: DEP-63
/// Whether a directory is still needed: some path in `dests` is below it. One
/// that Gripsack made and nothing needs goes when it is empty.
pub fn needed(dir: &[u8], dests: &[Vec<u8>]) -> bool {
    let mut j = 0;
    while j < dests.len() {
        if is_strict_ancestor(dir, &dests[j]) {
            return true;
        }
        j += 1;
    }
    false
}

/// claim: DEP-52
/// The first of `dests` that is above or below `path`: the two cannot both
/// be there, for nothing is below a file or a link. ASCII case is ignored.
pub fn crosses(path: &[u8], dests: &[Vec<u8>]) -> Option<usize> {
    let mut j = 0;
    while j < dests.len() {
        if is_strict_ancestor(path, &dests[j]) || is_strict_ancestor(&dests[j], path) {
            return Some(j);
        }
        j += 1;
    }
    None
}

/// Whether a path that is no longer managed makes way for one that crosses it.
#[derive(PartialEq, Eq, Clone, Copy)]
pub enum Clearance {
    /// Nothing is there once converge has left it.
    Clear,
    /// Its origin would return. It gets a record instead, and nothing is there.
    Release,
    /// It stays, and moves aside with the directory the user gave.
    Aside,
    /// Something of the user's stays there: refused.
    Blocked,
}

/// claim: DEP-52
/// Decide for a path that only `from` has. `spelled`: one path begins with
/// the other exactly, not only with another case. `consented`: `--take-over`
/// covers it. `below`: the path is inside the one that comes.
pub fn clears(from: &Entry, live: &Live, spelled: bool, consented: bool, below: bool) -> Clearance {
    if !spelled {
        return Clearance::Blocked;
    }
    let theirs = if consented && below {
        Clearance::Aside
    } else {
        Clearance::Blocked
    };
    // The file a block or keys are in stays when they go.
    match from.mode {
        Mode::Block | Mode::Patch => return theirs,
        Mode::Link | Mode::Copy | Mode::Seed | Mode::Absent => {}
    }
    match decide(Some(from), None, live) {
        Action::Remove => Clearance::Clear,
        Action::Restore(_) => {
            if consented {
                Clearance::Release
            } else {
                Clearance::Blocked
            }
        }
        Action::Nothing => match live {
            Live::Absent => Clearance::Clear,
            Live::Stable | Live::Node { .. } | Live::Span { .. } | Live::Other => theirs,
        },
        Action::Install | Action::Displace | Action::Unrestored(_) | Action::Drift => theirs,
    }
}
