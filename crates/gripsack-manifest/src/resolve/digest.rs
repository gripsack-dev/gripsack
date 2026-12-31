//! Spec: docs/spec/env.md
//!
//! The names that are digests: an environment's, and a Conda prefix's. The
//! bytes fed to each are the format.

use super::{ResolvedLauncher, StorePath};
use crate::lock::{LockedLaunchArg, LockedTool};
use crate::model::{EnvAtom, EnvExpr, Map, Source, ToolEntry, ValueAtom};
use crate::names::{CommandName, Sha256, ToolName, VarName};
use sha2::Digest as _;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// The name of a prepared environment: SHA-256 over its sorted commands,
/// each with its store path, and its variables. Two environments with equal
/// commands and variables are one directory under `envs/`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EnvDigest([u8; 32]);

impl EnvDigest {
    /// The 32 bytes of the digest.
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// The opaque versioned environment identifier exposed as
    /// `GRIPSACK_ENV_ID` and `grip env --json`'s `id` (`#797`, D-0117):
    /// `1-` followed by the first 16 lower-case hexadecimal digits of this
    /// digest.
    pub fn id(&self) -> String {
        let mut out = String::with_capacity(18);
        out.push_str("1-");
        for byte in &self.0[..8] {
            use std::fmt::Write as _;
            let _ = write!(out, "{byte:02x}");
        }
        out
    }

    /// The name of the environment's directory on a machine where its
    /// working trees are at `trees`: each `editable:` tool with the directory it
    /// names, ascending by tool. A command of such a tool links into that
    /// directory and not into the store, so two workspaces that declare the
    /// same environment must not share one directory under `envs/`. Without
    /// a working tree the digest is unchanged, and so the same on every
    /// machine.
    #[must_use]
    pub fn with_trees<'a>(self, trees: impl IntoIterator<Item = (&'a ToolName, &'a [u8])>) -> Self {
        let mut trees = trees.into_iter().peekable();
        if trees.peek().is_none() {
            return self;
        }
        let mut hash = sha2::Sha256::new();
        hash.update(TREES_TAG);
        frame(&mut hash, b'e', &self.0);
        for (tool, directory) in trees {
            frame(&mut hash, b'n', tool.as_str().as_bytes());
            frame(&mut hash, b'd', directory);
        }
        Self(hash.finalize().into())
    }
}

/// Sixty-four lower-case hexadecimal digits: the directory's name.
impl fmt::Display for EnvDigest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

impl fmt::Debug for EnvDigest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// The first bytes of what an [`EnvDigest`] hashes: no other digest of
/// Gripsack starts with them.
const TAG: &[u8] = b"gripsack-env-v1\0";

/// The first bytes of what [`EnvDigest::with_trees`] hashes.
const TREES_TAG: &[u8] = b"gripsack-env-trees-v1\0";

/// The first bytes of what [`prefix_digest`] hashes: no tree digest and no
/// digest of a file's bytes starts with them.
const PREFIX_TAG: &[u8] = b"gripsack-conda-prefix-v1\0";

/// The name of a Conda tool's prefix in the store: SHA-256 over the tag and
/// the sorted, distinct digests of the archives of its solve (D-0007). A
/// prefix is named by its inputs because its files embed its own path.
pub fn prefix_digest<'a>(packages: impl IntoIterator<Item = &'a Sha256>) -> Sha256 {
    let sorted: BTreeSet<&[u8; 32]> = packages.into_iter().map(Sha256::as_bytes).collect();
    let mut hash = sha2::Sha256::new();
    hash.update(PREFIX_TAG);
    for digest in sorted {
        hash.update(digest);
    }
    Sha256::from_bytes(hash.finalize().into())
}

/// What names the object of `locked`: its tree, or the prefix of a Conda
/// tool.
pub(crate) fn object_of(locked: &LockedTool) -> Option<Sha256> {
    match locked.source {
        Source::Conda { .. } => Some(prefix_digest(
            locked
                .platform
                .packages
                .iter()
                .map(|package| &package.sha256),
        )),
        Source::Github { .. }
        | Source::Git { .. }
        | Source::Url(_)
        | Source::UrlParts(_)
        | Source::Path(_)
        | Source::Editable(_) => locked.platform.tree,
    }
}

fn frame(hash: &mut sha2::Sha256, tag: u8, bytes: &[u8]) {
    hash.update([tag]);
    hash.update(u64::try_from(bytes.len()).unwrap_or(u64::MAX).to_le_bytes());
    hash.update(bytes);
}

pub(super) fn digest(
    commands: &Map<CommandName, StorePath>,
    launchers: &Map<CommandName, ResolvedLauncher>,
    vars: &Map<VarName, EnvExpr>,
    tool_trees: &BTreeMap<&ToolName, Option<Sha256>>,
    tool_paths: bool,
) -> EnvDigest {
    let mut hash = sha2::Sha256::new();
    hash.update(TAG);
    for (name, at) in commands.iter() {
        frame(&mut hash, b'c', name.as_str().as_bytes());
        frame_object(&mut hash, at.tree, &at.tool);
        frame(&mut hash, b'p', at.path.as_str().as_bytes());
    }
    for (name, value) in vars.iter() {
        frame(&mut hash, b'v', name.as_str().as_bytes());
        frame_value(&mut hash, value, tool_trees);
    }
    // Hash launchers ONLY when present so environments without launchers keep
    // byte-identical 1.0 EnvDigests (#611).
    if !launchers.is_empty() {
        for (name, launcher) in launchers.iter() {
            frame(&mut hash, b'L', name.as_str().as_bytes());
            frame_launcher(&mut hash, launcher);
        }
    }
    // Hash full tool membership (including `bin = []` tools) ONLY when
    // `tool_paths = true` so opt-out environments keep byte-identical 1.0
    // EnvDigests (`#687`, `VIEW-2`).
    if tool_paths {
        frame(&mut hash, b'V', b"tool-paths-v1");
        for (name, tree) in tool_trees {
            frame(&mut hash, b'M', name.as_str().as_bytes());
            frame_object(&mut hash, *tree, name);
        }
    }
    EnvDigest(hash.finalize().into())
}

/// The object of `tool`: its tree, or for a tool without one its name.
fn frame_object(hash: &mut sha2::Sha256, tree: Option<Sha256>, tool: &ToolName) {
    match tree {
        Some(tree) => frame(hash, b't', tree.as_bytes()),
        None => frame(hash, b'n', tool.as_str().as_bytes()),
    }
}

/// One variable's value, as written.
fn frame_value(
    hash: &mut sha2::Sha256,
    value: &EnvExpr,
    tool_trees: &BTreeMap<&ToolName, Option<Sha256>>,
) {
    let mut list = |tag: u8, atoms: &[EnvAtom]| {
        let count = u64::try_from(atoms.len()).unwrap_or(u64::MAX).to_le_bytes();
        frame(hash, tag, &count);
        for atom in atoms {
            frame_atom(hash, atom, tool_trees);
        }
    };
    match value {
        EnvExpr::Value(atom) => frame_atom(hash, atom, tool_trees),
        EnvExpr::List(atoms) => list(b'A', atoms),
        EnvExpr::Extend { prepend, append } => {
            list(b'B', prepend);
            list(b'E', append);
        }
        EnvExpr::Unset => frame(hash, b'U', &[]),
    }
}

fn frame_atom(
    hash: &mut sha2::Sha256,
    atom: &EnvAtom,
    tool_trees: &BTreeMap<&ToolName, Option<Sha256>>,
) {
    match atom {
        EnvAtom::Value(ValueAtom::Literal(text)) => frame(hash, b'l', text.as_bytes()),
        EnvAtom::Value(ValueAtom::Home(rest)) => frame(hash, b'h', rest.as_bytes()),
        EnvAtom::Value(ValueAtom::Tool(ToolEntry { tool, path })) => {
            let tool = &tool.value;
            frame(hash, b'T', tool.as_str().as_bytes());
            frame_object(hash, tool_trees.get(tool).copied().flatten(), tool);
            if let Some(glob) = path {
                frame(hash, b'p', glob.as_str().as_bytes());
            }
        }
        EnvAtom::Destination(at) => frame(hash, b'D', at.value.as_str().as_bytes()),
        EnvAtom::Caller => frame(hash, b'C', &[]),
    }
}

/// One launcher after its name: owner, program and words.
fn frame_launcher(hash: &mut sha2::Sha256, launcher: &ResolvedLauncher) {
    let object = |tool: &ToolName| launcher.trees.get(tool).copied().flatten();
    frame(hash, b'o', launcher.owner.as_str().as_bytes());
    let prog = &launcher.launch.program;
    frame(hash, b'P', prog.tool.as_str().as_bytes());
    frame_object(hash, object(&prog.tool), &prog.tool);
    frame(hash, b'p', prog.path.as_str().as_bytes());
    for arg in &launcher.launch.args {
        match arg {
            LockedLaunchArg::Literal(text) => frame(hash, b's', text.as_bytes()),
            LockedLaunchArg::Path { tool, path, prefix } => {
                frame(hash, b'r', tool.as_str().as_bytes());
                frame_object(hash, object(tool), tool);
                frame(hash, b'p', path.as_str().as_bytes());
                if let Some(prefix) = prefix {
                    frame(hash, b'x', prefix.as_bytes());
                }
            }
            LockedLaunchArg::Home { path, prefix } => {
                frame(hash, b'h', path.as_str().as_bytes());
                if let Some(prefix) = prefix {
                    frame(hash, b'x', prefix.as_bytes());
                }
            }
        }
    }
}
