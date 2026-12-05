//! Spec: docs/spec/lock.md
//!
//! Version choice: which release a requirement selects, and whether a glibc
//! is enough. A version is its numeric parts, read by the caller: `v14.1.1`
//! is `[14, 1, 1]`, and a tag that is not a version has none. Parts are
//! compared as numbers from the left, so `2.9` is less than `2.28`, and a
//! version that continues another is the greater of the two.
//!
//! Proved (proofs/Kernel/Version.lean): `choose` returns a tag that is a
//! version, is not a pre-release and starts with the wanted parts, no such
//! tag is greater, and of equal ones it is the first (`LOCK-4`); `admits` is
//! true exactly when what is needed is not greater than the target
//! (`LOCK-11`).
use alloc::vec::Vec;

/// One release tag. `parts` is empty when the tag is not a version.
pub struct Tag {
    pub parts: Vec<u64>,
    pub prerelease: bool,
}

/// `a` is greater than `b`: at the first part that differs `a` has the
/// greater number, or `b` ends first.
pub fn greater(a: &[u64], b: &[u64]) -> bool {
    let mut i = 0;
    while i < a.len() {
        if i >= b.len() {
            return true;
        }
        if a[i] != b[i] {
            return a[i] > b[i];
        }
        i += 1;
    }
    false
}

/// `parts` starts with `wanted`.
pub fn starts(parts: &[u64], wanted: &[u64]) -> bool {
    if parts.len() < wanted.len() {
        return false;
    }
    let mut i = 0;
    while i < wanted.len() {
        if parts[i] != wanted[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// A tag the requirement admits: a version, not a pre-release, that starts
/// with the wanted parts.
pub fn eligible(tag: &Tag, wanted: &[u64]) -> bool {
    !tag.prerelease && !tag.parts.is_empty() && starts(&tag.parts, wanted)
}

/// `candidate` when it is eligible and greater than the tag `chosen` so
/// far, else `chosen`: of two equal versions the earlier stays.
pub fn better(
    tags: &[Tag],
    wanted: &[u64],
    chosen: Option<usize>,
    candidate: usize,
) -> Option<usize> {
    if !eligible(&tags[candidate], wanted) {
        return chosen;
    }
    match chosen {
        Some(held) => {
            if greater(&tags[candidate].parts, &tags[held].parts) {
                Some(candidate)
            } else {
                Some(held)
            }
        }
        None => Some(candidate),
    }
}

/// The greatest eligible tag, the first of equals; none when no tag is
/// eligible. `wanted` is the numeric prefix the manifest gave: `"14"` is
/// `[14]`, and no version is `[]`.
pub fn choose(tags: &[Tag], wanted: &[u64]) -> Option<usize> {
    let mut chosen: Option<usize> = None;
    let mut i = 0;
    while i < tags.len() {
        chosen = better(tags, wanted, chosen, i);
        i += 1;
    }
    chosen
}

/// `needs` is not greater than `target`: a tool that needs glibc `needs`
/// runs where glibc is `target`.
pub fn admits(target: &[u64], needs: &[u64]) -> bool {
    !greater(needs, target)
}
