//! Spec: docs/spec/deploy.md
//!
//! The end of the list: the commands after the last destination.

use super::{Command, Converge, End, Event, Phase, halt, set};

/// The last command was carried out and returns nothing.
fn done(event: &Event) -> bool {
    match event {
        Event::Done => true,
        Event::Observed { .. }
        | Event::Created
        | Event::Exists
        | Event::Exchanged(_)
        | Event::Withdrawn(_)
        | Event::Missing
        | Event::Spliced { .. }
        | Event::Reverted { .. }
        | Event::Stored
        | Event::Synced
        | Event::Failed => false,
    }
}

/// The directories and the state directory are synced.
fn synced(event: &Event) -> bool {
    match event {
        Event::Synced => true,
        Event::Observed { .. }
        | Event::Created
        | Event::Exists
        | Event::Exchanged(_)
        | Event::Withdrawn(_)
        | Event::Missing
        | Event::Spliced { .. }
        | Event::Reverted { .. }
        | Event::Stored
        | Event::Done
        | Event::Failed => false,
    }
}

/// claim: DEP-7
/// The end of the list: `Sync`, then `ForgetHooks` when the converge started
/// from no generation, `Announce`, `ClearPending`, `Halt`, each in answer to
/// the one before.
pub(super) fn finish(state: Converge, event: Event) -> (Converge, Command) {
    let done = done(&event);
    let synced = synced(&event);
    match &state.phase {
        Phase::Syncing => {
            if !synced {
                halt(state, End::Refused)
            } else if state.forget {
                (set(state, Phase::Forgetting), Command::ForgetHooks)
            } else {
                (set(state, Phase::Announcing), Command::Announce)
            }
        }
        Phase::Forgetting => {
            if done {
                (set(state, Phase::Announcing), Command::Announce)
            } else {
                halt(state, End::Refused)
            }
        }
        Phase::Announcing => {
            if done {
                (set(state, Phase::Clearing), Command::ClearPending)
            } else {
                halt(state, End::Refused)
            }
        }
        Phase::Clearing => {
            if done {
                halt(state, End::Settled)
            } else {
                halt(state, End::Refused)
            }
        }
        Phase::Observing
        | Phase::Recording
        | Phase::Creating
        | Phase::Taking
        | Phase::Splicing
        | Phase::Reverting(_)
        | Phase::Discarding(_)
        | Phase::Keeping(_)
        | Phase::Reporting(_)
        | Phase::Halted(_) => halt(state, End::Refused),
    }
}
