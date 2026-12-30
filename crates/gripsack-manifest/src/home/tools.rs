//! Spec: docs/spec/manifest.md
//!
//! Every tool the plan refers to.

use super::plan::{Content, DestinationPlan, HookPlan, HookVar, Interpreter, ResolvedHookInput};
use crate::diag::Diagnostic;
use crate::lock::Lock;
use crate::model::Manifest;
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
            Content::File { .. } | Content::WholeTree { .. } | Content::External { .. } => {}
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
            if let HookVar::Tool { tool, .. } = value {
                named.insert(tool);
            }
        }
        for input in &hook.inputs {
            match input {
                ResolvedHookInput::Tool { tool, .. }
                | ResolvedHookInput::Variable {
                    value: Some(HookVar::Tool { tool, .. }),
                    ..
                } => {
                    named.insert(tool);
                }
                ResolvedHookInput::Destination(_)
                | ResolvedHookInput::Workspace(_)
                | ResolvedHookInput::Variable { .. }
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
        let Some(declared) = m.tool(name) else {
            continue;
        };
        match resolve::answer(m, lock, name, declared) {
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
