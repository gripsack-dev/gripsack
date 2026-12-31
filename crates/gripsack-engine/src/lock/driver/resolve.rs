//! Spec: docs/spec/lock.md
//!
//! Resolve every tool the plan names: one job each, a bounded window of them
//! in flight, taken in the plan's order.

use super::block::Declared;
use super::job::{Input, Job, Pending};
use super::plan::{Loaded, Plan, plan_of};
use super::report::{Line, Outcome, changed_packages, changed_parts};
use super::{LockCaps, Request};
use crate::fetch::workers;
use crate::port::{Fs, FsRead, Locks, Name, Net, Spawn, Spool};
use crate::progress::Progress;
use crate::workspace::Workspace;
use gripsack_kernel::lock::Action;
use gripsack_manifest::diag::{Code, DeployCode, Diagnostic, Report};
use gripsack_manifest::layers;
use gripsack_manifest::lock::{self as lockfile, Lock, LockedTool, Sibling};
use gripsack_manifest::model::Source;
use gripsack_manifest::names::ToolName;
use gripsack_manifest::spec::{self, SpecDigest};
use std::collections::VecDeque;
use std::io;
use std::thread::Scope;

/// A tool to resolve, the block the lock holds for it, and why it is resolved.
type Planned<'a, F, N, S, P, L> = (Job<'a, F, N, S, P, L>, Option<&'a LockedTool>, &'a Action);

/// A tool of the window, with what was started for it.
type Started<'e, 's, F, N, S, P, L> = (
    &'e Job<'e, F, N, S, P, L>,
    Option<&'e LockedTool>,
    &'e Action,
    Input<'s>,
);

/// A tool of the window whose pin is being made.
type Submitted<'e, 's, F, N, S, P, L> = (
    &'e Job<'e, F, N, S, P, L>,
    Option<&'e LockedTool>,
    &'e Action,
    Pending<'s, <F as FsRead>::Dir>,
);

/// What the plan has come to so far.
#[derive(Default)]
struct Resolution {
    outcome: Outcome,
    tools: Vec<LockedTool>,
    refused: Vec<Diagnostic>,
}

/// Resolve an in-memory `(Manifest, Lock)` pair without writing `gripsack.lock`.
/// Caller must hold the workspace lock.
pub(crate) fn resolve_loaded<F: Fs, N: Net, S: Spawn, P: Spool, L: Locks>(
    ws: &Workspace<F::Dir>,
    loaded: &Loaded,
    request: &Request,
    caps: &LockCaps<'_, F, N, S, P, L>,
) -> Result<(Outcome, Lock, String), Report> {
    let plan = plan_of(loaded, request)?;
    if plan.settled() {
        let written = loaded.lock_text.clone().filter(|_| !loaded.lock.outdated);
        let result = Lock {
            outdated: false,
            ..loaded.lock.clone()
        };
        let text = written.unwrap_or_else(|| lockfile::write(&result));
        let outcome = Outcome {
            // A lock of version 1 is written as version 2, its pins unmoved.
            changed: loaded.lock.outdated,
            ..Outcome::default()
        };
        return Ok((outcome, result, text));
    }
    // Recovery and GC sweep staging under the exclusive store lock. Keep
    // the shared guard until all workers have been joined and the lock written.
    let _store = share_store(caps.locks)?;
    let mut resolution = Resolution::default();
    let jobs = jobs_of(&plan, ws, loaded, caps, &mut resolution);
    run(&jobs, caps.progress, &mut resolution);
    let Resolution {
        mut outcome,
        mut tools,
        refused,
    } = resolution;
    if let Some(report) = Report::new(refused) {
        return Err(report);
    }
    tools.sort_by(|a, b| (&a.name, a.spec).cmp(&(&b.name, b.spec)));
    let result = Lock {
        tools,
        keys: loaded.lock.keys.clone(),
        foreign: loaded.lock.foreign.clone(),
        outdated: false,
    };
    let text = lockfile::write(&result);
    outcome.changed = loaded.lock_text.as_deref() != Some(text.as_str());
    Ok((outcome, result, text))
}

/// The shared store lock.
fn share_store<L: Locks>(locks: &L) -> Result<L::Guard, Report> {
    Name::new("store")
        .map_err(io::Error::from)
        .and_then(|name| locks.shared(&name))
        .map_err(|error| {
            Report::one(
                Diagnostic::new(
                    Code::Deploy(DeployCode::StateDirectory),
                    format!("the store lock cannot be taken: {error}"),
                )
                .help("check the state directory's mode and run the command again"),
            )
        })
}

/// The jobs of the plan. What the plan keeps or drops goes straight into
/// `resolution`.
fn jobs_of<'a, F: Fs, N, S, P, L>(
    plan: &'a Plan,
    ws: &'a Workspace<F::Dir>,
    loaded: &'a Loaded,
    caps: &'a LockCaps<'a, F, N, S, P, L>,
    resolution: &mut Resolution,
) -> Vec<Planned<'a, F, N, S, P, L>> {
    let manifest = &loaded.manifest;
    let declared = manifest.declared();
    let in_use: Vec<SpecDigest> = layers::tools(manifest, caps.environment)
        .iter()
        .map(|supplied| spec::digest(manifest, &supplied.declaration()))
        .collect();
    let mut jobs = Vec::new();
    for step in plan.steps().iter().filter(|step| step.sibling.is_none()) {
        let held = loaded.lock.pin(&step.name, step.spec);
        let declaration = declared.iter().find(|declaration| {
            *declaration.name == step.name && spec::digest(manifest, declaration) == step.spec
        });
        match (&step.action, held, declaration) {
            (Action::Keep, Some(held), _) => resolution.tools.push(held.clone()),
            (Action::Drop, Some(held), _) => {
                if !plan.replaces(&held.name) {
                    resolution.outcome.dropped.push(held.name.clone());
                }
            }
            (Action::Resolve | Action::Move, held, Some(declaration)) => {
                let held = held.or_else(|| replaced(plan, loaded, &step.name));
                let job = Job {
                    caps,
                    ws,
                    declared: Declared {
                        manifest,
                        name: declaration.name,
                        tool: declaration.tool,
                        spec: step.spec,
                        in_use: in_use.contains(&step.spec),
                    },
                    previous_packages: held
                        .filter(|t| matches!(t.source, Source::Conda { .. }))
                        .map_or(&[], |t| t.platform.packages.as_slice()),
                    siblings: held.map(|held| siblings(plan, held)).unwrap_or_default(),
                };
                jobs.push((job, held, &step.action));
            }
            // The plan names only what one of the two lists holds.
            (Action::Keep | Action::Drop, None, _) | (Action::Resolve | Action::Move, _, None) => {}
        }
    }
    jobs
}

/// The pin of `name` that this plan replaces, when it is the only one: what a
/// changed declaration is compared with.
fn replaced<'a>(plan: &Plan, loaded: &'a Loaded, name: &ToolName) -> Option<&'a LockedTool> {
    let mut dropped = plan.steps().iter().filter(|step| {
        step.name == *name && step.sibling.is_none() && matches!(step.action, Action::Drop)
    });
    match (dropped.next(), dropped.next()) {
        (Some(step), None) => loaded.lock.pin(name, step.spec),
        (Some(_), Some(_)) | (None, _) => None,
    }
}

/// What the plan keeps of `held` for other platforms (`LOCK-25`).
fn siblings(plan: &Plan, held: &LockedTool) -> Vec<Sibling> {
    held.siblings
        .iter()
        .filter(|sibling| {
            plan.steps().iter().any(|step| {
                step.name == held.name
                    && step.spec == held.spec
                    && step.sibling.as_ref() == Some(&sibling.platform)
                    && matches!(step.action, Action::Keep)
            })
        })
        .cloned()
        .collect()
}

/// Start, submit and finish the jobs, a window at a time and in order.
fn run<F: Fs, N: Net, S: Spawn, P: Spool, L: Locks>(
    jobs: &[Planned<'_, F, N, S, P, L>],
    progress: Progress<'_>,
    resolution: &mut Resolution,
) {
    // One window counts tools from lookup through ordered consumption. Do
    // not burst a second window of connections ahead of the pin workers.
    std::thread::scope(|scope| {
        // Each tool in the window has one request in flight at a time, so a
        // lookup may fan its pages out over what the others leave of the
        // window: one tool four pages, two tools two each, more serially.
        let width = workers::WINDOW / jobs.len().clamp(1, workers::WINDOW);
        let mut jobs = jobs.iter().map(|(job, held, action)| {
            (job, *held, *action, job.start(scope, jobs.len() > 1, width))
        });
        let mut window: VecDeque<_> = jobs.by_ref().take(workers::WINDOW).collect();
        while !window.is_empty() {
            for (job, held, action, pending) in next_batch(scope, &mut window) {
                match job.finish(pending, resolution.refused.len()) {
                    Ok(None) => {}
                    Ok(Some((mut tool, line))) => {
                        tool.siblings.clone_from(&job.siblings);
                        let (tool, line) = against_held(held, action, tool, line);
                        progress.report(crate::progress::Event::Resolved(&line));
                        resolution.tools.push(tool);
                        resolution.outcome.resolved.push(line);
                    }
                    Err(diagnostic) => resolution.refused.push(diagnostic),
                }
                window.extend(jobs.next());
            }
        }
    });
}

/// Submit from the head of the window: the downloads that may run side by
/// side, or the one tool that runs by itself.
fn next_batch<'e: 's, 's, F: Fs, N: Net, S: Spawn, P: Spool, L: Locks>(
    scope: &'s Scope<'s, 'e>,
    window: &mut VecDeque<Started<'e, 's, F, N, S, P, L>>,
) -> Vec<Submitted<'e, 's, F, N, S, P, L>> {
    let mut batch = Vec::new();
    while batch.len() < workers::WINDOW {
        let Some((_, _, _, next)) = window.front() else {
            break;
        };
        let remote = matches!(next, Input::Asset(_));
        if !remote && !batch.is_empty() {
            break;
        }
        let parallel = remote && (!batch.is_empty() || window.len() > 1);
        if let Some((job, held, action, input)) = window.pop_front() {
            batch.push((job, held, action, job.submit(scope, input, parallel)));
        }
        if !remote {
            break;
        }
    }
    batch
}

/// What moved since the block the lock held, if it held one.
fn against_held(
    held: Option<&LockedTool>,
    action: &Action,
    mut tool: LockedTool,
    mut line: Line,
) -> (LockedTool, Line) {
    if let Some(previous) = held
        && matches!(previous.source, Source::Conda { .. })
        && matches!(tool.source, Source::Conda { .. })
    {
        line.packages = changed_packages(&previous.platform.packages, &tool.platform.packages);
    }
    if let Some(previous) = held
        && matches!(previous.source, Source::UrlParts(_))
        && matches!(tool.source, Source::UrlParts(_))
    {
        line.parts = changed_parts(&previous.platform.parts, &tool.platform.parts);
    }
    if let (Action::Move, Some(held)) = (action, held) {
        line.moved_from = Some(held.version.clone());
        // Resolved to what the lock had: the block stays as it was written.
        let mut before = held.clone();
        before.raw = None;
        if before == tool {
            tool = held.clone();
        }
    }
    (tool, line)
}
