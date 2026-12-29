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
//! - Live `path:` tool tree digests and entry listings are cached across hooks
//!   (`ToolCache`), so editing files inside a `path:` tool always invalidates
//!   dependent hooks without leaking host paths into any digest.
//! - Every hook input across all nine closed `InputKind` namespaces lowers into
//!   canonical `AtomDigest`s via `kernel::inputs::canonicalize`, then folds into
//!   one single-layer Merkle root (`gripsack-hook-v2`).

use super::generation::{AtomSummary, Slot};
use crate::port::{FsRead, Name, ObjectKind};
use crate::store::{Sha256, tree};
use crate::workspace;
use gripsack_kernel::glob;
use gripsack_kernel::inputs::{self, AtomDigest, InputKind};
use gripsack_manifest::home::{
    HomePlan, HookPlan, HookVar, Interpreter, ResolvedHookInput, ToolPath,
};
use gripsack_manifest::model::{EnvPart, EnvValue, Source};
use gripsack_manifest::names::{Destination, Glob, ToolName};
use gripsack_manifest::resolve::ResolvedTool;
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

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

// ---- single-pass confined workspace observation ----------------------------

/// Shared single-pass workspace file digest cache for all hooks of one plan.
#[derive(Debug, Default)]
pub struct WorkspaceCache {
    files: BTreeMap<String, Sha256>,
    paths: Vec<String>,
    candidates: Vec<Vec<Vec<u8>>>,
}

impl WorkspaceCache {
    /// Walk the workspace once for all workspace globs across `hooks`.
    /// When no hook has a workspace glob, performs zero filesystem IO.
    ///
    /// # Errors
    ///
    /// Refuses matched links, links on a literal directory prefix, special
    /// files, non-UTF-8 names reached by a glob, or files that change mid-read.
    pub fn scan<F: FsRead>(
        fs: &F,
        workspace: &Path,
        state: &Path,
        hooks: &[HookPlan],
    ) -> io::Result<Self> {
        let mut patterns: Vec<Vec<Vec<u8>>> = Vec::new();
        for hook in hooks {
            for input in &hook.inputs {
                if let ResolvedHookInput::Workspace(glob) = input {
                    patterns.push(split_components(glob.as_str()));
                }
            }
        }
        Self::scan_globs(fs, workspace, state, &patterns)
    }

    /// Walk the workspace once for `patterns`. Exposed for unit testing over `MemFs`.
    ///
    /// # Errors
    ///
    /// Same refusals as [`Self::scan`].
    pub fn scan_globs<F: FsRead>(
        fs: &F,
        workspace: &Path,
        state: &Path,
        patterns: &[Vec<Vec<u8>>],
    ) -> io::Result<Self> {
        if patterns.is_empty() {
            return Ok(Self::default());
        }
        let mut reached = workspace::reach(fs, workspace)?;
        let resolved = reached.path();
        let root = reached
            .dirs
            .pop()
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        let state = workspace::reach(fs, state)
            .ok()
            .map(|state| state.path())
            .and_then(|state| {
                state
                    .strip_prefix(&resolved)
                    .ok()
                    .and_then(|rest| rest.to_str().map(str::to_owned))
            });
        let walk = Walk { patterns, state };
        let mut files = BTreeMap::new();
        walk.visit(fs, &root, "", &mut files)?;
        let paths: Vec<String> = files.keys().cloned().collect();
        let candidates: Vec<Vec<Vec<u8>>> = paths.iter().map(|p| split_components(p)).collect();
        Ok(Self {
            files,
            paths,
            candidates,
        })
    }

    /// Select the matched `(path, sha256)` pairs for one hook's workspace globs
    /// via Ring 0 `inputs::select_paths`.
    pub fn select(&self, globs: &[&Glob]) -> Vec<(&str, Sha256)> {
        if globs.is_empty() || self.candidates.is_empty() {
            return Vec::new();
        }
        let patterns: Vec<Vec<Vec<u8>>> = globs
            .iter()
            .map(|glob| split_components(glob.as_str()))
            .collect();
        inputs::select_paths(&patterns, &self.candidates)
            .into_iter()
            .filter_map(|idx| {
                let path = self.paths.get(idx)?;
                let sha = self.files.get(path)?;
                Some((path.as_str(), *sha))
            })
            .collect()
    }
}

struct Walk<'a> {
    patterns: &'a [Vec<Vec<u8>>],
    /// The state directory's path from the workspace, when it lies inside.
    state: Option<String>,
}

impl Walk<'_> {
    fn matches(&self, parts: &[Vec<u8>]) -> bool {
        self.patterns
            .iter()
            .any(|pattern| glob::path(pattern, parts))
    }

    fn below(&self, parts: &[Vec<u8>]) -> bool {
        self.patterns
            .iter()
            .any(|pattern| glob::can_enter_below(pattern, parts))
    }

    fn literal(&self, parts: &[Vec<u8>]) -> bool {
        self.patterns
            .iter()
            .any(|pattern| glob::requires_literal_dir(pattern, parts))
    }

    fn visit<F: FsRead>(
        &self,
        fs: &F,
        dir: &F::Dir,
        prefix: &str,
        found: &mut BTreeMap<String, Sha256>,
    ) -> io::Result<()> {
        for name in fs.read_dir(dir)? {
            let text = name.as_os_str().to_string_lossy();
            let path = if prefix.is_empty() {
                text.clone().into_owned()
            } else {
                format!("{prefix}/{text}")
            };
            let parts = split_components(&path);
            let hit = self.matches(&parts);
            let under = self.below(&parts);
            let literal_dir = self.literal(&parts);
            if !hit && !under && !literal_dir {
                continue;
            }
            if name.as_os_str().to_str().is_none() {
                return Err(refused(&path, "has a name that is not UTF-8"));
            }
            match fs.metadata(dir, &name)?.kind {
                ObjectKind::Dir => {
                    if under && text != ".git" && self.state.as_deref() != Some(path.as_str()) {
                        self.visit(fs, &fs.open_dir(dir, &name)?, &path, found)?;
                    }
                }
                ObjectKind::File => {
                    if hit {
                        found.insert(path.clone(), read_stable(fs, dir, &name, &path)?);
                    }
                }
                ObjectKind::Symlink => {
                    if hit {
                        return Err(refused(&path, "is a link; name the file it points to"));
                    }
                    if literal_dir {
                        return Err(refused(
                            &path,
                            "is a link, and a hook input path goes through it",
                        ));
                    }
                }
                ObjectKind::Other => {
                    if hit {
                        return Err(refused(&path, "is not a regular file"));
                    }
                }
            }
        }
        Ok(())
    }
}

/// The SHA-256 of the file `name`, refused when it changes while read.
fn read_stable<F: FsRead>(fs: &F, dir: &F::Dir, name: &Name, path: &str) -> io::Result<Sha256> {
    let (file, opened) = fs.open_file_with_metadata(dir, name)?;
    let bytes = fs.read_file(&file)?;
    let after = fs.metadata(dir, name)?;
    let same = u64::try_from(bytes.len()).is_ok_and(|len| len == opened.len)
        && after.kind == ObjectKind::File
        && after.object == opened.object
        && after.len == opened.len;
    if !same {
        return Err(refused(path, "changed while it was read; apply again"));
    }
    Ok(Sha256::of(&bytes))
}

fn refused(path: &str, why: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("the input `{path}` {why}"),
    )
}

// ---- tool tree caching & host-independent resolution -----------------------

/// One file or symlink inside a tool's tree, with its content/link digest and exec bit.
#[derive(Debug, Clone)]
struct ToolEntry {
    rel: String,
    parts: Vec<Vec<u8>>,
    digest: Sha256,
    exec: bool,
}

/// Caches live `path:` tool tree digests and walked tool entry lists across hooks.
#[derive(Debug, Default)]
pub struct ToolCache {
    tree_digests: BTreeMap<ToolName, Sha256>,
    entries: BTreeMap<ToolName, Vec<ToolEntry>>,
}

/// Resolved path and host-independent identity for a `{ tool [, path] }` reference.
#[derive(Debug, Clone)]
pub struct ResolvedToolRef {
    /// Absolute host path projected into `hook.env` or `hook.program`.
    pub host_path: PathBuf,
    /// Host-independent tree digest of the tool (store digest, or live workspace tree digest for `path:` tools).
    pub tree_digest: Sha256,
    /// Relative path inside the tool (`""` for the whole tree).
    pub rel_path: String,
}

impl ToolCache {
    fn find_tool<'a>(plan: &'a HomePlan, name: &ToolName) -> io::Result<&'a ResolvedTool> {
        plan.tools
            .iter()
            .find(|resolved| resolved.name == *name)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("no tool `{name}`")))
    }

    fn tool_root(tool: &ResolvedTool, state: &Path, workspace: &Path) -> io::Result<PathBuf> {
        if let Some(tree) = tool.tree {
            return Ok(state.join("store").join(tree.to_string()));
        }
        match &tool.locked.source {
            Source::Path(path) => Ok(workspace.join(path.as_str())),
            Source::Github { .. }
            | Source::Conda { .. }
            | Source::Git { .. }
            | Source::Url(_)
            | Source::UrlParts(_) => Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("tool `{}` has no tree", tool.name),
            )),
        }
    }

    /// Host-independent tree digest of `tool`: its store tree digest, or for a
    /// `path:` tool the confined live workspace tree digest.
    pub fn tree_digest<F: FsRead>(
        &mut self,
        fs: &F,
        plan: &HomePlan,
        name: &ToolName,
        state: &Path,
        workspace: &Path,
    ) -> io::Result<Sha256> {
        if let Some(&cached) = self.tree_digests.get(name) {
            return Ok(cached);
        }
        let tool = Self::find_tool(plan, name)?;
        let sha = match tool.tree {
            Some(tree) => Sha256::from_bytes(*tree.as_bytes()),
            None => {
                let root = Self::tool_root(tool, state, workspace)?;
                let mut reached = workspace::reach(fs, &root)?;
                let dir = reached
                    .dirs
                    .pop()
                    .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
                tree::digest(fs, &dir)?
            }
        };
        self.tree_digests.insert(name.clone(), sha);
        Ok(sha)
    }

    /// List and hash every entry in a tool's tree once, sorted ascending by relative path.
    fn tool_entries<F: FsRead>(
        &mut self,
        fs: &F,
        plan: &HomePlan,
        name: &ToolName,
        state: &Path,
        workspace: &Path,
    ) -> io::Result<&[ToolEntry]> {
        if !self.entries.contains_key(name) {
            let tool = Self::find_tool(plan, name)?;
            let root = Self::tool_root(tool, state, workspace)?;
            let mut reached = workspace::reach(fs, &root)?;
            let dir = reached
                .dirs
                .pop()
                .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
            let mut list = Vec::new();
            walk_tool_dir(fs, &dir, "", &mut list)?;
            list.sort_by(|a, b| a.rel.cmp(&b.rel));
            self.entries.insert(name.clone(), list);
        }
        Ok(self.entries.get(name).map_or(&[], Vec::as_slice))
    }

    /// Resolve a single `{ tool [, path] }` reference (for `hook.env` or `Interpreter::Environment`),
    /// returning both its host path and its host-independent `(tree_digest, rel_path)`.
    pub fn resolve_one<F: FsRead>(
        &mut self,
        fs: &F,
        plan: &HomePlan,
        name: &ToolName,
        path: &ToolPath,
        state: &Path,
        workspace: &Path,
    ) -> io::Result<ResolvedToolRef> {
        let tool = Self::find_tool(plan, name)?;
        let root = Self::tool_root(tool, state, workspace)?;
        let tree_digest = self.tree_digest(fs, plan, name, state, workspace)?;
        match path {
            ToolPath::Root => Ok(ResolvedToolRef {
                host_path: root,
                tree_digest,
                rel_path: String::new(),
            }),
            ToolPath::Path(rel) => Ok(ResolvedToolRef {
                host_path: root.join(rel.as_str()),
                tree_digest,
                rel_path: rel.as_str().to_owned(),
            }),
            ToolPath::Glob(glob) => {
                let pattern = vec![split_components(glob.as_str())];
                let entries = self.tool_entries(fs, plan, name, state, workspace)?;
                let candidates: Vec<Vec<Vec<u8>>> =
                    entries.iter().map(|entry| entry.parts.clone()).collect();
                let matched = inputs::select_paths(&pattern, &candidates);
                match matched.as_slice() {
                    [idx] => {
                        let entry = entries
                            .get(*idx)
                            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
                        Ok(ResolvedToolRef {
                            host_path: root.join(&entry.rel),
                            tree_digest,
                            rel_path: entry.rel.clone(),
                        })
                    }
                    _ => Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        format!(
                            "`{glob}` matches {} entries of tool `{name}`, not one",
                            matched.len()
                        ),
                    )),
                }
            }
        }
    }

    /// Build the fingerprint for a `{ tool [, path] }` selector in `hook.inputs`.
    fn tool_input_fingerprint<F: FsRead>(
        &mut self,
        fs: &F,
        plan: &HomePlan,
        name: &ToolName,
        path: Option<&Glob>,
        state: &Path,
        workspace: &Path,
    ) -> io::Result<Vec<u8>> {
        match path {
            None => {
                let sha = self.tree_digest(fs, plan, name, state, workspace)?;
                let mut fp = Vec::with_capacity(33);
                fp.push(0x01);
                fp.extend_from_slice(sha.as_bytes());
                Ok(fp)
            }
            Some(glob) => {
                let pattern = vec![split_components(glob.as_str())];
                let entries = self.tool_entries(fs, plan, name, state, workspace)?;
                let candidates: Vec<Vec<Vec<u8>>> =
                    entries.iter().map(|entry| entry.parts.clone()).collect();
                let matched = inputs::select_paths(&pattern, &candidates);
                let mut fp = Vec::new();
                fp.push(0x02);
                let count = u64::try_from(matched.len()).unwrap_or(u64::MAX);
                fp.extend_from_slice(&count.to_le_bytes());
                for idx in matched {
                    if let Some(entry) = entries.get(idx) {
                        push_framed(&mut fp, entry.rel.as_bytes());
                        fp.extend_from_slice(entry.digest.as_bytes());
                        fp.push(u8::from(entry.exec));
                    }
                }
                Ok(fp)
            }
        }
    }
}

fn walk_tool_dir<F: FsRead>(
    fs: &F,
    dir: &F::Dir,
    prefix: &str,
    out: &mut Vec<ToolEntry>,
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
        let meta = fs.metadata(dir, &name)?;
        match meta.kind {
            ObjectKind::Dir => {
                walk_tool_dir(fs, &fs.open_dir(dir, &name)?, &rel, out)?;
            }
            ObjectKind::File => {
                let (file, _) = fs.open_file_with_metadata(dir, &name)?;
                let digest = Sha256::of_file(fs, &file)?;
                out.push(ToolEntry {
                    parts: split_components(&rel),
                    rel,
                    digest,
                    exec: meta.permissions.bits() & 0o111 != 0,
                });
            }
            ObjectKind::Symlink => {
                let target = fs.read_link(dir, &name)?;
                let mut buf = b"link\0".to_vec();
                buf.extend_from_slice(target.as_os_str().as_encoded_bytes());
                out.push(ToolEntry {
                    parts: split_components(&rel),
                    rel,
                    digest: Sha256::of(&buf),
                    exec: false,
                });
            }
            ObjectKind::Other => {}
        }
    }
    Ok(())
}

// ---- building all atoms for one hook ---------------------------------------

fn expand_destination(dest: &Destination, home: &Path) -> String {
    match dest.under_home() {
        Some(rest) => home.join(rest).to_string_lossy().into_owned(),
        None => dest.as_str().to_owned(),
    }
}

fn expand_env_value(value: &EnvValue, home: &Path) -> String {
    match value {
        EnvValue::Literal(text) => text.clone(),
        EnvValue::UnderHome(rest) => home.join(rest).to_string_lossy().into_owned(),
        // Hook-local `env` only admits literal strings, `{ tool }`, or `{ dest }`.
        EnvValue::Tool { .. } | EnvValue::List(_) => String::new(),
    }
}

fn tool_path_from_glob(path: Option<&Glob>) -> ToolPath {
    match path {
        None => ToolPath::Root,
        Some(glob) if glob.as_str().contains(['*', '?']) => ToolPath::Glob(glob.clone()),
        Some(glob) => match gripsack_manifest::names::RelPath::new(glob.as_str()) {
            Ok(rel) => ToolPath::Path(rel),
            Err(_) => ToolPath::Glob(glob.clone()),
        },
    }
}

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

fn hook_var_fingerprint<F: FsRead>(
    fs: &F,
    plan: &HomePlan,
    slots: &[Slot],
    tools: &mut ToolCache,
    var: &HookVar,
    state: &Path,
    workspace: &Path,
) -> io::Result<Vec<u8>> {
    let mut fp = Vec::new();
    match var {
        HookVar::Literal(EnvValue::Literal(text)) => {
            fp.push(0x01);
            push_framed(&mut fp, text.as_bytes());
        }
        HookVar::Literal(EnvValue::UnderHome(rest)) => {
            fp.push(0x02);
            push_framed(&mut fp, rest.as_bytes());
        }
        HookVar::Literal(EnvValue::Tool { tool, path }) => {
            let tp = tool_path_from_glob(path.as_ref());
            let resolved = tools.resolve_one(fs, plan, &tool.value, &tp, state, workspace)?;
            fp.push(0x03);
            push_framed(&mut fp, tool.value.as_str().as_bytes());
            fp.extend_from_slice(resolved.tree_digest.as_bytes());
            push_framed(&mut fp, resolved.rel_path.as_bytes());
        }
        HookVar::Literal(EnvValue::List(parts)) => {
            fp.push(0x05);
            fp.extend_from_slice(&(u64::try_from(parts.len()).unwrap_or(u64::MAX)).to_le_bytes());
            for part in parts {
                match part {
                    EnvPart::Literal(text) => {
                        fp.push(0x01);
                        push_framed(&mut fp, text.as_bytes());
                    }
                    EnvPart::UnderHome(rest) => {
                        fp.push(0x02);
                        push_framed(&mut fp, rest.as_bytes());
                    }
                    EnvPart::Tool { tool, path } => {
                        let tp = tool_path_from_glob(path.as_ref());
                        let resolved =
                            tools.resolve_one(fs, plan, &tool.value, &tp, state, workspace)?;
                        fp.push(0x03);
                        push_framed(&mut fp, tool.value.as_str().as_bytes());
                        fp.extend_from_slice(resolved.tree_digest.as_bytes());
                        push_framed(&mut fp, resolved.rel_path.as_bytes());
                    }
                }
            }
        }
        HookVar::Tool { tool, path } => {
            let resolved = tools.resolve_one(fs, plan, tool, path, state, workspace)?;
            fp.push(0x03);
            push_framed(&mut fp, tool.as_str().as_bytes());
            fp.extend_from_slice(resolved.tree_digest.as_bytes());
            push_framed(&mut fp, resolved.rel_path.as_bytes());
        }
        HookVar::Destination(dest) => {
            let slot = lookup_slot(slots, dest)?;
            fp.push(0x04);
            push_framed(&mut fp, dest.as_str().as_bytes());
            fp.extend_from_slice(&slot_fingerprint(slot));
        }
    }
    Ok(fp)
}

/// The resolved launch environment and canonical v2 identity of one hook.
pub struct ComputedHook {
    pub digest: Sha256,
    pub atoms: Vec<AtomSummary>,
    pub env: Vec<(String, String)>,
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
    for (name, var) in &hook.env {
        let value = match var {
            HookVar::Literal(literal) => expand_env_value(literal, ctx.home),
            HookVar::Tool { tool, path } => ctx
                .tool_cache
                .resolve_one(fs, ctx.plan, tool, path, ctx.state, ctx.workspace)?
                .host_path
                .to_string_lossy()
                .into_owned(),
            HookVar::Destination(dest) => expand_destination(dest, ctx.home),
        };
        let fp = hook_var_fingerprint(
            fs,
            ctx.plan,
            ctx.slots,
            &mut ctx.tool_cache,
            var,
            ctx.state,
            ctx.workspace,
        )?;
        atoms.push(atom_digest(
            InputKind::HookEnv,
            name.as_str().as_bytes(),
            &fp,
        ));
        launch_env.push((name.to_string(), value));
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
                    Some(var) => hook_var_fingerprint(
                        fs,
                        ctx.plan,
                        ctx.slots,
                        &mut ctx.tool_cache,
                        var,
                        ctx.state,
                        ctx.workspace,
                    )?,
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
    })
}
