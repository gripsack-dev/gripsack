//! Spec: docs/spec/deploy.md
//!
//! Generalized hook inputs and canonical `gripsack-hook-v2` Merkle framing
//! (`#795`, `#814`, `#815`):
//!
//! - One confined walk from the workspace's root for all hooks' workspace globs
//!   (`WorkspaceCache`), using Ring 0 `glob::path`, `glob::can_enter_below`, and
//!   `glob::requires_literal_dir`. With no workspace selectors, zero walk runs.
//!   `.git`, the state directory, and directory symlinks are never entered;
//!   matched symlinks, special files, non-UTF-8 names, and mid-read changes are
//!   refused (`E0509`).
//! - Live `editable:` tool tree digests and entry listings are cached across hooks
//!   (`ToolCache`), so editing files inside an `editable:` tool always invalidates
//!   dependent hooks without leaking host paths into any digest.
//! - Every hook input across all nine closed `InputKind` namespaces lowers into
//!   canonical `AtomDigest`s via `kernel::inputs::canonicalize`, then folds into
//!   one single-layer Merkle root (`gripsack-hook-v2`).

mod tool_trees;
mod workspace_files;

pub use tool_trees::{ResolvedToolRef, ToolCache};
pub use workspace_files::WorkspaceCache;

use super::generation::{AtomSummary, Slot};
use crate::port::FsRead;
use crate::session::{self, ResolvedVar};
use crate::store::Sha256;
use gripsack_kernel::inputs::{self, AtomDigest, InputKind};
use gripsack_manifest::home::{HomePlan, HookPlan, Interpreter, ResolvedHookInput, ToolPath};
use gripsack_manifest::model::{EnvAtom, EnvExpr, ToolEntry, ValueAtom};
use gripsack_manifest::names::{Destination, Glob};
use std::collections::BTreeMap;
use std::io;
use std::path::Path;

const ATOM_DOMAIN: &[u8] = b"gripsack-hook-atom-v2\0";
const HOOK_DOMAIN: &[u8] = b"gripsack-hook-v2\0";

fn push_framed(buf: &mut Vec<u8>, bytes: &[u8]) {
    let len = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    buf.extend_from_slice(&len.to_le_bytes());
    buf.extend_from_slice(bytes);
}

fn split_components(path: &str) -> Vec<Vec<u8>> {
    path.split('/')
        .map(|part| part.as_bytes().to_vec())
        .collect()
}

/// Compute one `gripsack-hook-atom-v2` atom digest.
pub fn atom_digest(kind: InputKind, key: &[u8], fingerprint: &[u8]) -> AtomDigest {
    let mut buf = Vec::with_capacity(
        ATOM_DOMAIN
            .len()
            .saturating_add(17)
            .saturating_add(key.len())
            .saturating_add(fingerprint.len()),
    );
    buf.extend_from_slice(ATOM_DOMAIN);
    buf.push(inputs::kind_tag(&kind));
    push_framed(&mut buf, key);
    push_framed(&mut buf, fingerprint);
    AtomDigest {
        kind,
        key: key.to_vec(),
        digest: *Sha256::of(&buf).as_bytes(),
    }
}

/// Canonicalize `raw` atoms via Ring 0 `inputs::canonicalize` and compute the
/// single-layer `gripsack-hook-v2` Merkle root.
pub fn hook_merkle(raw: &[AtomDigest]) -> (Sha256, Vec<AtomSummary>) {
    let canonical = inputs::canonicalize(raw);
    let mut buf = HOOK_DOMAIN.to_vec();
    let count = u64::try_from(canonical.len()).unwrap_or(u64::MAX);
    buf.extend_from_slice(&count.to_le_bytes());
    for atom in &canonical {
        buf.push(inputs::kind_tag(&atom.kind));
        push_framed(&mut buf, &atom.key);
        buf.extend_from_slice(&atom.digest);
    }
    let root = Sha256::of(&buf);
    let summaries = canonical.iter().map(AtomSummary::from_kernel).collect();
    (root, summaries)
}

/// Fingerprint of a resolved overlay slot, excluding `displaced` so drift or
/// take-over carry never alters destination identity.
fn slot_fingerprint(slot: &Slot) -> Vec<u8> {
    let mut buf = Vec::with_capacity(48);
    push_framed(&mut buf, slot.mode.word().as_bytes());
    buf.extend_from_slice(slot.object.as_bytes());
    buf.push(u8::from(slot.exec));
    buf.push(u8::from(slot.private));
    buf
}

// ---- building all atoms for one hook ---------------------------------------

fn lookup_slot<'a>(slots: &'a [Slot], dest: &Destination) -> io::Result<&'a Slot> {
    slots
        .binary_search_by(|slot| slot.destination.as_str().cmp(dest.as_str()))
        .ok()
        .and_then(|idx| slots.get(idx))
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("destination `{dest}` is not in the planned generation"),
            )
        })
}

/// What a variable says, as an input: never a host path.
fn variable_fingerprint<F: FsRead>(
    fs: &F,
    ctx: &mut HookBuildContext<'_>,
    var: &EnvExpr,
) -> io::Result<Vec<u8>> {
    let mut fp = Vec::new();
    let mut list = |fp: &mut Vec<u8>, tag: u8, atoms: &[EnvAtom]| {
        fp.push(tag);
        fp.extend_from_slice(&u64::try_from(atoms.len()).unwrap_or(u64::MAX).to_le_bytes());
        atoms
            .iter()
            .try_for_each(|atom| push_atom(fs, ctx, atom, fp))
    };
    match var {
        EnvExpr::Value(atom) => push_atom(fs, ctx, atom, &mut fp)?,
        EnvExpr::List(atoms) => list(&mut fp, 0x05, atoms)?,
        EnvExpr::Extend { prepend, append } => {
            list(&mut fp, 0x06, prepend)?;
            list(&mut fp, 0x07, append)?;
        }
        EnvExpr::Unset => fp.push(0x08),
    }
    Ok(fp)
}

fn push_atom<F: FsRead>(
    fs: &F,
    ctx: &mut HookBuildContext<'_>,
    atom: &EnvAtom,
    fp: &mut Vec<u8>,
) -> io::Result<()> {
    match atom {
        EnvAtom::Value(ValueAtom::Literal(text)) => {
            fp.push(0x01);
            push_framed(fp, text.as_bytes());
        }
        EnvAtom::Value(ValueAtom::Home(rest)) => {
            fp.push(0x02);
            push_framed(fp, rest.as_bytes());
        }
        EnvAtom::Value(ValueAtom::Tool(at)) => {
            let resolved = ctx.entry(fs, at)?;
            fp.push(0x03);
            push_framed(fp, at.tool.value.as_str().as_bytes());
            fp.extend_from_slice(resolved.tree_digest.as_bytes());
            push_framed(fp, resolved.rel_path.as_bytes());
        }
        EnvAtom::Destination(at) => {
            let slot = lookup_slot(ctx.slots, &at.value)?;
            fp.push(0x04);
            push_framed(fp, at.value.as_str().as_bytes());
            fp.extend_from_slice(&slot_fingerprint(slot));
        }
        EnvAtom::Caller => fp.push(0x09),
    }
    Ok(())
}

/// The resolved launch environment and canonical v2 identity of one hook.
pub struct ComputedHook {
    pub digest: Sha256,
    pub atoms: Vec<AtomSummary>,
    pub env: Vec<(String, String)>,
    pub over: Vec<(String, ResolvedVar)>,
}

/// Context shared across all hooks of a single `stage::build` pass.
pub struct HookBuildContext<'a> {
    pub plan: &'a HomePlan,
    pub slots: &'a [Slot],
    pub state: &'a Path,
    pub home: &'a Path,
    pub workspace: &'a Path,
    pub workspace_cache: &'a WorkspaceCache,
    pub tool_cache: ToolCache,
    pub hook_digests: BTreeMap<String, Sha256>,
}

impl HookBuildContext<'_> {
    /// The entry of a tool's tree a variable names.
    fn entry<F: FsRead>(&mut self, fs: &F, at: &ToolEntry) -> io::Result<ResolvedToolRef> {
        self.tool_cache.resolve_one(
            fs,
            self.plan,
            &at.tool.value,
            &ToolPath::of(at.path.as_ref()),
            self.state,
            self.workspace,
        )
    }
}

/// Compute the launch environment, canonical atom summaries, and `gripsack-hook-v2`
/// Merkle root for one hook.
///
/// # Errors
///
/// Fails if a referenced tool, destination, or predecessor hook cannot be resolved.
pub fn compute_hook<F: FsRead>(
    fs: &F,
    ctx: &mut HookBuildContext<'_>,
    hook: &HookPlan,
    script_tree: Sha256,
) -> io::Result<ComputedHook> {
    let mut atoms: Vec<AtomDigest> = Vec::new();

    // 0. Script
    atoms.push(atom_digest(InputKind::Script, b"", script_tree.as_bytes()));

    // 1. Interpreter
    let mut interp_fp = Vec::new();
    match &hook.interpreter {
        Interpreter::Environment { tool, path } => {
            let resolved = ctx.tool_cache.resolve_one(
                fs,
                ctx.plan,
                tool,
                &ToolPath::Path(path.clone()),
                ctx.state,
                ctx.workspace,
            )?;
            interp_fp.push(0x01);
            push_framed(&mut interp_fp, tool.as_str().as_bytes());
            interp_fp.extend_from_slice(resolved.tree_digest.as_bytes());
            push_framed(&mut interp_fp, resolved.rel_path.as_bytes());
        }
        Interpreter::Launcher {
            command,
            owner,
            launcher,
        } => {
            // Host-path-independent fingerprint covering the launcher's recipe
            // and the content digest of every referenced tool tree (#611).
            interp_fp.push(0x03);
            push_framed(&mut interp_fp, command.as_str().as_bytes());
            push_framed(&mut interp_fp, owner.as_str().as_bytes());
            let prog = &launcher.launch.program;
            let prog_resolved = ctx.tool_cache.resolve_one(
                fs,
                ctx.plan,
                &prog.tool,
                &ToolPath::Path(prog.path.clone()),
                ctx.state,
                ctx.workspace,
            )?;
            push_framed(&mut interp_fp, prog.tool.as_str().as_bytes());
            interp_fp.extend_from_slice(prog_resolved.tree_digest.as_bytes());
            push_framed(&mut interp_fp, prog.path.as_str().as_bytes());
            for arg in &launcher.launch.args {
                match arg {
                    gripsack_manifest::lock::LockedLaunchArg::Literal(text) => {
                        interp_fp.push(0x01);
                        push_framed(&mut interp_fp, text.as_bytes());
                    }
                    gripsack_manifest::lock::LockedLaunchArg::Path { tool, path, prefix } => {
                        let resolved = ctx.tool_cache.resolve_one(
                            fs,
                            ctx.plan,
                            tool,
                            &ToolPath::Path(path.clone()),
                            ctx.state,
                            ctx.workspace,
                        )?;
                        interp_fp.push(0x02);
                        push_framed(&mut interp_fp, tool.as_str().as_bytes());
                        interp_fp.extend_from_slice(resolved.tree_digest.as_bytes());
                        push_framed(&mut interp_fp, path.as_str().as_bytes());
                        push_framed(&mut interp_fp, prefix.as_deref().unwrap_or("").as_bytes());
                    }
                    gripsack_manifest::lock::LockedLaunchArg::Home { path, prefix } => {
                        interp_fp.push(0x03);
                        push_framed(&mut interp_fp, path.as_str().as_bytes());
                        push_framed(&mut interp_fp, prefix.as_deref().unwrap_or("").as_bytes());
                    }
                }
            }
        }
        Interpreter::Machine { program, argument } => {
            interp_fp.push(0x02);
            push_framed(&mut interp_fp, program.as_bytes());
            match argument {
                None => interp_fp.push(0x00),
                Some(arg) => {
                    interp_fp.push(0x01);
                    push_framed(&mut interp_fp, arg.as_bytes());
                }
            }
        }
    }
    atoms.push(atom_digest(InputKind::Interpreter, b"", &interp_fp));

    // 2. CommandDir (iff non-default)
    if let Some(bin) = &ctx.plan.bin {
        let mut fp = Vec::new();
        push_framed(&mut fp, bin.as_str().as_bytes());
        atoms.push(atom_digest(InputKind::CommandDir, b"", &fp));
    }

    // 3. HookEnv (every projected binding is also a host-independent input atom)
    let mut launch_env = Vec::with_capacity(hook.env.len());
    let mut over = Vec::new();
    for (name, var) in &hook.env {
        let value = session::resolve(
            var,
            |at| {
                ctx.entry(fs, at)
                    .map(|found| found.host_path.to_string_lossy().into_owned())
            },
            |why| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("variable `{name}`: {why}"),
                )
            },
        )?;
        let fp = variable_fingerprint(fs, ctx, var)?;
        atoms.push(atom_digest(
            InputKind::HookEnv,
            name.as_str().as_bytes(),
            &fp,
        ));
        if value.depends_on_the_caller() {
            over.push((name.to_string(), value));
        } else if let Some(text) = value.evaluate(Some(ctx.home), None) {
            launch_env.push((name.to_string(), text.to_string_lossy().into_owned()));
        }
    }

    // 4..8. Declared inputs across all five namespaces
    let mut ws_globs: Vec<&Glob> = Vec::new();
    for input in &hook.inputs {
        match input {
            ResolvedHookInput::Destination(dest) => {
                let slot = lookup_slot(ctx.slots, dest)?;
                let fp = slot_fingerprint(slot);
                atoms.push(atom_digest(
                    InputKind::Destination,
                    dest.as_str().as_bytes(),
                    &fp,
                ));
            }
            ResolvedHookInput::Workspace(glob) => {
                ws_globs.push(glob);
            }
            ResolvedHookInput::Variable { name, value } => {
                let fp = match value {
                    None => vec![0x00],
                    Some(var) => variable_fingerprint(fs, ctx, var)?,
                };
                atoms.push(atom_digest(
                    InputKind::Variable,
                    name.as_str().as_bytes(),
                    &fp,
                ));
            }
            ResolvedHookInput::Tool { tool, path } => {
                let key = match path {
                    None => tool.as_str().as_bytes().to_vec(),
                    Some(glob) => {
                        let mut k = tool.as_str().as_bytes().to_vec();
                        k.push(0);
                        k.extend_from_slice(glob.as_str().as_bytes());
                        k
                    }
                };
                let fp = ctx.tool_cache.tool_input_fingerprint(
                    fs,
                    ctx.plan,
                    tool,
                    path.as_ref(),
                    ctx.state,
                    ctx.workspace,
                )?;
                atoms.push(atom_digest(InputKind::Tool, &key, &fp));
            }
            ResolvedHookInput::Hook(pred) => {
                let pred_digest = ctx.hook_digests.get(pred.as_str()).ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!(
                            "predecessor hook `{pred}` was not scheduled before `{}`",
                            hook.name
                        ),
                    )
                })?;
                atoms.push(atom_digest(
                    InputKind::Hook,
                    pred.as_str().as_bytes(),
                    pred_digest.as_bytes(),
                ));
            }
        }
    }
    for (path, sha) in ctx.workspace_cache.select(&ws_globs) {
        atoms.push(atom_digest(
            InputKind::WorkspaceFile,
            path.as_bytes(),
            sha.as_bytes(),
        ));
    }

    let (digest, summaries) = hook_merkle(&atoms);
    ctx.hook_digests.insert(hook.name.to_string(), digest);
    Ok(ComputedHook {
        digest,
        atoms: summaries,
        env: launch_env,
        over,
    })
}
