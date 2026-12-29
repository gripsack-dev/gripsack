//! Spec: docs/spec/manifest.md
//!
//! The home plan: what an environment deploys, as a pure function of the
//! file, the lock, the environment's name and a listing of the workspace.
//! The engine lists; nothing here reads a file, so `grip check` plans every
//! environment on any machine and `grip plan` is tested without a
//! filesystem.
//!
//! A destination comes from one of three places: a command of a tool
//! (`~/.local/bin/NAME`, or `DIR/NAME` where the environment names a
//! command directory with `bin`), a file of the merged home tree (`home/`, then
//! `home.NAME/` of each layer), or an entry of the merged `[files]` table,
//! a tree expanded to its files. Layer folding, hidden-leaf refusal (`E0128`),
//! case-folding clashes, command clashes, and prefix containment (`E0129`) are
//! all decided by `gripsack_kernel::overlay::resolve_overlay` (`#840`). A
//! hook's interpreter is read from the first line of its script
//! (docs/spec/deploy.md, Hooks).

use crate::diag::{Code, Diagnostic, Report, Span, Spanned};
use crate::layers;
use crate::lock::Lock;
use crate::model::{
    EnvValue, FileRule, Hook, HookValue, InputSelector, Manifest, Map, Origin, ToolMode,
};
use crate::names::{
    CommandName, Destination, EnvName, ExternalTarget, Glob, HookName, RelPath, ToolName,
    UrlPrefix, VarName,
};
use crate::resolve::{self, ResolvedTool, StorePath};
use gripsack_kernel::glob;
use gripsack_kernel::inputs;
use gripsack_kernel::overlay::{EntryKind, OverlayClaim, OverlayError, resolve_overlay_sorted};
use std::collections::{BTreeMap, BTreeSet};

/// The directory of a workspace whose files are deployed at the same path
/// under `~`. A layer's own is `home.NAME`.
pub const HOME_TREE: &str = "home";

/// The directory commands are linked into unless an environment names
/// another with `bin` (docs/spec/env.md).
pub const COMMANDS: &str = "~/.local/bin";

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
    leaves: BTreeMap<Vec<u8>, Leaf>,
    home_dirs: BTreeSet<Vec<u8>>,
    whole_sources: BTreeMap<String, WholeSource>,
    scripts: BTreeMap<String, Vec<u8>>,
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
            FileRule::Link(origin) | FileRule::Copy(origin) | FileRule::Block(origin) => {
                if let Origin::Workspace { path, .. } = origin {
                    trees.push(path.clone());
                }
            }
            FileRule::WholeLink { path, .. } => {
                whole_trees.push(path.clone());
            }
            FileRule::Tool { .. } | FileRule::Symlink(_) => {}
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

/// How an entry reaches its destination.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// A link that follows the current generation.
    Link,
    /// A real file.
    Copy,
    /// The lines between Gripsack's markers.
    Block,
}

/// The part of a tool's tree an entry names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolPath {
    /// The whole tree.
    Root,
    /// This entry of it.
    Path(RelPath),
    /// The one entry the glob matches; the engine finds it in the tree.
    Glob(Glob),
}

/// Where a destination's content comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Content {
    /// A file or a link of the workspace, by its path from the root.
    File {
        /// The path from the workspace's root.
        path: RelPath,
        /// What the listing found there.
        leaf: Leaf,
    },
    /// `{ link = "dir/", whole = true }` (#612): one real workspace directory
    /// deployed as a single read-only link to a shared store tree.
    WholeTree {
        /// The directory path from the workspace's root (no trailing `/`).
        path: RelPath,
        /// Globs relative to `path` left out before hashing and publishing.
        exclude: Vec<Glob>,
    },
    /// A tool's tree, or an entry of it.
    Tool {
        /// The tool, which is one of [`HomePlan::tools`].
        tool: ToolName,
        /// The part of its tree.
        path: ToolPath,
        /// Globs relative to the copied root (empty for `Mode::Link`, `#711`).
        exclude: Vec<Glob>,
    },
    /// `{ symlink = "/PATH" }`: the path the generation's link names,
    /// outside the workspace and the store; it is never read (#613).
    External {
        /// The target, as written.
        target: ExternalTarget,
    },
    /// A command launcher (`#611`): materialized as a derived one-command
    /// executable tree `store/DIGEST/COMMAND`.
    Launcher {
        /// The tool declaring this launcher in `bin`.
        owner: ToolName,
        /// The exported command name.
        command: CommandName,
        /// The canonical locked recipe and resolved referenced tool trees.
        launcher: resolve::ResolvedLauncher,
    },
}

/// One destination of the plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DestinationPlan {
    /// Where it is deployed.
    pub destination: Destination,
    /// How.
    pub mode: Mode,
    /// From what.
    pub content: Content,
    /// A command of a tool. In `~/.local/bin` its link resolves through
    /// `current/bin/`; in a command directory, like an explicit entry at
    /// that path.
    pub command: bool,
    /// The layer that supplies the content; `None` is the default.
    pub layer: Option<EnvName>,
    /// The `[files]` entry or the tool that gives it; none for a home file.
    pub span: Option<Span>,
}

/// The program a hook's script is given to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Interpreter {
    /// `env NAME`: a program of the environment, in a tool's tree.
    Environment {
        /// The tool that has it, one of [`HomePlan::tools`].
        tool: ToolName,
        /// The program's path in the tool's tree.
        path: RelPath,
    },
    /// `env NAME`: a command launcher of the environment (`#611`).
    Launcher {
        /// The launcher command name.
        command: CommandName,
        /// The tool declaring the launcher.
        owner: ToolName,
        /// The canonical recipe and resolved referenced tool trees.
        launcher: resolve::ResolvedLauncher,
    },
    /// An absolute path: a program of the machine, with at most one
    /// argument before the script.
    Machine {
        /// The path, as the line has it.
        program: String,
        /// The rest of the line.
        argument: Option<String>,
    },
}

/// The value of a hook's own variable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookVar {
    /// As written.
    Literal(EnvValue),
    /// The path of a tool's tree, or of an entry of it.
    Tool {
        /// The tool, one of [`HomePlan::tools`].
        tool: ToolName,
        /// The part of its tree.
        path: ToolPath,
    },
    /// A deployed overlay destination (`{ dest = "~/…" | "/…" }`, `#795`).
    Destination(Destination),
}

/// One resolved input of a hook (`#795`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolvedHookInput {
    /// One resolved overlay destination matched by a destination glob.
    Destination(Destination),
    /// A workspace glob observed in Ring 2's single-pass confined walk.
    Workspace(Glob),
    /// A manifest `[env]` variable (`hook.env` overrides folded `[env]`; `None` if unset in this environment).
    Variable {
        /// The variable name.
        name: VarName,
        /// Its effective value in this environment, or `None` when unset.
        value: Option<HookVar>,
    },
    /// A resolved tool (whole tree or glob over entries).
    Tool {
        /// The tool, one of [`HomePlan::tools`].
        tool: ToolName,
        /// Optional glob over entries of the tool's tree (`None` for the whole tree).
        path: Option<Glob>,
    },
    /// A predecessor hook that executes earlier in [`HomePlan::hooks`].
    Hook(HookName),
}

/// One hook of the plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookPlan {
    /// Its name; [`HomePlan::hooks`] is emitted in scheduled topological order.
    pub name: HookName,
    /// Its script, from the workspace's root.
    pub script: RelPath,
    /// What runs the script.
    pub interpreter: Interpreter,
    /// Its own variables, ascending by name.
    pub env: Vec<(VarName, HookVar)>,
    /// Resolved inputs across all five namespaces (`#795`).
    pub inputs: Vec<ResolvedHookInput>,
    /// Direct predecessor hooks (`{ hook = "NAME" }`), ascending.
    pub predecessors: Vec<HookName>,
    /// The layer that supplies it; `None` is the default.
    pub layer: Option<EnvName>,
}

/// What an environment deploys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomePlan {
    /// The environment; `None` is the default.
    pub env: Option<EnvName>,
    /// Every destination, ascending.
    pub destinations: Vec<DestinationPlan>,
    /// Every hook, in scheduled topological order (`kernel::inputs::schedule_hooks`).
    pub hooks: Vec<HookPlan>,
    /// Every tool the plan refers to, ascending by name: the environment's
    /// and those a `[files]` entry or a hook names.
    pub tools: Vec<ResolvedTool>,
    /// The environment's commands and where each program is.
    pub commands: Map<CommandName, StorePath>,
    /// The environment's command launchers (`#611`).
    pub launchers: Map<CommandName, resolve::ResolvedLauncher>,
    /// The command directory when it is not `~/.local/bin` (1.1, #610).
    pub bin: Option<Destination>,
    /// The environment's variables, for the session files.
    pub vars: Map<VarName, EnvValue>,
    /// The download mirrors, ascending by upstream prefix.
    pub mirrors: Vec<(UrlPrefix, UrlPrefix)>,
    /// What does not refuse the plan: `W0131`.
    pub warnings: Vec<Diagnostic>,
}

/// Whether `path` matches `glob`: component by component, `*` and `?`
/// within one, and a component `**` for any number of them.
pub fn matches(glob: &Glob, path: &str) -> bool {
    let pattern: Vec<Vec<u8>> = glob
        .as_str()
        .split('/')
        .map(|part| part.as_bytes().to_vec())
        .collect();
    let parts: Vec<Vec<u8>> = path
        .split('/')
        .map(|part| part.as_bytes().to_vec())
        .collect();
    glob::path(&pattern, &parts)
}

/// Whether `path` or a directory above it matches one of `globs`: what an
/// `exclude` leaves out, a directory with everything below it.
pub fn is_excluded(globs: &[Glob], path: &str) -> bool {
    excluded(globs, path)
}

/// Whether `path` or a directory above it matches one of `globs`: what an
/// `exclude` leaves out, a directory with everything below it.
fn excluded<'g>(globs: impl IntoIterator<Item = &'g Glob>, path: &str) -> bool {
    let prefixes: Vec<&str> = path
        .match_indices('/')
        .filter_map(|(at, _)| path.get(..at))
        .chain(std::iter::once(path))
        .collect();
    globs
        .into_iter()
        .any(|glob| prefixes.iter().any(|prefix| matches(glob, prefix)))
}

/// A glob without `*` and `?` names one path.
fn tool_path(path: Option<&Glob>) -> ToolPath {
    match path {
        None => ToolPath::Root,
        Some(glob) if glob.as_str().contains(['*', '?']) => ToolPath::Glob(glob.clone()),
        Some(glob) => match RelPath::new(glob.as_str()) {
            Ok(path) => ToolPath::Path(path),
            Err(_) => ToolPath::Glob(glob.clone()),
        },
    }
}

/// The layers of the environment, with what the plan is folded over.
struct Layers {
    order: Vec<Option<EnvName>>,
}

impl Layers {
    fn name(&self, layer: u32) -> Option<EnvName> {
        usize::try_from(layer)
            .ok()
            .and_then(|index| self.order.get(index))
            .cloned()
            .flatten()
    }

    /// The position of the layer whose home tree is the directory `top`.
    fn of_tree(&self, top: &[u8]) -> Option<u32> {
        let position = self.order.iter().position(|layer| match layer {
            None => top == HOME_TREE.as_bytes(),
            Some(name) => top
                .strip_prefix(HOME_TREE.as_bytes())
                .and_then(|rest| rest.strip_prefix(b"."))
                .is_some_and(|rest| rest == name.as_str().as_bytes()),
        })?;
        u32::try_from(position).ok()
    }

    /// How a diagnostic names a layer's `[files]` table.
    fn files_table(&self, layer: u32) -> String {
        match self.name(layer) {
            None => String::from("`[files]`"),
            Some(name) => format!("`[environments.{name}.files]`"),
        }
    }
}

/// A file of a layer's home tree.
#[derive(Debug, Clone)]
struct HomeFile {
    path: RelPath,
    leaf: Leaf,
    layer: u32,
}

/// An entry of a layer's `[files]` table at one destination, a tree
/// already expanded.
#[derive(Debug, Clone)]
struct Ruled {
    mode: Mode,
    /// `None`: the file of the merged home tree.
    content: Option<Content>,
    layer: u32,
    span: Span,
}

/// Deterministic path-component interner for lowering destinations into
/// `gripsack_kernel::overlay::OverlayClaim`.
#[derive(Default)]
struct Interner {
    ids: BTreeMap<String, u32>,
}

impl Interner {
    fn component(&mut self, part: &str) -> u32 {
        if let Some(&id) = self.ids.get(part) {
            return id;
        }
        let id = u32::try_from(self.ids.len()).unwrap_or(u32::MAX);
        self.ids.insert(part.to_owned(), id);
        id
    }

    fn path(&mut self, text: &str) -> Vec<u32> {
        text.split('/').map(|part| self.component(part)).collect()
    }
}

/// Fold exact-destination home tree leaves across layers via `resolve_overlay`.
fn merge_home_tree(
    interner: &mut Interner,
    files: Vec<(Destination, HomeFile)>,
) -> BTreeMap<Destination, HomeFile> {
    let mut claims: Vec<OverlayClaim> = files
        .iter()
        .enumerate()
        .filter_map(|(index, (destination, file))| {
            let exact = interner.path(destination.as_str());
            Some(OverlayClaim {
                path: exact.clone(),
                case_key: exact,
                layer: file.layer,
                kind: EntryKind::TreeLeaf,
                payload: u32::try_from(index).ok()?,
            })
        })
        .collect();
    claims.sort_by(|a, b| {
        a.case_key
            .cmp(&b.case_key)
            .then_with(|| a.payload.cmp(&b.payload))
    });
    let Ok(won) = resolve_overlay_sorted(&claims) else {
        return BTreeMap::new();
    };
    let mut tree = BTreeMap::new();
    for entry in won {
        if let Some((destination, file)) = usize::try_from(entry.payload)
            .ok()
            .and_then(|i| files.get(i))
        {
            tree.insert(destination.clone(), file.clone());
        }
    }
    tree
}

/// Fold exact-destination `[files]` rules across layers via `resolve_overlay`,
/// surfacing same-layer duplicate destinations as `E0129`.
fn merge_file_table(
    interner: &mut Interner,
    layers: &Layers,
    entries: Vec<(Destination, Ruled)>,
    diagnostics: &mut Vec<Diagnostic>,
) -> BTreeMap<Destination, Ruled> {
    let mut claims: Vec<OverlayClaim> = entries
        .iter()
        .enumerate()
        .filter_map(|(index, (destination, entry))| {
            let exact = interner.path(destination.as_str());
            Some(OverlayClaim {
                path: exact.clone(),
                case_key: exact,
                layer: entry.layer,
                kind: EntryKind::FileRule { whole_dir: false },
                payload: u32::try_from(index).ok()?,
            })
        })
        .collect();
    claims.sort_by(|a, b| {
        a.case_key
            .cmp(&b.case_key)
            .then_with(|| a.payload.cmp(&b.payload))
    });
    let won = loop {
        match resolve_overlay_sorted(&claims) {
            Ok(won) => break won,
            Err(OverlayError::PathClash { first, second }) => {
                if let (Some((first_dest, first_entry)), Some((second_dest, second_entry))) = (
                    usize::try_from(first).ok().and_then(|i| entries.get(i)),
                    usize::try_from(second).ok().and_then(|i| entries.get(i)),
                ) {
                    if first_dest == second_dest {
                        diagnostics.push(
                            Diagnostic::new(
                                Code::DestinationClash,
                                format!(
                                    "`{second_dest}` is given twice in {}",
                                    layers.files_table(second_entry.layer)
                                ),
                            )
                            .at(second_entry.span)
                            .label(first_entry.span, "the other entry")
                            .help(
                                "keep one of the two, or leave the file out of the tree with `exclude`",
                            ),
                        );
                    } else {
                        let (outer_dest, outer_entry, inner_dest, inner_entry) =
                            if first_dest.as_str().len() <= second_dest.as_str().len() {
                                (first_dest, first_entry, second_dest, second_entry)
                            } else {
                                (second_dest, second_entry, first_dest, first_entry)
                            };
                        diagnostics.push(
                            Diagnostic::new(
                                Code::DestinationClash,
                                format!(
                                    "`{inner_dest}` lies inside `{outer_dest}`, which is a destination itself"
                                ),
                            )
                            .at(inner_entry.span)
                            .label(outer_entry.span, "the containing destination")
                            .help(
                                "a destination is a file or a link, never a directory with destinations below it: remove one of the two",
                            ),
                        );
                    }
                }
                let before = claims.len();
                claims.retain(|claim| claim.payload != second);
                if claims.len() == before {
                    break Vec::new();
                }
            }
            Err(OverlayError::HiddenLeaf { .. }) => break Vec::new(),
        }
    };
    let mut table = BTreeMap::new();
    for entry in won {
        if let Some((destination, ruled)) = usize::try_from(entry.payload)
            .ok()
            .and_then(|i| entries.get(i))
        {
            table.insert(destination.clone(), ruled.clone());
        }
    }
    table
}

fn lossy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Every file of the home trees of the environment's layers, by layer.
fn home_files(
    m: &Manifest,
    layers: &Layers,
    listing: &WorkspaceListing,
    diagnostics: &mut Vec<Diagnostic>,
) -> Vec<(Destination, HomeFile)> {
    let exclude: Vec<&Glob> = m.home().exclude.iter().map(|glob| &glob.value).collect();
    let mut found = Vec::new();
    for (path, leaf) in &listing.leaves {
        let Some(slash) = path.iter().position(|byte| *byte == b'/') else {
            continue;
        };
        let (Some(top), Some(rest)) = (path.get(..slash), path.get(slash.saturating_add(1)..))
        else {
            continue;
        };
        let Some(layer) = layers.of_tree(top) else {
            continue;
        };
        let invalid = |why: &str| {
            Diagnostic::new(
                Code::InvalidPath,
                format!("`{}` cannot be deployed: {why}", lossy(path)),
            )
            .help("rename the file, or leave it out with `exclude` under `[home]`")
        };
        let (Ok(rest), Ok(whole)) = (std::str::from_utf8(rest), std::str::from_utf8(path)) else {
            diagnostics.push(invalid("its name is not UTF-8"));
            continue;
        };
        if excluded(exclude.iter().copied(), rest) {
            continue;
        }
        match (Destination::new(&format!("~/{rest}")), RelPath::new(whole)) {
            (Ok(destination), Ok(path)) => found.push((
                destination,
                HomeFile {
                    path,
                    leaf: *leaf,
                    layer,
                },
            )),
            (Err(why), _) | (_, Err(why)) => diagnostics.push(invalid(why.0)),
        }
    }
    found
}

/// `E0126`: an entry whose source the workspace does not have.
fn no_source(span: Span, what: String, help: &str) -> Diagnostic {
    Diagnostic::new(Code::FilesSource, what).at(span).help(help)
}

/// The file or the files of the tree at `path`, each with its path below
/// `path` (empty for a file).
fn sources(
    listing: &WorkspaceListing,
    path: &RelPath,
    exclude: &[Glob],
) -> Vec<(String, RelPath, Leaf)> {
    if let Some(leaf) = listing.leaves.get(path.as_str().as_bytes()) {
        return vec![(String::new(), path.clone(), *leaf)];
    }
    let prefix = format!("{path}/");
    listing
        .leaves
        .range(prefix.clone().into_bytes()..)
        .take_while(|(found, _)| found.starts_with(prefix.as_bytes()))
        .filter_map(|(found, leaf)| {
            let whole = std::str::from_utf8(found).ok()?;
            let below = whole.strip_prefix(prefix.as_str())?;
            if excluded(exclude, below) {
                return None;
            }
            Some((below.to_owned(), RelPath::new(whole).ok()?, *leaf))
        })
        .collect()
}

/// One layer's `[files]` table, a tree expanded to its files.
fn ruled(
    m: &Manifest,
    layers: &Layers,
    layer: u32,
    listing: &WorkspaceListing,
    diagnostics: &mut Vec<Diagnostic>,
) -> Vec<(Destination, Ruled)> {
    let name = layers.name(layer);
    let Some(table) = layers::files_of(m, name.as_ref()) else {
        return Vec::new();
    };
    let mut entries: Vec<(Destination, Ruled)> = Vec::new();
    for (destination, rule) in table.iter() {
        let span = rule.span;
        let (mode, origin) = match &rule.value {
            FileRule::Link(origin) => (Mode::Link, origin),
            FileRule::WholeLink { path, exclude } => {
                let mut combined: Vec<Glob> = m
                    .files_exclude()
                    .iter()
                    .map(|glob| glob.value.clone())
                    .collect();
                combined.extend(exclude.iter().cloned());
                match listing.whole_sources.get(path.as_str()) {
                    Some(WholeSource::Directory) => entries.push((
                        destination.clone(),
                        Ruled {
                            mode: Mode::Link,
                            content: Some(Content::WholeTree {
                                path: path.clone(),
                                exclude: combined,
                            }),
                            layer,
                            span,
                        },
                    )),
                    Some(WholeSource::File) => diagnostics.push(no_source(
                        span,
                        format!("`{path}` is a file, not a directory, for whole-directory link `{destination}`"),
                        "point `link` at a workspace directory, or remove `whole = true` to link one file",
                    )),
                    Some(WholeSource::Symlink) => diagnostics.push(no_source(
                        span,
                        format!("`{path}` is a symlink or lies behind a symlink for whole-directory link `{destination}`"),
                        "`whole = true` requires a real directory inside the workspace with no symlink ancestors",
                    )),
                    Some(WholeSource::Other) => diagnostics.push(no_source(
                        span,
                        format!("`{path}` is not a real directory for whole-directory link `{destination}`"),
                        "name a real directory inside the workspace",
                    )),
                    None => diagnostics.push(no_source(
                        span,
                        format!("the workspace has no directory `{path}` for whole-directory link `{destination}`"),
                        "name an existing directory of the workspace, from its root",
                    )),
                }
                continue;
            }
            FileRule::Copy(origin) => (Mode::Copy, origin),
            FileRule::Block(origin) => (Mode::Block, origin),
            FileRule::Tool {
                tool,
                path,
                mode: tool_mode,
                exclude,
            } => {
                let deploy_mode = match tool_mode {
                    ToolMode::Link => Mode::Link,
                    ToolMode::Copy => Mode::Copy,
                };
                entries.push((
                    destination.clone(),
                    Ruled {
                        mode: deploy_mode,
                        content: Some(Content::Tool {
                            tool: tool.value.clone(),
                            path: tool_path(path.as_ref()),
                            exclude: exclude.clone(),
                        }),
                        layer,
                        span,
                    },
                ));
                continue;
            }
            FileRule::Symlink(target) => {
                entries.push((
                    destination.clone(),
                    Ruled {
                        mode: Mode::Link,
                        content: Some(Content::External {
                            target: target.clone(),
                        }),
                        layer,
                        span,
                    },
                ));
                continue;
            }
        };
        let (path, exclude) = match origin {
            Origin::Mirror => {
                entries.push((
                    destination.clone(),
                    Ruled {
                        mode,
                        content: None,
                        layer,
                        span,
                    },
                ));
                continue;
            }
            Origin::Workspace { path, exclude } => (path, exclude),
        };
        let mut combined: Vec<Glob> = m
            .files_exclude()
            .iter()
            .map(|glob| glob.value.clone())
            .collect();
        combined.extend(exclude.iter().cloned());
        let found = sources(listing, path, &combined);
        if found.is_empty() {
            diagnostics.push(no_source(
                span,
                format!("the workspace has no file or tree `{path}` for `{destination}`"),
                "name a file or a directory of the workspace, from its root",
            ));
        }
        let tree = found.iter().any(|(below, _, _)| !below.is_empty());
        if tree && mode == Mode::Block {
            diagnostics.push(no_source(
                span,
                format!("`{path}` is a directory, and a block comes from one file"),
                "name the one file whose content goes between the markers",
            ));
            continue;
        }
        for (below, path, leaf) in found {
            let at = if below.is_empty() {
                Ok(destination.clone())
            } else {
                Destination::new(&format!("{destination}/{below}"))
            };
            match at {
                Ok(at) => entries.push((
                    at,
                    Ruled {
                        mode,
                        content: Some(Content::File { path, leaf }),
                        layer,
                        span,
                    },
                )),
                Err(why) => diagnostics.push(
                    Diagnostic::new(
                        Code::InvalidPath,
                        format!("`{path}` cannot be deployed: {}", why.0),
                    )
                    .at(span),
                ),
            }
        }
    }
    entries
}

/// `E0128`: a home file that an entry with its own source hides.
fn hidden(
    layers: &Layers,
    destination: &Destination,
    file: &HomeFile,
    entry: &Ruled,
) -> Diagnostic {
    let diagnostic = Diagnostic::new(
        Code::HiddenHomeFile,
        format!(
            "`{}` is never deployed: the entry of `{destination}` in {} names another source",
            file.path,
            layers.files_table(entry.layer)
        ),
    )
    .at(entry.span);
    if file.layer == entry.layer {
        diagnostic.help(format!(
            "remove `{}`, or write `\"{destination}\" = \"link\"`, `\"copy\"` or `\"block\"` to deploy it",
            file.path
        ))
    } else {
        diagnostic.help(format!(
            "write `\"{destination}\" = \"link\"` in {} to deploy it on that machine",
            layers.files_table(file.layer)
        ))
    }
}

fn at(diagnostic: Diagnostic, span: Option<Span>) -> Diagnostic {
    match span {
        Some(span) => diagnostic.at(span),
        None => diagnostic,
    }
}

/// `E0125`, for a line that names no interpreter.
fn no_interpreter(hook: &HookName, span: Span, why: &str) -> Diagnostic {
    Diagnostic::new(
        Code::HookInterpreter,
        format!("the first line of the hook `{hook}` names no interpreter: {why}"),
    )
    .at(span)
    .help("write `#!/usr/bin/env NAME` for a command or a tool of the environment, or an absolute path such as `#!/bin/sh` for a program of the machine")
}

/// The longest first line that is read: what Linux reads of one.
const LINE: usize = 255;

/// What the first line of a script says, before the environment is asked.
enum Shebang<'l> {
    /// No `#!`: `/bin/sh`.
    Shell,
    /// `env NAME`.
    Env(&'l str),
    /// An absolute path and the rest of the line.
    Path(&'l str, Option<&'l str>),
}

/// The table of docs/spec/deploy.md, "Hooks", without the environment.
fn shebang(line: &[u8]) -> Result<Shebang<'_>, &'static str> {
    let Some(rest) = line.strip_prefix(b"#!") else {
        return Ok(Shebang::Shell);
    };
    if line.len() > LINE {
        return Err("it is longer than 255 bytes");
    }
    let Ok(rest) = std::str::from_utf8(rest) else {
        return Err("it is not UTF-8");
    };
    if rest.chars().any(char::is_control) {
        return Err("it has a control character");
    }
    let blank = ' ';
    let rest = rest.trim_matches(blank);
    let (program, argument) = match rest.split_once(blank) {
        Some((program, argument)) => (program, Some(argument.trim_start_matches(blank))),
        None => (rest, None),
    };
    if !program.starts_with('/') {
        return Err("it is not an absolute path");
    }
    if program != "/usr/bin/env" && program != "/bin/env" {
        return Ok(Shebang::Path(program, argument));
    }
    match argument {
        None => Err("`env` is given no name"),
        Some(name) if name.starts_with('-') => Err("`env` is given an option"),
        Some(name) if name.contains(blank) => Err("`env` is given more than one word"),
        Some(name) => Ok(Shebang::Env(name)),
    }
}

/// The program `env NAME` names in the environment: its command `NAME`,
/// else `bin/NAME` of the tool called `NAME`.
fn of_environment(env: &resolve::ResolvedEnv, name: &str) -> Option<Interpreter> {
    let command = env
        .commands
        .iter()
        .find(|(command, _)| command.as_str() == name);
    if let Some((_, program)) = command {
        return Some(Interpreter::Environment {
            tool: program.tool.clone(),
            path: program.path.clone(),
        });
    }
    let launcher = env
        .launchers
        .iter()
        .find(|(command, _)| command.as_str() == name);
    if let Some((cmd, resolved)) = launcher {
        return Some(Interpreter::Launcher {
            command: cmd.clone(),
            owner: resolved.owner.clone(),
            launcher: resolved.clone(),
        });
    }
    let tool = env.tools.iter().find(|tool| tool.name.as_str() == name)?;
    Some(Interpreter::Environment {
        tool: tool.name.clone(),
        path: RelPath::new(&format!("bin/{name}")).ok()?,
    })
}

/// A hook's interpreter, from the first line of its script and the
/// environment.
fn interpreter(
    env: &resolve::ResolvedEnv,
    hook: &HookName,
    span: Span,
    line: &[u8],
) -> Result<Interpreter, Diagnostic> {
    match shebang(line).map_err(|why| no_interpreter(hook, span, why))? {
        Shebang::Shell => Ok(Interpreter::Machine {
            program: String::from("/bin/sh"),
            argument: None,
        }),
        Shebang::Path(program, argument) => Ok(Interpreter::Machine {
            program: program.to_owned(),
            argument: argument.map(str::to_owned),
        }),
        Shebang::Env(name) => of_environment(env, name).ok_or_else(|| {
            Diagnostic::new(
                Code::HookInterpreter,
                format!(
                    "the hook `{hook}` asks for `env {name}`, and the environment `{}` has no command and no tool `{name}`",
                    env.label()
                ),
            )
            .at(span)
            .note("`env NAME` is the environment's own; the machine's `PATH` is not searched")
            .help(format!(
                "write `#!/bin/{name}` for the machine's own, or add a tool that provides `{name}`"
            ))
        }),
    }
}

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
fn hooks(
    m: &Manifest,
    env: &resolve::ResolvedEnv,
    destinations: &[DestinationPlan],
    listing: &WorkspaceListing,
    diagnostics: &mut Vec<Diagnostic>,
) -> Vec<HookPlan> {
    let active = layers::hooks(m, env.name.as_ref());
    let name_to_id: BTreeMap<HookName, u32> = active
        .iter()
        .enumerate()
        .filter_map(|(idx, supplied)| Some((supplied.key.clone(), u32::try_from(idx).ok()?)))
        .collect();
    let id_to_name: Vec<&HookName> = active.iter().map(|supplied| supplied.key).collect();
    let dest_set: BTreeSet<&Destination> =
        destinations.iter().map(|plan| &plan.destination).collect();
    let dest_candidates: Vec<Vec<Vec<u8>>> = destinations
        .iter()
        .map(|plan| split_components(plan.destination.as_str()))
        .collect();

    let mut edges: Vec<(u32, u32)> = Vec::new();
    let mut edge_spans: BTreeMap<(u32, u32), Span> = BTreeMap::new();
    let mut built: Vec<Option<HookPlan>> = Vec::with_capacity(active.len());

    for (idx, supplied) in active.iter().enumerate() {
        let (name, hook): (&HookName, &Spanned<Hook>) = (supplied.key, supplied.value);
        let cur_id = u32::try_from(idx).unwrap_or(u32::MAX);

        // Validate `hook.env` including `{ dest = "…" }` against resolved overlay.
        let mut variables: Vec<(VarName, HookVar)> = Vec::new();
        let mut env_by_name: BTreeMap<&VarName, HookVar> = BTreeMap::new();
        for (variable, value) in hook.value.env.iter() {
            let lowered = match &value.value {
                HookValue::Literal(value) => HookVar::Literal(value.clone()),
                HookValue::Tool { tool, path } => HookVar::Tool {
                    tool: tool.value.clone(),
                    path: tool_path(path.as_ref()),
                },
                HookValue::Destination(dest) => {
                    if !dest_set.contains(&dest.value) {
                        diagnostics.push(
                            Diagnostic::new(
                                Code::UnboundHookInput,
                                format!(
                                    "hook `{name}` variable `{variable}` references destination `{}`, which environment `{}` does not deploy",
                                    dest.value,
                                    env.label()
                                ),
                            )
                            .at(dest.span)
                            .help("name a destination deployed by `home/`, `[files]`, or a tool command of this environment"),
                        );
                    }
                    HookVar::Destination(dest.value.clone())
                }
            };
            env_by_name.insert(variable, lowered.clone());
            variables.push((variable.clone(), lowered));
        }

        // Validate and lower `hook.inputs`.
        let mut dest_patterns: Vec<Vec<Vec<u8>>> = Vec::new();
        let mut resolved_inputs: Vec<ResolvedHookInput> = Vec::new();
        let mut predecessors: BTreeSet<HookName> = BTreeSet::new();
        for selector in &hook.value.inputs {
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
                        .cloned()
                        .or_else(|| env.vars.get(var).cloned().map(HookVar::Literal));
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
                InputSelector::Hook(pred) => match name_to_id.get(pred) {
                    Some(&pred_id) => {
                        let edge = (pred_id, cur_id);
                        if !edges.contains(&edge) {
                            edges.push(edge);
                        }
                        edge_spans.entry(edge).or_insert(selector.span);
                        if predecessors.insert(pred.clone()) {
                            resolved_inputs.push(ResolvedHookInput::Hook(pred.clone()));
                        }
                    }
                    None => {
                        diagnostics.push(
                            Diagnostic::new(
                                Code::UnboundHookInput,
                                format!(
                                    "hook `{name}` depends on hook `{pred}`, which is not active in environment `{}`",
                                    env.label()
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
            for matched_idx in inputs::select_paths(&dest_patterns, &dest_candidates) {
                if let Some(plan) = destinations.get(matched_idx) {
                    resolved_inputs.push(ResolvedHookInput::Destination(plan.destination.clone()));
                }
            }
        }

        let script = &hook.value.run;
        let Some(line) = listing.scripts.get(script.as_str()) else {
            diagnostics.push(
                Diagnostic::new(
                    Code::HookInterpreter,
                    format!("the workspace has no script `{script}` for the hook `{name}`"),
                )
                .at(hook.span)
                .help("name a script of the workspace, from its root"),
            );
            built.push(None);
            continue;
        };
        let interpreter = match interpreter(env, name, hook.span, line) {
            Ok(interpreter) => interpreter,
            Err(diagnostic) => {
                diagnostics.push(diagnostic);
                built.push(None);
                continue;
            }
        };
        built.push(Some(HookPlan {
            name: name.clone(),
            script: script.clone(),
            interpreter,
            env: variables,
            inputs: resolved_inputs,
            predecessors: predecessors.into_iter().collect(),
            layer: supplied.layer.clone(),
        }));
    }

    match inputs::schedule_hooks(active.len(), &edges) {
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
            let chain = find_cycle(&cycle_ids, &edges);
            let mut names: Vec<String> = chain
                .iter()
                .filter_map(|&(dep, _)| {
                    usize::try_from(dep)
                        .ok()
                        .and_then(|i| id_to_name.get(i))
                        .map(|n| format!("`{n}`"))
                })
                .collect();
            if let Some(first) = names.first().cloned() {
                names.push(first);
            }
            let summary = if names.is_empty() {
                String::from("hooks form a dependency cycle")
            } else {
                format!("hook dependency cycle: {}", names.join(" -> "))
            };
            let mut diag = Diagnostic::new(Code::HookCycle, summary)
                .help("remove one `{ hook = \"NAME\" }` dependency to break the cycle");
            for (step, &(dep, pred)) in chain.iter().enumerate() {
                if let Some(&span) = edge_spans.get(&(pred, dep)) {
                    if step == 0 {
                        diag = diag.at(span);
                    } else if let (Some(dep_name), Some(pred_name)) = (
                        usize::try_from(dep).ok().and_then(|i| id_to_name.get(i)),
                        usize::try_from(pred).ok().and_then(|i| id_to_name.get(i)),
                    ) {
                        diag = diag.label(span, format!("`{dep_name}` depends on `{pred_name}`"));
                    }
                }
            }
            diagnostics.push(diag);
            Vec::new()
        }
    }
}

/// Every tool the plan refers to, with the block of the lock that answers
/// for it: the environment's, and those an entry or a hook names from
/// another environment of the file.
fn tools(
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

/// `W0131`: a `home.NAME/` that no environment of the file deploys.
fn unmatched(m: &Manifest, listing: &WorkspaceListing) -> Vec<Diagnostic> {
    let prefix = format!("{HOME_TREE}.");
    listing
        .home_dirs
        .iter()
        .filter(|dir| {
            let name = std::str::from_utf8(dir)
                .ok()
                .and_then(|dir| dir.strip_prefix(prefix.as_str()))
                .and_then(|name| EnvName::new(name).ok());
            !name.is_some_and(|name| m.environments().contains_key(&name))
        })
        .map(|dir| {
            Diagnostic::new(
                Code::UnmatchedHomeDirectory,
                format!(
                    "`{}/` matches no environment of the file and is not deployed",
                    lossy(dir)
                ),
            )
            .help("name it after an environment, as in `home.NAME/` for `[environments.NAME]`")
        })
        .collect()
}

/// What the environment `env` deploys (`None` is the default): the commands
/// of its tools, the merged home tree under the merged `[files]` table, and
/// its hooks.
///
/// # Errors
///
/// Every finding, sorted by position: what [`resolve::declared`] refuses
/// (`E0402`, `E0220`, `E0215`); `E0106` for a name that cannot be deployed;
/// `E0125` for a hook without an interpreter; `E0126` for an entry without a
/// source; `E0128` for a home file an entry hides; `E0129` for a destination
/// given twice or inside another.
pub fn home_plan(
    m: &Manifest,
    lock: &Lock,
    env: Option<&EnvName>,
    listing: &WorkspaceListing,
) -> Result<HomePlan, Report> {
    let declared = resolve::declared(m, lock, env)?;
    resolved_home_plan(m, lock, env, listing, declared)
}

/// One candidate submitted to the final `resolve_overlay` pass of `home_plan`.
struct Candidate {
    plan: DestinationPlan,
    source: CandidateSource,
    layer: u32,
}

enum CandidateSource {
    TreeLeaf(HomeFile),
    FileRule(Ruled),
    Command {
        command: CommandName,
        tool: ToolName,
    },
}

/// Expand and merge workspace files into overlay candidates (before tool commands).
fn file_candidates(
    m: &Manifest,
    env: Option<&EnvName>,
    listing: &WorkspaceListing,
) -> (Layers, Interner, Vec<Candidate>, Vec<Diagnostic>) {
    let layers = Layers {
        order: layers::order(m, env),
    };
    let mut interner = Interner::default();
    let mut diagnostics = Vec::new();
    let count = u32::try_from(layers.order.len()).unwrap_or(u32::MAX);

    let files = home_files(m, &layers, listing, &mut diagnostics);
    let tree = merge_home_tree(&mut interner, files);

    let entries: Vec<(Destination, Ruled)> = (0..count)
        .flat_map(|layer| ruled(m, &layers, layer, listing, &mut diagnostics))
        .collect();
    let table = merge_file_table(&mut interner, &layers, entries, &mut diagnostics);

    let mut candidates = Vec::new();
    let mut consumed_by_mirror = BTreeSet::new();
    for (destination, entry) in &table {
        match &entry.content {
            Some(content) => {
                candidates.push(Candidate {
                    plan: DestinationPlan {
                        destination: destination.clone(),
                        mode: entry.mode,
                        content: content.clone(),
                        command: false,
                        layer: layers.name(entry.layer),
                        span: Some(entry.span),
                    },
                    source: CandidateSource::FileRule(entry.clone()),
                    layer: entry.layer,
                });
            }
            None => match tree.get(destination) {
                Some(file) => {
                    consumed_by_mirror.insert(destination.clone());
                    candidates.push(Candidate {
                        plan: DestinationPlan {
                            destination: destination.clone(),
                            mode: entry.mode,
                            content: Content::File {
                                path: file.path.clone(),
                                leaf: file.leaf,
                            },
                            command: false,
                            layer: layers.name(file.layer),
                            span: Some(entry.span),
                        },
                        source: CandidateSource::TreeLeaf(file.clone()),
                        layer: file.layer,
                    });
                }
                None => {
                    let help = match destination.under_home() {
                        Some(path) => format!(
                            "add the file `{HOME_TREE}/{path}`, or name its source: `{{ copy = \"PATH\" }}`"
                        ),
                        None => String::from(
                            "a destination outside `~` names its source: `{ copy = \"PATH\" }`",
                        ),
                    };
                    diagnostics.push(no_source(
                        entry.span,
                        format!("`{destination}` has no file under `{HOME_TREE}/`"),
                        &help,
                    ));
                }
            },
        }
    }
    for (destination, file) in &tree {
        if !consumed_by_mirror.contains(destination) {
            candidates.push(Candidate {
                plan: DestinationPlan {
                    destination: destination.clone(),
                    mode: Mode::Link,
                    content: Content::File {
                        path: file.path.clone(),
                        leaf: file.leaf,
                    },
                    command: false,
                    layer: layers.name(file.layer),
                    span: None,
                },
                source: CandidateSource::TreeLeaf(file.clone()),
                layer: file.layer,
            });
        }
    }
    (layers, interner, candidates, diagnostics)
}

/// Home-plan diagnostics for `check`. Without usable tool declarations,
/// only the workspace-file part of the plan can establish source errors.
pub fn check_home(
    m: &Manifest,
    lock: Option<&Lock>,
    env: Option<&EnvName>,
    listing: &WorkspaceListing,
) -> Option<Report> {
    if let Some(lock) = lock
        && let Ok(declared) = resolve::declared(m, lock, env)
    {
        return resolved_home_plan(m, lock, env, listing, declared).err();
    }
    let (_, _, _, mut diagnostics) = file_candidates(m, env, listing);
    diagnostics.retain(|diagnostic| diagnostic.code == Code::FilesSource);
    Report::new(diagnostics)
}

/// Resolve all home destinations (workspace trees, `[files]` rules, and tool
/// commands) through `gripsack_kernel::overlay::resolve_overlay`.
fn resolve_candidates(
    layers: &Layers,
    interner: &mut Interner,
    candidates: Vec<Candidate>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Vec<DestinationPlan> {
    let mut claims: Vec<OverlayClaim> = candidates
        .iter()
        .enumerate()
        .filter_map(|(index, candidate)| {
            let exact = interner.path(candidate.plan.destination.as_str());
            let folded = interner.path(&candidate.plan.destination.folded());
            let kind = match candidate.source {
                CandidateSource::TreeLeaf(_) => EntryKind::TreeLeaf,
                CandidateSource::FileRule(_) => EntryKind::FileRule {
                    whole_dir: matches!(candidate.plan.content, Content::WholeTree { .. }),
                },
                CandidateSource::Command { .. } => EntryKind::Command,
            };
            Some(OverlayClaim {
                path: exact,
                case_key: folded,
                layer: candidate.layer,
                kind,
                payload: u32::try_from(index).ok()?,
            })
        })
        .collect();

    claims.sort_by(|a, b| {
        a.case_key
            .cmp(&b.case_key)
            .then_with(|| a.payload.cmp(&b.payload))
    });
    let won = loop {
        match resolve_overlay_sorted(&claims) {
            Ok(won) => break won,
            Err(OverlayError::HiddenLeaf { leaf, rule }) => {
                if let (Some(leaf_cand), Some(rule_cand)) = (
                    usize::try_from(leaf).ok().and_then(|i| candidates.get(i)),
                    usize::try_from(rule).ok().and_then(|i| candidates.get(i)),
                ) && let (CandidateSource::TreeLeaf(file), CandidateSource::FileRule(entry)) =
                    (&leaf_cand.source, &rule_cand.source)
                {
                    if leaf_cand.plan.destination == rule_cand.plan.destination {
                        diagnostics.push(hidden(layers, &rule_cand.plan.destination, file, entry));
                    } else {
                        diagnostics.push(
                            Diagnostic::new(
                                Code::DestinationClash,
                                format!(
                                    "`{}` (from `{}`) lies inside whole-directory link `{}`",
                                    leaf_cand.plan.destination,
                                    file.path,
                                    rule_cand.plan.destination
                                ),
                            )
                            .at(entry.span)
                            .help(format!(
                                "remove `{}` (or exclude it under `[home]`), or remove `whole = true` on `{}`",
                                file.path, rule_cand.plan.destination
                            )),
                        );
                    }
                }
                let before = claims.len();
                claims.retain(|claim| claim.payload != leaf);
                if claims.len() == before {
                    break Vec::new();
                }
            }
            Err(OverlayError::PathClash { first, second }) => {
                let drop_payload = match (
                    usize::try_from(first).ok().and_then(|i| candidates.get(i)),
                    usize::try_from(second).ok().and_then(|i| candidates.get(i)),
                ) {
                    (Some(a), Some(b)) => {
                        let a_folded = a.plan.destination.folded();
                        let b_folded = b.plan.destination.folded();
                        if a.plan.destination == b.plan.destination {
                            match (&a.source, &b.source) {
                                (CandidateSource::Command { command, tool }, _) => {
                                    diagnostics.push(at(
                                        Diagnostic::new(
                                            Code::DestinationClash,
                                            format!(
                                                "`{}` is given twice: it is the command `{command}` of `{tool}`",
                                                a.plan.destination
                                            ),
                                        )
                                        .help(format!(
                                            "remove the entry, or expose the command under another name with `bin` in `{tool}`"
                                        )),
                                        b.plan.span,
                                    ));
                                    first
                                }
                                (_, CandidateSource::Command { command, tool }) => {
                                    diagnostics.push(at(
                                        Diagnostic::new(
                                            Code::DestinationClash,
                                            format!(
                                                "`{}` is given twice: it is the command `{command}` of `{tool}`",
                                                b.plan.destination
                                            ),
                                        )
                                        .help(format!(
                                            "remove the entry, or expose the command under another name with `bin` in `{tool}`"
                                        )),
                                        a.plan.span,
                                    ));
                                    second
                                }
                                _ => second,
                            }
                        } else if a_folded == b_folded {
                            let (early, late, drop_id) = if a.plan.destination <= b.plan.destination
                            {
                                (a, b, second)
                            } else {
                                (b, a, first)
                            };
                            diagnostics.push(at(
                                Diagnostic::new(
                                    Code::DestinationClash,
                                    format!(
                                        "`{}` and `{}` differ only in case and are one destination",
                                        early.plan.destination, late.plan.destination
                                    ),
                                )
                                .note("the file is written on one filesystem and applied on another, which may fold case")
                                .help("rename one of the two"),
                                late.plan.span.or(early.plan.span),
                            ));
                            drop_id
                        } else {
                            let (outer, inner, drop_id) = if a_folded.len() <= b_folded.len() {
                                (a, b, second)
                            } else {
                                (b, a, first)
                            };
                            diagnostics.push(at(
                                Diagnostic::new(
                                    Code::DestinationClash,
                                    format!(
                                        "`{}` lies inside `{}`, which is a destination itself",
                                        inner.plan.destination, outer.plan.destination
                                    ),
                                )
                                .help("a destination is a file or a link, never a directory with destinations below it: remove one of the two"),
                                inner.plan.span.or(outer.plan.span),
                            ));
                            drop_id
                        }
                    }
                    _ => second,
                };
                let before = claims.len();
                claims.retain(|claim| claim.payload != drop_payload);
                if claims.len() == before {
                    break Vec::new();
                }
            }
        }
    };

    let mut destinations: Vec<DestinationPlan> = won
        .into_iter()
        .filter_map(|entry| {
            usize::try_from(entry.payload)
                .ok()
                .and_then(|i| candidates.get(i))
                .map(|candidate| candidate.plan.clone())
        })
        .collect();
    destinations.sort_by(|a, b| a.destination.cmp(&b.destination));
    destinations
}

fn resolved_home_plan(
    m: &Manifest,
    lock: &Lock,
    env: Option<&EnvName>,
    listing: &WorkspaceListing,
    declared: resolve::ResolvedEnv,
) -> Result<HomePlan, Report> {
    let (layers, mut interner, mut candidates, mut diagnostics) = file_candidates(m, env, listing);
    // Every command of every tool of the environment, in its directory.
    let bin = layers::bin(m, env)
        .map(|(directory, _)| directory.value)
        .filter(|directory| directory.as_str() != COMMANDS);
    let directory = bin.as_ref().map_or(COMMANDS, Destination::as_str);
    let supplying = layers::tools(m, env);
    for (command, program) in declared.commands.iter() {
        let Ok(destination) = Destination::new(&format!("{directory}/{command}")) else {
            continue;
        };
        let supplied = supplying
            .iter()
            .find(|supplied| *supplied.key == program.tool);
        candidates.push(Candidate {
            plan: DestinationPlan {
                destination,
                mode: Mode::Link,
                content: Content::Tool {
                    tool: program.tool.clone(),
                    path: ToolPath::Path(program.path.clone()),
                    exclude: Vec::new(),
                },
                command: true,
                layer: supplied.and_then(|supplied| supplied.layer.clone()),
                span: supplied.map(|supplied| supplied.value.span),
            },
            source: CandidateSource::Command {
                command: command.clone(),
                tool: program.tool.clone(),
            },
            layer: 0,
        });
    }
    for (command, launcher) in declared.launchers.iter() {
        let Ok(destination) = Destination::new(&format!("{directory}/{command}")) else {
            continue;
        };
        let supplied = supplying
            .iter()
            .find(|supplied| *supplied.key == launcher.owner);
        candidates.push(Candidate {
            plan: DestinationPlan {
                destination,
                mode: Mode::Link,
                content: Content::Launcher {
                    owner: launcher.owner.clone(),
                    command: command.clone(),
                    launcher: launcher.clone(),
                },
                command: true,
                layer: supplied.and_then(|supplied| supplied.layer.clone()),
                span: supplied.map(|supplied| supplied.value.span),
            },
            source: CandidateSource::Command {
                command: command.clone(),
                tool: launcher.owner.clone(),
            },
            layer: 0,
        });
    }
    let destinations = resolve_candidates(&layers, &mut interner, candidates, &mut diagnostics);

    let hooks = hooks(m, &declared, &destinations, listing, &mut diagnostics);
    let tools = tools(m, lock, &declared, &destinations, &hooks, &mut diagnostics);
    if let Some(report) = Report::new(diagnostics) {
        return Err(report);
    }
    Ok(HomePlan {
        env: env.cloned(),
        destinations,
        hooks,
        tools,
        commands: declared.commands,
        launchers: declared.launchers,
        bin,
        vars: declared.vars,
        mirrors: layers::mirrors(m, env)
            .into_iter()
            .map(|supplied| (supplied.key.clone(), supplied.value.value.clone()))
            .collect(),
        warnings: unmatched(m, listing),
    })
}
