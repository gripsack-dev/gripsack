//! Spec: docs/spec/store.md
//!
//! Pure repair classification for a corrupt store object (`STORE-15`,
//! `STORE-22`, `#790`): protects displaced user originals (`KeepTheirs`),
//! live process roots (`DeferHeldRoot`), and deployed trees (atomic
//! `ExchangeVerified` only when a sealed candidate matches `expected`, else
//! `CannotExchange`), retiring only unreferenced, unleased, non-displaced
//! corrupt objects (`Retire`).

use crate::ids::Digest;

/// Legacy exchange decision kept for direct callers of `decide`.
pub enum Decision {
    Unavailable,
    WrongTree,
    Exchange,
}

/// Why a corrupt deployed object could not be atomically exchanged.
pub enum ExchangeRefusal {
    Unavailable,
    WrongTree,
}

/// Pure disposition for one corrupt store object during `doctor --repair`.
pub enum RepairDisposition {
    /// Displaced original (`private/` / `roots/displaced/`): never retired.
    KeepTheirs,
    /// Named by a live process root (`roots/processes/ID` flock held): defer (`#790`).
    DeferHeldRoot,
    /// Verified sealed candidate matches `expected`: atomic exchange (`STORE-15`).
    ExchangeVerified,
    /// Deployed object whose replacement is unavailable or has the wrong digest.
    CannotExchange(ExchangeRefusal),
    /// Unleased, non-displaced, non-deployed corrupt object: retire via `fs_plan`.
    Retire,
}

/// Observed protection and candidate facts for one corrupt object.
pub struct RepairFacts {
    pub is_private: bool,
    pub is_theirs: bool,
    pub is_leased: bool,
    pub is_deployed: bool,
    pub expected: Digest,
    pub candidate: Option<Digest>,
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

/// claim: STORE-15
/// claim: STORE-22
/// Classify one corrupt object during `doctor --repair`. Never returns
/// `Retire` when the object is protected (`is_theirs` in `private/`, `is_leased`
/// by a live process root, or `is_deployed` by an active generation).
pub fn classify(facts: &RepairFacts) -> RepairDisposition {
    if facts.is_private && facts.is_theirs {
        return RepairDisposition::KeepTheirs;
    }
    if facts.is_leased {
        return RepairDisposition::DeferHeldRoot;
    }
    if facts.is_deployed {
        let cand = match &facts.candidate {
            Some(d) => Some(d),
            None => None,
        };
        return match decide(&facts.expected, cand) {
            Decision::Exchange => RepairDisposition::ExchangeVerified,
            Decision::Unavailable => {
                RepairDisposition::CannotExchange(ExchangeRefusal::Unavailable)
            }
            Decision::WrongTree => RepairDisposition::CannotExchange(ExchangeRefusal::WrongTree),
        };
    }
    RepairDisposition::Retire
}
