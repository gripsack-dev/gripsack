//! Spec: docs/spec/env.md
//!
//! Pure transition decision for an opt-in stable project tool view (`#687`):
//! `.gripsack/tools/NAME` (default) and `.gripsack/environments/ENV/tools/NAME`
//! (named environments), routed through a per-(workspace, environment) state
//! pointer to the immutable prepared view `envs/DIGEST/tools`.

/// Ownership status observed for the project binding (`.gripsack/.../tools`)
/// and its parent directories without following symlinks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ownership {
    /// No binding exists yet (and all existing parent segments are owned/absent).
    Absent,
    /// The binding is already our managed symlink to the per-(workspace, env)
    /// state pointer.
    Owned,
    /// A foreign file, foreign symlink, symlink ancestor, or unowned directory
    /// occupies the path: never replace or traverse.
    Conflict,
}

/// Durability phase of the current view switch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Initial observation: nothing written yet for this switch.
    Start,
    /// The project root durably pins the union of the old and new closures.
    UnionRooted,
    /// The state pointer durably points to the new view (and the project
    /// binding is durably published if it was absent).
    PointerSynced,
}

/// Observation passed to [`decide`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Observation {
    /// Observed ownership of the project binding.
    pub ownership: Ownership,
    /// Whether the state pointer already names the target view identity and
    /// the project root is already narrowed to it (`old == new`).
    pub same_identity: bool,
    /// Whether an earlier published view or extra pinned closure exists that
    /// must be kept during the switch and narrowed once the pointer is synced.
    pub has_old: bool,
    /// Current durability phase of this transition.
    pub phase: Phase,
}

/// Next step authorized by the kernel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// The view is already published with the target identity; write nothing.
    NoOp,
    /// Refuse: the project path is unowned or occupied; touch nothing.
    RefuseConflict,
    /// Write and sync the project root naming the union of old and new closures.
    RootUnion,
    /// Atomically publish the state pointer to the new view (and project
    /// binding if absent) and sync parents.
    PublishPointer,
    /// Narrow the project root to the new closure only, releasing old-only pins.
    NarrowRoot,
    /// Transition complete.
    Done,
}

/// Decide the next step of a project tool-view transition (`VIEW-1`–`VIEW-4`).
#[must_use]
pub fn decide(obs: Observation) -> Action {
    match obs.ownership {
        Ownership::Conflict => Action::RefuseConflict,
        Ownership::Owned => match obs.phase {
            Phase::Start => {
                if obs.same_identity {
                    Action::NoOp
                } else {
                    Action::RootUnion
                }
            }
            Phase::UnionRooted => Action::PublishPointer,
            Phase::PointerSynced => {
                if obs.has_old {
                    Action::NarrowRoot
                } else {
                    Action::Done
                }
            }
        },
        Ownership::Absent => match obs.phase {
            Phase::Start => Action::RootUnion,
            Phase::UnionRooted => Action::PublishPointer,
            Phase::PointerSynced => {
                if obs.has_old {
                    Action::NarrowRoot
                } else {
                    Action::Done
                }
            }
        },
    }
}
