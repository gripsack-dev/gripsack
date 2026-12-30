//! Spec: docs/spec/deploy.md
//!
//! Whether the lock of the home workspace answers its file: `lock --check`'s
//! question.

use gripsack_engine::lock::driver::{self, Loaded, Request};
use gripsack_kernel::lock::Action;
use gripsack_manifest::diag::Report;

pub(super) fn lock_action_word(action: &Action) -> &'static str {
    match action {
        Action::Keep => "keep",
        Action::Resolve => "lock",
        Action::Move => "update",
        Action::Drop => "drop",
    }
}

pub(super) enum LockSummary {
    None,
    Unreadable,
    Settled,
    Pending(Vec<(String, Action)>),
}

pub(super) fn lock_summary(loaded: Option<&Result<Loaded, Report>>) -> LockSummary {
    let Some(loaded) = loaded else {
        return LockSummary::None;
    };
    let Ok(loaded) = loaded else {
        return LockSummary::Unreadable;
    };
    match driver::pending_in(loaded, &Request::Complete) {
        Err(_) => LockSummary::Unreadable,
        Ok(pending) if pending.is_empty() => LockSummary::Settled,
        Ok(pending) => LockSummary::Pending(pending),
    }
}

/// What the lock of the home workspace says, from an already-loaded pair (#864).
#[tauten::pure]
pub(super) fn lock_line(summary: &LockSummary) -> String {
    match summary {
        LockSummary::None => String::from("Workspace: none; `grip init --home DIR` makes one"),
        LockSummary::Unreadable => {
            String::from("Lock: the workspace cannot be read; `grip check` says why")
        }
        LockSummary::Settled => String::from("Lock: it answers gripsack.toml"),
        LockSummary::Pending(pending) => {
            let names: Vec<String> = pending
                .iter()
                .map(|(name, action)| match action {
                    Action::Drop => format!("`{name}` (dropped)"),
                    Action::Keep | Action::Resolve | Action::Move => format!("`{name}`"),
                })
                .collect();
            format!("Lock: `grip lock` would change {}", names.join(", "))
        }
    }
}
