//! Spec: docs/spec/deploy.md
//!
//! The plan as text: each destination that needs something, why a generation is
//! proposed and the hooks that are due.

use crate::output::Output;
use gripsack_engine::deploy::generation::{AtomKind, Mode};
use gripsack_engine::deploy::hooks::{AtomChange, DueHook, HookDueReason};
use gripsack_engine::deploy::stage::{self, Decided, Reason};
use gripsack_kernel::deploy::Action;
use gripsack_manifest::home::{self, HomePlan};
use gripsack_manifest::model::PatchKeys;
use gripsack_manifest::resolve;

/// What one destination needs, as `plan` says it.
fn line(decided: &Decided) -> Option<String> {
    let verb = match &decided.action {
        Action::Nothing if !decided.unprobed => return None,
        Action::Nothing => "leave",
        Action::Install if decided.mode == Mode::Absent => "remove",
        Action::Displace if decided.mode == Mode::Absent => "remove (keeping yours)",
        Action::Install => "install",
        Action::Displace => "replace (keeping yours)",
        Action::Remove => "remove",
        Action::Restore(_) => "put back",
        Action::Unrestored(_) => "keep what cannot go back",
        Action::Drift if !decided.managed => "refuse: foreign object stands there",
        Action::Drift if decided.link_replaced_by_file => "refuse: link replaced by a file",
        Action::Drift => "refuse: changed outside gripsack",
    };
    let mode = match decided.mode {
        Mode::Link | Mode::Whole => "link",
        Mode::Copy => "copy",
        Mode::Block => "block",
        Mode::Patch => "patch",
        Mode::Seed => "seed",
        Mode::Absent => "absent",
    };
    let difference = decided.modes.map_or_else(String::new, |(reads, wants)| {
        format!("; reads {reads:04o}; the entry wants {wants:04o}")
    });
    let unprobed = if decided.unprobed {
        "; apply checks whether the mode is kept"
    } else {
        ""
    };
    let verb = if decided.unprobed && decided.modes.is_some() {
        "check mode of"
    } else {
        verb
    };
    let origin = match &decided.tool_copy {
        Some(tc) => format!("{mode}, {}", tc.tool),
        None => mode.to_owned(),
    };
    Some(format!(
        "  {verb} {} ({origin}){difference}{unprobed}\n",
        decided.destination
    ))
}

fn change_text(change: &AtomChange) -> String {
    match change.kind {
        AtomKind::Script => String::from("script"),
        AtomKind::Interpreter => String::from("interpreter"),
        AtomKind::CommandDir => String::from("command dir"),
        AtomKind::HookEnv => format!("env {}", change.key),
        AtomKind::Destination => format!("destination {}", change.key),
        AtomKind::Variable => format!("variable {}", change.key),
        AtomKind::Tool => format!("tool {}", change.key.replace('\0', " ")),
        AtomKind::Hook => format!("hook {}", change.key),
        AtomKind::WorkspaceFile => format!("workspace {}", change.key),
    }
}

fn hook_reason_text(hook: &DueHook) -> String {
    match &hook.reason {
        HookDueReason::Repair => String::from("repair"),
        HookDueReason::Unrecorded => String::from("unrecorded"),
        HookDueReason::Changed(changes) => changes
            .iter()
            .map(change_text)
            .collect::<Vec<_>>()
            .join(", "),
    }
}

/// Maximum `content` reason lines printed without `--verbose` (RFC Part 1).
const CONTENT_REASON_CAP: usize = 20;

fn write_reasons(reasons: &[Reason], plan: Option<&HomePlan>, out: &mut Output<'_>) {
    let sources: std::collections::BTreeMap<&str, &str> = plan
        .map(|plan| {
            plan.destinations
                .iter()
                .filter_map(|at| match &at.content {
                    home::Content::File { path, .. } | home::Content::WholeTree { path, .. } => {
                        Some((at.destination.as_str(), path.as_str()))
                    }
                    home::Content::Patch {
                        keys: PatchKeys::File(path),
                        ..
                    } => Some((at.destination.as_str(), path.as_str())),
                    home::Content::Absent
                    | home::Content::Patch { .. }
                    | home::Content::Tool { .. }
                    | home::Content::External { .. }
                    | home::Content::Launcher { .. } => None,
                })
                .collect()
        })
        .unwrap_or_default();
    let verbose = out.is_verbose();
    let mut content_shown = 0usize;
    let mut content_omitted = 0usize;
    for reason in reasons {
        match reason {
            Reason::Content { destination, mode } => {
                if !verbose && content_shown >= CONTENT_REASON_CAP {
                    content_omitted = content_omitted.saturating_add(1);
                    continue;
                }
                content_shown = content_shown.saturating_add(1);
                let detail = match sources.get(destination.as_str()) {
                    Some(src) => format!("{}, from {src}", mode.word()),
                    None => mode.word().to_owned(),
                };
                out.say(&format!("  content {destination} ({detail})\n"));
            }
            Reason::Command { command, tool } => {
                out.say(&format!("  command {command} (tool {tool} changed)\n"));
            }
            Reason::Tool(name) => {
                out.say(&format!("  tool    {name}\n"));
            }
            Reason::Hook(name) => {
                out.say(&format!("  hook    {name}\n"));
            }
            Reason::Env(name) => {
                out.say(&format!("  env     {name}\n"));
            }
            Reason::Environment { from, to } => {
                out.say(&format!("  environment {from} → {to}\n"));
            }
            Reason::Mirrors => {
                out.say("  mirrors\n");
            }
            Reason::Bin => {
                out.say("  bin\n");
            }
            Reason::Record => {
                out.say("  record\n");
            }
        }
    }
    if content_omitted > 0 {
        out.say(&format!(
            "  and {content_omitted} more content changes (use --verbose for all)\n"
        ));
    }
}

/// What `plan` says: each destination that needs something, the reasons why a
/// new generation is proposed, the hooks that are due, or that nothing would
/// change.
pub(super) fn planned_text(
    preview: &stage::Preview,
    plan: Option<&HomePlan>,
    out: &mut Output<'_>,
) {
    if preview.nothing() {
        out.say("Nothing to do\n");
        return;
    }
    let would = out.palette().bold("Would");
    let env = preview.env.as_deref().unwrap_or(resolve::DEFAULT);
    if !preview.same {
        out.say(&format!("{would} create a generation for `{env}`\n"));
        write_reasons(&preview.reasons, plan, out);
    }
    if preview.pending {
        out.say(&format!("{would} finish the apply that was interrupted\n"));
    }
    if preview.missing_objects {
        out.say("  restore missing objects of the current generation\n");
    }
    for decided in &preview.decided {
        if let Some(text) = line(decided) {
            out.say(&text);
        }
    }
    for tool in plan.map_or(&[][..], |plan| plan.tools.as_slice()) {
        if let Some(path) = tool.locked.source.live() {
            out.say(&format!(
                "  live    {} ({path}; `rollback` does not undo edits)\n",
                tool.name
            ));
        }
    }
    for hook in &preview.due {
        out.say(&format!(
            "  run hook {} ({})\n",
            hook.name,
            hook_reason_text(hook)
        ));
    }
}

/// What `plan --rollback [N]` says (RFC Part 2, `#794`).
pub(super) fn rollback_planned_text(rb: &stage::RollbackPreview, out: &mut Output<'_>) {
    let preview = &rb.preview;
    let would = out.palette().bold("Would");
    if preview.pending {
        out.say(&format!("{would} finish the apply that was interrupted\n"));
        return;
    }
    let env = preview.env.as_deref().unwrap_or(resolve::DEFAULT);
    match rb.from {
        Some(from) => out.say(&format!(
            "{would} roll back `{env}` from generation {from} to generation {}\n",
            rb.target
        )),
        None => out.say(&format!(
            "{would} roll back `{env}` to generation {}\n",
            rb.target
        )),
    }
    write_reasons(&preview.reasons, None, out);
    for decided in &preview.decided {
        match &decided.action {
            Action::Nothing if !decided.unprobed => {}
            Action::Drift => {
                out.say(&format!(
                    "  drift   {} ({}; edited outside gripsack, would be left as it is)\n",
                    decided.destination,
                    decided.mode.word()
                ));
            }
            _ => {
                if let Some(text) = line(decided) {
                    out.say(&text);
                }
            }
        }
    }
    for hook in &preview.due {
        out.say(&format!(
            "  hook    {} (would run; a hook's earlier effects are not undone)\n",
            hook.name
        ));
    }
}
