//! Spec: docs/spec/deploy.md
//!
//! The work list: every destination with what each manifest asks of it.

use super::{Turn, held};
use crate::deploy::{Manifest, worklist};
use alloc::vec::Vec;

/// O(|F| + |T|) two-pointer merge producing the exact turns of `from` -> `to`
/// when both manifests are strictly ascending by `DestId` (`#863`).
fn turns_sorted(from: &[crate::deploy::Slot], to: &[crate::deploy::Slot]) -> Vec<Turn> {
    let mut out: Vec<Turn> = Vec::new();
    let mut i = 0;
    let mut j = 0;
    while i < from.len() {
        let dest = from[i].dest;
        j = crate::deploy::advance_slot_index(to, j, dest.value());
        let absent = if j < to.len() {
            !to[j].dest.same(dest)
        } else {
            true
        };
        if absent {
            out.push(Turn {
                dest,
                from: Some(from[i].entry),
                to: None,
            });
        }
        i += 1;
    }
    let mut fi = 0;
    let mut tj = 0;
    while tj < to.len() {
        let dest = to[tj].dest;
        fi = crate::deploy::advance_slot_index(from, fi, dest.value());
        let from_entry = if fi < from.len() && from[fi].dest.same(dest) {
            Some(from[fi].entry)
        } else {
            None
        };
        out.push(Turn {
            dest,
            from: from_entry,
            to: Some(to[tj].entry),
        });
        tj += 1;
    }
    out
}

fn turns_linear(from: &Manifest, to: &Manifest) -> Vec<Turn> {
    let list = worklist(from, to);
    let mut out: Vec<Turn> = Vec::new();
    let mut i = 0;
    while i < list.len() {
        let dest = list[i];
        out.push(Turn {
            dest,
            from: held(from.entry(dest)),
            to: held(to.entry(dest)),
        });
        i += 1;
    }
    out
}

/// The work list with what each manifest asks of every destination.
pub fn turns(from: &Manifest, to: &Manifest) -> Vec<Turn> {
    let from_slots = from.slots();
    let to_slots = to.slots();
    if crate::deploy::ascending(from_slots) && crate::deploy::ascending(to_slots) {
        turns_sorted(from_slots, to_slots)
    } else {
        turns_linear(from, to)
    }
}
