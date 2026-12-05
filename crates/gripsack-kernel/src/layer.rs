//! Spec: docs/spec/machines.md
//!
//! The layer fold: which layer of an environment supplies each key. A later
//! layer adds or replaces; nothing is removed. The caller interns its keys
//! (variable names, destinations, upstream prefixes) and numbers the layers
//! by their position in the order.
//!
//! Proved (proofs/Kernel/Layer.lean): the result has every claimed key
//! exactly once and no other (`MACH-1`), each with its latest layer
//! (`MACH-2`), whatever the order of the claims (`MACH-3`).
use alloc::vec::Vec;

/// A key of a fold, interned by the caller.
pub type KeyId = u32;

/// A layer's claim on a key.
pub struct Claim {
    pub key: KeyId,
    pub layer: u32,
}

/// One claim per key, ascending by key: the claim of the greatest layer.
pub fn winners(claims: &[Claim]) -> Vec<Claim> {
    let mut won: Vec<Claim> = Vec::new();
    let mut i = 0;
    while i < claims.len() {
        won = place(&won, claims[i]);
        i += 1;
    }
    won
}

/// `won` and `claim`: `won` is ascending by key and stays so. A key it
/// already has keeps the later of its two layers.
pub fn place(won: &[Claim], claim: Claim) -> Vec<Claim> {
    let mut out: Vec<Claim> = Vec::new();
    let mut placed = false;
    let mut i = 0;
    while i < won.len() {
        let held = won[i];
        if placed || held.key < claim.key {
            out.push(held);
        } else if held.key == claim.key {
            out.push(later(held, claim));
            placed = true;
        } else {
            out.push(claim);
            out.push(held);
            placed = true;
        }
        i += 1;
    }
    if !placed {
        out.push(claim);
    }
    out
}

/// Of two claims on one key, the one of the later layer.
pub fn later(a: Claim, b: Claim) -> Claim {
    if a.layer < b.layer { b } else { a }
}
