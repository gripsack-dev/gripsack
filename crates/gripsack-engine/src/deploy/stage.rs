//! Spec: docs/spec/deploy.md
//!
//! Stage: the generation a home plan asks for, written under
//! `generations/N` before anything in `$HOME` changes.
//!
//! - [`listing`] reads the workspace for `home_plan`: `home/`, every
//!   `home.NAME/`, the trees `[files]` names and the first line of each
//!   hook's script.
//! - [`planned`] turns the plan into a generation: each destination's
//!   object (a one-entry tree named by the destination, the digest of a
//!   block's content, or a tool's path), each hook's script, program and
//!   digest. [`preview_plan`] builds the same generation without keeping
//!   publishable bodies. A missing machine interpreter is `E0513` here.
//! - [`preview`] observes and decides, and performs nothing (`grip plan`).
//! - [`stage`] observes every destination, spends the consent of
//!   `--take-over` by storing what stands and recording it as the entry's
//!   `displaced` (D-0045), refuses the whole apply when any destination is
//!   Drift without it, and otherwise publishes every object (links under
//!   `store/`, everything else under `private/`: `deploy::area`), syncs both
//!   roots, and writes `generations/N` under `staging/` and renames it into
//!   place.
use super::generation::{self, Displaced, Generation, Hook, Mode, Slot};
use super::hooks::{DueHook, HookDueReason};
use super::inputs::{self, HookBuildContext, ToolCache, WorkspaceCache};
use super::observe::{self, Bits, Directories, Place, block_digest, one};
use super::{
    DeployCaps, DeployError, Layout, Settled, Staged, commit, hooks, layout, read_generation,
};
use crate::env::State;
use crate::fs_exec::{self, Slots};
use crate::port::{Fs, FsRead, Name, ObjectKind, Permissions};
use crate::progress::Task;
use crate::store::tree::Node;
use crate::store::{Area, Home, Sha256, object};
use crate::workspace;
use gripsack_kernel::GenerationId;
use gripsack_kernel::admission::{self, Admit};
use gripsack_kernel::deploy::{self as kernel, Action, Entry, Kept, Live};
use gripsack_kernel::fs_plan;
use gripsack_kernel::publication::{self, Allocation};
use gripsack_manifest::home::{
    self, Content, DestinationPlan, HomePlan, Interpreter, Leaf, ToolPath, WholeSource,
    WorkspaceListing,
};
use gripsack_manifest::model::{EnvPart, EnvValue, Manifest, Source};
use gripsack_manifest::names::{Glob, RelPath};
use gripsack_manifest::resolve::ResolvedTool;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io;
use std::path::{Component, Path, PathBuf};

/// The manifest's name in a generation.
pub const MANIFEST: &str = "manifest";

const SHARED: Permissions = Permissions::new(0o711);
const PRIVATE: Permissions = Permissions::new(0o700);
const FILE: Permissions = Permissions::new(0o600);

// ---- the listing -----------------------------------------------------------

fn path_bytes(path: &str) -> Vec<u8> {
    path.as_bytes().to_vec()
}

/// Every file and link below `dir`, whose path from the workspace is
/// `prefix`.
fn walk<F: FsRead>(
    fs: &F,
    dir: &F::Dir,
    prefix: &str,
    listing: &mut WorkspaceListing,
) -> io::Result<()> {
    for name in fs.read_dir(dir)? {
        let Some(text) = name.as_os_str().to_str() else {
            continue;
        };
        let path = format!("{prefix}/{text}");
        let meta = fs.metadata(dir, &name)?;
        match meta.kind {
            ObjectKind::Dir => walk(fs, &fs.open_dir(dir, &name)?, &path, listing)?,
            ObjectKind::File => listing.leaf(
                path_bytes(&path),
                Leaf::File {
                    executable: meta.permissions.bits() & 0o111 != 0,
                },
            ),
            ObjectKind::Symlink => listing.leaf(path_bytes(&path), Leaf::Link),
            ObjectKind::Other => {}
        }
    }
    Ok(())
}

/// What `home_plan` reads of the workspace at `workspace`.
///
/// # Errors
///
/// What the port refuses; a path that is not there is not listed.
pub fn listing<F: FsRead>(
    fs: &F,
    workspace: &Path,
    manifest: &Manifest,
) -> io::Result<WorkspaceListing> {
    let mut listing = WorkspaceListing::new();
    let mut reached = workspace::reach(fs, workspace)?;
    let root = reached
        .dirs
        .pop()
        .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
    for name in fs.read_dir(&root)? {
        let Some(text) = name.as_os_str().to_str() else {
            continue;
        };
        let home = text == home::HOME_TREE;
        let layer = text.starts_with("home.");
        if !(home || layer) || fs.metadata(&root, &name)?.kind != ObjectKind::Dir {
            continue;
        }
        if layer {
            listing.home_dir(path_bytes(text));
        }
        walk(fs, &fs.open_dir(&root, &name)?, text, &mut listing)?;
    }
    let wanted = home::wanted(manifest);
    for tree in &wanted.trees {
        let path = workspace.join(tree.as_str());
        if let Some((dir, name, kind)) = located(fs, &path)? {
            match kind {
                ObjectKind::Dir => {
                    walk(fs, &fs.open_dir(&dir, &name)?, tree.as_str(), &mut listing)?;
                }
                ObjectKind::File => {
                    let meta = fs.metadata(&dir, &name)?;
                    listing.leaf(
                        path_bytes(tree.as_str()),
                        Leaf::File {
                            executable: meta.permissions.bits() & 0o111 != 0,
                        },
                    );
                }
                ObjectKind::Symlink => listing.leaf(path_bytes(tree.as_str()), Leaf::Link),
                ObjectKind::Other => {}
            }
        }
    }
    for tree in &wanted.whole_trees {
        if let Some(kind) = classify_whole_source(fs, &root, tree)? {
            listing.whole_source(tree, kind);
        }
    }
    for script in &wanted.scripts {
        let path = workspace.join(script.as_str());
        if let Some((dir, name, ObjectKind::File)) = located(fs, &path)? {
            let bytes = fs.read(&dir, &name)?;
            let line = bytes
                .split(|byte| *byte == b'\n')
                .next()
                .unwrap_or_default();
            listing.script(script, line.to_vec());
        }
    }
    Ok(listing)
}

/// Whether something stands at `path`, links above it followed.
///
/// # Errors
///
/// What the port refuses.
pub fn there<F: FsRead>(fs: &F, path: &Path) -> io::Result<bool> {
    Ok(located(fs, path)?.is_some())
}

/// The directory holding `path`, its name and its kind, following links
/// above it; `None` when it is not there.
fn located<F: FsRead>(fs: &F, path: &Path) -> io::Result<Option<(F::Dir, Name, ObjectKind)>> {
    locate(fs, path, None)
}

/// A sibling may use the preceding source's pinned parent. Drop a miss
/// before opening the next chain; never retain an ancestor per source.
fn locate<F: FsRead>(
    fs: &F,
    path: &Path,
    previous: Option<(PathBuf, F::Dir)>,
) -> io::Result<Option<(F::Dir, Name, ObjectKind)>> {
    lookup(fs, path, |parent| {
        match previous.filter(|(path, _)| path == parent) {
            Some((_, dir)) => Ok(Some(dir)),
            None => workspace::reach(fs, parent).map(|mut reached| reached.dirs.pop()),
        }
    })
}

/// Follow the parent, but never the leaf. A non-directory on the way
/// means the path is absent; an error looking up the leaf is not hidden.
fn lookup<F: FsRead>(
    fs: &F,
    path: &Path,
    open: impl FnOnce(&Path) -> io::Result<Option<F::Dir>>,
) -> io::Result<Option<(F::Dir, Name, ObjectKind)>> {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Ok(None);
    };
    let dir = match open(parent) {
        Ok(Some(dir)) => dir,
        Ok(None) => return Ok(None),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    let name = Name::new(name)?;
    match fs.metadata(&dir, &name) {
        Ok(meta) => Ok(Some((dir, name, meta.kind))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

// ---- the generation a plan asks for ----------------------------------------

/// Classify the workspace path of a `{ link = "dir/", whole = true }` rule
/// without following symlink ancestors (#612).
fn classify_whole_source<F: FsRead>(
    fs: &F,
    workspace_root: &F::Dir,
    rel: &RelPath,
) -> io::Result<Option<WholeSource>> {
    let parts: Vec<&str> = rel.as_str().split('/').collect();
    let Some((leaf, parents)) = parts.split_last() else {
        return Ok(None);
    };
    let mut current: Option<F::Dir> = None;
    for part in parents {
        let parent = current.as_ref().unwrap_or(workspace_root);
        let name = Name::new(part)?;
        match fs.metadata(parent, &name) {
            Ok(meta) => match meta.kind {
                ObjectKind::Dir => current = Some(fs.open_dir(parent, &name)?),
                ObjectKind::Symlink => return Ok(Some(WholeSource::Symlink)),
                ObjectKind::File | ObjectKind::Other => return Ok(None),
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        }
    }
    let parent = current.as_ref().unwrap_or(workspace_root);
    let name = Name::new(leaf)?;
    match fs.metadata(parent, &name) {
        Ok(meta) => Ok(Some(match meta.kind {
            ObjectKind::Dir => WholeSource::Directory,
            ObjectKind::File => WholeSource::File,
            ObjectKind::Symlink => WholeSource::Symlink,
            ObjectKind::Other => WholeSource::Other,
        })),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// One entry of a filtered whole-directory tree staged into `store/` (#612).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WholeEntryKind {
    File { bytes: Vec<u8>, executable: bool },
    Link { target: String },
    EmptyDir,
}

/// One path and payload inside a whole-directory tree (#612).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WholeEntry {
    pub rel: String,
    pub kind: WholeEntryKind,
}

/// The content of an object of one entry, an external link's descriptor, or a
/// whole-directory tree (#612).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Body {
    File {
        bytes: Vec<u8>,
        executable: bool,
    },
    Link {
        target: PathBuf,
    },
    /// The descriptor of an external link (#613): a tree of two regular
    /// files, `kind` holding [`EXTERNAL_KIND`] and `target` the target's
    /// text, never a link and never a byte of the target.
    External {
        target: String,
    },
    /// A filtered workspace directory published as one shared read-only store
    /// tree (`{ link = "dir/", whole = true }`, #612).
    Tree {
        digest: Sha256,
        entries: Vec<WholeEntry>,
    },
}

impl Body {
    fn node(&self) -> Node {
        match self {
            Body::File { bytes, executable } => Node::File {
                executable: *executable,
                content: Sha256::of(bytes),
            },
            Body::Link { target } => Node::Link {
                target: target.as_os_str().as_encoded_bytes().to_vec(),
            },
            Body::External { target } => Node::File {
                executable: false,
                content: Sha256::of(target.as_bytes()),
            },
            Body::Tree { .. } => Node::EmptyDir,
        }
    }
}

/// The `kind` of an external link's descriptor.
pub const EXTERNAL_KIND: &[u8] = b"external-link-v1";

/// The digest of the descriptor of an external link to `target`: two
/// entries, which no object of one entry has (#613).
pub fn external_descriptor(target: &str) -> Sha256 {
    let file = |path: &str, bytes: &[u8]| crate::store::tree::Entry {
        path: path.as_bytes().to_vec(),
        node: Node::File {
            executable: false,
            content: Sha256::of(bytes),
        },
    };
    crate::store::tree::digest_of(vec![
        file("kind", EXTERNAL_KIND),
        file("target", target.as_bytes()),
    ])
}

/// An object stage publishes: the tree of one entry `name`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Publish {
    pub area: Area,
    pub name: Name,
    pub body: Body,
}

impl Publish {
    pub fn digest(&self) -> Sha256 {
        match &self.body {
            Body::External { target } => external_descriptor(target),
            Body::Tree { digest, .. } => *digest,
            Body::File { .. } | Body::Link { .. } => one(&self.name, self.body.node()),
        }
    }

    /// Where it is, below the state directory.
    pub fn path(&self) -> String {
        self.path_with_tree(self.digest())
    }

    fn path_with_tree(&self, tree: Sha256) -> String {
        let root = match self.area {
            Area::Shared => "store",
            Area::Private => "private",
        };
        if matches!(self.body, Body::External { .. } | Body::Tree { .. }) {
            return format!("{root}/{tree}");
        }
        entry_path(root, tree, &self.name)
    }
}

fn entry_path(root: &str, tree: Sha256, name: &Name) -> String {
    format!("{root}/{tree}/{}", name.as_os_str().to_string_lossy())
}

/// Kind of an entry copied out of a tool tree (`#711`), for `plan --json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolCopyKind {
    File,
    Executable,
    Symlink,
}

impl ToolCopyKind {
    pub fn word(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Executable => "executable",
            Self::Symlink => "symlink",
        }
    }
}

/// Provenance of a destination copied out of a tool tree (`#711`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCopyOrigin {
    pub kind: ToolCopyKind,
    /// Relative path inside the tool's tree.
    pub source: String,
    pub tool: String,
}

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
type CopyAliases = std::collections::BTreeMap<Sha256, Sha256>;

/// Read-only inputs to the same comparison as a full plan. No stage can
/// accept this in place of a `Planned` with captured publication bodies.
pub struct PreviewPlan {
    generation: Generation,
    aliases: CopyAliases,
    tool_copies: BTreeMap<String, ToolCopyOrigin>,
}

enum Payloads<'a> {
    Capture(&'a mut Vec<Publish>),
    Preview(&'a mut CopyAliases),
}

struct Scan<'a, D> {
    previous: Option<(PathBuf, D)>,
    payloads: Payloads<'a>,
}

fn file_tree(name: &Name, content: Sha256, executable: bool) -> Sha256 {
    one(
        name,
        Node::File {
            executable,
            content,
        },
    )
}

fn copy_aliases(planned: &Planned) -> CopyAliases {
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

fn admission(
    slot: &Slot,
    first: bool,
    live: &Live,
    takeover: bool,
    aliases: &CopyAliases,
) -> Option<(bool, Displaced)> {
    if slot.mode != Mode::Copy {
        return None;
    }
    let alternate = aliases.get(&slot.object)?;
    let Live::Node { object, perm } = live else {
        return None;
    };
    let object = generation::sha(object);
    let same = object == slot.object || object == *alternate;
    let private = kernel::copy_admission(first, same, takeover, *perm, slot.exec)?;
    Some((
        private,
        Displaced {
            object,
            perm: *perm,
        },
    ))
}

enum Opened<T> {
    File { file: T, executable: bool },
    Link(PathBuf),
}

/// Open once, whether the caller needs the bytes or just their digest.
fn open_source<F: FsRead>(
    fs: &F,
    path: &Path,
    previous: &mut Option<(PathBuf, F::Dir)>,
) -> io::Result<Opened<F::File>> {
    let Some((dir, name, kind)) = locate(fs, path, previous.take())? else {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("{} is not there", path.display()),
        ));
    };
    let body = match kind {
        ObjectKind::Symlink => Ok(Opened::Link(fs.read_link(&dir, &name)?)),
        ObjectKind::File => {
            let (file, meta) = fs.open_file_with_metadata(&dir, &name)?;
            Ok(Opened::File {
                file,
                executable: meta.permissions.bits() & 0o111 != 0,
            })
        }
        ObjectKind::Dir | ObjectKind::Other => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} is not a file", path.display()),
        )),
    }?;
    *previous = path.parent().map(|parent| (parent.to_owned(), dir));
    Ok(body)
}

/// Where a tool's tree is: its object in the store, or a `path:` tool's
/// working tree.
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

/// Every file and link below `dir`, by its path from it.
fn files<F: FsRead>(fs: &F, dir: &F::Dir, prefix: &str, out: &mut Vec<String>) -> io::Result<()> {
    for name in fs.read_dir(dir)? {
        let Some(text) = name.as_os_str().to_str() else {
            continue;
        };
        let path = if prefix.is_empty() {
            text.to_owned()
        } else {
            format!("{prefix}/{text}")
        };
        match fs.metadata(dir, &name)?.kind {
            ObjectKind::Dir => files(fs, &fs.open_dir(dir, &name)?, &path, out)?,
            ObjectKind::File | ObjectKind::Symlink => out.push(path),
            ObjectKind::Other => {}
        }
    }
    Ok(())
}

/// The path an entry of a tool names, together with its path relative to the
/// tool's root (empty for the root itself).
fn tool_path_with_rel<F: FsRead>(
    fs: &F,
    plan: &HomePlan,
    tool: &gripsack_manifest::names::ToolName,
    path: &ToolPath,
    state: &Path,
    workspace: &Path,
) -> io::Result<(PathBuf, String)> {
    let found = plan
        .tools
        .iter()
        .find(|resolved| resolved.name == *tool)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("no tool `{tool}`")))?;
    let root = tool_root(found, state, workspace)?;
    match path {
        ToolPath::Root => Ok((root, String::new())),
        ToolPath::Path(path) => Ok((root.join(path.as_str()), path.as_str().to_owned())),
        ToolPath::Glob(glob) => {
            let mut reached = workspace::reach(fs, &root)?;
            let dir = reached
                .dirs
                .pop()
                .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
            let mut all = Vec::new();
            files(fs, &dir, "", &mut all)?;
            let matched: Vec<&String> = all
                .iter()
                .filter(|path| home::matches(glob, path))
                .collect();
            match matched.as_slice() {
                [one] => Ok((root.join(one), (*one).clone())),
                _ => Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "`{glob}` matches {} entries of tool `{tool}`, not one",
                        matched.len()
                    ),
                )),
            }
        }
    }
}

/// The path an entry of a tool names: its root, an entry of it, or the one
/// entry its glob matches.
fn tool_path<F: FsRead>(
    fs: &F,
    plan: &HomePlan,
    tool: &gripsack_manifest::names::ToolName,
    path: &ToolPath,
    state: &Path,
    workspace: &Path,
) -> io::Result<PathBuf> {
    tool_path_with_rel(fs, plan, tool, path, state, workspace).map(|(full, _)| full)
}

/// The object a `{ tool }` link names: no live file equals it.
fn tool_object(target: &Path) -> Sha256 {
    let mut bytes = b"gripsack-tool\0".to_vec();
    bytes.extend_from_slice(target.as_os_str().as_encoded_bytes());
    Sha256::of(&bytes)
}

/// The path-link identity of a `mode: "whole"` directory link (#612): in its
/// own hash domain so no live one-leaf file digest ever collides with it.
fn whole_object(tree: Sha256) -> Sha256 {
    let mut bytes = b"gripsack-whole\0".to_vec();
    bytes.extend_from_slice(tree.as_bytes());
    Sha256::of(&bytes)
}

/// Open a workspace-relative real directory without following any symlink
/// ancestor (#612).
fn open_whole_source_dir<F: FsRead>(
    fs: &F,
    workspace: &Path,
    rel: &RelPath,
) -> Result<F::Dir, DeployError> {
    let mut reached = workspace::reach(fs, workspace)?;
    let mut dir = reached
        .dirs
        .pop()
        .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
    for part in rel.as_str().split('/') {
        let name = Name::new(part).map_err(io::Error::from)?;
        let meta = fs.metadata(&dir, &name)?;
        if meta.kind != ObjectKind::Dir {
            return Err(DeployError::Io(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("`{rel}` is not a real directory inside the workspace"),
            )));
        }
        dir = fs.open_dir(&dir, &name)?;
    }
    Ok(dir)
}

/// Walk, filter, validate, and hash a whole-directory source tree (#612).
/// Never follows symlinks; validates internal relative symlinks against the
/// filtered tree before returning.
fn read_whole_tree<F: FsRead>(
    fs: &F,
    workspace: &Path,
    state: &Path,
    destination: &str,
    rel: &RelPath,
    exclude: &[Glob],
    capture: bool,
) -> Result<(Sha256, Vec<WholeEntry>), DeployError> {
    let source_path = workspace.join(rel.as_str());
    if source_path.starts_with(state) || state.starts_with(&source_path) {
        return Err(DeployError::Inside(destination.to_owned()));
    }
    let root = open_whole_source_dir(fs, workspace, rel)?;
    let mut tree_entries = Vec::new();
    let mut payload = Vec::new();
    let mut kept_files = BTreeSet::new();
    let mut kept_dirs = BTreeSet::new();
    kept_dirs.insert(String::new());
    let mut kept_links = BTreeMap::new();

    #[expect(
        clippy::too_many_arguments,
        reason = "confined recursive walker collecting filtered tree entries, payload, and symlink validation sets"
    )]
    fn walk_whole<F: FsRead>(
        fs: &F,
        dir: &F::Dir,
        source_root: &Path,
        state: &Path,
        destination: &str,
        source_label: &str,
        prefix: &str,
        exclude: &[Glob],
        capture: bool,
        tree_entries: &mut Vec<crate::store::tree::Entry>,
        payload: &mut Vec<WholeEntry>,
        kept_files: &mut BTreeSet<String>,
        kept_dirs: &mut BTreeSet<String>,
        kept_links: &mut BTreeMap<String, String>,
    ) -> Result<(), DeployError> {
        for name in fs.read_dir(dir)? {
            let Some(text) = name.as_os_str().to_str() else {
                return Err(DeployError::InvalidWholePath {
                    source: source_label.to_owned(),
                    why: format!("entry `{name:?}` is not valid UTF-8"),
                });
            };
            if text.is_empty() || text.chars().any(char::is_control) {
                return Err(DeployError::InvalidWholePath {
                    source: source_label.to_owned(),
                    why: format!("entry `{text:?}` contains a control character"),
                });
            }
            let rel = if prefix.is_empty() {
                text.to_owned()
            } else {
                format!("{prefix}/{text}")
            };
            if exclude.iter().any(|glob| home::matches(glob, &rel)) {
                continue;
            }
            let full = source_root.join(&rel);
            if full.starts_with(state) || state.starts_with(&full) {
                return Err(DeployError::Inside(destination.to_owned()));
            }
            let meta = fs.metadata(dir, &name)?;
            match meta.kind {
                ObjectKind::Dir => {
                    let sub = fs.open_dir(dir, &name)?;
                    let before = tree_entries.len();
                    walk_whole(
                        fs,
                        &sub,
                        source_root,
                        state,
                        destination,
                        source_label,
                        &rel,
                        exclude,
                        capture,
                        tree_entries,
                        payload,
                        kept_files,
                        kept_dirs,
                        kept_links,
                    )?;
                    kept_dirs.insert(rel.clone());
                    if tree_entries.len() == before {
                        tree_entries.push(crate::store::tree::Entry {
                            path: rel.as_bytes().to_vec(),
                            node: Node::EmptyDir,
                        });
                        if capture {
                            payload.push(WholeEntry {
                                rel,
                                kind: WholeEntryKind::EmptyDir,
                            });
                        }
                    }
                }
                ObjectKind::File => {
                    let (file, meta) = fs.open_file_with_metadata(dir, &name)?;
                    let executable = meta.permissions.bits() & 0o111 != 0;
                    let content = if capture {
                        let bytes = fs.read_file(&file)?;
                        let content = Sha256::of(&bytes);
                        payload.push(WholeEntry {
                            rel: rel.clone(),
                            kind: WholeEntryKind::File { bytes, executable },
                        });
                        content
                    } else {
                        Sha256::of_file(fs, &file)?
                    };
                    tree_entries.push(crate::store::tree::Entry {
                        path: rel.as_bytes().to_vec(),
                        node: Node::File {
                            executable,
                            content,
                        },
                    });
                    kept_files.insert(rel);
                }
                ObjectKind::Symlink => {
                    let raw_target = fs.read_link(dir, &name)?;
                    let Some(target) = raw_target.to_str() else {
                        return Err(DeployError::InvalidWholePath {
                            source: source_label.to_owned(),
                            why: format!("symlink `{rel}` target is not valid UTF-8"),
                        });
                    };
                    if target.is_empty() || target.chars().any(char::is_control) {
                        return Err(DeployError::UnsafeWholeTree {
                            source: source_label.to_owned(),
                            why: format!(
                                "symlink `{rel}` has an empty or control-character target"
                            ),
                        });
                    }
                    if target.starts_with('/') {
                        return Err(DeployError::UnsafeWholeTree {
                            source: source_label.to_owned(),
                            why: format!("symlink `{rel}` points to absolute path `{target}`"),
                        });
                    }
                    kept_links.insert(rel.clone(), target.to_owned());
                    tree_entries.push(crate::store::tree::Entry {
                        path: rel.as_bytes().to_vec(),
                        node: Node::Link {
                            target: target.as_bytes().to_vec(),
                        },
                    });
                    if capture {
                        payload.push(WholeEntry {
                            rel,
                            kind: WholeEntryKind::Link {
                                target: target.to_owned(),
                            },
                        });
                    }
                }
                ObjectKind::Other => {
                    return Err(DeployError::NotAFile(format!("{source_label}/{rel}")));
                }
            }
        }
        Ok(())
    }

    walk_whole(
        fs,
        &root,
        &source_path,
        state,
        destination,
        rel.as_str(),
        "",
        exclude,
        capture,
        &mut tree_entries,
        &mut payload,
        &mut kept_files,
        &mut kept_dirs,
        &mut kept_links,
    )?;
    verify_whole_symlinks(rel.as_str(), &kept_files, &kept_dirs, &kept_links)?;
    let digest = crate::store::tree::digest_of(tree_entries);
    Ok((digest, payload))
}

/// Verify every kept symlink resolves within the filtered tree without
/// escaping, cycling, or targeting an absent/excluded entry (#612).
fn verify_whole_symlinks(
    source_label: &str,
    kept_files: &BTreeSet<String>,
    kept_dirs: &BTreeSet<String>,
    kept_links: &BTreeMap<String, String>,
) -> Result<(), DeployError> {
    const MAX_HOPS: usize = 40;
    for (start_rel, start_target) in kept_links {
        let mut stack: Vec<String> = match start_rel.rsplit_once('/') {
            Some((parent, _)) => parent.split('/').map(str::to_owned).collect(),
            None => Vec::new(),
        };
        let mut pending: VecDeque<String> = start_target.split('/').map(str::to_owned).collect();
        let mut hops = 0usize;
        while let Some(part) = pending.pop_front() {
            if part.is_empty() || part == "." {
                continue;
            }
            if part == ".." {
                if stack.pop().is_none() {
                    return Err(DeployError::UnsafeWholeTree {
                        source: source_label.to_owned(),
                        why: format!(
                            "symlink `{start_rel}` -> `{start_target}` escapes the directory"
                        ),
                    });
                }
                continue;
            }
            stack.push(part);
            let current = stack.join("/");
            if let Some(next_target) = kept_links.get(&current) {
                hops = hops.saturating_add(1);
                if hops > MAX_HOPS {
                    return Err(DeployError::UnsafeWholeTree {
                        source: source_label.to_owned(),
                        why: format!(
                            "symlink `{start_rel}` -> `{start_target}` forms a cycle or exceeds link depth"
                        ),
                    });
                }
                if next_target.starts_with('/') {
                    return Err(DeployError::UnsafeWholeTree {
                        source: source_label.to_owned(),
                        why: format!("symlink `{current}` points to absolute path `{next_target}`"),
                    });
                }
                stack.pop();
                for piece in next_target.split('/').rev() {
                    pending.push_front(piece.to_owned());
                }
            }
        }
        let resolved = stack.join("/");
        if !kept_files.contains(&resolved) && !kept_dirs.contains(&resolved) {
            return Err(DeployError::UnsafeWholeTree {
                source: source_label.to_owned(),
                why: format!(
                    "symlink `{start_rel}` -> `{start_target}` does not resolve inside the filtered directory"
                ),
            });
        }
    }
    Ok(())
}

/// Cross-generation whole-directory link overlap guard (`DEP-52`, `#612`):
/// calls Ring 0 `gripsack_kernel::deploy::whole_overlap` on `(from, to)` and
/// refuses with `E0518` before staging or switching `current`.
pub(crate) fn check_whole_overlap(
    from: Option<&Generation>,
    to: &Generation,
) -> Result<(), DeployError> {
    let Some(from) = from else {
        return Ok(());
    };
    let from_whole: Vec<Vec<u8>> = from
        .slots
        .iter()
        .filter(|s| s.mode == Mode::Whole)
        .map(|s| s.destination.as_bytes().to_vec())
        .collect();
    let from_all: Vec<Vec<u8>> = from
        .slots
        .iter()
        .map(|s| s.destination.as_bytes().to_vec())
        .collect();
    let to_whole: Vec<Vec<u8>> = to
        .slots
        .iter()
        .filter(|s| s.mode == Mode::Whole)
        .map(|s| s.destination.as_bytes().to_vec())
        .collect();
    let to_all: Vec<Vec<u8>> = to
        .slots
        .iter()
        .map(|s| s.destination.as_bytes().to_vec())
        .collect();
    if !kernel::whole_overlap(&from_whole, &from_all, &to_whole, &to_all) {
        return Ok(());
    }
    for root in from.slots.iter().filter(|s| s.mode == Mode::Whole) {
        let prefix = format!("{}/", root.destination.to_ascii_lowercase());
        if let Some(child) = to
            .slots
            .iter()
            .find(|s| s.destination.to_ascii_lowercase().starts_with(&prefix))
        {
            return Err(DeployError::WholeOverlap {
                whole: root.destination.clone(),
                nested: child.destination.clone(),
                from_whole: true,
            });
        }
    }
    for root in to.slots.iter().filter(|s| s.mode == Mode::Whole) {
        let prefix = format!("{}/", root.destination.to_ascii_lowercase());
        if let Some(child) = from
            .slots
            .iter()
            .find(|s| s.destination.to_ascii_lowercase().starts_with(&prefix))
        {
            return Err(DeployError::WholeOverlap {
                whole: root.destination.clone(),
                nested: child.destination.clone(),
                from_whole: false,
            });
        }
    }
    Err(DeployError::WholeOverlap {
        whole: String::new(),
        nested: String::new(),
        from_whole: false,
    })
}

fn mode(mode: home::Mode) -> Mode {
    match mode {
        home::Mode::Link => Mode::Link,
        home::Mode::Copy => Mode::Copy,
        home::Mode::Block => Mode::Block,
    }
}

/// Identify a link or copy from one open source. Only a publishing plan
/// needs the bytes; a preview needs the opposite executable bit for copies.
fn entry<F: FsRead>(
    fs: &F,
    opened: Opened<F::File>,
    name: &Name,
    slot: &mut Slot,
    payloads: &mut Payloads<'_>,
) -> io::Result<Option<Body>> {
    let body = match opened {
        Opened::Link(target) => Body::Link { target },
        Opened::File { file, executable } => {
            slot.exec = executable;
            if let Payloads::Preview(aliases) = payloads {
                let content = Sha256::of_file(fs, &file)?;
                slot.object = file_tree(name, content, executable);
                if slot.mode == Mode::Copy {
                    aliases.insert(slot.object, file_tree(name, content, !executable));
                }
                return Ok(None);
            }
            Body::File {
                bytes: fs.read_file(&file)?,
                executable,
            }
        }
    };
    slot.object = one(name, body.node());
    Ok(Some(body))
}

/// Expand a `{ tool = "NAME", as = "copy" }` entry into one or more ordinary
/// `Mode::Copy` slots (`#711`): single file/symlink or recursively expanded
/// directory tree with `exclude` filtering and case-fold clash detection (`E0129`).
fn tool_copy_slots<F: FsRead>(
    fs: &F,
    plan: &HomePlan,
    at: &DestinationPlan,
    scan: &mut Scan<'_, F::Dir>,
    state: &Path,
    workspace: &Path,
) -> Result<Vec<(Slot, Option<Publish>, ToolCopyOrigin)>, DeployError> {
    let Content::Tool {
        tool,
        path,
        exclude,
    } = &at.content
    else {
        return Ok(Vec::new());
    };
    let dest_root = at.destination.as_str();
    let (resolved, rel_base) =
        tool_path_with_rel(fs, plan, tool, path, state, workspace).map_err(|error| {
            DeployError::ToolCopySource {
                tool: tool.to_string(),
                why: error.to_string(),
            }
        })?;
    let Some((dir, leaf_name, kind)) = located(fs, &resolved)? else {
        return Err(DeployError::ToolCopySource {
            tool: tool.to_string(),
            why: format!("`{}` does not exist in tool `{tool}`", rel_base),
        });
    };

    let stage_one = |source_path: &Path,
                     dest: String,
                     rel_in_tool: String,
                     scan: &mut Scan<'_, F::Dir>|
     -> Result<(Slot, Option<Publish>, ToolCopyOrigin), DeployError> {
        let final_name = dest
            .rsplit('/')
            .next()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, dest.clone()))?;
        let name = Name::new(final_name).map_err(io::Error::from)?;
        let mut slot = Slot {
            destination: dest,
            mode: Mode::Copy,
            object: Sha256::of(b""),
            exec: false,
            private: false,
            displaced: None,
            command: false,
            source: None,
            external_target: None,
        };
        let opened = open_source(fs, source_path, &mut scan.previous)?;
        let copy_kind = match &opened {
            Opened::Link(_) => ToolCopyKind::Symlink,
            Opened::File {
                executable: true, ..
            } => ToolCopyKind::Executable,
            Opened::File {
                executable: false, ..
            } => ToolCopyKind::File,
        };
        let body = entry(fs, opened, &name, &mut slot, &mut scan.payloads)?;
        let publish = body.map(|body| Publish {
            area: Area::Private,
            name,
            body,
        });
        let origin = ToolCopyOrigin {
            kind: copy_kind,
            source: rel_in_tool,
            tool: tool.to_string(),
        };
        Ok((slot, publish, origin))
    };

    match kind {
        ObjectKind::File | ObjectKind::Symlink => {
            let one = stage_one(&resolved, dest_root.to_owned(), rel_base, scan)?;
            Ok(vec![one])
        }
        ObjectKind::Dir => {
            let sub_dir = fs.open_dir(&dir, &leaf_name)?;
            let mut all = Vec::new();
            files(fs, &sub_dir, "", &mut all)?;
            all.sort();
            let mut folded: BTreeMap<String, String> = BTreeMap::new();
            let mut kept = Vec::new();
            for below in all {
                if home::is_excluded(exclude, &below) {
                    continue;
                }
                let dest = format!("{dest_root}/{below}");
                let key = dest.to_ascii_lowercase();
                if let Some(previous) = folded.insert(key, below.clone()) {
                    return Err(DeployError::ToolCopyClash {
                        tool: tool.to_string(),
                        first: previous,
                        second: below,
                    });
                }
                kept.push((below, dest));
            }
            if kept.is_empty() {
                return Err(DeployError::ToolCopySource {
                    tool: tool.to_string(),
                    why: format!("`{dest_root}` matched no files in tool `{tool}`"),
                });
            }
            let mut out = Vec::with_capacity(kept.len());
            for (below, dest) in kept {
                let source_path = resolved.join(&below);
                let rel_in_tool = if rel_base.is_empty() {
                    below
                } else {
                    format!("{rel_base}/{below}")
                };
                out.push(stage_one(&source_path, dest, rel_in_tool, scan)?);
            }
            Ok(out)
        }
        ObjectKind::Other => Err(DeployError::NotAFile(dest_root.to_owned())),
    }
}

/// One destination of the plan, and what it publishes.
fn destination<F: FsRead>(
    fs: &F,
    plan: &HomePlan,
    at: &DestinationPlan,
    scan: &mut Scan<'_, F::Dir>,
    state: &Path,
    home: &Path,
    workspace: &Path,
) -> Result<(Slot, Option<Publish>), DeployError> {
    let text = at.destination.as_str();
    let final_name = text
        .rsplit('/')
        .next()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, text.to_owned()))?;
    let name = Name::new(final_name).map_err(io::Error::from)?;
    let mode = mode(at.mode);
    let mut slot = Slot {
        destination: text.to_owned(),
        mode,
        object: Sha256::of(b""),
        exec: false,
        private: false,
        displaced: None,
        // In a command directory a command is a plain link slot, served
        // at its path, as a 1.0 reader serves it too (#610).
        command: at.command && plan.bin.is_none(),
        source: None,
        external_target: None,
    };
    let source_path = match &at.content {
        Content::File { path, .. } => workspace.join(path.as_str()),
        Content::WholeTree { path, exclude } => {
            let capture = matches!(scan.payloads, Payloads::Capture(_));
            let (tree_digest, entries) =
                read_whole_tree(fs, workspace, state, text, path, exclude, capture)?;
            slot.mode = Mode::Whole;
            slot.object = whole_object(tree_digest);
            slot.source = Some(
                state
                    .join("store")
                    .join(tree_digest.to_string())
                    .to_string_lossy()
                    .into_owned(),
            );
            let publish = capture.then_some(Publish {
                area: Area::Shared,
                name,
                body: Body::Tree {
                    digest: tree_digest,
                    entries,
                },
            });
            return Ok((slot, publish));
        }
        Content::Tool { tool, path, .. } => tool_path(fs, plan, tool, path, state, workspace)?,
        Content::External { target } => {
            external(&at.destination, target.as_str(), home, state)?;
            let publish = Publish {
                area: Area::Shared,
                name,
                body: Body::External {
                    target: target.as_str().to_owned(),
                },
            };
            slot.object = publish.digest();
            slot.source = Some(
                state
                    .join(publish.path_with_tree(slot.object))
                    .to_string_lossy()
                    .into_owned(),
            );
            slot.external_target = Some(target.as_str().to_owned());
            return Ok((slot, Some(publish)));
        }
        Content::Launcher {
            command, launcher, ..
        } => {
            let verify = matches!(scan.payloads, Payloads::Capture(_));
            let (bytes, digest) = crate::env::launcher::build_script(
                fs,
                command,
                launcher,
                &plan.tools,
                state,
                workspace,
                verify,
            )
            .map_err(|why| DeployError::Launcher {
                command: command.to_string(),
                why,
            })?;
            slot.object = digest;
            slot.exec = true;
            slot.source = Some(
                state
                    .join(entry_path("store", digest, &name))
                    .to_string_lossy()
                    .into_owned(),
            );
            let publish = matches!(scan.payloads, Payloads::Capture(_)).then_some(Publish {
                area: Area::Shared,
                name,
                body: Body::File {
                    bytes,
                    executable: true,
                },
            });
            return Ok((slot, publish));
        }
    };
    let tool_link = matches!(at.content, Content::Tool { .. }) && mode == Mode::Link;
    if tool_link {
        slot.object = tool_object(&source_path);
        slot.source = Some(source_path.to_string_lossy().into_owned());
        return Ok((slot, None));
    }
    let opened = open_source(fs, &source_path, &mut scan.previous)?;
    let publish = match mode {
        Mode::Link | Mode::Whole | Mode::Copy => {
            let body = entry(fs, opened, &name, &mut slot, &mut scan.payloads)?;
            if mode.is_link() {
                slot.source = Some(
                    state
                        .join(entry_path("store", slot.object, &name))
                        .to_string_lossy()
                        .into_owned(),
                );
            }
            let Some(body) = body else {
                return Ok((slot, None));
            };
            Publish {
                area: if mode.is_link() {
                    Area::Shared
                } else {
                    Area::Private
                },
                name,
                body,
            }
        }
        Mode::Block => {
            let Opened::File { file, .. } = opened else {
                return Err(DeployError::Io(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("the block of `{text}` comes from a link"),
                )));
            };
            let bytes = fs.read_file(&file)?;
            slot.object = block_digest(&bytes);
            let publish = Publish {
                area: Area::Private,
                name,
                body: Body::File {
                    bytes,
                    executable: false,
                },
            };
            slot.source = Some(publish.path());
            publish
        }
    };
    // `deploy::area` is canonical (PRIV-2): only a link is shared.
    debug_assert!(
        (publish.area == Area::Shared)
            == matches!(kernel::area(mode.kernel()), kernel::Area::Shared)
    );
    Ok((slot, Some(publish)))
}

/// `E0516`: an external link's target that is its own destination, or a
/// path under the state directory, as written: an external link is not a
/// store pin. Nothing is resolved (#613).
fn external(
    destination: &gripsack_manifest::names::Destination,
    target: &str,
    home: &Path,
    state: &Path,
) -> Result<(), DeployError> {
    let at = match destination.under_home() {
        Some(rest) => home.join(rest),
        None => PathBuf::from(destination.as_str()),
    };
    let target_path = Path::new(target);
    if target_path == at {
        return Err(DeployError::ExternalTarget {
            destination: destination.to_string(),
            target: target.to_owned(),
            why: "it is the link itself",
        });
    }
    if target_path.starts_with(state) {
        return Err(DeployError::ExternalTarget {
            destination: destination.to_string(),
            target: target.to_owned(),
            why: "it is inside the state directory, which Gripsack manages",
        });
    }
    Ok(())
}

/// Whether `path` is an executable file of this machine, following links.
fn executable<F: FsRead>(fs: &F, path: &Path) -> io::Result<bool> {
    let mut path = path.to_path_buf();
    for _ in 0..40 {
        let Some((dir, name, kind)) = located(fs, &path)? else {
            return Ok(false);
        };
        match kind {
            ObjectKind::Symlink => {
                let target = fs.read_link(&dir, &name)?;
                path = path
                    .parent()
                    .map_or(target.clone(), |parent| parent.join(&target));
            }
            ObjectKind::File => {
                return Ok(fs.metadata(&dir, &name)?.permissions.bits() & 0o111 != 0);
            }
            ObjectKind::Dir | ObjectKind::Other => return Ok(false),
        }
    }
    Ok(false)
}

/// The generation `plan` asks for, read from the workspace and the store.
///
/// # Errors
///
/// `E0513` for a hook whose program is the machine's and is not an
/// executable file here; `E0509` when a source cannot be read.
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
    let mut slots = Vec::new();
    let mut tool_copies = BTreeMap::new();
    let mut scan = Scan {
        previous: None,
        payloads,
    };
    for at in &plan.destinations {
        if matches!(at.content, Content::Tool { .. }) && at.mode == home::Mode::Copy {
            let expanded = tool_copy_slots(fs, plan, at, &mut scan, state, workspace)?;
            for (slot, object, origin) in expanded {
                tool_copies.insert(slot.destination.clone(), origin);
                slots.push(slot);
                if let Payloads::Capture(publish) = &mut scan.payloads {
                    publish.extend(object);
                }
            }
            continue;
        }
        let (slot, object) = destination(fs, plan, at, &mut scan, state, home, workspace)?;
        slots.push(slot);
        if let Payloads::Capture(publish) = &mut scan.payloads {
            publish.extend(object);
        }
    }
    drop(scan.previous);
    slots.sort_by(|a, b| a.destination.cmp(&b.destination));
    let workspace_cache = WorkspaceCache::scan(fs, workspace, state, &plan.hooks)?;
    let mut hook_ctx = HookBuildContext {
        plan,
        slots: &slots,
        state,
        home,
        workspace,
        workspace_cache: &workspace_cache,
        tool_cache: ToolCache::default(),
        hook_digests: BTreeMap::new(),
    };
    let mut hooks = Vec::with_capacity(plan.hooks.len());
    for hook in &plan.hooks {
        let script_path = workspace.join(hook.script.as_str());
        let Opened::File { file, .. } = open_source(fs, &script_path, &mut None)? else {
            return Err(DeployError::Io(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("the script of hook `{}` is a link", hook.name),
            )));
        };
        let bytes = fs.read_file(&file)?;
        drop(file);
        let script_name = Name::new(
            script_path
                .file_name()
                .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?,
        )
        .map_err(io::Error::from)?;
        let script = Publish {
            area: Area::Private,
            name: script_name,
            body: Body::File {
                bytes,
                executable: false,
            },
        };
        let (program, argument, machine) = match &hook.interpreter {
            Interpreter::Environment { tool, path } => (
                hook_ctx
                    .tool_cache
                    .resolve_one(
                        fs,
                        plan,
                        tool,
                        &ToolPath::Path(path.clone()),
                        state,
                        workspace,
                    )?
                    .host_path
                    .to_string_lossy()
                    .into_owned(),
                None,
                false,
            ),
            Interpreter::Launcher {
                command, launcher, ..
            } => {
                let verify = matches!(scan.payloads, Payloads::Capture(_));
                let (bytes, digest) = crate::env::launcher::build_script(
                    fs,
                    command,
                    launcher,
                    &plan.tools,
                    state,
                    workspace,
                    verify,
                )
                .map_err(|why| DeployError::Launcher {
                    command: command.to_string(),
                    why,
                })?;
                let cmd_name = Name::new(command.as_str()).map_err(io::Error::from)?;
                let program = state
                    .join(entry_path("store", digest, &cmd_name))
                    .to_string_lossy()
                    .into_owned();
                if let Payloads::Capture(publish) = &mut scan.payloads {
                    publish.push(Publish {
                        area: Area::Shared,
                        name: cmd_name,
                        body: Body::File {
                            bytes,
                            executable: true,
                        },
                    });
                }
                (program, None, false)
            }
            Interpreter::Machine { program, argument } => {
                if !executable(fs, Path::new(program))? {
                    return Err(DeployError::NoInterpreter {
                        hook: hook.name.to_string(),
                        program: program.clone(),
                    });
                }
                (program.clone(), argument.clone(), true)
            }
        };
        let tree = script.digest();
        let computed = inputs::compute_hook(fs, &mut hook_ctx, hook, tree).map_err(|error| {
            DeployError::Io(io::Error::new(
                error.kind(),
                format!("hook `{}`: {error}", hook.name),
            ))
        })?;
        hooks.push(Hook {
            name: hook.name.to_string(),
            digest: computed.digest,
            atoms: computed.atoms,
            after: hook.predecessors.iter().map(ToString::to_string).collect(),
            script: script.path_with_tree(tree),
            program,
            argument,
            machine,
            env: computed.env,
        });
        if let Payloads::Capture(publish) = &mut scan.payloads {
            publish.push(script);
        }
    }
    let mut tool_links_map: BTreeMap<String, PathBuf> = BTreeMap::new();
    let current_tools = state.join("current").join("tools");
    let mut resolved_vars: Vec<(String, String, bool)> = Vec::with_capacity(plan.vars.len());
    for (name, value) in plan.vars.iter() {
        let var = name.to_string();
        match value {
            EnvValue::Literal(text) => resolved_vars.push((var, text.clone(), false)),
            EnvValue::UnderHome(rest) => resolved_vars.push((var, rest.clone(), true)),
            EnvValue::Tool { tool, path } => {
                let (tool_root, _, rel) = crate::env::prepare::resolve_tool_entry(
                    fs,
                    &plan.tools,
                    &tool.value,
                    path.as_ref(),
                    state,
                    workspace,
                )
                .map_err(|why| DeployError::EnvValue {
                    var: var.clone(),
                    why,
                })?;
                tool_links_map.insert(tool.value.to_string(), tool_root);
                let base = current_tools.join(tool.value.as_str());
                let full = if rel.is_empty() {
                    base
                } else {
                    base.join(&rel)
                };
                resolved_vars.push((var, full.to_string_lossy().into_owned(), false));
            }
            EnvValue::List(parts) => {
                let mut joined = Vec::with_capacity(parts.len());
                for part in parts {
                    let member = match part {
                        EnvPart::Literal(text) => text.clone(),
                        EnvPart::UnderHome(rest) => home.join(rest).to_string_lossy().into_owned(),
                        EnvPart::Tool { tool, path } => {
                            let (tool_root, _, rel) = crate::env::prepare::resolve_tool_entry(
                                fs,
                                &plan.tools,
                                &tool.value,
                                path.as_ref(),
                                state,
                                workspace,
                            )
                            .map_err(|why| DeployError::EnvValue {
                                var: var.clone(),
                                why,
                            })?;
                            tool_links_map.insert(tool.value.to_string(), tool_root);
                            let base = current_tools.join(tool.value.as_str());
                            let full = if rel.is_empty() {
                                base
                            } else {
                                base.join(&rel)
                            };
                            full.to_string_lossy().into_owned()
                        }
                    };
                    if member.contains(':') {
                        return Err(DeployError::EnvValue {
                            var,
                            why: format!("resolved list member `{member}` contains `:`"),
                        });
                    }
                    joined.push(member);
                }
                resolved_vars.push((var, joined.join(":"), false));
            }
        }
    }
    let tool_links: Vec<(String, PathBuf)> = tool_links_map.into_iter().collect();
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
            vars: resolved_vars,
            hooks,
            bin: plan.bin.as_ref().map(ToString::to_string),
            slots,
        },
        tool_copies,
        tool_links,
    })
}

// ---- observing and deciding ------------------------------------------------

/// What `--take-over` consents to: every drifted destination, or these.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Consent {
    pub all: bool,
    /// Destinations as the manifest writes them, or absolute paths.
    pub paths: Vec<String>,
}

impl Consent {
    fn covers(&self, place: &Place, destination: &str) -> bool {
        self.all
            || self
                .paths
                .iter()
                .any(|path| path == destination || Path::new(path) == place.path)
    }
}

/// A destination where a foreign object stands and nothing consented.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drifted {
    pub destination: String,
    pub path: PathBuf,
    /// What stands there has the entry's bytes, or its link's target, and
    /// differs only by the executable or the private bit (D-0037).
    pub bits_only: bool,
}

/// What a destination is decided to need, as `plan` and `status` show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decided {
    pub destination: String,
    pub mode: Mode,
    pub action: Action,
    /// Whether the current generation already manages this destination
    /// (`false` distinguishes a foreign unmanaged occupant from drift, `#325`).
    pub managed: bool,
    /// A managed link whose live occupant is now a regular file (`#325`).
    pub link_replaced_by_file: bool,
    /// Whether the destination sits on a filesystem without permission bits
    /// (recorded or unprobed; `#325`, `#416`).
    pub best_effort: bool,
    /// Observed mode and entry's default mode, not a filesystem diagnosis.
    pub modes: Option<(u16, u16)>,
    /// The destination's directory may keep no permission bits and `plan`,
    /// which writes nothing, could not probe it; the action differs by
    /// whether it does. `action` is the one `apply` takes where it keeps
    /// none: files compared by their bytes.
    pub unprobed: bool,
    /// Present for a destination copied out of a tool tree (`#711`).
    pub tool_copy: Option<ToolCopyOrigin>,
    /// True when `action` is `Nothing` and the object behind a stable link
    /// differs from the current generation (`#793`).
    pub content_changed: bool,
}

/// One reason a new generation (or rollback) differs from the current one
/// (`docs/rfcs/2026-12-18-plan-reasons-and-rollback-preview.md`, `#793`, `#794`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    /// A destination whose action is `nothing` and whose object differs.
    Content { destination: String, mode: Mode },
    /// A command link whose tool's tree differs.
    Command { command: String, tool: String },
    /// A tool whose tree differs and that no listed `Command` belongs to.
    Tool(String),
    /// A hook added, removed, or whose retained record differs.
    Hook(String),
    /// An environment variable added, removed, or changed (never its value).
    Env(String),
    /// The generation is for a different environment than the current one.
    Environment { from: String, to: String },
    /// The download mirror rules differ.
    Mirrors,
    /// The command directory differs.
    Bin,
    /// Something else in the generation record differs.
    Record,
}

/// What `grip plan` shows: every destination with its action, whether the
/// manifest equals the current one, the reasons for a new generation, and the
/// hooks that are due.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preview {
    pub env: Option<String>,
    pub decided: Vec<Decided>,
    pub same: bool,
    pub pending: bool,
    /// The current generation lacks at least one deployable store object (`#575`).
    pub missing_objects: bool,
    pub due: Vec<DueHook>,
    /// The directories where a file reads `0777`, as on a filesystem that
    /// keeps no permission bits: `apply` probes them, `plan` cannot.
    pub unprobed: Vec<PathBuf>,
    /// Ordered reasons why `to` differs from the current generation (`#793`).
    pub reasons: Vec<Reason>,
}

/// Result of `grip plan --rollback [N]` (`#794`): read-only preview against a
/// retained generation without opening the workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RollbackPreview {
    /// Current generation number, if settled or converging.
    pub from: Option<u64>,
    /// Target generation number to roll back to.
    pub target: u64,
    pub preview: Preview,
}

impl Preview {
    /// An `apply` would do nothing (`plan --check`, D-0035). A destination
    /// whose action depends on a probe `plan` cannot make is a difference:
    /// the answer is "nothing" only when it is certain.
    pub fn nothing(&self) -> bool {
        self.same
            && !self.pending
            && !self.missing_objects
            && self.due.is_empty()
            && self
                .decided
                .iter()
                .all(|decided| matches!(decided.action, Action::Nothing) && !decided.unprobed)
    }
}

/// The place of a slot.
fn place(slot: &Slot, home: &Path, state: &Path) -> io::Result<Place> {
    let served = slot
        .served()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, slot.destination.clone()))?;
    Place::new(home, state, &slot.destination, &served)
}

/// The destination observed as `slot` sees it.
fn seen<F: Fs>(
    fs: &F,
    dirs: &Directories<F::Dir>,
    place: &Place,
    slot: &Slot,
) -> io::Result<(Live, Bits)> {
    let Some((dir, resolved)) = dirs.reach(fs, &place.parent)? else {
        return Ok((Live::Absent, Bits::Kept));
    };
    let bits = dirs.bits(
        fs,
        &dir,
        &resolved,
        &[&place.name],
        Some((slot.exec, slot.private)),
    )?;
    Ok((
        observe::live(fs, &dir, place, slot.mode.kernel(), bits)?,
        bits,
    ))
}

struct ReadObserved {
    live: Live,
    modeless: Option<(Live, PathBuf)>,
    regular_file: bool,
}

/// The same, through `FsRead` alone: as observed, and, when a file there
/// reads `0777` (the read-only half of `apply`'s probe), also as `apply`
/// observes it where the filesystem keeps no permission bits; and the
/// directory, resolved, when it is in doubt; plus whether the live occupant
/// is a regular file (`#325`).
fn seen_read<F: FsRead>(
    fs: &F,
    dirs: &Directories<F::Dir>,
    place: &Place,
    slot: &Slot,
) -> io::Result<ReadObserved> {
    let Some((dir, resolved)) = dirs.reach(fs, &place.parent)? else {
        return Ok(ReadObserved {
            live: Live::Absent,
            modeless: None,
            regular_file: false,
        });
    };
    let regular_file = match fs.metadata(&dir, &place.name) {
        Ok(meta) => meta.kind == ObjectKind::File,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(error),
    };
    let mode = slot.mode.kernel();
    let live = observe::live(fs, &dir, place, mode, Bits::Kept)?;
    if !observe::suspect(fs, &dir, &[&place.name, &place.temporary])? {
        return Ok(ReadObserved {
            live,
            modeless: None,
            regular_file,
        });
    }
    let bits = Bits::Entry {
        exec: slot.exec,
        private: slot.private,
    };
    let modeless = observe::live(fs, &dir, place, mode, bits)?;
    Ok(ReadObserved {
        live,
        modeless: Some((modeless, resolved)),
        regular_file,
    })
}

/// The action and the slot `plan` shows for one destination of the plan,
/// observed as `live`.
fn previewed(
    slot: &Slot,
    from: Option<&Entry>,
    live: &Live,
    aliases: &CopyAliases,
) -> (Action, Slot) {
    let mut slot = slot.clone();
    slot.private = private_bit(&slot, from, live, false);
    let entry = kernel::carry(from, slot.entry());
    slot.displaced = entry.displaced.map(|kept| Displaced {
        object: generation::sha(&kept.object),
        perm: kept.perm,
    });
    if let Some((private, _)) = admission(&slot, from.is_none(), live, false, aliases) {
        slot.private = private;
        return (Action::Install, slot);
    }
    (kernel::decide(from, Some(&entry), live), slot)
}

/// A copy is private exactly when `landing(standing, exec)` is, where
/// `standing` is the bits of the file stage found when it is `own`, has the
/// entry's object, or consent was given.
fn private_bit(slot: &Slot, from: Option<&Entry>, live: &Live, consented: bool) -> bool {
    if slot.mode != Mode::Copy {
        return false;
    }
    let Live::Node { object, perm } = live else {
        return false;
    };
    let ours = generation::digest(&slot.object);
    let standing = kernel::own(from, live) || object.same(&ours) || consented;
    standing && kernel::private(kernel::landing(Some(*perm), slot.exec))
}

/// `E0507`: a destination whose directory resolves into the workspace or
/// the state directory.
fn inside<F: FsRead>(
    fs: &F,
    dirs: &Directories<F::Dir>,
    place: &Place,
    workspace: &Path,
    state: &Path,
) -> io::Result<bool> {
    let mut path = place.parent.clone();
    let mut rest = Vec::new();
    let resolved = loop {
        if let Some((_, resolved)) = dirs.reach(fs, &path)? {
            break resolved;
        }
        match (path.file_name(), path.parent()) {
            (Some(name), Some(parent)) => {
                rest.push(name.to_owned());
                path = parent.to_path_buf();
            }
            _ => break path,
        }
    };
    let mut full = resolved;
    while let Some(name) = rest.pop() {
        full.push(name);
    }
    Ok(full.starts_with(workspace) || full.starts_with(state))
}

/// `grip plan`: observe every destination of the current generation and of
/// the plan, and decide; nothing is written, so nothing is probed. Where a
/// file reads `0777`, as every file does on a filesystem that keeps no
/// permission bits, the destination is decided both ways: when the two
/// differ it is marked `unprobed` and shows what `apply` does on such a
/// filesystem, where files are compared by their bytes (#416, D-0076).
///
/// # Errors
///
/// What the port refuses.
pub fn preview<F: FsRead>(
    fs: &F,
    state: &Path,
    home: &Path,
    planned: &Planned,
) -> Result<Preview, DeployError> {
    compare(
        fs,
        state,
        home,
        &planned.generation,
        &copy_aliases(planned),
        &planned.tool_copies,
    )
}

impl PreviewPlan {
    /// Compare the planned generation with the home without publishing it.
    ///
    /// # Errors
    ///
    /// The same observation failures as [`preview`].
    pub fn preview<F: FsRead>(
        &self,
        fs: &F,
        state: &Path,
        home: &Path,
    ) -> Result<Preview, DeployError> {
        compare(
            fs,
            state,
            home,
            &self.generation,
            &self.aliases,
            &self.tool_copies,
        )
    }
}

fn compare<F: FsRead>(
    fs: &F,
    state: &Path,
    home: &Path,
    to: &Generation,
    aliases: &CopyAliases,
    tool_copies: &BTreeMap<String, ToolCopyOrigin>,
) -> Result<Preview, DeployError> {
    let dirs = Directories::new(false);
    let (current, pending, generations, hooks_dir, recorded_modeless) =
        match workspace::reach(fs, state) {
            Ok(mut reached) => match reached.dirs.pop() {
                Some(dir) => {
                    let phase = super::phase(fs, &dir)?;
                    let (current, pending) = match phase {
                        super::Phase::Settled { current } => (current, false),
                        super::Phase::Converging { to, .. } => (Some(to), true),
                    };
                    let open = |name: &str| -> io::Result<Option<F::Dir>> {
                        match fs.open_dir(&dir, &Name::new(name)?) {
                            Ok(found) => Ok(Some(found)),
                            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
                            Err(error) => Err(error),
                        }
                    };
                    let recorded = observe::read_modeless(fs, &dir)?;
                    (
                        current,
                        pending,
                        open("generations")?,
                        open("hooks")?,
                        recorded,
                    )
                }
                None => (None, false, None, None, BTreeSet::new()),
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                (None, false, None, None, BTreeSet::new())
            }
            Err(error) => return Err(error.into()),
        };
    let current = match (current, &generations) {
        (Some(number), Some(generations)) => Some(read_generation(fs, generations, number)?),
        _ => None,
    };
    check_whole_overlap(current.as_ref(), to)?;
    let mut decided = Vec::new();
    let mut slots: Vec<Slot> = Vec::new();
    let mut unprobed: Vec<PathBuf> = Vec::new();
    let mut doubt = |resolved: PathBuf| {
        if !unprobed.contains(&resolved) {
            unprobed.push(resolved);
        }
    };
    for slot in &to.slots {
        let from = current
            .as_ref()
            .and_then(|generation| generation.slot(&slot.destination));
        let from_entry = from.map(Slot::entry);
        let place = place(slot, home, state)?;
        let ReadObserved {
            live,
            modeless,
            regular_file,
        } = seen_read(fs, &dirs, &place, slot)?;
        let (mut action, mut staged) = previewed(slot, from_entry.as_ref(), &live, aliases);
        let mut modes = match live {
            Live::Node { perm, .. } if !matches!(action, Action::Nothing) => {
                let wants = kernel::bits(slot.exec, staged.private);
                (perm != wants).then_some((perm, wants))
            }
            _ => None,
        };
        let mut differs = false;
        let mut best_effort = false;
        if let Some((modeless, resolved)) = modeless {
            if recorded_modeless.contains(&resolved) {
                best_effort = true;
                (action, staged) = previewed(slot, from_entry.as_ref(), &modeless, aliases);
                modes = match modeless {
                    Live::Node { perm, .. } if !matches!(action, Action::Nothing) => {
                        let wants = kernel::bits(slot.exec, staged.private);
                        (perm != wants).then_some((perm, wants))
                    }
                    _ => None,
                };
            } else {
                doubt(resolved);
                let (other, other_slot) = previewed(slot, from_entry.as_ref(), &modeless, aliases);
                differs = other != action;
                best_effort = differs;
                (action, staged) = (other, other_slot);
            }
        }
        let managed = from.is_some();
        let link_replaced_by_file = from
            .is_some_and(|prev| matches!(prev.mode, Mode::Link | Mode::Whole))
            && matches!(action, Action::Drift)
            && regular_file;
        decided.push(Decided {
            destination: staged.destination.clone(),
            mode: staged.mode,
            managed,
            link_replaced_by_file,
            best_effort,
            modes,
            action,
            unprobed: differs,
            tool_copy: tool_copies.get(&staged.destination).cloned(),
            content_changed: false,
        });
        slots.push(staged);
    }
    if let Some(current) = &current {
        for slot in &current.slots {
            if to.slot(&slot.destination).is_some() {
                continue;
            }
            let place = place(slot, home, state)?;
            let ReadObserved {
                live,
                modeless,
                regular_file,
            } = seen_read(fs, &dirs, &place, slot)?;
            let entry = slot.entry();
            let mut action = kernel::decide(Some(&entry), None, &live);
            let mut differs = false;
            let mut best_effort = false;
            if let Some((modeless, resolved)) = modeless {
                if recorded_modeless.contains(&resolved) {
                    best_effort = true;
                    action = kernel::decide(Some(&entry), None, &modeless);
                } else {
                    doubt(resolved);
                    let other = kernel::decide(Some(&entry), None, &modeless);
                    differs = other != action;
                    best_effort = differs;
                    action = other;
                }
            }
            let link_replaced_by_file = matches!(slot.mode, Mode::Link | Mode::Whole)
                && matches!(action, Action::Drift)
                && regular_file;
            decided.push(Decided {
                destination: slot.destination.clone(),
                mode: slot.mode,
                managed: true,
                link_replaced_by_file,
                best_effort,
                modes: None,
                action,
                unprobed: differs,
                tool_copy: None,
                content_changed: false,
            });
        }
    }
    unprobed.sort();
    decided.sort_by(|a, b| a.destination.cmp(&b.destination));
    let staged = Generation {
        slots,
        ..to.clone()
    };
    let same = current.as_ref().is_some_and(|current| *current == staged);
    let non_nothing: BTreeSet<&str> = decided
        .iter()
        .filter(|item| !matches!(item.action, Action::Nothing))
        .map(|item| item.destination.as_str())
        .collect();
    let reasons = if same {
        Vec::new()
    } else {
        diff_reasons(current.as_ref(), &staged, &non_nothing)
    };
    let content_dests: BTreeSet<&str> = reasons
        .iter()
        .filter_map(|reason| match reason {
            Reason::Content { destination, .. } => Some(destination.as_str()),
            Reason::Command { .. }
            | Reason::Tool(_)
            | Reason::Hook(_)
            | Reason::Env(_)
            | Reason::Environment { .. }
            | Reason::Mirrors
            | Reason::Bin
            | Reason::Record => None,
        })
        .collect();
    for item in &mut decided {
        item.content_changed = content_dests.contains(item.destination.as_str());
    }
    let missing_objects = if same {
        current
            .as_ref()
            .map(|current| missing_deployable(fs, state, current))
            .transpose()?
            .unwrap_or(false)
    } else {
        false
    };
    let actions: Vec<Action> = decided.iter().map(|item| item.action).collect();
    let due = if same && kernel::settle(&actions, missing_objects) == kernel::Settle::Repair {
        // Repair converges from no generation and forgets prior hook records,
        // so every hook of the generation runs again (#789, D-0113).
        staged
            .hooks
            .iter()
            .map(|hook| DueHook {
                name: hook.name.clone(),
                reason: HookDueReason::Repair,
            })
            .collect()
    } else {
        match &hooks_dir {
            Some(dir) => hooks::due(fs, dir, &staged)?,
            None => staged
                .hooks
                .iter()
                .map(|hook| DueHook {
                    name: hook.name.clone(),
                    reason: HookDueReason::Unrecorded,
                })
                .collect(),
        }
    };
    Ok(Preview {
        env: to.env.clone(),
        decided,
        same,
        pending,
        missing_objects,
        due,
        unprobed,
        reasons,
    })
}

/// Whether `slot` is a command link of `generation` (either under `~/.local/bin`
/// or the environment's custom `bin` directory).
fn is_command_slot(slot: &Slot, bin_dir: Option<&str>) -> bool {
    if slot.command {
        return true;
    }
    if let Some(dir) = bin_dir {
        let prefix = dir.trim_end_matches('/');
        if let Some(rest) = slot.destination.strip_prefix(prefix)
            && let Some(leaf) = rest.strip_prefix('/')
        {
            return !leaf.is_empty() && !leaf.contains('/');
        }
    }
    false
}

/// Compute ordered reasons explaining why `to` differs from `from`
/// (`#793`, `#794`, `CLI-15`).
///
/// Uses the Lean-proved `gripsack_kernel::deploy::changed` for slot
/// differences and destructures `Generation` exhaustively without a rest
/// pattern so adding any new field forces adding its reason here.
pub fn diff_reasons(
    from: Option<&Generation>,
    to: &Generation,
    non_nothing: &BTreeSet<&str>,
) -> Vec<Reason> {
    if from.is_some_and(|prev| prev == to) {
        return Vec::new();
    }
    // Exhaustive destructure of `Generation` (no `..`): adding a member fails
    // to compile until it has a reason below.
    let Generation {
        format: to_format,
        env: to_env,
        mirrors: to_mirrors,
        tools: to_tools,
        vars: to_vars,
        hooks: to_hooks,
        bin: to_bin,
        slots: to_slots,
    } = to;
    let _ = to_format;
    let _ = to_slots;

    let mut out = Vec::new();

    // Map tool names to their tree digests on each side, and reverse-map
    // store digests to tool names so changed command links attribute to tools.
    let mut from_tools_map: BTreeMap<&str, Option<Sha256>> = BTreeMap::new();
    let mut digest_to_tool: BTreeMap<Sha256, &str> = BTreeMap::new();
    if let Some(prev) = from {
        for (name, tree) in &prev.tools {
            from_tools_map.insert(name.as_str(), *tree);
            if let Some(sha) = tree {
                digest_to_tool.insert(*sha, name.as_str());
            }
        }
    }
    let mut to_tools_map: BTreeMap<&str, Option<Sha256>> = BTreeMap::new();
    for (name, tree) in to_tools {
        to_tools_map.insert(name.as_str(), *tree);
        if let Some(sha) = tree {
            digest_to_tool.insert(*sha, name.as_str());
        }
    }
    let mut changed_tools: BTreeSet<&str> = BTreeSet::new();
    for name in from_tools_map
        .keys()
        .chain(to_tools_map.keys())
        .copied()
        .collect::<BTreeSet<_>>()
    {
        if from_tools_map.get(name) != to_tools_map.get(name) {
            changed_tools.insert(name);
        }
    }

    // Slot differences via proved `gripsack_kernel::deploy::changed`.
    let gens: Vec<&Generation> = from.into_iter().chain(std::iter::once(to)).collect();
    let interned = generation::Interned::new(gens);
    let changed_dests: Vec<String> = match (interned.manifest(from), interned.manifest(Some(to))) {
        (Ok(fm), Ok(tm)) => kernel::changed(&fm, &tm)
            .into_iter()
            .filter_map(|id| interned.path(id).map(str::to_owned))
            .collect(),
        _ => Vec::new(),
    };

    let mut content_reasons = Vec::new();
    let mut command_reasons = Vec::new();
    let mut explained_tools: BTreeSet<String> = BTreeSet::new();
    let from_bin_dir = from.and_then(|prev| prev.bin.as_deref());
    let to_bin_dir = to_bin.as_deref();

    for dest in &changed_dests {
        let from_slot = from.and_then(|prev| prev.slot(dest));
        let to_slot = to.slot(dest);
        let is_cmd = to_slot.is_some_and(|s| is_command_slot(s, to_bin_dir))
            || from_slot.is_some_and(|s| is_command_slot(s, from_bin_dir));
        let mut matched_tool: Option<&str> = None;
        if is_cmd {
            for slot in [to_slot, from_slot].into_iter().flatten() {
                if let Some(src) = &slot.source {
                    for sha in store_digests_in(src) {
                        if let Some(&tool) = digest_to_tool.get(&sha)
                            && changed_tools.contains(tool)
                        {
                            matched_tool = Some(tool);
                            break;
                        }
                    }
                }
                if matched_tool.is_some() {
                    break;
                }
            }
        }
        if let Some(tool) = matched_tool {
            let cmd = dest.rsplit('/').next().unwrap_or(dest).to_owned();
            explained_tools.insert(tool.to_owned());
            command_reasons.push(Reason::Command {
                command: cmd,
                tool: tool.to_owned(),
            });
            continue;
        }
        if non_nothing.contains(dest.as_str()) {
            continue;
        }
        if let (Some(f_slot), Some(t_slot)) = (from_slot, to_slot)
            && f_slot.object != t_slot.object
        {
            content_reasons.push(Reason::Content {
                destination: dest.clone(),
                mode: t_slot.mode,
            });
        }
    }

    // Order per RFC Part 1: content, command, tool, hook, env, environment, mirrors, bin, record.
    out.extend(content_reasons);
    command_reasons.sort_by(|a, b| match (a, b) {
        (
            Reason::Command {
                command: ca,
                tool: ta,
            },
            Reason::Command {
                command: cb,
                tool: tb,
            },
        ) => (ca, ta).cmp(&(cb, tb)),
        _ => std::cmp::Ordering::Equal,
    });
    command_reasons.dedup();
    out.extend(command_reasons);

    for tool in &changed_tools {
        if !explained_tools.contains(*tool) {
            out.push(Reason::Tool((*tool).to_owned()));
        }
    }

    // Hooks
    let from_hooks: BTreeMap<&str, &Hook> = from
        .map(|prev| {
            prev.hooks
                .iter()
                .map(|h| (h.name.as_str(), h))
                .collect::<BTreeMap<_, _>>()
        })
        .unwrap_or_default();
    let to_hooks_map: BTreeMap<&str, &Hook> =
        to_hooks.iter().map(|h| (h.name.as_str(), h)).collect();
    for name in from_hooks
        .keys()
        .chain(to_hooks_map.keys())
        .copied()
        .collect::<BTreeSet<_>>()
    {
        if from_hooks.get(name) != to_hooks_map.get(name) {
            out.push(Reason::Hook(name.to_owned()));
        }
    }

    // Variables (names only, never values)
    let from_vars: BTreeMap<&str, (&str, bool)> = from
        .map(|prev| {
            prev.vars
                .iter()
                .map(|(k, v, uh)| (k.as_str(), (v.as_str(), *uh)))
                .collect::<BTreeMap<_, _>>()
        })
        .unwrap_or_default();
    let to_vars_map: BTreeMap<&str, (&str, bool)> = to_vars
        .iter()
        .map(|(k, v, uh)| (k.as_str(), (v.as_str(), *uh)))
        .collect();
    for name in from_vars
        .keys()
        .chain(to_vars_map.keys())
        .copied()
        .collect::<BTreeSet<_>>()
    {
        if from_vars.get(name) != to_vars_map.get(name) {
            out.push(Reason::Env(name.to_owned()));
        }
    }

    // Environment name
    if let Some(prev) = from
        && prev.env != *to_env
    {
        out.push(Reason::Environment {
            from: prev.env.as_deref().unwrap_or("default").to_owned(),
            to: to_env.as_deref().unwrap_or("default").to_owned(),
        });
    }

    // Mirrors
    let from_mirrors = from.map_or(&[][..], |prev| prev.mirrors.as_slice());
    if from_mirrors != to_mirrors.as_slice() {
        out.push(Reason::Mirrors);
    }

    // Command directory
    let from_bin = from.and_then(|prev| prev.bin.as_deref());
    if from_bin != to_bin.as_deref() {
        out.push(Reason::Bin);
    }

    // Guarantee: a generation is never proposed without a printed reason.
    if out.is_empty() && non_nothing.is_empty() {
        out.push(Reason::Record);
    }
    out
}

/// Preview rolling back to retained generation `to` (or the one before
/// `current` when `to` is `None`), without opening the workspace or writing
/// anything (`#794`, `CLI-16`).
///
/// # Errors
///
/// `E0502` / `E0514` for state format; `E0503` when no target generation
/// exists; `E0508` when an object the target names is absent from the store;
/// `E0518` for whole-directory link overlap; `E0509` for port failures.
pub fn preview_rollback<F: FsRead>(
    fs: &F,
    state: &Path,
    home: &Path,
    to: Option<u64>,
) -> Result<RollbackPreview, DeployError> {
    let dir = match workspace::reach(fs, state) {
        Ok(mut reached) => match reached.dirs.pop() {
            Some(dir) => dir,
            None => {
                return Err(match to {
                    Some(n) => DeployError::NoSuchGeneration(n),
                    None => DeployError::NoEarlierGeneration,
                });
            }
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(match to {
                Some(n) => DeployError::NoSuchGeneration(n),
                None => DeployError::NoEarlierGeneration,
            });
        }
        Err(error) => return Err(error.into()),
    };
    crate::state::check(fs, &dir)?;
    let phase = super::phase(fs, &dir)?;
    let current = match phase {
        super::Phase::Converging { to: pending_to, .. } => {
            // An unfinished convergence is reported as `plan` reports it, and
            // nothing is predicted past it.
            return Ok(RollbackPreview {
                from: Some(pending_to),
                target: to.unwrap_or(pending_to),
                preview: Preview {
                    env: None,
                    decided: Vec::new(),
                    same: true,
                    pending: true,
                    missing_objects: false,
                    due: Vec::new(),
                    unprobed: Vec::new(),
                    reasons: Vec::new(),
                },
            });
        }
        super::Phase::Settled { current } => current,
    };
    let generations = match fs.open_dir(&dir, &Name::new("generations").map_err(io::Error::from)?) {
        Ok(found) => found,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(match to {
                Some(n) => DeployError::NoSuchGeneration(n),
                None => DeployError::NoEarlierGeneration,
            });
        }
        Err(error) => return Err(error.into()),
    };
    let numbers = commit::numbers(fs, &generations)?;
    let target = match to {
        Some(number) => number,
        None => {
            let cur = current.unwrap_or(0);
            numbers
                .iter()
                .copied()
                .filter(|number| *number < cur)
                .max()
                .ok_or(DeployError::NoEarlierGeneration)?
        }
    };
    if !numbers.contains(&target) {
        return Err(DeployError::NoSuchGeneration(target));
    }
    let target_gen = read_generation(fs, &generations, target)?;
    let current_gen = match current {
        Some(number) => Some(read_generation(fs, &generations, number)?),
        None => None,
    };
    check_whole_overlap(current_gen.as_ref(), &target_gen)?;
    if let Some(object) = missing(fs, state, &target_gen)? {
        return Err(DeployError::MissingObject {
            generation: target,
            object,
        });
    }
    let preview = compare(
        fs,
        state,
        home,
        &target_gen,
        &CopyAliases::default(),
        &BTreeMap::new(),
    )?;
    Ok(RollbackPreview {
        from: current,
        target,
        preview,
    })
}

/// What stage did.
#[derive(Debug, PartialEq, Eq)]
pub enum StageOutcome {
    /// The manifest equals the current one and every destination is `met`.
    Unchanged(Settled),
    /// The manifest equals the current one, no destination writes, and at
    /// least one destination is drifted: stay settled, report the drift, and
    /// run only hooks that are already due (#805, D-0113).
    Drifted {
        settled: Settled,
        left: Vec<super::Left>,
    },
    /// The manifest equals the current one and some destination writes:
    /// `pending` is `0`, and converge runs as from no generation.
    Repair(super::Converging),
    Staged(Staged),
    /// Foreign objects stand where nothing consented; nothing was written
    /// outside the state directory.
    Refused(Vec<Drifted>),
}

/// Store what stands at a destination, under `private/`, as the tree of one
/// entry named by the destination.
fn take<F: Fs>(
    fs: &F,
    home: &Home<F::Dir>,
    dir: &F::Dir,
    place: &Place,
    bits: Bits,
    live: &Live,
) -> Result<Kept, DeployError> {
    let meta = fs.metadata(dir, &place.name)?;
    let (body, meta) = match meta.kind {
        ObjectKind::Symlink => (
            Body::Link {
                target: fs.read_link(dir, &place.name)?,
            },
            meta,
        ),
        ObjectKind::File => {
            let (file, meta) = fs.open_file_with_metadata(dir, &place.name)?;
            (
                Body::File {
                    bytes: fs.read_file(&file)?,
                    executable: meta.permissions.bits() & 0o111 != 0,
                },
                meta,
            )
        }
        ObjectKind::Dir | ObjectKind::Other => {
            return Err(DeployError::NotAFile(
                place.path.to_string_lossy().into_owned(),
            ));
        }
    };
    let perm = u16::try_from(meta.permissions.bits() & 0o7777).unwrap_or(0);
    let publish = Publish {
        area: Area::Private,
        name: place.name.clone(),
        body,
    };
    let (observed, compared) = match (&publish.body, bits) {
        (Body::File { bytes, .. }, Bits::Entry { exec, private }) => (
            one(
                &place.name,
                Node::File {
                    executable: exec,
                    content: Sha256::of(bytes),
                },
            ),
            kernel::bits(exec, private),
        ),
        _ => (publish.digest(), perm),
    };
    if !kernel::exactly(
        &Kept {
            object: generation::digest(&observed),
            perm: compared,
        },
        live,
    ) {
        return Err(io::Error::other(format!(
            "{} changed while staging take-over",
            place.path.display()
        ))
        .into());
    }
    Ok(Kept {
        object: generation::digest(&put(fs, home, &publish, publish.digest())?),
        perm,
    })
}

/// Publish an object of one entry, unless the store already holds it: its
/// digest, from the bytes the planner read, is looked up first, and a held
/// object is named without staging it again (#650, `STORE-20`).
fn put<F: Fs>(
    fs: &F,
    home: &Home<F::Dir>,
    publish: &Publish,
    digest: Sha256,
) -> Result<Sha256, DeployError> {
    let found = object::lookup(&digest, publish.area, home, fs)?;
    let private = publish.area == Area::Private;
    if let Admit::Reuse = admission::decide(private, &generation::digest(&digest), &found) {
        object::present(&digest, publish.area, home, fs)?;
        return Ok(digest);
    }
    let staged = write_source(fs, home, publish)?;
    let sealed = object::seal_closed(staged, home, fs)?;
    Ok(object::name_beside(sealed, publish.area, home, fs)?)
}

/// Stage and seal the workspace payload, leaving its published name alone.
pub fn seal_source<F: Fs>(
    fs: &F,
    home: &Home<F::Dir>,
    publish: &Publish,
) -> Result<object::Sealed<F::Dir>, DeployError> {
    let staged = write_source(fs, home, publish)?;
    Ok(object::seal(staged, None, home, fs)?)
}

/// Write the workspace payload into a tree staged beside the root of its
/// area, where it will be named (#649).
fn write_source<F: Fs>(
    fs: &F,
    home: &Home<F::Dir>,
    publish: &Publish,
) -> Result<object::Staged<F::Dir>, DeployError> {
    let staged = object::stage_beside(home, publish.area, fs)?;
    let written = match &publish.body {
        Body::External { target } => {
            let write = |name: &str, bytes: &[u8]| -> io::Result<()> {
                let mut file = fs.create_file(staged.root(), &Name::new(name)?, FILE)?;
                fs.write(&mut file, bytes)?;
                fs.set_mode(&file, FILE)
            };
            write("kind", EXTERNAL_KIND).and_then(|()| write("target", target.as_bytes()))
        }
        Body::Link { target } => fs.symlink(staged.root(), &publish.name, target),
        Body::File { bytes, executable } => fs
            .create_file(staged.root(), &publish.name, FILE)
            .and_then(|mut file| {
                fs.write(&mut file, bytes)?;
                fs.set_mode(&file, if *executable { PRIVATE } else { FILE })
            }),
        Body::Tree { entries, .. } => write_whole_entries(fs, staged.root(), entries),
    };
    if let Err(error) = written {
        object::abandon(staged, home, fs);
        return Err(error.into());
    }
    Ok(staged)
}

/// Extract store/private object digests referenced by a path (such as
/// `private/HEX/NAME` or `<state>/store/HEX/...`).
fn store_digests_in(path: &str) -> Vec<Sha256> {
    let parts: Vec<&str> = Path::new(path)
        .components()
        .filter_map(|component| match component {
            Component::Normal(part) => part.to_str(),
            Component::RootDir
            | Component::CurDir
            | Component::ParentDir
            | Component::Prefix(_) => None,
        })
        .collect();
    parts
        .windows(2)
        .filter_map(|pair| match pair {
            [root, hex] if *root == "store" || *root == "private" => Sha256::from_hex(hex),
            _ => None,
        })
        .collect()
}

/// Digests referenced under `state` by a hook's store-backed program and env.
fn hook_store_digests(state: &Path, hook: &Hook) -> Vec<Sha256> {
    let mut out = Vec::new();
    if !hook.machine && Path::new(&hook.program).starts_with(state) {
        out.extend(store_digests_in(&hook.program));
    }
    for (_, value) in &hook.env {
        if Path::new(value).starts_with(state) {
            out.extend(store_digests_in(value));
        }
    }
    out
}

/// Every object `generation` names is in the store: a rollback restores
/// exactly or does not start.
///
/// # Errors
///
/// `E0508` for the first object the store does not hold.
pub fn present<F: Fs>(
    fs: &F,
    state: &State<F::Dir>,
    generation: &Generation,
    number: u64,
) -> Result<(), DeployError> {
    let home = state.home();
    let missing = |object: Sha256| DeployError::MissingObject {
        generation: number,
        object,
    };
    let held = |object: &Sha256| -> Result<bool, DeployError> {
        Ok(object::present(object, Area::Private, home, fs)?
            || object::present(object, Area::Shared, home, fs)?)
    };
    for slot in &generation.slots {
        match (slot.mode, &slot.source) {
            (Mode::Copy, _) => {
                if !held(&slot.object)? {
                    return Err(missing(slot.object));
                }
            }
            (Mode::Whole, Some(source)) => {
                let tree = store_digests_in(source)
                    .into_iter()
                    .next()
                    .unwrap_or(slot.object);
                if !object::present(&tree, Area::Shared, home, fs)?
                    || located(fs, &state.path().join(source))?.is_none()
                {
                    return Err(missing(tree));
                }
            }
            (Mode::Link | Mode::Block, Some(source)) => {
                if located(fs, &state.path().join(source))?.is_none() {
                    return Err(missing(slot.object));
                }
            }
            (Mode::Link | Mode::Whole | Mode::Block, None) => return Err(missing(slot.object)),
        }
        if let Some(kept) = slot.displaced
            && !held(&kept.object)?
        {
            return Err(missing(kept.object));
        }
    }
    for hook in &generation.hooks {
        if located(fs, &state.path().join(&hook.script))?.is_none() {
            let object = store_digests_in(&hook.script)
                .into_iter()
                .next()
                .unwrap_or(hook.digest);
            return Err(missing(object));
        }
        for digest in hook_store_digests(state.path(), hook) {
            if !held(&digest)? {
                return Err(missing(digest));
            }
        }
    }
    Ok(())
}

/// The first object `generation` names that the store at `state` does not
/// hold, read through `FsRead` alone: what [`present`] refuses a rollback
/// for (`E0508`), asked without the right to seal anything. `grip
/// generations` says from it whether a rollback can reach a generation, and
/// `grip doctor` reports it.
///
/// # Errors
///
/// What the port refuses.
pub fn missing<F: FsRead>(
    fs: &F,
    state: &Path,
    generation: &Generation,
) -> io::Result<Option<Sha256>> {
    let held = |object: &Sha256| -> io::Result<bool> {
        for root in ["private", "store"] {
            if located(fs, &state.join(root).join(object.to_string()))?.is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    };
    let store = state.join("store");
    let mut previous = None;
    for slot in &generation.slots {
        let found = if let Some(path) = store_link(&store, slot) {
            lookup(fs, path, |parent| {
                workspace::reach_sibling(fs, parent, &mut previous)
            })?
            .is_some()
        } else {
            previous = None;
            match (slot.mode, &slot.source) {
                (Mode::Copy, _) => held(&slot.object)?,
                (Mode::Link | Mode::Whole | Mode::Block, Some(source)) => {
                    there(fs, &state.join(source))?
                }
                (Mode::Link | Mode::Whole | Mode::Block, None) => false,
            }
        };
        if !found {
            let missing_digest = if slot.mode == Mode::Whole {
                slot.source
                    .as_deref()
                    .and_then(|src| store_digests_in(src).into_iter().next())
                    .unwrap_or(slot.object)
            } else {
                slot.object
            };
            return Ok(Some(missing_digest));
        }
        if let Some(kept) = slot.displaced {
            previous = None;
            if !held(&kept.object)? {
                return Ok(Some(kept.object));
            }
        }
    }
    for hook in &generation.hooks {
        if !there(fs, &state.join(&hook.script))? {
            let object = store_digests_in(&hook.script)
                .into_iter()
                .next()
                .unwrap_or(hook.digest);
            return Ok(Some(object));
        }
        for digest in hook_store_digests(state, hook) {
            if !held(&digest)? {
                return Ok(Some(digest));
            }
        }
    }
    Ok(None)
}

/// Whether any deployable store object of `generation` (its slots' objects,
/// tool trees, and hook scripts/store objects, excluding `slot.displaced` user
/// originals that `apply` cannot regenerate) is absent from `store/` or
/// `private/` (`#575`).
pub(crate) fn missing_deployable<F: FsRead>(
    fs: &F,
    state: &Path,
    generation: &Generation,
) -> io::Result<bool> {
    let held = |object: &Sha256| -> io::Result<bool> {
        for root in ["private", "store"] {
            if located(fs, &state.join(root).join(object.to_string()))?.is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    };
    let store = state.join("store");
    let mut previous = None;
    for slot in &generation.slots {
        let found = if let Some(path) = store_link(&store, slot) {
            lookup(fs, path, |parent| {
                workspace::reach_sibling(fs, parent, &mut previous)
            })?
            .is_some()
        } else {
            previous = None;
            match (slot.mode, &slot.source) {
                (Mode::Copy, _) => held(&slot.object)?,
                (Mode::Link | Mode::Whole | Mode::Block, Some(source)) => {
                    there(fs, &state.join(source))?
                }
                (Mode::Link | Mode::Whole | Mode::Block, None) => false,
            }
        };
        if !found {
            return Ok(true);
        }
    }
    for (_, tree) in &generation.tools {
        if let Some(digest) = tree
            && located(fs, &store.join(digest.to_string()))?.is_none()
        {
            return Ok(true);
        }
    }
    for hook in &generation.hooks {
        if !there(fs, &state.join(&hook.script))? {
            return Ok(true);
        }
        for digest in hook_store_digests(state, hook) {
            if !held(&digest)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Only the exact absolute spelling of a one-entry source can share
/// the store walk. Never substitute an inferred path for the recorded one.
fn store_link<'a>(store: &Path, slot: &'a Slot) -> Option<&'a Path> {
    let path = Path::new(slot.source.as_deref()?);
    if slot.mode != Mode::Link || !path.is_absolute() {
        return None;
    }
    let expected = store.join(slot.object.to_string()).join(path.file_name()?);
    (path.as_os_str() == expected.as_os_str()).then_some(path)
}

/// The descriptor of an external link is in the store, is the object the
/// slot names, and holds exactly `target`: a generation is never served
/// from a digest read as a path, nor from a descriptor that disagrees with
/// its record (#613). Only the descriptor is read, never the target.
///
/// # Errors
///
/// `InvalidData` for a descriptor that is missing, corrupt or another's.
pub fn described<F: FsRead>(fs: &F, state: &Path, slot: &Slot, target: &str) -> io::Result<()> {
    let refused = |why: &str| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "the link of `{}` to `{target}` is not served: {why}",
                slot.destination
            ),
        )
    };
    let expected = state.join("store").join(slot.object.to_string());
    if slot.source.as_deref() != Some(expected.to_string_lossy().as_ref())
        || external_descriptor(target) != slot.object
    {
        return Err(refused("its record does not name its descriptor"));
    }
    let mut reached = workspace::reach(fs, &expected)
        .map_err(|_| refused("its descriptor is not in the store"))?;
    let dir = reached
        .dirs
        .pop()
        .ok_or_else(|| refused("its descriptor is not in the store"))?;
    let read = |name: &str| -> io::Result<Vec<u8>> { fs.read(&dir, &Name::new(name)?) };
    if crate::store::tree::digest(fs, &dir)? != slot.object
        || read("kind")? != EXTERNAL_KIND
        || read("target")? != target.as_bytes()
    {
        return Err(refused("its descriptor is corrupt"));
    }
    Ok(())
}

/// Write `generations/N`: built under `staging/`, given its modes, synced,
/// and renamed into place, so one that exists is complete. Each file is
/// synced once when written and each directory once when the build leaves
/// it, after everything in it and before its parent; the root is synced
/// last (#646, `DEP-41`).
fn write_generation<F: Fs>(
    fs: &F,
    state: &State<F::Dir>,
    layout: &Layout<F::Dir>,
    generation: &Generation,
    tool_links: &[(String, PathBuf)],
    number: u64,
) -> Result<(), DeployError> {
    let home = state.home();
    let staged = object::stage(home, fs)?;
    let root = staged.root();
    let built = (|| -> Result<(), DeployError> {
        let name = |text: &str| -> io::Result<Name> { Ok(Name::new(text)?) };
        let mut file = fs.create_file(root, &name(MANIFEST)?, FILE)?;
        fs.write(&mut file, &generation.encode())?;
        fs.set_mode(&file, FILE)?;
        fs.sync_file(&file)?;
        // The links in order of their path, so that what one directory
        // holds is written in one run and the directory is synced once.
        let mut links: Vec<(String, &String)> = Vec::new();
        for slot in &generation.slots {
            let (Mode::Link | Mode::Whole, Some(source), Some(served)) =
                (slot.mode, &slot.source, slot.served())
            else {
                continue;
            };
            // An external link names its target as written, once the
            // descriptor it is published as says the same (#613).
            let source = match &slot.external_target {
                Some(target) => {
                    described(fs, state.path(), slot, target)?;
                    target
                }
                None => source,
            };
            links.push((served, source));
        }
        links.sort();
        let mut open = Open::default();
        for (served, source) in &links {
            let mut parts: Vec<&str> = served.split('/').collect();
            let Some(leaf) = parts.pop() else {
                continue;
            };
            let dir = open.enter(fs, root, &parts)?;
            fs.symlink(
                dir.unwrap_or(root),
                &name(leaf)?,
                Path::new(source.as_str()),
            )?;
        }
        open.enter(fs, root, &[])?;
        open.flush(fs)?;
        // The trees no link was written in are there, empty, synced together
        // with `commands` and `session` in one depth-1 `sync_dirs` round (#860).
        let mut depth1_dirs = Vec::new();
        for top in ["home", "root", "bin"] {
            let top = name(top)?;
            match fs.metadata(root, &top) {
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    depth1_dirs.push(building(fs, root, &top, SHARED)?);
                }
                Err(error) => return Err(error.into()),
            }
        }
        // With a command directory, the view its hooks find commands
        // through (#610): each link of the generation directly in that
        // directory, to what the link reaches.
        if let Some(bin) = &generation.bin {
            let commands = building(fs, root, &name("commands")?, SHARED)?;
            for slot in &generation.slots {
                let leaf = slot
                    .destination
                    .strip_prefix(bin.as_str())
                    .and_then(|rest| rest.strip_prefix('/'))
                    .filter(|leaf| !leaf.contains('/'));
                let reaches = slot.external_target.as_ref().or(slot.source.as_ref());
                let (Mode::Link | Mode::Whole, Some(leaf), Some(reaches)) =
                    (slot.mode, leaf, reaches)
                else {
                    continue;
                };
                fs.symlink(&commands, &name(leaf)?, Path::new(reaches))?;
            }
            depth1_dirs.push(commands);
        }
        // With `[env]` tool references, write `generations/N/tools/NAME` so
        // home sessions point through `$GRIPSACK_HOME/current/tools/NAME` (#539).
        if !tool_links.is_empty() {
            let tools_dir = building(fs, root, &name("tools")?, SHARED)?;
            for (tool_name, target) in tool_links {
                fs.symlink(&tools_dir, &name(tool_name)?, target)?;
            }
            depth1_dirs.push(tools_dir);
        }
        if !depth1_dirs.is_empty()
            && (fs.sync_batch_limit() <= 2 || depth1_dirs.len() >= fs.sync_batch_limit())
        {
            let depth1_refs: Vec<&F::Dir> = depth1_dirs.iter().collect();
            fs.sync_dirs(&depth1_refs)?;
            depth1_dirs.clear();
        }
        let session = building(fs, root, &name("session")?, PRIVATE)?;
        let vars: Vec<(String, crate::env::prepare::ResolvedVar)> = generation
            .vars
            .iter()
            .map(|(name, value, under)| {
                (
                    name.clone(),
                    if *under {
                        crate::env::prepare::ResolvedVar::UnderHome(value.clone())
                    } else {
                        crate::env::prepare::ResolvedVar::Literal(value.clone())
                    },
                )
            })
            .collect();
        let file_batch = if fs.sync_batch_limit() <= 2 {
            1
        } else {
            fs.sync_batch_limit()
        };
        let mut session_files = Vec::new();
        for (file_name, text) in crate::env::prepare::session(&vars) {
            let mut file = fs.create_file(&session, &name(file_name)?, FILE)?;
            fs.write(&mut file, text.as_bytes())?;
            fs.set_mode(&file, FILE)?;
            session_files.push(file);
            if session_files.len() >= file_batch {
                fs.sync_files(&session_files)?;
                session_files.clear();
            }
        }
        if !session_files.is_empty() {
            fs.sync_files(&session_files)?;
        }
        depth1_dirs.push(session);
        let depth1_refs: Vec<&F::Dir> = depth1_dirs.iter().collect();
        fs.sync_dirs(&depth1_refs)?;
        Ok(())
    })();
    if let Err(error) = built {
        object::abandon(staged, home, fs);
        return Err(error);
    }
    let number_name = Name::new(number.to_string()).map_err(io::Error::from)?;
    let mut slots = Slots::new();
    let staging_slot = slots.push_dir(home.staging())?;
    let staged_slot = slots.push_dir(staged.root())?;
    let generations_slot = slots.push_dir(&layout.generations)?;
    let staged_name = slots.push_name(staged.name().clone())?;
    let number_slot = slots.push_name(number_name)?;
    let ops = [
        fs_plan::Op::SetDirMode {
            dir: staged_slot,
            mode: 0o711,
        },
        fs_plan::Op::SyncDir { dir: staged_slot },
        fs_plan::Op::RenameNoReplace {
            src_dir: staging_slot,
            src_name: staged_name,
            dst_dir: generations_slot,
            dst_name: number_slot,
        },
        fs_plan::Op::SyncDir {
            dir: generations_slot,
        },
        fs_plan::Op::SyncDir { dir: staging_slot },
    ];
    fs_exec::run(fs, &ops, &[generations_slot], &mut slots)?;
    Ok(())
}

/// The directory `name` of `parent` in a tree being built under `staging/`,
/// made with `mode` when it is not there yet. No barrier here: nobody else
/// sees the tree before it is renamed, and the build syncs each directory
/// once, when it is done with it.
fn building<F: Fs>(fs: &F, parent: &F::Dir, name: &Name, mode: Permissions) -> io::Result<F::Dir> {
    match fs.create_dir(parent, name, mode) {
        Ok(()) => {
            let made = fs.open_dir(parent, name)?;
            // The umask has no say.
            fs.set_dir_mode(&made, mode)?;
            Ok(made)
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => fs.open_dir(parent, name),
        Err(error) => Err(error),
    }
}

/// The directories a generation's build is in, outermost first, each with
/// the path that reached it. Directories left behind are bucketed by depth and
/// synced deepest-first in batches via `Fs::sync_dirs` (`#646`, `#860`), so
/// every child is still durable strictly before its parent (`DEP-41`) while
/// sibling directories share journal commits.
struct Open<D> {
    held: Vec<(String, D)>,
    deferred: Vec<Vec<D>>,
    deferred_count: usize,
}

const GENERATION_DIR_SYNC_BATCH: usize = 256;

impl<D> Default for Open<D> {
    fn default() -> Self {
        Self {
            held: Vec::new(),
            deferred: Vec::new(),
            deferred_count: 0,
        }
    }
}

impl<D> Open<D> {
    /// Be in the directory `parts` below `root`, made `SHARED` where it is
    /// not there yet. `None` is `root` itself.
    fn enter<F: Fs<Dir = D>>(
        &mut self,
        fs: &F,
        root: &D,
        parts: &[&str],
    ) -> io::Result<Option<&D>> {
        let mut kept = 0;
        for ((held, _), part) in self.held.iter().zip(parts) {
            if held != part {
                break;
            }
            kept += 1;
        }
        while self.held.len() > kept {
            let depth = self.held.len().saturating_sub(1);
            if let Some((_, dir)) = self.held.pop() {
                if self.deferred.len() <= depth {
                    self.deferred.resize_with(depth.saturating_add(1), Vec::new);
                }
                if let Some(bucket) = self.deferred.get_mut(depth) {
                    bucket.push(dir);
                    self.deferred_count = self.deferred_count.saturating_add(1);
                }
            }
        }
        if self.deferred_count >= fs.sync_batch_limit().min(GENERATION_DIR_SYNC_BATCH) {
            self.flush(fs)?;
        }
        for part in parts.iter().skip(kept) {
            let parent = self.held.last().map_or(root, |(_, dir)| dir);
            let made = building(fs, parent, &Name::new(*part)?, SHARED)?;
            self.held.push(((*part).to_owned(), made));
        }
        Ok(self.held.last().map(|(_, dir)| dir))
    }

    fn flush<F: Fs<Dir = D>>(&mut self, fs: &F) -> io::Result<()> {
        for bucket in self.deferred.iter_mut().rev() {
            if bucket.is_empty() {
                continue;
            }
            let refs: Vec<&D> = bucket.iter().collect();
            fs.sync_dirs(&refs)?;
            bucket.clear();
        }
        self.deferred_count = 0;
        Ok(())
    }
}

/// Stage the generation `planned` asks for.
///
/// # Errors
///
/// `E0504` for a block whose markers cannot be placed; `E0506` for a
/// directory or a special file at a destination; `E0507` for a destination
/// inside the workspace or the state directory; `E0509` when an effect
/// failed. Nothing outside the state directory has changed.
pub fn stage<F: Fs, S>(
    settled: &Settled,
    planned: Planned,
    consent: &Consent,
    caps: &DeployCaps<'_, F, S>,
) -> Result<StageOutcome, DeployError> {
    stage_observed(settled, planned, consent, caps, Task::default())
}

/// [`stage`], timing the observation of each destination, the admission of
/// each object and the generation's write under `--verbose`.
///
/// # Errors
///
/// What [`stage`] refuses.
pub fn stage_observed<F: Fs, S>(
    settled: &Settled,
    planned: Planned,
    consent: &Consent,
    caps: &DeployCaps<'_, F, S>,
    task: Task<'_>,
) -> Result<StageOutcome, DeployError> {
    let fs = caps.fs;
    let layout = layout(fs, caps.state)?;
    let state = layout.path.clone();
    let current = match settled.current {
        Some(number) => Some(read_generation(fs, &layout.generations, number)?),
        None => None,
    };
    check_whole_overlap(current.as_ref(), &planned.generation)?;
    let dirs = Directories::new(true);
    let mut slots = Vec::new();
    let mut drifted = Vec::new();
    let mut actions = Vec::new();
    let mut captures = Vec::new();
    let aliases = copy_aliases(&planned);
    let mut admissions = generation::Admissions::new();
    let mut observed = task.tally();
    for (unit, slot) in (0u32..).zip(&planned.generation.slots) {
        observed.during("deploy observe", Some(unit), || -> Result<(), DeployError> {
            let place = place(slot, caps.home, &state)?;
            if inside(fs, &dirs, &place, caps.workspace, &state)? {
                return Err(DeployError::Inside(slot.destination.clone()));
            }
            let from = current
                .as_ref()
                .and_then(|generation| generation.slot(&slot.destination));
            let from_entry = from.map(Slot::entry);
            let (live, bits) = seen(fs, &dirs, &place, slot)?;
            let consented = consent.covers(&place, &slot.destination);
            let mut slot = slot.clone();
            slot.private = private_bit(&slot, from_entry.as_ref(), &live, consented);
            let mut entry = kernel::carry(from_entry.as_ref(), slot.entry());
            let mut action = kernel::decide(from_entry.as_ref(), Some(&entry), &live);
            if let Some((private, preimage)) = admission(&slot, from.is_none(), &live, false, &aliases) {
                slot.private = private;
                admissions.insert(slot.destination.clone(), preimage);
                action = Action::Install;
            }
            if matches!(action, Action::Drift) {
                match live {
                    Live::Other => {
                        let (dir, parent) = dirs
                            .reach(fs, &place.parent)?
                            .ok_or(io::ErrorKind::NotFound)
                            .map_err(io::Error::from)?;
                        let meta = fs.metadata(&dir, &place.name)?;
                        if slot.mode == Mode::Block && meta.kind == ObjectKind::File {
                            return Err(DeployError::MalformedBlock(slot.destination.clone()));
                        }
                        if !consented || meta.kind != ObjectKind::Dir || slot.mode == Mode::Block {
                            return Err(DeployError::NotAFile(slot.destination.clone()));
                        }
                        let source = parent.join(place.name.as_path());
                        if state.starts_with(&source) || caps.workspace.starts_with(&source) {
                            return Err(io::Error::other(format!(
                                "cannot take over {}: it contains the state directory or the workspace",
                                source.display()
                            ))
                            .into());
                        }
                        let archive = super::interpret::archive(
                            fs,
                            caps.state.home(),
                            &dir,
                            &place.name,
                            &place.name,
                            &slot.destination,
                            0,
                        )?;
                        captures.push(super::retained::Request { source, archive });
                    }
                    Live::Node { .. } if consented => {
                        let Some((dir, _)) = dirs.reach(fs, &place.parent)? else {
                            return Err(DeployError::Io(io::ErrorKind::NotFound.into()));
                        };
                        let kept = take(fs, caps.state.home(), &dir, &place, bits, &live)?;
                        if let Some((private, preimage)) = admission(&slot, false, &live, true, &aliases) {
                            slot.private = private;
                            admissions.insert(slot.destination.clone(), preimage);
                        }
                        entry.displaced = Some(kept);
                        action = kernel::decide(from_entry.as_ref(), Some(&entry), &live);
                    }
                    Live::Node { .. } => {
                        // Observed again as if its bits were the entry's: the
                        // same object then is the same bytes with other bits.
                        let bits_only = match dirs.reach(fs, &place.parent)? {
                            Some((dir, _)) => {
                                let bits = Bits::Entry {
                                    exec: slot.exec,
                                    private: slot.private,
                                };
                                matches!(
                                    observe::live(fs, &dir, &place, slot.mode.kernel(), bits)?,
                                    Live::Node { object, .. } if object == entry.object
                                )
                            }
                            None => false,
                        };
                        drifted.push(Drifted {
                            destination: slot.destination.clone(),
                            path: place.path.clone(),
                            bits_only,
                        });
                    }
                    Live::Absent | Live::Stable | Live::Span { .. } => {
                        drifted.push(Drifted {
                            destination: slot.destination.clone(),
                            path: place.path.clone(),
                            bits_only: false,
                        });
                    }
                }
            }
            slot.displaced = entry.displaced.map(|kept| Displaced {
                object: generation::sha(&kept.object),
                perm: kept.perm,
            });
            actions.push(action);
            slots.push(slot);
            Ok(())
        })?;
    }
    observed.finish();
    observe::record_modeless(fs, &layout.dir, &dirs.probed())?;
    let generation = Generation {
        slots,
        ..planned.generation
    };
    if let (Some(number), Some(current)) = (settled.current, &current)
        && captures.is_empty()
        && admissions.is_empty()
        && *current == generation
    {
        // Every destination of an equal manifest is on the list: none is
        // only `from`'s. `deploy::settle` decides whether anything writes or
        // a current store object is missing (`#575`: Repair), only drift
        // stands (Drifted), or nothing changed (#805).
        let missing_current_objects = missing_deployable(fs, caps.state.path(), current)?;
        return match kernel::settle(&actions, missing_current_objects) {
            kernel::Settle::Unchanged => Ok(StageOutcome::Unchanged(*settled)),
            kernel::Settle::Drifted => Ok(StageOutcome::Drifted {
                settled: *settled,
                left: drifted
                    .into_iter()
                    .map(|item| super::Left::Drift(item.destination))
                    .collect(),
            }),
            kernel::Settle::Repair => {
                if missing_current_objects {
                    admit_planned(fs, caps.state.home(), &planned.publish, &task)?;
                }
                Ok(StageOutcome::Repair(commit::repair(fs, &layout, number)?))
            }
        };
    }
    if !drifted.is_empty() {
        return Ok(StageOutcome::Refused(drifted));
    }
    admit_planned(fs, caps.state.home(), &planned.publish, &task)?;
    let numbers = commit::numbers(fs, &layout.generations)?;
    let number = publication::allocate(&Allocation {
        current: settled.current.map(GenerationId::new),
        newest: numbers.last().copied().map(GenerationId::new),
        floor: commit::floor(fs, &layout.generations)?.map(GenerationId::new),
    })
    .ok_or_else(|| DeployError::Internal("generation numbers are exhausted".into()))?
    .value();
    for request in &mut captures {
        request.archive.generation = number;
    }
    if generation.has_whole() {
        crate::state::upgrade_format_v2(fs, &layout.dir)?;
    }
    task.during("deploy generation", || {
        write_generation(
            fs,
            caps.state,
            &layout,
            &generation,
            &planned.tool_links,
            number,
        )
    })?;
    Ok(StageOutcome::Staged(Staged {
        from: settled.current,
        to: number,
        captures,
        admissions,
    }))
}

/// Maximum beside-staged objects published in one batched barrier round (`#860`).
const ADMIT_BATCH: usize = 256;
const STORE_FILE: Permissions = Permissions::new(0o444);
const STORE_EXEC: Permissions = Permissions::new(0o555);

/// Publish every staged object of `publish` into `store/` and `private/` and
/// sync both roots (`STORE-21`, `#575`, `#860`).
///
/// Computes each object's digest once, skips already-present objects, stages
/// all missing objects in bounded batches, batch-syncs their files via
/// `Fs::sync_files`, and closes + syncs + renames + root-syncs each batch via
/// the proved Ring 0 `fs_plan::publish_beside_batch_plan` + `Fs::sync_dirs`.
fn admit_planned<F: Fs>(
    fs: &F,
    home: &Home<F::Dir>,
    publish: &[Publish],
    task: &Task<'_>,
) -> Result<(), DeployError> {
    let mut admitted = task.tally();
    let mut seen = std::collections::BTreeSet::new();
    let mut missing: Vec<(&Publish, Sha256)> = Vec::new();
    for (unit, item) in (0u32..).zip(publish) {
        let maybe_missing = admitted.during(
            "deploy admit",
            Some(unit),
            || -> Result<Option<Sha256>, DeployError> {
                let digest = item.digest();
                let private = item.area == Area::Private;
                if !seen.insert((private, digest)) {
                    return Ok(None);
                }
                let found = object::lookup(&digest, item.area, home, fs)?;
                if let Admit::Reuse =
                    admission::decide(private, &generation::digest(&digest), &found)
                {
                    object::present(&digest, item.area, home, fs)?;
                    return Ok(None);
                }
                Ok(Some(digest))
            },
        )?;
        if let Some(digest) = maybe_missing {
            missing.push((item, digest));
        }
    }

    let mut missing_trees: Vec<(Sha256, &[WholeEntry])> = Vec::new();
    let mut missing_flat: Vec<(&Publish, Sha256)> = Vec::new();
    for (item, digest) in missing {
        match &item.body {
            Body::Tree { entries, .. } => missing_trees.push((digest, entries.as_slice())),
            Body::File { .. } | Body::Link { .. } | Body::External { .. } => {
                missing_flat.push((item, digest));
            }
        }
    }

    for (digest, entries) in &missing_trees {
        admitted.during("deploy admit", None, || -> Result<(), DeployError> {
            admit_whole_tree(fs, home, *digest, entries)
        })?;
    }

    if missing_flat.is_empty() {
        // An object that was already there need not be durable yet.
        admitted.during("deploy admit", None, || -> io::Result<()> {
            fs.sync_dirs(&[home.store(), home.private()])
        })?;
        admitted.finish();
        return Ok(());
    }

    let batch_size = fs.sync_batch_limit().clamp(1, ADMIT_BATCH);
    let chunks: Vec<&[(&Publish, Sha256)]> = missing_flat.chunks(batch_size).collect();
    let last_chunk = chunks.len().saturating_sub(1);
    for (chunk_idx, chunk) in chunks.into_iter().enumerate() {
        admitted.during("deploy admit", None, || -> Result<(), DeployError> {
            let mut staged_batch: Vec<(object::Staged<F::Dir>, Area, Sha256)> =
                Vec::with_capacity(chunk.len());
            let mut files_to_sync: Vec<F::File> = Vec::with_capacity(chunk.len());
            for &(item, digest) in chunk {
                let staged = match object::stage_beside(home, item.area, fs) {
                    Ok(staged) => staged,
                    Err(error) => {
                        for (s, _, _) in staged_batch {
                            object::abandon(s, home, fs);
                        }
                        return Err(error.into());
                    }
                };
                let write_res = match &item.body {
                    Body::External { target } => {
                        let write_one = |name: &str, bytes: &[u8]| -> io::Result<F::File> {
                            let mut file =
                                fs.create_file(staged.root(), &Name::new(name)?, FILE)?;
                            fs.write(&mut file, bytes)?;
                            fs.set_mode(&file, STORE_FILE)?;
                            Ok(file)
                        };
                        write_one("kind", EXTERNAL_KIND).and_then(|f1| {
                            write_one("target", target.as_bytes()).map(|f2| {
                                files_to_sync.push(f1);
                                files_to_sync.push(f2);
                            })
                        })
                    }
                    Body::Link { target } => fs.symlink(staged.root(), &item.name, target),
                    Body::File { bytes, executable } => fs
                        .create_file(staged.root(), &item.name, FILE)
                        .and_then(|mut file| {
                            fs.write(&mut file, bytes)?;
                            fs.set_mode(&file, if *executable { STORE_EXEC } else { STORE_FILE })?;
                            files_to_sync.push(file);
                            Ok(())
                        }),
                    Body::Tree { .. } => Ok(()),
                };
                if let Err(error) = write_res {
                    object::abandon(staged, home, fs);
                    for (s, _, _) in staged_batch {
                        object::abandon(s, home, fs);
                    }
                    return Err(error.into());
                }
                if fs.sync_batch_limit() <= 2 && !files_to_sync.is_empty() {
                    if let Err(error) = fs.sync_files(&files_to_sync) {
                        object::abandon(staged, home, fs);
                        for (s, _, _) in staged_batch {
                            object::abandon(s, home, fs);
                        }
                        return Err(error.into());
                    }
                    files_to_sync.clear();
                }
                staged_batch.push((staged, item.area, digest));
            }
            if !files_to_sync.is_empty()
                && let Err(error) = fs.sync_files(&files_to_sync)
            {
                for (s, _, _) in staged_batch {
                    object::abandon(s, home, fs);
                }
                return Err(error.into());
            }
            drop(files_to_sync);
            object::publish_beside_batch(staged_batch, home, fs, chunk_idx == last_chunk)?;
            Ok(())
        })?;
    }
    admitted.finish();
    Ok(())
}

/// Populate `root` with the filtered files, symlinks, and empty directories of
/// a whole-directory source tree (#612).
fn write_whole_entries<F: Fs>(fs: &F, root: &F::Dir, entries: &[WholeEntry]) -> io::Result<()> {
    let mut dirs: BTreeMap<String, F::Dir> = BTreeMap::new();
    for entry in entries {
        let parts: Vec<&str> = entry.rel.split('/').collect();
        let Some((leaf, parents)) = parts.split_last() else {
            continue;
        };
        let mut cur_path = String::new();
        for part in parents {
            let next_path = if cur_path.is_empty() {
                (*part).to_owned()
            } else {
                format!("{cur_path}/{part}")
            };
            if !dirs.contains_key(&next_path) {
                let parent = if cur_path.is_empty() {
                    root
                } else {
                    dirs.get(&cur_path)
                        .ok_or_else(|| io::Error::other("missing staged parent dir"))?
                };
                let name = Name::new(part)?;
                match fs.create_dir(parent, &name, PRIVATE) {
                    Ok(()) => {}
                    Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
                    Err(err) => return Err(err),
                }
                let opened = fs.open_dir(parent, &name)?;
                dirs.insert(next_path.clone(), opened);
            }
            cur_path = next_path;
        }
        let parent = if cur_path.is_empty() {
            root
        } else {
            dirs.get(&cur_path)
                .ok_or_else(|| io::Error::other("missing staged parent dir"))?
        };
        let leaf_name = Name::new(leaf)?;
        match &entry.kind {
            WholeEntryKind::EmptyDir => match fs.create_dir(parent, &leaf_name, PRIVATE) {
                Ok(()) => {}
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
                Err(err) => return Err(err),
            },
            WholeEntryKind::File { bytes, executable } => {
                let mut file = fs.create_file(parent, &leaf_name, FILE)?;
                fs.write(&mut file, bytes)?;
                fs.set_mode(&file, if *executable { STORE_EXEC } else { STORE_FILE })?;
            }
            WholeEntryKind::Link { target } => {
                fs.symlink(parent, &leaf_name, Path::new(target.as_str()))?;
            }
        }
    }
    Ok(())
}

/// Materialize a filtered whole-directory tree under `staging/`, seal it with
/// verified `tree::digest == expected`, and publish it into `store/DIGEST` (#612).
fn admit_whole_tree<F: Fs>(
    fs: &F,
    home: &Home<F::Dir>,
    expected: Sha256,
    entries: &[WholeEntry],
) -> Result<(), DeployError> {
    let staged = object::stage(home, fs)?;
    if let Err(error) = write_whole_entries(fs, staged.root(), entries) {
        object::abandon(staged, home, fs);
        return Err(error.into());
    }
    let sealed = object::seal(staged, Some(&expected), home, fs)?;
    object::publish(sealed, Area::Shared, home, fs)?;
    Ok(())
}
