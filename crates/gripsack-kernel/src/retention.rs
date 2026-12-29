//! Spec: docs/spec/gc.md
//!
//! Retention: what `grip gc` deletes, as one pure plan over an inventory of
//! digests and generation numbers (#507). The engine reads the inventory
//! (generations, the digests each manifest names, the live roots already
//! expanded, the objects the two roots hold) and carries out the plan it
//! gets back; this module never touches the filesystem.
//!
//! Proved (proofs/Kernel/Retention.lean):
//!
//! - nothing a retained manifest names, as an entry or as displaced, and
//!   nothing a root names is deleted (`T5`, `plan_deletes_nothing_live`);
//! - a pruned generation is none of `current`, `pending` and the newest
//!   `keep` (`GC-1`, `plan_prunes_only_old`);
//! - every deleted digest is an object of the inventory, and with `keep` at
//!   least the number of generations nothing is pruned (`GC-2`,
//!   `plan_within_inventory`).
//!
//! `same_bytes` and `contains_bytes` are byte identities the inference
//! rules (`select`, `tree`) use; they stay here with their proofs.
use crate::{Digest, GenerationId, GenerationList, generation::names_generation};
use alloc::vec::Vec;

/// What one generation's manifest names.
pub struct Pins {
    pub generation: GenerationId,
    /// The objects of its entries, its tools, its hook scripts and the
    /// sources of its links and blocks, with what they depend on.
    pub entries: Vec<Digest>,
    /// The objects its entries displaced.
    pub displaced: Vec<Digest>,
}

/// The state directory as `gc` read it: digests and numbers only.
pub struct Inventory {
    /// Every generation under `generations/`, ascending.
    pub generations: GenerationList,
    pub current: Option<GenerationId>,
    pub pending: Option<GenerationId>,
    /// One for every manifest that was read.
    pub manifests: Vec<Pins>,
    /// What the live roots name, already expanded: project, process and
    /// environment roots, the records of `roots/displaced/`, and what a live
    /// prefix or prepared environment depends on.
    pub roots: Vec<Digest>,
    /// What `store/` and `private/` hold, in either.
    pub objects: Vec<Digest>,
}

/// What `gc` removes: generations, then objects.
pub struct Plan {
    pub prune: Vec<GenerationId>,
    pub delete: Vec<Digest>,
}

/// Membership over generation identities.
pub fn contains_generation(haystack: &[GenerationId], needle: GenerationId) -> bool {
    let mut i = 0;
    while i < haystack.len() {
        if haystack[i].same(needle) {
            return true;
        }
        i += 1;
    }
    false
}

/// Byte-exact membership of a digest.
pub fn contains_digest(haystack: &[Digest], needle: &Digest) -> bool {
    let mut i = 0;
    while i < haystack.len() {
        if haystack[i].same(needle) {
            return true;
        }
        i += 1;
    }
    false
}

/// Whether `digests` is non-decreasing under `Digest::lt` (`#863`).
pub fn is_sorted_digests(digests: &[Digest]) -> bool {
    let mut i = 1;
    while i < digests.len() {
        if digests[i].lt(&digests[i - 1]) {
            return false;
        }
        i += 1;
    }
    true
}

/// Binary-search membership of `needle` in a `Digest::lt`-sorted slice (`#863`).
pub fn contains_digest_sorted(haystack: &[Digest], needle: &Digest) -> bool {
    let mut lo = 0;
    let mut hi = haystack.len();
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if haystack[mid].lt(needle) {
            lo = mid + 1;
        } else if needle.lt(&haystack[mid]) {
            hi = mid;
        } else {
            return true;
        }
    }
    false
}

fn contains_digest_fast(haystack: &[Digest], needle: &Digest, sorted: bool) -> bool {
    if sorted {
        contains_digest_sorted(haystack, needle)
    } else {
        contains_digest(haystack, needle)
    }
}

/// Precomputed per-manifest retention & sortedness metadata so `unreferenced`
/// checks each manifest once rather than per object (`#863`).
struct ManifestFlags {
    kept: bool,
    entries_sorted: bool,
    displaced_sorted: bool,
}

fn compute_manifest_flags(inv: &Inventory, pruned: &[GenerationId]) -> Vec<ManifestFlags> {
    let mut flags = Vec::new();
    let mut i = 0;
    while i < inv.manifests.len() {
        let pins = &inv.manifests[i];
        let kept = !contains_generation(pruned, pins.generation);
        let entries_sorted = if kept {
            is_sorted_digests(&pins.entries)
        } else {
            false
        };
        let displaced_sorted = if kept {
            is_sorted_digests(&pins.displaced)
        } else {
            false
        };
        flags.push(ManifestFlags {
            kept,
            entries_sorted,
            displaced_sorted,
        });
        i += 1;
    }
    flags
}

fn pinned_fast(inv: &Inventory, flags: &[ManifestFlags], digest: &Digest) -> bool {
    let mut i = 0;
    while i < inv.manifests.len() && i < flags.len() {
        let flag = &flags[i];
        if flag.kept {
            let pins = &inv.manifests[i];
            if contains_digest_fast(&pins.entries, digest, flag.entries_sorted)
                || contains_digest_fast(&pins.displaced, digest, flag.displaced_sorted)
            {
                return true;
            }
        }
        i += 1;
    }
    false
}

fn live_fast(
    inv: &Inventory,
    flags: &[ManifestFlags],
    roots_sorted: bool,
    digest: &Digest,
) -> bool {
    contains_digest_fast(&inv.roots, digest, roots_sorted) || pinned_fast(inv, flags, digest)
}

/// `candidate` stands at one of the newest `keep` positions of
/// `generations`.
pub fn newest(generations: &[GenerationId], keep: usize, candidate: GenerationId) -> bool {
    let n = generations.len();
    let mut i = 0;
    while i < n {
        if n - i <= keep && generations[i].same(candidate) {
            return true;
        }
        i += 1;
    }
    false
}

/// A generation that is kept: one of the newest `keep`, `current` or
/// `pending`.
pub fn retained(inv: &Inventory, keep: usize, candidate: GenerationId) -> bool {
    newest(inv.generations.as_slice(), keep, candidate)
        || names_generation(inv.current, candidate)
        || names_generation(inv.pending, candidate)
}

/// Every generation of the inventory that is not retained, in order.
pub fn prune(inv: &Inventory, keep: usize) -> Vec<GenerationId> {
    let generations = inv.generations.as_slice();
    let mut out: Vec<GenerationId> = Vec::new();
    let mut i = 0;
    while i < generations.len() {
        let candidate = generations[i];
        if !retained(inv, keep, candidate) {
            out.push(candidate);
        }
        i += 1;
    }
    out
}

/// A manifest whose generation is not pruned names `digest`, as an entry
/// or as displaced. A manifest of a generation the inventory does not list
/// is not pruned, so it keeps what it names.
pub fn pinned(inv: &Inventory, pruned: &[GenerationId], digest: &Digest) -> bool {
    let mut i = 0;
    while i < inv.manifests.len() {
        let pins = &inv.manifests[i];
        if !contains_generation(pruned, pins.generation)
            && (contains_digest(&pins.entries, digest) || contains_digest(&pins.displaced, digest))
        {
            return true;
        }
        i += 1;
    }
    false
}

/// A root or a kept manifest names `digest`.
pub fn live(inv: &Inventory, pruned: &[GenerationId], digest: &Digest) -> bool {
    contains_digest(&inv.roots, digest) || pinned(inv, pruned, digest)
}

/// Every object of the inventory that is not live, in order.
pub fn unreferenced(inv: &Inventory, pruned: &[GenerationId]) -> Vec<Digest> {
    let roots_sorted = is_sorted_digests(&inv.roots);
    let flags = compute_manifest_flags(inv, pruned);
    let mut out: Vec<Digest> = Vec::new();
    let mut i = 0;
    while i < inv.objects.len() {
        let digest = inv.objects[i];
        if !live_fast(inv, &flags, roots_sorted, &digest) {
            out.push(digest);
        }
        i += 1;
    }
    out
}

/// What `gc` with `keep` removes from the state `inv` describes: the
/// generations that are not retained, and the objects nothing left names.
pub fn plan(inv: &Inventory, keep: usize) -> Plan {
    let pruned = prune(inv, keep);
    let deleted = unreferenced(inv, &pruned);
    Plan {
        prune: pruned,
        delete: deleted,
    }
}

/// Byte-exact identity of two path identities.
pub fn same_bytes(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// Membership over path identities. Identities are owned byte vectors: a
/// slice of borrowed slices is a nested borrow, which the Aeneas
/// translation does not support.
pub fn contains_bytes(haystack: &[Vec<u8>], needle: &[u8]) -> bool {
    let mut i = 0;
    while i < haystack.len() {
        if same_bytes(&haystack[i], needle) {
            return true;
        }
        i += 1;
    }
    false
}
