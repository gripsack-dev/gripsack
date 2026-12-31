//! Spec: docs/spec/deploy.md
//!
//! Whether the lock of the home workspace answers its file: `lock --check`'s
//! question.

use crate::render;
use gripsack_engine::lock::driver::{self, Loaded, Request};
use gripsack_kernel::lock::Action;
use gripsack_manifest::diag::Report;
use gripsack_manifest::lock::{LockedTool, Trust};
use gripsack_manifest::model::Source;
use gripsack_manifest::names::ToolName;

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

/// A pin of the home workspace's lock, for whoever reviews the lock.
pub(super) struct Pin {
    name: ToolName,
    version: String,
    trust: Option<Trust>,
    source: Source,
}

pub(super) fn pins(loaded: Option<&Result<Loaded, Report>>) -> Vec<Pin> {
    let Some(Ok(loaded)) = loaded else {
        return Vec::new();
    };
    let pin = |tool: &LockedTool| Pin {
        name: tool.name.clone(),
        version: tool.version.clone(),
        trust: tool.trust,
        source: tool.source.clone(),
    };
    loaded.lock.tools.iter().map(pin).collect()
}

/// Who vouches for the pins: how many have each grade, and the names of those
/// nobody but the first download vouches for. `None` when no pin has a grade.
#[tauten::pure]
pub(super) fn trust_line(pins: &[Pin]) -> Option<String> {
    let of = |grade: Trust| pins.iter().filter(move |pin| pin.trust == Some(grade));
    let counts: Vec<String> = Trust::ALL
        .into_iter()
        .map(|grade| (grade, of(grade).count()))
        .filter(|(_, count)| *count != 0)
        .map(|(grade, count)| format!("{count} {}", grade.as_str()))
        .collect();
    if counts.is_empty() {
        return None;
    }
    let first: Vec<String> = of(Trust::MirrorTofu)
        .map(|pin| format!("`{}`", pin.name))
        .collect();
    let named = match first.as_slice() {
        [] => String::new(),
        names => format!(" ({})", names.join(", ")),
    };
    Some(format!("Trust: {}{named}", counts.join(", ")))
}

/// The tools that are live directories of the workspace.
#[tauten::pure]
pub(super) fn live_line(pins: &[Pin]) -> Option<String> {
    let live: Vec<String> = pins
        .iter()
        .filter_map(|pin| Some(format!("`{}` ({})", pin.name, pin.source.live()?)))
        .collect();
    (!live.is_empty()).then(|| {
        format!(
            "Live: {}: edits take effect at once, and `rollback` does not undo them",
            live.join(", ")
        )
    })
}

#[tauten::pure]
pub(super) fn pin_json(pin: &Pin) -> String {
    let nullable = |text: Option<&str>| text.map_or_else(|| "null".to_owned(), render::quoted);
    format!(
        "{{\"name\":{},\"version\":{},\"trust_grade\":{},\"purity\":{}}}",
        render::quoted(pin.name.as_str()),
        nullable((!pin.version.is_empty()).then_some(pin.version.as_str())),
        nullable(pin.trust.map(Trust::as_str)),
        render::quoted(pin.source.purity().word()),
    )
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
