//! Spec: docs/spec/deploy.md
//!
//! The generation a plan asks for, before anything is observed.

use super::super::DeployError;
use super::super::generation::{self, Generation, Slot};
use super::super::observe::one;
use super::destination::{destination, tool_copy_slots};
use super::plan_hooks::hooks_of;
use super::plan_vars::vars_of;
use super::publish::{Body, Publish, ToolCopyOrigin};
use crate::port::{FsRead, Name};
use crate::store::tree::Node;
use crate::store::{Area, Sha256};
use gripsack_manifest::home::{self, Content, HomePlan};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The generation a plan asks for, before anything is observed: a copy's
/// private bit and what a destination displaced are stage's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Planned {
    pub generation: Generation,
    pub publish: Vec<Publish>,
    pub tool_copies: BTreeMap<String, ToolCopyOrigin>,
    /// Links written under `generations/N/tools/NAME` for `[env]` tool references (`#539`).
    pub tool_links: Vec<(String, PathBuf)>,
}

/// Identity of the same regular payload with the other executable bit. Both
/// keys come from one source payload; compare them to one live observation.
pub(super) type CopyAliases = std::collections::BTreeMap<Sha256, Sha256>;

/// Read-only inputs to the same comparison as a full plan. No stage can
/// accept this in place of a `Planned` with captured publication bodies.
pub struct PreviewPlan {
    pub(super) generation: Generation,
    pub(super) aliases: CopyAliases,
    pub(super) tool_copies: BTreeMap<String, ToolCopyOrigin>,
}

pub(super) enum Payloads<'a> {
    Capture(&'a mut Vec<Publish>),
    Preview(&'a mut CopyAliases),
}

pub(super) struct Scan<'a, D> {
    pub(super) previous: Option<(PathBuf, D)>,
    pub(super) payloads: Payloads<'a>,
}

pub(super) fn file_tree(name: &Name, content: Sha256, executable: bool) -> Sha256 {
    one(
        name,
        Node::File {
            executable,
            content,
        },
    )
}

pub(super) fn copy_aliases(planned: &Planned) -> CopyAliases {
    planned
        .publish
        .iter()
        .filter_map(|p| {
            let Body::File { bytes, executable } = &p.body else {
                return None;
            };
            if p.area != Area::Private {
                return None;
            }
            let content = Sha256::of(bytes);
            let tree = |executable| file_tree(&p.name, content, executable);
            Some((tree(*executable), tree(!executable)))
        })
        .collect()
}

/// The generation `plan` asks for, read from the workspace and the store.
///
/// # Errors
///
/// `E0513` for a hook whose program is the machine's and is not an
/// executable file here; `E0509` when a source cannot be read.
/// What a plan is built from: the plan and the three roots it is read against.
#[derive(Clone, Copy)]
pub(super) struct Roots<'a> {
    pub(super) plan: &'a HomePlan,
    pub(super) state: &'a Path,
    pub(super) home: &'a Path,
    pub(super) workspace: &'a Path,
}

struct Built {
    generation: Generation,
    tool_copies: BTreeMap<String, ToolCopyOrigin>,
    tool_links: Vec<(String, PathBuf)>,
}

pub fn planned<F: FsRead>(
    fs: &F,
    plan: &HomePlan,
    state: &Path,
    home: &Path,
    workspace: &Path,
) -> Result<Planned, DeployError> {
    let mut publish = Vec::new();
    let built = build(
        fs,
        plan,
        state,
        home,
        workspace,
        Payloads::Capture(&mut publish),
    )?;
    Ok(Planned {
        generation: built.generation,
        publish,
        tool_copies: built.tool_copies,
        tool_links: built.tool_links,
    })
}

/// Build the inputs for a read-only comparison, not publication.
///
/// # Errors
///
/// The same source and interpreter errors as [`planned`].
pub fn preview_plan<F: FsRead>(
    fs: &F,
    plan: &HomePlan,
    state: &Path,
    home: &Path,
    workspace: &Path,
) -> Result<PreviewPlan, DeployError> {
    let mut aliases = CopyAliases::new();
    let built = build(
        fs,
        plan,
        state,
        home,
        workspace,
        Payloads::Preview(&mut aliases),
    )?;
    Ok(PreviewPlan {
        generation: built.generation,
        aliases,
        tool_copies: built.tool_copies,
    })
}

fn build<F: FsRead>(
    fs: &F,
    plan: &HomePlan,
    state: &Path,
    home: &Path,
    workspace: &Path,
    payloads: Payloads<'_>,
) -> Result<Built, DeployError> {
    let mut scan = Scan {
        previous: None,
        payloads,
    };
    let (mut slots, tool_copies) = slots_of(fs, plan, &mut scan, state, home, workspace)?;
    drop(scan.previous);
    slots.sort_by(|a, b| a.destination.cmp(&b.destination));
    let roots = Roots {
        plan,
        state,
        home,
        workspace,
    };
    let hooks = hooks_of(fs, &roots, &slots, &mut scan.payloads)?;
    let vars = vars_of(fs, &roots)?;
    Ok(Built {
        generation: Generation {
            format: generation::FORMAT,
            env: plan.env.as_ref().map(ToString::to_string),
            mirrors: plan
                .mirrors
                .iter()
                .map(|(from, to)| (from.to_string(), to.to_string()))
                .collect(),
            tools: plan
                .tools
                .iter()
                .map(|tool| {
                    (
                        tool.name.to_string(),
                        tool.tree.map(|tree| Sha256::from_bytes(*tree.as_bytes())),
                    )
                })
                .collect(),
            vars: vars.plain,
            over: vars.over,
            hooks,
            bin: plan.bin.as_ref().map(ToString::to_string),
            slots,
        },
        tool_copies,
        tool_links: vars.tool_links,
    })
}

/// The slot of every destination, in the plan's order, and where each entry
/// copied out of a tool came from.
fn slots_of<F: FsRead>(
    fs: &F,
    plan: &HomePlan,
    scan: &mut Scan<'_, F::Dir>,
    state: &Path,
    home: &Path,
    workspace: &Path,
) -> Result<(Vec<Slot>, BTreeMap<String, ToolCopyOrigin>), DeployError> {
    let mut slots = Vec::new();
    let mut tool_copies = BTreeMap::new();
    for at in &plan.destinations {
        if matches!(at.content, Content::Tool { .. }) && at.mode == home::Mode::Copy {
            let expanded = tool_copy_slots(fs, plan, at, scan, state, workspace)?;
            for (slot, object, origin) in expanded {
                tool_copies.insert(slot.destination.clone(), origin);
                slots.push(slot);
                if let Payloads::Capture(publish) = &mut scan.payloads {
                    publish.extend(object);
                }
            }
            continue;
        }
        let (slot, object) = destination(fs, plan, at, scan, state, home, workspace)?;
        slots.push(slot);
        if let Payloads::Capture(publish) = &mut scan.payloads {
            publish.extend(object);
        }
    }
    Ok((slots, tool_copies))
}
