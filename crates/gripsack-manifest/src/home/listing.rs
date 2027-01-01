//! Spec: docs/spec/manifest.md
//!
//! What the engine lists for the plan, and what it is asked to list.

use crate::model::{FileRule, InputSelector, Manifest, Map, Origin, PatchKeys};
use crate::names::{Glob, RelPath};
use std::collections::{BTreeMap, BTreeSet};

/// What the listing found at a path: a regular file or a link. Directories
/// are implied by the paths below them and are never deployed themselves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leaf {
    /// A regular file; executable when any of its execute bits is set.
    File {
        /// Whether any execute bit is set.
        executable: bool,
    },
    /// A symbolic link, deployed as the link it is.
    Link,
}

/// What the engine found at the workspace path of a `{ link = "dir/", whole = true }` rule (#612).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WholeSource {
    /// A real workspace-relative directory with no symlink ancestors.
    Directory,
    /// A regular file (not a directory).
    File,
    /// A symbolic link, or a path behind a symbolic link ancestor.
    Symlink,
    /// A special file (FIFO, socket, device).
    Other,
}

/// The workspace as the engine listed it: every file and link below `home/`,
/// each `home.NAME/` and each tree a `[files]` entry names, the `home.NAME`
/// directories themselves, the source classification of each `whole = true`
/// directory rule, and the first line of each hook's script.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkspaceListing {
    pub(super) leaves: BTreeMap<Vec<u8>, Leaf>,
    pub(super) home_dirs: BTreeSet<Vec<u8>>,
    pub(super) whole_sources: BTreeMap<String, WholeSource>,
    pub(super) scripts: BTreeMap<String, Vec<u8>>,
}

impl WorkspaceListing {
    /// A listing of nothing.
    pub fn new() -> Self {
        Self::default()
    }

    /// A file or a link at `path`, from the workspace's root, components
    /// joined by `/`. A path is bytes: a name is never converted.
    pub fn leaf(&mut self, path: impl Into<Vec<u8>>, leaf: Leaf) {
        self.leaves.insert(path.into(), leaf);
    }

    /// The listing once the file at `path` is gone.
    pub(crate) fn without(&mut self, path: &RelPath) {
        self.leaves.remove(path.as_str().as_bytes());
    }

    /// A directory `home.NAME` at the top of the workspace, by its whole
    /// name.
    pub fn home_dir(&mut self, name: impl Into<Vec<u8>>) {
        self.home_dirs.insert(name.into());
    }

    /// Record what stands at the source path of a `whole = true` rule (#612).
    pub fn whole_source(&mut self, path: &RelPath, kind: WholeSource) {
        self.whole_sources.insert(path.as_str().to_owned(), kind);
    }

    /// The first line of the script at `path`, without its line end. A
    /// script that is not listed is missing.
    pub fn script(&mut self, path: &RelPath, first_line: impl Into<Vec<u8>>) {
        self.scripts
            .insert(path.as_str().to_owned(), first_line.into());
    }
}

/// What the engine lists for [`home_plan`] besides `home/` and every
/// `home.NAME/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wanted {
    /// The file or tree each `[files]` entry of any layer names.
    pub trees: Vec<RelPath>,
    /// The workspace-relative directory paths named by `{ link = "dir/", whole = true }` (#612).
    pub whole_trees: Vec<RelPath>,
    /// The script of each hook of any layer.
    pub scripts: Vec<RelPath>,
    /// Workspace globs named in `inputs` by any hook of any layer (`#795`).
    pub hook_globs: Vec<Glob>,
}

/// The paths of the workspace the plan of any environment reads.
pub fn wanted(m: &Manifest) -> Wanted {
    let tables = std::iter::once(m.files()).chain(m.environments().values().map(|e| &e.files));
    let mut trees = Vec::new();
    let mut whole_trees = Vec::new();
    for rule in tables.flat_map(Map::values) {
        match &rule.value {
            FileRule::Link(origin)
            | FileRule::Copy { from: origin, .. }
            | FileRule::Seed { from: origin, .. }
            | FileRule::Block(origin) => {
                if let Origin::Workspace { path, .. } = origin {
                    trees.push(path.clone());
                }
            }
            FileRule::WholeLink { path, .. } => {
                whole_trees.push(path.clone());
            }
            FileRule::Patch { keys, .. } => {
                if let PatchKeys::File(path) = keys {
                    trees.push(path.clone());
                }
            }
            FileRule::Tool { .. } | FileRule::Symlink(_) | FileRule::Absent => {}
        }
    }
    trees.sort();
    trees.dedup();
    whole_trees.sort();
    whole_trees.dedup();
    let hooks = std::iter::once(m.hooks()).chain(m.environments().values().map(|e| &e.hooks));
    let mut scripts = Vec::new();
    let mut hook_globs = Vec::new();
    for hook in hooks.flat_map(Map::values) {
        scripts.push(hook.value.run.clone());
        for selector in &hook.value.inputs {
            if let InputSelector::Workspace(glob) = &selector.value {
                hook_globs.push(glob.clone());
            }
        }
    }
    scripts.sort();
    scripts.dedup();
    hook_globs.sort();
    hook_globs.dedup();
    Wanted {
        trees,
        whole_trees,
        scripts,
        hook_globs,
    }
}

pub(super) fn lossy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}
