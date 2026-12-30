//! Spec: docs/spec/authoring.md
//!
//! Workspace authoring drivers (`grip add` and `grip remove`).
//! Both acquire the exclusive workspace lock, read `gripsack.toml` and
//! `gripsack.lock`, edit in memory via [`gripsack_manifest::edit`], resolve
//! the lock in memory under `Request::Complete`, verify affected `{ tool, path }`
//! references (`#800`) and environment constraints, and only then publish
//! `gripsack.toml` followed by `gripsack.lock` via temp + sync + rename
//! (`EDIT-4`).

pub mod adopt;

use crate::lock::driver::{self, Line, Loaded, LockCaps, Request};
use crate::port::{Fs, FsRead, Locks, Name, Net, ObjectKind, Permissions, Spawn, Spool};
use crate::workspace::{self, LOCK, MANIFEST, Workspace};
use gripsack_manifest::diag::{
    Code, DeclarationCode, Diagnostic, LockCode, Report, Sources, Span, WorkspaceCode,
};
use gripsack_manifest::edit::{self, ParsedSpec};
use gripsack_manifest::home;
use gripsack_manifest::lock::{Lock, LockedTool};
use gripsack_manifest::model::{
    EnvPart, EnvValue, FileRule, HookValue, InputSelector, Manifest, Source,
};
use gripsack_manifest::names::{EnvName, Glob, RelPath, ToolName};
use gripsack_manifest::resolve::{self, HostFacts};
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};

/// The result of [`add`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddOutcome {
    /// Tools newly resolved or re-pinned during lock completion.
    pub resolved: Vec<Line>,
    /// True when `-e ENV` created an environment not previously declared.
    pub created_env: bool,
    /// Tools that already existed in the target table with the same source
    /// and were re-pinned in place (`#800`).
    pub repinned: Vec<ToolName>,
    /// Non-fatal warnings from lock resolution (e.g. `W0308`).
    pub warnings: Vec<Diagnostic>,
}

/// The result of [`remove`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoveOutcome {
    /// Removed tool names, in the order requested.
    pub removed: Vec<ToolName>,
}

/// Add or re-pin `specs` in `[tools]` (`env == None`) or `[environments.ENV.tools]`,
/// complete the lock, verify every affected `{ tool, path }` reference (`#800`),
/// and write `gripsack.toml` then `gripsack.lock`.
///
/// # Errors
///
/// Every reader, editor (`E0702`, `E0703`, `E0706`), lock/inference, reference
/// (`E0126`, `E0215`, `E0224`) or filesystem error; on any error neither file
/// is written (`EDIT-4`).
pub fn add<F: Fs, N: Net, S: Spawn, P: Spool, L: Locks>(
    ws: &Workspace<F::Dir>,
    start: &Path,
    env: Option<&EnvName>,
    specs: &[ParsedSpec],
    caps: &LockCaps<'_, F, N, S, P, L>,
    sources: &mut Sources,
) -> Result<AddOutcome, Report> {
    let _held = driver::lock_workspace(&ws.path, caps.state.path(), caps.locks)?;
    let loaded = driver::load(caps.fs, ws, start, sources)?;
    let edited = edit::add_tools(loaded.manifest_file, &loaded.manifest_text, env, specs)?;

    let shown = workspace::shown(&ws.path, start, MANIFEST);
    let edited_file = sources.add(shown, edited.text.as_str());
    let edited_manifest = gripsack_manifest::read(edited_file, &edited.text)?;

    let previous_versions: BTreeMap<ToolName, String> = loaded
        .lock
        .tools
        .iter()
        .map(|tool| (tool.name.clone(), tool.version.clone()))
        .collect();

    let in_memory = Loaded {
        manifest: edited_manifest,
        manifest_text: edited.text.clone(),
        manifest_file: edited_file,
        lock: loaded.lock,
        lock_text: loaded.lock_text,
        warnings: Vec::new(),
    };
    let (mut lock_outcome, new_lock, new_lock_text) =
        driver::resolve_loaded(ws, &in_memory, &Request::Complete, caps)?;

    // Record `moved_from` for tools that were re-pinned in place (`#800`).
    let repin_set: BTreeSet<&ToolName> = edited.repinned.iter().collect();
    for line in &mut lock_outcome.resolved {
        if repin_set.contains(&line.name)
            && line.moved_from.is_none()
            && let Some(prev) = previous_versions.get(&line.name)
        {
            line.moved_from = Some(prev.clone());
        }
    }

    // Verify all environments (`E0215` command clash, `E0224` glibc too new) and
    // every `{ tool = "NAME", path = "…" }` reference for added/re-pinned tools (`#800`).
    let affected: BTreeSet<ToolName> = specs.iter().map(|s| s.name.clone()).collect();
    verify_post_edit(
        caps.fs,
        &in_memory.manifest,
        &new_lock,
        &affected,
        caps.state.path(),
        &ws.path,
    )?;

    if edited.changed {
        write_manifest(caps.fs, &ws.dir, &ws.path, &edited.text)?;
    }
    if lock_outcome.changed {
        driver::write(caps.fs, &ws.dir, &new_lock_text)
            .map_err(|error| write_error(&ws.path, LOCK, &error))?;
    }

    let warnings = lock_outcome
        .resolved
        .iter()
        .flat_map(|line| line.warnings.iter().cloned())
        .collect();
    Ok(AddOutcome {
        resolved: lock_outcome.resolved,
        created_env: edited.created_env,
        repinned: edited.repinned,
        warnings,
    })
}

/// Remove `names` from `gripsack.toml`, drop their blocks from `gripsack.lock`,
/// and write both files only after all checks pass.
///
/// # Errors
///
/// Reader errors, `E0704`, `E0705`, `E0706`, or filesystem errors; on any error
/// neither file is written (`EDIT-4`).
pub fn remove<F: Fs, N: Net, S: Spawn, P: Spool, L: Locks>(
    ws: &Workspace<F::Dir>,
    start: &Path,
    names: &[String],
    caps: &LockCaps<'_, F, N, S, P, L>,
    sources: &mut Sources,
) -> Result<RemoveOutcome, Report> {
    let _held = driver::lock_workspace(&ws.path, caps.state.path(), caps.locks)?;
    let loaded = driver::load(caps.fs, ws, start, sources)?;

    let hook_first_lines = read_hook_first_lines(caps.fs, &ws.path, &loaded.manifest);
    let tool_commands: BTreeMap<ToolName, Vec<String>> = loaded
        .lock
        .tools
        .iter()
        .map(|tool| {
            (
                tool.name.clone(),
                tool.platform
                    .bin
                    .keys()
                    .map(|c| c.as_str().to_owned())
                    .collect(),
            )
        })
        .collect();
    let name_refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let edited = edit::remove_tools(
        loaded.manifest_file,
        &loaded.manifest_text,
        &name_refs,
        &hook_first_lines,
        &tool_commands,
    )?;

    let shown = workspace::shown(&ws.path, start, MANIFEST);
    let edited_file = sources.add(shown, edited.text.as_str());
    let edited_manifest = gripsack_manifest::read(edited_file, &edited.text)?;

    let had_lock_file = loaded.lock_text.is_some();
    let in_memory = Loaded {
        manifest: edited_manifest,
        manifest_text: edited.text.clone(),
        manifest_file: edited_file,
        lock: loaded.lock,
        lock_text: loaded.lock_text,
        warnings: Vec::new(),
    };
    let (lock_outcome, new_lock, new_lock_text) =
        driver::resolve_loaded(ws, &in_memory, &Request::Complete, caps)?;

    write_manifest(caps.fs, &ws.dir, &ws.path, &edited.text)?;
    // Avoid creating a brand-new empty lock file if none existed before removal.
    let should_write_lock = lock_outcome.changed && (had_lock_file || !new_lock.tools.is_empty());
    if should_write_lock {
        driver::write(caps.fs, &ws.dir, &new_lock_text)
            .map_err(|error| write_error(&ws.path, LOCK, &error))?;
    }

    Ok(RemoveOutcome {
        removed: edited.removed,
    })
}

/// Write `gripsack.toml` atomically: `gripsack.toml.tmp`, sync, rename, sync dir.
fn write_manifest<F: Fs>(fs: &F, dir: &F::Dir, ws_path: &Path, text: &str) -> Result<(), Report> {
    write_manifest_io(fs, dir, text).map_err(|error| write_error(ws_path, MANIFEST, &error))
}

fn write_manifest_io<F: Fs>(fs: &F, dir: &F::Dir, text: &str) -> io::Result<()> {
    let temporary = Name::new("gripsack.toml.tmp")?;
    match fs.unlink(dir, &temporary) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        Ok(()) | Err(_) => {}
    }
    let mut file = fs.create_file(dir, &temporary, Permissions::new(0o644))?;
    fs.write(&mut file, text.as_bytes())?;
    fs.sync_file(&file)?;
    fs.rename(dir, &temporary, dir, &Name::new(MANIFEST)?)?;
    fs.sync_dir(dir)
}

fn write_error(ws_path: &Path, file: &str, error: &io::Error) -> Report {
    Report::one(
        Diagnostic::new(
            Code::Workspace(WorkspaceCode::NoWorkspace),
            format!(
                "the workspace cannot be written: `{}`: {error}",
                ws_path.join(file).display()
            ),
        )
        .help(format!(
            "make `{}` a directory you may write",
            ws_path.display()
        )),
    )
}

/// Read the first line of every hook script declared in `manifest`, ignoring
/// missing or unreadable scripts.
fn read_hook_first_lines<F: FsRead>(
    fs: &F,
    ws_path: &Path,
    manifest: &Manifest,
) -> BTreeMap<RelPath, Vec<u8>> {
    let mut out = BTreeMap::new();
    let hooks = manifest.hooks().values().chain(
        manifest
            .environments()
            .values()
            .flat_map(|e| e.hooks.values()),
    );
    for hook in hooks {
        let script = &hook.value.run;
        if out.contains_key(script) {
            continue;
        }
        let full = ws_path.join(script.as_str());
        let (Some(parent), Some(leaf)) = (full.parent(), full.file_name()) else {
            continue;
        };
        let Ok(name) = Name::new(leaf) else {
            continue;
        };
        let Ok(mut reached) = workspace::reach(fs, parent) else {
            continue;
        };
        let Some(dir) = reached.dirs.pop() else {
            continue;
        };
        if let Ok(bytes) = fs.read(&dir, &name) {
            let first = bytes.split(|b| *b == b'\n').next().unwrap_or_default();
            out.insert(script.clone(), first.to_vec());
        }
    }
    out
}

/// Post-edit verification (`#800`):
/// 1. Every environment resolves without cross-tool command clashes (`E0215`)
///    or glibc constraint violations (`E0224`).
/// 2. Every `{ tool = "NAME", path = "GLOB" }` reference in `[files]`, `[env]`
///    and `[hooks]` for an added or re-pinned tool matches exactly one entry
///    in the newly locked tool tree (`E0126`).
fn verify_post_edit<F: FsRead>(
    fs: &F,
    manifest: &Manifest,
    lock: &Lock,
    affected: &BTreeSet<ToolName>,
    state_path: &Path,
    ws_path: &Path,
) -> Result<(), Report> {
    let mut diagnostics: Vec<Diagnostic> = Vec::new();

    // 1. Cross-environment resolution checks (`E0215`, `E0224`).
    let envs = std::iter::once(None).chain(manifest.environments().keys().map(Some));
    for env in envs {
        if let Err(report) = resolve::resolve(manifest, lock, env, &HostFacts::default()) {
            for diag in report.diagnostics() {
                if matches!(
                    diag.code,
                    Code::Lock(LockCode::CommandClash) | Code::Lock(LockCode::GlibcTooNew)
                ) && !diagnostics.contains(diag)
                {
                    diagnostics.push(diag.clone());
                }
            }
        }
    }

    // 2. Verify `{ tool = "NAME", path = "GLOB" }` references against newly locked trees.
    let mut refs: Vec<(&ToolName, &Glob, Span)> = Vec::new();
    collect_files_tool_paths(manifest.files(), affected, &mut refs);
    collect_env_map_tool_paths(manifest.env(), affected, &mut refs);
    collect_hooks_tool_paths(manifest.hooks(), affected, &mut refs);
    for env in manifest.environments().values() {
        collect_files_tool_paths(&env.files, affected, &mut refs);
        collect_env_map_tool_paths(&env.env, affected, &mut refs);
        collect_hooks_tool_paths(&env.hooks, affected, &mut refs);
    }

    let mut tree_cache: BTreeMap<ToolName, Option<Vec<String>>> = BTreeMap::new();
    for (tool_name, glob, span) in refs {
        let Some(locked) = lock.tools.iter().find(|t| &t.name == tool_name) else {
            continue;
        };
        let root = match locked_tool_root(locked, state_path, ws_path) {
            Some(path) => path,
            None => continue,
        };
        let entries = tree_cache
            .entry(tool_name.clone())
            .or_insert_with(|| list_tree_entries(fs, &root));
        let Some(entries) = entries.as_ref() else {
            continue;
        };
        let matched: Vec<&String> = entries
            .iter()
            .filter(|candidate| home::matches(glob, candidate))
            .collect();
        if matched.len() != 1 {
            let detail = if matched.is_empty() {
                format!(
                    "`{glob}` does not match any entry in tool `{tool_name}` (version `{}`)",
                    locked.version
                )
            } else {
                format!(
                    "`{glob}` matches {} entries in tool `{tool_name}` (version `{}`), expected one",
                    matched.len(),
                    locked.version
                )
            };
            diagnostics.push(
                Diagnostic::new(Code::Declaration(DeclarationCode::FilesSource), detail)
                    .at(span)
                    .help(
                        "update the `path` in `gripsack.toml`, or keep the previous tool version",
                    ),
            );
        }
    }

    if let Some(report) = Report::new(diagnostics) {
        return Err(report);
    }
    Ok(())
}

fn collect_files_tool_paths<'a>(
    files: &'a gripsack_manifest::model::Map<
        gripsack_manifest::names::Destination,
        gripsack_manifest::diag::Spanned<FileRule>,
    >,
    affected: &BTreeSet<ToolName>,
    out: &mut Vec<(&'a ToolName, &'a Glob, Span)>,
) {
    for rule in files.values() {
        if let FileRule::Tool {
            tool,
            path: Some(glob),
            ..
        } = &rule.value
            && affected.contains(&tool.value)
        {
            out.push((&tool.value, glob, rule.span));
        }
    }
}

fn collect_env_map_tool_paths<'a>(
    vars: &'a gripsack_manifest::model::Map<
        gripsack_manifest::names::VarName,
        gripsack_manifest::diag::Spanned<EnvValue>,
    >,
    affected: &BTreeSet<ToolName>,
    out: &mut Vec<(&'a ToolName, &'a Glob, Span)>,
) {
    for val in vars.values() {
        collect_env_tool_paths(&val.value, val.span, affected, out);
    }
}

fn collect_hooks_tool_paths<'a>(
    hooks: &'a gripsack_manifest::model::Map<
        gripsack_manifest::names::HookName,
        gripsack_manifest::diag::Spanned<gripsack_manifest::model::Hook>,
    >,
    affected: &BTreeSet<ToolName>,
    out: &mut Vec<(&'a ToolName, &'a Glob, Span)>,
) {
    for hook in hooks.values() {
        for val in hook.value.env.values() {
            match &val.value {
                HookValue::Tool {
                    tool,
                    path: Some(glob),
                } if affected.contains(&tool.value) => {
                    out.push((&tool.value, glob, val.span));
                }
                HookValue::Literal(ev) => {
                    collect_env_tool_paths(ev, val.span, affected, out);
                }
                HookValue::Tool { .. } | HookValue::Destination(_) => {}
            }
        }
        for selector in &hook.value.inputs {
            if let InputSelector::Tool {
                tool,
                path: Some(glob),
            } = &selector.value
                && affected.contains(&tool.value)
            {
                out.push((&tool.value, glob, selector.span));
            }
        }
    }
}

fn collect_env_tool_paths<'a>(
    value: &'a EnvValue,
    span: Span,
    affected: &BTreeSet<ToolName>,
    out: &mut Vec<(&'a ToolName, &'a Glob, Span)>,
) {
    match value {
        EnvValue::Literal(_) | EnvValue::UnderHome(_) => {}
        EnvValue::Tool {
            tool,
            path: Some(glob),
        } => {
            if affected.contains(&tool.value) {
                out.push((&tool.value, glob, span));
            }
        }
        EnvValue::Tool { path: None, .. } => {}
        EnvValue::List(parts) => {
            for part in parts {
                if let EnvPart::Tool {
                    tool,
                    path: Some(glob),
                } = part
                    && affected.contains(&tool.value)
                {
                    out.push((&tool.value, glob, span));
                }
            }
        }
    }
}

fn locked_tool_root(locked: &LockedTool, state_path: &Path, ws_path: &Path) -> Option<PathBuf> {
    if let Some(tree) = locked.platform.tree {
        return Some(state_path.join("store").join(tree.to_string()));
    }
    match &locked.source {
        Source::Path(rel) => Some(ws_path.join(rel.as_str())),
        Source::Github { .. }
        | Source::Conda { .. }
        | Source::Git { .. }
        | Source::Url(_)
        | Source::UrlParts(_) => None,
    }
}

fn list_tree_entries<F: FsRead>(fs: &F, root: &Path) -> Option<Vec<String>> {
    let mut reached = workspace::reach(fs, root).ok()?;
    let dir = reached.dirs.pop()?;
    let mut out = Vec::new();
    walk_tree(fs, &dir, "", &mut out).ok()?;
    out.sort();
    Some(out)
}

fn walk_tree<F: FsRead>(
    fs: &F,
    dir: &F::Dir,
    prefix: &str,
    out: &mut Vec<String>,
) -> io::Result<()> {
    for name in fs.read_dir(dir)? {
        let Some(text) = name.as_os_str().to_str() else {
            continue;
        };
        let rel = if prefix.is_empty() {
            text.to_owned()
        } else {
            format!("{prefix}/{text}")
        };
        match fs.metadata(dir, &name)?.kind {
            ObjectKind::Dir => {
                out.push(rel.clone());
                walk_tree(fs, &fs.open_dir(dir, &name)?, &rel, out)?;
            }
            ObjectKind::File | ObjectKind::Symlink => out.push(rel),
            ObjectKind::Other => {}
        }
    }
    Ok(())
}
