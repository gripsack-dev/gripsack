//! Spec: docs/spec/machines.md
//!
//! The destinations a layer takes from the layers before it (#941). A removal
//! covers the destination and all below it, in a home tree or a `[files]`
//! table; the kernel's `overlay::unmask` decides.

use super::files::ruled;
use super::listing::WorkspaceListing;
use super::stack::{Interner, Layers};
use super::tree::home_files;
use crate::diag::{Diagnostic, Span};
use crate::layers;
use crate::lower::nothing_removed;
use crate::model::Manifest;
use crate::names::Destination;
use gripsack_kernel::overlay::{EntryKind, Mask, OverlayClaim, is_masked, unmask};
use std::collections::BTreeMap;

/// What the layers of an environment remove.
pub(super) fn masks(m: &Manifest, layers: &Layers, interner: &mut Interner) -> Vec<Mask> {
    let mut masks = Vec::new();
    for (layer, name) in layers.numbered() {
        for removed in layers::removed_files(m, name) {
            masks.push(Mask {
                case_key: interner.path(&removed.destination.folded()),
                layer,
            });
        }
    }
    masks
}

fn claim(interner: &mut Interner, at: &Destination, layer: u32, payload: u32) -> OverlayClaim {
    let folded = interner.path(&at.folded());
    OverlayClaim {
        path: folded.clone(),
        case_key: folded,
        layer,
        kind: EntryKind::TreeLeaf,
        payload,
    }
}

/// The entries that no later layer removes, in their order.
pub(super) fn standing<T>(
    interner: &mut Interner,
    entries: Vec<(Destination, T)>,
    masks: &[Mask],
    layer: impl Fn(&T) -> u32,
) -> Vec<(Destination, T)> {
    let claims: Vec<OverlayClaim> = (0u32..)
        .zip(&entries)
        .map(|(index, (at, entry))| claim(interner, at, layer(entry), index))
        .collect();
    let mut left = unmask(&claims, masks).into_iter().peekable();
    (0u32..)
        .zip(entries)
        .filter(|(index, _)| left.next_if(|claim| claim.payload == *index).is_some())
        .map(|(_, entry)| entry)
        .collect()
}

/// `E0135`: every `[environments.NAME.files]` removal that takes nothing away
/// in any environment of the file.
pub fn unused_removals(m: &Manifest, listing: &WorkspaceListing) -> Vec<Diagnostic> {
    // Each removal, by place, until an environment uses it.
    let mut unused: BTreeMap<Span, (String, &Destination)> = BTreeMap::new();
    for (name, e) in m.environments().iter() {
        for (destination, span) in e.removed.files.iter() {
            unused.insert(
                *span,
                (format!("`[environments.{name}.files]`"), destination),
            );
        }
    }
    if unused.is_empty() {
        return Vec::new();
    }
    let mut given: Vec<Destination> = Vec::new();
    for env in m.environments().keys() {
        let layers = Layers {
            order: layers::order(m, Some(env)),
        };
        let mut interner = Interner::default();
        // Another part of the plan reports these.
        let mut elsewhere = Vec::new();
        let mut claims: Vec<OverlayClaim> = Vec::new();
        for (at, file) in home_files(m, &layers, listing, &mut elsewhere) {
            claims.push(claim(&mut interner, &at, file.layer, 0));
            given.push(at);
        }
        for (layer, _) in layers.numbered() {
            for (at, entry) in ruled(m, &layers, layer, listing, &mut elsewhere) {
                claims.push(claim(&mut interner, &at, entry.layer, 0));
                given.push(at);
            }
        }
        for (layer, name) in layers.numbered() {
            for removed in layers::removed_files(m, name) {
                let mask = [Mask {
                    case_key: interner.path(&removed.destination.folded()),
                    layer,
                }];
                if claims.iter().any(|claim| is_masked(claim, &mask)) {
                    unused.remove(&removed.span);
                }
            }
        }
    }
    given.sort();
    given.dedup();
    unused
        .into_iter()
        .map(|(span, (place, destination))| {
            let given = given.iter().map(Destination::as_str);
            nothing_removed(&place, destination.as_str(), span, given)
        })
        .collect()
}
