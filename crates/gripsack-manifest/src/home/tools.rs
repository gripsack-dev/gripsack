//! Spec: docs/spec/manifest.md
//!
//! Every tool the plan refers to.

use super::plan::{Content, DestinationPlan, HookPlan, Interpreter, ResolvedHookInput};
use crate::diag::{Code, DeclarationCode, Diagnostic};
use crate::lock::Lock;
use crate::model::{Declaration, EnvExpr, Manifest};
use crate::names::ToolName;
use crate::resolve::{self, ResolvedTool};
use std::collections::BTreeSet;

/// Every tool the plan refers to, with the block of the lock that answers
/// for it: the environment's, and those an entry or a hook names from
/// another environment of the file.
pub(super) fn tools(
    m: &Manifest,
    lock: &Lock,
    env: &resolve::ResolvedEnv,
    destinations: &[DestinationPlan],
    hooks: &[HookPlan],
    diagnostics: &mut Vec<Diagnostic>,
) -> Vec<ResolvedTool> {
    let mut named: BTreeSet<&ToolName> = BTreeSet::new();
    for plan in destinations {
        match &plan.content {
            Content::Tool { tool, .. } => {
                named.insert(tool);
            }
            Content::Launcher {
                owner, launcher, ..
            } => {
                named.insert(owner);
                named.extend(launcher.trees.keys());
            }
            Content::Absent
            | Content::File { .. }
            | Content::Patch { .. }
            | Content::WholeTree { .. }
            | Content::External { .. } => {}
        }
    }
    for hook in hooks {
        match &hook.interpreter {
            Interpreter::Environment { tool, .. } => {
                named.insert(tool);
            }
            Interpreter::Launcher {
                owner, launcher, ..
            } => {
                named.insert(owner);
                named.extend(launcher.trees.keys());
            }
            Interpreter::Machine { .. } => {}
        }
        for (_, value) in &hook.env {
            named.extend(value.tools().map(|entry| &entry.tool.value));
        }
        for input in &hook.inputs {
            match input {
                ResolvedHookInput::Tool { tool, .. } => {
                    named.insert(tool);
                }
                ResolvedHookInput::Variable { value, .. } => {
                    let tools = value.iter().flat_map(EnvExpr::tools);
                    named.extend(tools.map(|entry| &entry.tool.value));
                }
                ResolvedHookInput::Destination(_)
                | ResolvedHookInput::Workspace(_)
                | ResolvedHookInput::Hook(_) => {}
            }
        }
    }
    let mut all: Vec<ResolvedTool> = env.tools.clone();
    for name in named {
        if all.iter().any(|tool| tool.name == *name) {
            continue;
        }
        // The reader checked that the file declares it (`E0121`).
        let declared: Vec<Declaration<'_>> = m
            .declared()
            .into_iter()
            .filter(|declaration| declaration.name == name)
            .collect();
        let [declaration] = declared.as_slice() else {
            diagnostics.extend(which(&declared));
            continue;
        };
        match resolve::answer(m, lock, declaration) {
            Ok(locked) => all.push(ResolvedTool {
                name: name.clone(),
                tree: resolve::object_of(locked),
                locked: locked.clone(),
            }),
            Err(diagnostic) => diagnostics.push(diagnostic),
        }
    }
    all.sort_by(|a, b| a.name.cmp(&b.name));
    all
}

/// `E0121`: a tool the environment does not have, which several others
/// declare: nothing says which of them is meant.
fn which(declared: &[Declaration<'_>]) -> Option<Diagnostic> {
    let (first, others) = declared.split_first()?;
    let mut diagnostic = Diagnostic::new(
        Code::Declaration(DeclarationCode::UnknownTool),
        format!(
            "`{}` is not a tool of this environment, and {} others declare it",
            first.name,
            declared.len()
        ),
    )
    .at(first.tool.span)
    .help(format!(
        "declare `{}` in a layer of the environment, or refer to a tool with another name",
        first.name
    ));
    for other in others {
        diagnostic = diagnostic.label(other.tool.span, "also declared here");
    }
    Some(diagnostic)
}
