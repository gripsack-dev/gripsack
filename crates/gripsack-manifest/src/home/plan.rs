//! Spec: docs/spec/manifest.md
//!
//! The types of the plan.

use super::listing::Leaf;
use crate::diag::{Diagnostic, Span};
use crate::document::Format;
use crate::model::{EnvExpr, Map, PatchKeys};
use crate::names::{
    CommandName, Destination, EnvName, ExternalTarget, Glob, HookName, RelPath, ToolName,
    UrlPrefix, VarName,
};
use crate::resolve::{self, ResolvedTool, StorePath};

/// How an entry reaches its destination.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// A link that follows the current generation.
    Link,
    /// A real file.
    Copy,
    /// The lines between Gripsack's markers.
    Block,
    /// Some keys of a file whose other keys are a program's.
    Patch,
    /// A real file, written once where nothing is.
    Seed,
    /// Nothing.
    Absent,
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

impl ToolPath {
    /// The part `path` names; a glob without `*` and `?` names one path.
    pub fn of(path: Option<&Glob>) -> Self {
        match path {
            None => ToolPath::Root,
            Some(glob) if glob.as_str().contains(['*', '?']) => ToolPath::Glob(glob.clone()),
            Some(glob) => match RelPath::new(glob.as_str()) {
                Ok(path) => ToolPath::Path(path),
                Err(_) => ToolPath::Glob(glob.clone()),
            },
        }
    }
}

/// Where a destination's content comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Content {
    /// `{ absent = true }`: no content.
    Absent,
    /// A file or a link of the workspace, by its path from the root.
    File {
        /// The path from the workspace's root.
        path: RelPath,
        /// What the listing found there.
        leaf: Leaf,
    },
    /// `{ patch = … }`: the keys, or the file of the workspace that has them.
    Patch {
        /// How the destination is written.
        format: Format,
        /// The keys and what they hold.
        keys: PatchKeys,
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
    /// No other user may read it: declared, for a copy or a seed.
    pub private: bool,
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
        value: Option<EnvExpr>,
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
    /// Its own variables, ascending by name, each laid over the environment's.
    pub env: Vec<(VarName, EnvExpr)>,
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
    pub vars: Map<VarName, EnvExpr>,
    /// The download mirrors, ascending by upstream prefix.
    pub mirrors: Vec<(UrlPrefix, UrlPrefix)>,
    /// What does not refuse the plan: `W0131`.
    pub warnings: Vec<Diagnostic>,
}
