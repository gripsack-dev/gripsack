//! Spec: docs/spec/store.md
//!
//! Admission to exchange a replacement for a known corrupt deployed tree.

use crate::ids::Digest;

pub enum Decision {
    Unavailable,
    WrongTree,
    Exchange,
}

/// claim: STORE-15
/// The candidate digest comes from sealing the new tree, never from its name.
pub fn decide(expected: &Digest, candidate: Option<&Digest>) -> Decision {
    match candidate {
        None => Decision::Unavailable,
        Some(tree) => {
            if expected.same(tree) {
                Decision::Exchange
            } else {
                Decision::WrongTree
            }
        }
    }
}
