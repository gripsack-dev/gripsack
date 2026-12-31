//! Spec: docs/spec/deploy.md
//!
//! The plan under `--json`, format 1 (docs/spec/cli.md, "`plan --json`").

use crate::render;
use gripsack_engine::deploy::generation::AtomKind;
use gripsack_engine::deploy::hooks::{DueHook, HookDueReason};
use gripsack_engine::deploy::stage::{self, Reason};
use gripsack_kernel::deploy::Action;
use gripsack_kernel::inputs::DiffOp;
use gripsack_manifest::home::{self, HomePlan};
use gripsack_manifest::model::{PatchKeys, Purity};
use gripsack_manifest::resolve;

/// The word `plan --json` gives an action (docs/spec/cli.md).
fn action_word(action: &Action) -> &'static str {
    match action {
        Action::Nothing => "nothing",
        Action::Install => "install",
        Action::Displace => "displace",
        Action::Remove => "remove",
        Action::Restore(_) => "restore",
        Action::Unrestored(_) => "unrestored",
        Action::Drift => "drift",
    }
}

/// What the workspace deploys at a destination, as `plan --json` names it.
struct Deployed {
    kind: &'static str,
    source: Option<String>,
    tool: Option<String>,
    /// An external link's target (#613); the key is left out otherwise.
    target: Option<String>,
}

/// What the workspace deploys at a destination: its kind, its source, the
/// tool it is in and an external link's target.
fn deployed(at: &home::DestinationPlan) -> Deployed {
    match &at.content {
        home::Content::Absent => Deployed {
            kind: "absent",
            source: None,
            tool: None,
            target: None,
        },
        home::Content::Patch { keys, .. } => Deployed {
            kind: "keys",
            source: match keys {
                PatchKeys::File(path) => Some(path.as_str().to_owned()),
                PatchKeys::Inline(_) => None,
            },
            tool: None,
            target: None,
        },
        home::Content::File { path, leaf } => {
            let kind = match leaf {
                home::Leaf::File { executable: false } => "file",
                home::Leaf::File { executable: true } => "executable",
                home::Leaf::Link => "symlink",
            };
            Deployed {
                kind,
                source: Some(path.as_str().to_owned()),
                tool: None,
                target: None,
            }
        }
        home::Content::WholeTree { path, .. } => Deployed {
            kind: "tree",
            source: Some(path.as_str().to_owned()),
            tool: None,
            target: None,
        },
        home::Content::Tool { tool, path, .. } => {
            let inside = match path {
                home::ToolPath::Root => String::new(),
                home::ToolPath::Path(path) => path.as_str().to_owned(),
                home::ToolPath::Glob(glob) => glob.to_string(),
            };
            Deployed {
                kind: "tool",
                source: Some(inside),
                tool: Some(tool.to_string()),
                target: None,
            }
        }
        home::Content::External { target } => Deployed {
            kind: "external-link",
            source: None,
            tool: None,
            target: Some(target.as_str().to_owned()),
        },
        home::Content::Launcher { owner, .. } => Deployed {
            kind: "launcher",
            source: Some(String::new()),
            tool: Some(owner.to_string()),
            target: None,
        },
    }
}

/// A JSON string, or `null`.
fn nullable(text: Option<&str>) -> String {
    text.map_or_else(|| "null".to_owned(), render::quoted)
}

fn diff_op_word(op: DiffOp) -> &'static str {
    match op {
        DiffOp::Added => "added",
        DiffOp::Removed => "removed",
        DiffOp::Modified => "modified",
    }
}

fn hook_reason_json(hook: &DueHook) -> String {
    let (reason, inputs) = match &hook.reason {
        HookDueReason::Repair => ("repair", Vec::new()),
        HookDueReason::Unrecorded => ("unrecorded", Vec::new()),
        HookDueReason::Changed(changes) => (
            "changed",
            changes
                .iter()
                .map(|change| {
                    let key = if change.kind == AtomKind::Tool {
                        change.key.replace('\0', ":")
                    } else {
                        change.key.clone()
                    };
                    format!(
                        "{{\"kind\":{},\"key\":{},\"op\":\"{}\"}}",
                        render::quoted(change.kind.word()),
                        render::quoted(&key),
                        diff_op_word(change.op),
                    )
                })
                .collect(),
        ),
    };
    format!(
        "{{\"name\":{},\"reason\":\"{reason}\",\"inputs\":[{}]}}",
        render::quoted(&hook.name),
        inputs.join(","),
    )
}

fn reason_json(reason: &Reason) -> String {
    match reason {
        Reason::Content { destination, .. } => format!(
            "{{\"kind\":\"content\",\"name\":{}}}",
            render::quoted(destination),
        ),
        Reason::Command { command, tool } => format!(
            "{{\"kind\":\"command\",\"name\":{},\"tool\":{}}}",
            render::quoted(command),
            render::quoted(tool),
        ),
        Reason::Tool(name) => format!("{{\"kind\":\"tool\",\"name\":{}}}", render::quoted(name)),
        Reason::Hook(name) => format!("{{\"kind\":\"hook\",\"name\":{}}}", render::quoted(name)),
        Reason::Env(name) => format!("{{\"kind\":\"env\",\"name\":{}}}", render::quoted(name)),
        Reason::Environment { from, to } => format!(
            "{{\"kind\":\"environment\",\"from\":{},\"to\":{}}}",
            render::quoted(from),
            render::quoted(to),
        ),
        Reason::Mirrors => String::from("{\"kind\":\"mirrors\"}"),
        Reason::Bin => String::from("{\"kind\":\"bin\"}"),
        Reason::Record => String::from("{\"kind\":\"record\"}"),
    }
}

/// The plan under `--json`, format 1 (docs/spec/cli.md, "`plan --json`").
#[tauten::pure]
pub(super) fn plan_json(
    preview: &stage::Preview,
    plan: Option<&HomePlan>,
    rollback: Option<u64>,
) -> String {
    let sources: std::collections::BTreeMap<&str, &home::DestinationPlan> = plan
        .map(|plan| {
            plan.destinations
                .iter()
                .map(|at| (at.destination.as_str(), at))
                .collect()
        })
        .unwrap_or_default();
    let destinations: Vec<String> = preview
        .decided
        .iter()
        .map(|decided| {
            let (kind, source, tool, target) = if let Some(tc) = &decided.tool_copy {
                (
                    Some(tc.kind.word()),
                    Some(tc.source.clone()),
                    Some(tc.tool.clone()),
                    None,
                )
            } else {
                match sources
                    .get(decided.destination.as_str())
                    .copied()
                    .map(deployed)
                {
                    Some(found) => (Some(found.kind), found.source, found.tool, found.target),
                    None => (None, None, None, None),
                }
            };
            let target = target
                .map(|target| format!(",\"target\":{}", render::quoted(&target)))
                .unwrap_or_default();
            let content = if decided.content_changed {
                ",\"content\":\"changed\""
            } else {
                ""
            };
            let live = |name: &str| {
                plan.is_some_and(|plan| {
                    plan.tools.iter().any(|tool| {
                        tool.name.as_str() == name && tool.locked.source.live().is_some()
                    })
                })
            };
            let purity = if tool.as_deref().is_some_and(live) {
                format!(
                    ",\"purity\":{}",
                    render::quoted(Purity::LiveEditable.word())
                )
            } else {
                String::new()
            };
            format!(
                "{{\"destination\":{},\"action\":\"{}\",\"mode\":\"{}\",\"kind\":{},\"source\":{},\"tool\":{}{target},\"takes_over\":{},\"unprobed\":{}{content}{purity}}}",
                render::quoted(&decided.destination),
                action_word(&decided.action),
                decided.mode.word(),
                nullable(kind),
                nullable(source.as_deref()),
                nullable(tool.as_deref()),
                matches!(decided.action, Action::Displace),
                decided.unprobed,
            )
        })
        .collect();
    let list = |items: Vec<String>| items.join(",");
    let rollback_field = rollback
        .map(|n| format!(",\"rollback\":{n}"))
        .unwrap_or_default();
    format!(
        "{{\"format\":1,\"environment\":{},\"new_generation\":{},\"pending\":{},\"nothing\":{}{rollback_field},\"hooks\":[{}],\"hook_reasons\":[{}],\"unprobed\":[{}],\"reasons\":[{}],\"destinations\":[{}]}}",
        render::quoted(preview.env.as_deref().unwrap_or(resolve::DEFAULT)),
        !preview.same,
        preview.pending,
        preview.nothing(),
        list(
            preview
                .due
                .iter()
                .map(|hook| render::quoted(&hook.name))
                .collect()
        ),
        list(preview.due.iter().map(hook_reason_json).collect()),
        list(
            preview
                .unprobed
                .iter()
                .map(|dir| render::quoted(&dir.to_string_lossy()))
                .collect()
        ),
        list(preview.reasons.iter().map(reason_json).collect()),
        list(destinations),
    )
}
