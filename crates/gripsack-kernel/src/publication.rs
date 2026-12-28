//! Spec: docs/spec/deploy.md
//!
//! Generation numbering and floor maintenance (plan/0056 K6).
//!
//! Generations are immutable history: a number names one published state
//! forever, so a new generation must take a number no generation ever had,
//! even after gc retired the newest ones or a rollback selected an older one.
//! The durable high-water floor (`generations/high-water`) records the
//! highest number ever allocated; the host reads it with `current` and the
//! newest generation on disk and asks [`allocate`]. Before a generation is
//! renamed into place (and before gc retires the newest), the floor is moved
//! up, never down ([`floor_action`]).
//!
//! Proved (proofs/Kernel/Publication.lean): an allocated number exceeds the
//! current generation, the newest on disk and the floor; the floor action
//! never lowers the floor.
use crate::GenerationId;

/// What the allocator observed.
pub struct Allocation {
    /// The generation `current` selects.
    pub current: Option<GenerationId>,
    /// The newest generation directory on disk.
    pub newest: Option<GenerationId>,
    /// The durable high-water floor.
    pub floor: Option<GenerationId>,
}

/// The larger of two optional generations.
pub fn later(a: Option<GenerationId>, b: Option<GenerationId>) -> Option<GenerationId> {
    match (a, b) {
        (None, None) => None,
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (Some(a), Some(b)) => {
            if a.value() < b.value() {
                Some(b)
            } else {
                Some(a)
            }
        }
    }
}

/// The next generation number: one above everything observed (`1` on a
/// fresh home), or `None` once the numbers are exhausted.
pub fn allocate(observed: &Allocation) -> Option<GenerationId> {
    match later(later(observed.current, observed.newest), observed.floor) {
        None => Some(GenerationId::new(1)),
        Some(top) => top.checked_next(),
    }
}

/// What to do with the floor before publishing (or retiring) names.
pub enum FloorAction {
    /// No generation was ever allocated: nothing to keep.
    Nothing,
    /// The observed floor already covers everything retained: make it
    /// durable as it is.
    Seal,
    /// Write this floor durably.
    Raise(GenerationId),
}

/// Keep every admitted allocation: the floor becomes the larger of what it
/// says and the highest retained (or about to be published) generation. It
/// never moves down.
pub fn floor_action(observed: Option<GenerationId>, retained: Option<GenerationId>) -> FloorAction {
    match later(observed, retained) {
        None => FloorAction::Nothing,
        Some(floor) => match observed {
            Some(observed) => {
                if observed.same(floor) {
                    FloorAction::Seal
                } else {
                    FloorAction::Raise(floor)
                }
            }
            None => FloorAction::Raise(floor),
        },
    }
}
