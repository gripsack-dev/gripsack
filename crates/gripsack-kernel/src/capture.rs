//! Spec: docs/spec/deploy.md
//!
//! One-shot capture at an explicitly consented live destination. The interpreter
//! supplies observations for this operation only. In particular `IntentSynced`
//! is the return from syncing the plan, never the observation of a plan on disk.

pub enum Phase {
    /// No attempt receipt exists for this operation.
    Candidate,
    /// This invocation just made the archive, displaced record and intent durable.
    IntentSynced,
    /// This invocation just moved the live occupant aside and synced the parent.
    MovedAndSynced,
    Collision,
    /// Restarted with a planned intent and an occupied live path.
    RecoveredIntent,
    /// Restarted with a planned intent and a vacant live path.
    RecoveredVacant,
    /// The retained receipt is durable. Only continue into absence or over a
    /// destination already met, using this observation (not a later lookup).
    Retained {
        settled_or_absent: bool,
    },
}

pub enum Command {
    /// Record the archive first, then the exact planned live and aside paths.
    ArchiveAndPlan,
    /// The only public write: live destination to planned aside, no replacement.
    RenameNoReplace,
    RecordRetained,
    StopAndReport,
    /// Hand the sampled live state back to ordinary convergence.
    Done,
}

/// claim: DEP-27
/// `consented` belongs to this destination and pending operation, not a CLI
/// flag at restart, a pathname match, or the observation that an aside exists.
#[must_use]
pub fn step(consented: bool, phase: Phase) -> Command {
    match phase {
        Phase::Candidate if consented => Command::ArchiveAndPlan,
        Phase::Candidate => Command::Done,
        Phase::IntentSynced if consented => Command::RenameNoReplace,
        Phase::MovedAndSynced if consented => Command::RecordRetained,
        Phase::RecoveredVacant
        | Phase::Retained {
            settled_or_absent: true,
        } => Command::Done,
        Phase::IntentSynced
        | Phase::MovedAndSynced
        | Phase::Collision
        | Phase::RecoveredIntent
        | Phase::Retained {
            settled_or_absent: false,
        } => Command::StopAndReport,
    }
}
