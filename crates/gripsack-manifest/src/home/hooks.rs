//! Spec: docs/spec/manifest.md
//!
//! The hooks of the plan: variables, inputs, interpreter and order.

use super::interpreter::interpreter;
use super::listing::WorkspaceListing;
use super::pattern::tool_path;
use super::plan::{DestinationPlan, HookPlan, HookVar, Interpreter, ResolvedHookInput};
use crate::diag::{Code, DeclarationCode, Diagnostic, Span, Spanned};
use crate::layers;
use crate::model::{Hook, HookValue, InputSelector, Manifest};
use crate::names::{Destination, HookName, VarName};
use crate::resolve;
use gripsack_kernel::inputs;
use std::collections::{BTreeMap, BTreeSet};

fn split_components(path: &str) -> Vec<Vec<u8>> {
    path.split('/')
        .map(|part| part.as_bytes().to_vec())
        .collect()
}

/// Extract one concrete dependency cycle `(dependent, predecessor)` chain from
/// the vertices left unscheduled by `kernel::inputs::schedule_hooks`.
fn find_cycle(cycle_ids: &[u32], edges: &[(u32, u32)]) -> Vec<(u32, u32)> {
    // Follow `dependent -> predecessor` edges (opposite of execution order)
    // inside `cycle_ids`: every unscheduled vertex has at least one unscheduled
    // predecessor, so walking backwards from the lowest cycle vertex always
    // revisits a vertex in at most `cycle_ids.len()` steps.
    let in_cycle = |id: u32| cycle_ids.contains(&id);
    let Some(&start) = cycle_ids.first() else {
        return Vec::new();
    };
    let mut visited: Vec<u32> = Vec::new();
    let mut current = start;
    loop {
        if let Some(pos) = visited.iter().position(|&id| id == current) {
            let mut chain = Vec::new();
            let ring = visited.get(pos..).unwrap_or_default();
            for (idx, &node) in ring.iter().enumerate() {
                let next = ring.get(idx.saturating_add(1)).copied().unwrap_or(current);
                chain.push((node, next));
            }
            return chain;
        }
        visited.push(current);
        // `edges` stores `(predecessor, dependent)`: find a predecessor of `current` in `cycle_ids`.
        let next = edges
            .iter()
            .filter(|&&(pred, dep)| dep == current && in_cycle(pred))
            .map(|&(pred, _)| pred)
            .min();
        let Some(pred) = next else {
            return Vec::new();
        };
        current = pred;
    }
}

/// The hooks of the environment, each with its interpreter, validated inputs,
/// and scheduled in topological order via `kernel::inputs::schedule_hooks`.
pub(super) fn hooks(
    m: &Manifest,
    env: &resolve::ResolvedEnv,
    destinations: &[DestinationPlan],
    listing: &WorkspaceListing,
    diagnostics: &mut Vec<Diagnostic>,
) -> Vec<HookPlan> {
    let active = layers::hooks(m, env.name.as_ref());
    let id_to_name: Vec<&HookName> = active.iter().map(|supplied| supplied.key).collect();
    let scope = Scope {
        env,
        destinations,
        name_to_id: active
            .iter()
            .enumerate()
            .filter_map(|(idx, supplied)| Some((supplied.key.clone(), u32::try_from(idx).ok()?)))
            .collect(),
        dest_set: destinations.iter().map(|plan| &plan.destination).collect(),
        dest_candidates: destinations
            .iter()
            .map(|plan| split_components(plan.destination.as_str()))
            .collect(),
    };

    let mut edges = Edges::default();
    let mut built: Vec<Option<HookPlan>> = Vec::with_capacity(active.len());

    for (idx, supplied) in active.iter().enumerate() {
        let (name, hook): (&HookName, &Spanned<Hook>) = (supplied.key, supplied.value);
        let cur_id = u32::try_from(idx).unwrap_or(u32::MAX);

        let variables = scope.variables(name, &hook.value, diagnostics);
        let (inputs, predecessors) = scope.inputs(
            (cur_id, name),
            &hook.value,
            &variables,
            &mut edges,
            diagnostics,
        );
        let interpreter = match script_interpreter(env, listing, name, hook) {
            Ok(interpreter) => interpreter,
            Err(diagnostic) => {
                diagnostics.push(diagnostic);
                built.push(None);
                continue;
            }
        };
        built.push(Some(HookPlan {
            name: name.clone(),
            script: hook.value.run.clone(),
            interpreter,
            env: variables,
            inputs,
            predecessors: predecessors.into_iter().collect(),
            layer: supplied.layer.clone(),
        }));
    }

    match inputs::schedule_hooks(active.len(), &edges.pairs) {
        Ok(order) => order
            .into_iter()
            .filter_map(|id| {
                usize::try_from(id)
                    .ok()
                    .and_then(|idx| built.get_mut(idx))
                    .and_then(Option::take)
            })
            .collect(),
        Err(cycle_ids) => {
            diagnostics.push(cycle(&cycle_ids, &edges, &id_to_name));
            Vec::new()
        }
    }
}

/// The dependencies between hooks, `(predecessor, dependent)`, and where each
/// is first written.
#[derive(Default)]
struct Edges {
    pairs: Vec<(u32, u32)>,
    spans: BTreeMap<(u32, u32), Span>,
}

/// What every hook of one environment is checked against.
struct Scope<'a> {
    env: &'a resolve::ResolvedEnv,
    destinations: &'a [DestinationPlan],
    name_to_id: BTreeMap<HookName, u32>,
    dest_set: BTreeSet<&'a Destination>,
    dest_candidates: Vec<Vec<Vec<u8>>>,
}

impl Scope<'_> {
    /// Validate `hook.env` including `{ dest = "…" }` against resolved overlay.
    fn variables(
        &self,
        name: &HookName,
        hook: &Hook,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> Vec<(VarName, HookVar)> {
        let mut variables: Vec<(VarName, HookVar)> = Vec::new();
        for (variable, value) in hook.env.iter() {
            let lowered = match &value.value {
                HookValue::Literal(value) => HookVar::Literal(value.clone()),
                HookValue::Tool { tool, path } => HookVar::Tool {
                    tool: tool.value.clone(),
                    path: tool_path(path.as_ref()),
                },
                HookValue::Destination(dest) => {
                    if !self.dest_set.contains(&dest.value) {
                        diagnostics.push(
                            Diagnostic::new(
                                Code::Declaration(DeclarationCode::UnboundHookInput),
                                format!(
                                    "hook `{name}` variable `{variable}` references destination `{}`, which environment `{}` does not deploy",
                                    dest.value,
                                    self.env.label()
                                ),
                            )
                            .at(dest.span)
                            .help("name a destination deployed by `home/`, `[files]`, or a tool command of this environment"),
                        );
                    }
                    HookVar::Destination(dest.value.clone())
                }
            };
            variables.push((variable.clone(), lowered));
        }
        variables
    }

    /// Validate and lower `hook.inputs` of the hook `(id, name)`.
    fn inputs(
        &self,
        (cur_id, name): (u32, &HookName),
        hook: &Hook,
        variables: &[(VarName, HookVar)],
        edges: &mut Edges,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> (Vec<ResolvedHookInput>, BTreeSet<HookName>) {
        let env_by_name: BTreeMap<&VarName, &HookVar> = variables
            .iter()
            .map(|(name, value)| (name, value))
            .collect();
        let mut dest_patterns: Vec<Vec<Vec<u8>>> = Vec::new();
        let mut resolved_inputs: Vec<ResolvedHookInput> = Vec::new();
        let mut predecessors: BTreeSet<HookName> = BTreeSet::new();
        for selector in &hook.inputs {
            match &selector.value {
                InputSelector::Destination(glob) => {
                    dest_patterns.push(split_components(glob.as_str()));
                }
                InputSelector::Workspace(glob) => {
                    resolved_inputs.push(ResolvedHookInput::Workspace(glob.clone()));
                }
                InputSelector::Variable(var) => {
                    let effective = env_by_name
                        .get(var)
                        .map(|value| (*value).clone())
                        .or_else(|| self.env.vars.get(var).cloned().map(HookVar::Literal));
                    resolved_inputs.push(ResolvedHookInput::Variable {
                        name: var.clone(),
                        value: effective,
                    });
                }
                InputSelector::Tool { tool, path } => {
                    resolved_inputs.push(ResolvedHookInput::Tool {
                        tool: tool.value.clone(),
                        path: path.clone(),
                    });
                }
                InputSelector::Hook(pred) => match self.name_to_id.get(pred) {
                    Some(&pred_id) => {
                        let edge = (pred_id, cur_id);
                        if !edges.pairs.contains(&edge) {
                            edges.pairs.push(edge);
                        }
                        edges.spans.entry(edge).or_insert(selector.span);
                        if predecessors.insert(pred.clone()) {
                            resolved_inputs.push(ResolvedHookInput::Hook(pred.clone()));
                        }
                    }
                    None => {
                        diagnostics.push(
                            Diagnostic::new(
                                Code::Declaration(DeclarationCode::UnboundHookInput),
                                format!(
                                    "hook `{name}` depends on hook `{pred}`, which is not active in environment `{}`",
                                    self.env.label()
                                ),
                            )
                            .at(selector.span)
                            .help("declare the hook under `[hooks]` or `[environments.NAME.hooks]` for this environment"),
                        );
                    }
                },
            }
        }
        if !dest_patterns.is_empty() {
            for matched_idx in inputs::select_paths(&dest_patterns, &self.dest_candidates) {
                if let Some(plan) = self.destinations.get(matched_idx) {
                    resolved_inputs.push(ResolvedHookInput::Destination(plan.destination.clone()));
                }
            }
        }
        (resolved_inputs, predecessors)
    }
}

/// The interpreter of a hook's listed script.
fn script_interpreter(
    env: &resolve::ResolvedEnv,
    listing: &WorkspaceListing,
    name: &HookName,
    hook: &Spanned<Hook>,
) -> Result<Interpreter, Diagnostic> {
    let script = &hook.value.run;
    let Some(line) = listing.scripts.get(script.as_str()) else {
        return Err(Diagnostic::new(
            Code::Declaration(DeclarationCode::HookInterpreter),
            format!("the workspace has no script `{script}` for the hook `{name}`"),
        )
        .at(hook.span)
        .help("name a script of the workspace, from its root"));
    };
    interpreter(env, name, hook.span, line)
}

/// `E0133`, with one cycle of those that could not be scheduled.
fn cycle(cycle_ids: &[u32], edges: &Edges, id_to_name: &[&HookName]) -> Diagnostic {
    let name_of = |id: u32| usize::try_from(id).ok().and_then(|i| id_to_name.get(i));
    let chain = find_cycle(cycle_ids, &edges.pairs);
    let mut names: Vec<String> = chain
        .iter()
        .filter_map(|&(dep, _)| name_of(dep).map(|n| format!("`{n}`")))
        .collect();
    if let Some(first) = names.first().cloned() {
        names.push(first);
    }
    let summary = if names.is_empty() {
        String::from("hooks form a dependency cycle")
    } else {
        format!("hook dependency cycle: {}", names.join(" -> "))
    };
    let mut diag = Diagnostic::new(Code::Declaration(DeclarationCode::HookCycle), summary)
        .help("remove one `{ hook = \"NAME\" }` dependency to break the cycle");
    for (step, &(dep, pred)) in chain.iter().enumerate() {
        if let Some(&span) = edges.spans.get(&(pred, dep)) {
            if step == 0 {
                diag = diag.at(span);
            } else if let (Some(dep_name), Some(pred_name)) = (name_of(dep), name_of(pred)) {
                diag = diag.label(span, format!("`{dep_name}` depends on `{pred_name}`"));
            }
        }
    }
    diag
}
