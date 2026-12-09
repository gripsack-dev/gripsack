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
//! a tree expanded to its files. Which layer supplies a key is the kernel's
//! grouped form of `layer::winners` (docs/spec/machines.md). A hook's interpreter is read
//! from the first line of its script (docs/spec/deploy.md, Hooks).

use crate::diag::{Code, Diagnostic, Report, Span, Spanned};
use crate::layers;
use crate::lock::Lock;
use crate::model::{EnvValue, FileRule, Hook, HookValue, Manifest, Map, Origin};
use crate::names::{
    CommandName, Destination, EnvName, ExternalTarget, Glob, HookName, RelPath, ToolName,
    UrlPrefix, VarName,
};
use crate::resolve::{self, ResolvedTool, StorePath};
use gripsack_kernel::glob;
use gripsack_kernel::layer::{Claim, grouped};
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

/// The workspace as the engine listed it: every file and link below `home/`,
/// each `home.NAME/` and each tree a `[files]` entry names, the `home.NAME`
/// directories themselves, and the first line of each hook's script.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkspaceListing {
    leaves: BTreeMap<Vec<u8>, Leaf>,
    home_dirs: BTreeSet<Vec<u8>>,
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
    /// The script of each hook of any layer.
    pub scripts: Vec<RelPath>,
}

/// The paths of the workspace the plan of any environment reads.
pub fn wanted(m: &Manifest) -> Wanted {
    let tables = std::iter::once(m.files()).chain(m.environments().values().map(|e| &e.files));
    let mut trees: Vec<RelPath> = tables
        .flat_map(Map::values)
        .filter_map(|rule| match &rule.value {
            FileRule::Link(origin) | FileRule::Copy(origin) | FileRule::Block(origin) => {
                match origin {
                    Origin::Workspace { path, .. } => Some(path.clone()),
                    Origin::Mirror => None,
                }
            }
            FileRule::Tool { .. } | FileRule::Symlink(_) => None,
        })
        .collect();
    trees.sort();
    trees.dedup();
    let hooks = std::iter::once(m.hooks()).chain(m.environments().values().map(|e| &e.hooks));
    let mut scripts: Vec<RelPath> = hooks
        .flat_map(Map::values)
        .map(|hook| hook.value.run.clone())
        .collect();
    scripts.sort();
    scripts.dedup();
    Wanted { trees, scripts }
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
    /// A tool's tree, or an entry of it.
    Tool {
        /// The tool, which is one of [`HomePlan::tools`].
        tool: ToolName,
        /// The part of its tree.
        path: ToolPath,
    },
    /// `{ symlink = "/PATH" }`: the path the generation's link names,
    /// outside the workspace and the store; it is never read (#613).
    External {
        /// The target, as written.
        target: ExternalTarget,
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
}

/// One hook of the plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookPlan {
    /// Its name; hooks run in name order.
    pub name: HookName,
    /// Its script, from the workspace's root.
    pub script: RelPath,
    /// What runs the script.
    pub interpreter: Interpreter,
    /// Its own variables, ascending by name.
    pub env: Vec<(VarName, HookVar)>,
    /// `watch`, as written: the workspace files whose bytes enter its
    /// digest. Empty is the 1.0 identity.
    pub watch: Vec<Glob>,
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
    /// Every hook, ascending by name.
    pub hooks: Vec<HookPlan>,
    /// Every tool the plan refers to, ascending by name: the environment's
    /// and those a `[files]` entry or a hook names.
    pub tools: Vec<ResolvedTool>,
    /// The environment's commands and where each program is.
    pub commands: Map<CommandName, StorePath>,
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
    let pattern: Vec<&str> = glob.as_str().split('/').collect();
    let parts: Vec<&str> = path.split('/').collect();
    components(&pattern, &parts)
}

fn components(pattern: &[&str], parts: &[&str]) -> bool {
    match pattern.split_first() {
        None => parts.is_empty(),
        Some((&"**", rest)) => {
            components(rest, parts)
                || parts
                    .split_first()
                    .is_some_and(|(_, tail)| components(pattern, tail))
        }
        Some((first, rest)) => parts.split_first().is_some_and(|(part, tail)| {
            glob::matches(first.as_bytes(), part.as_bytes()) && components(rest, tail)
        }),
    }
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

/// Assign a key to each group of equal destinations, then join each group
/// with its kernel winner. Stable sorting preserves the original first
/// entry (and span) when two entries have the winning layer.
fn latest<V>(
    rows: &mut [(Destination, V)],
    layer: impl Fn(&V) -> u32,
) -> BTreeMap<Destination, &V> {
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    let groups = || rows.chunk_by(|a, b| a.0 == b.0);
    let mut claims = Vec::with_capacity(rows.len());
    for (index, group) in groups().enumerate() {
        let Ok(key) = u32::try_from(index) else { break };
        claims.extend(group.iter().map(|(_, row)| Claim {
            key,
            layer: layer(row),
        }));
    }
    groups()
        .zip(grouped(&claims))
        .filter_map(|(group, winner)| {
            let (destination, row) = group.iter().find(|(_, row)| layer(row) == winner.layer)?;
            Some((destination.clone(), row))
        })
        .collect()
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
            FileRule::Copy(origin) => (Mode::Copy, origin),
            FileRule::Block(origin) => (Mode::Block, origin),
            FileRule::Tool { tool, path } => {
                entries.push((
                    destination.clone(),
                    Ruled {
                        mode: Mode::Link,
                        content: Some(Content::Tool {
                            tool: tool.value.clone(),
                            path: tool_path(path.as_ref()),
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
        let found = sources(listing, path, exclude);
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
    // One layer gives a destination once.
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let mut once: Vec<(Destination, Ruled)> = Vec::new();
    for (destination, entry) in entries {
        match once.last() {
            Some((last, first)) if *last == destination => diagnostics.push(
                Diagnostic::new(
                    Code::DestinationClash,
                    format!(
                        "`{destination}` is given twice in {}",
                        layers.files_table(layer)
                    ),
                )
                .at(entry.span)
                .label(first.span, "the other entry")
                .help("keep one of the two, or leave the file out of the tree with `exclude`"),
            ),
            _ => once.push((destination, entry)),
        }
    }
    once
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

/// `E0129` over the whole plan: one destination inside another, and two that
/// differ only in case.
fn clashes(destinations: &[DestinationPlan], diagnostics: &mut Vec<Diagnostic>) {
    let mut spellings: BTreeMap<String, &DestinationPlan> = BTreeMap::new();
    for plan in destinations {
        let folded = plan.destination.folded();
        if let Some(first) = spellings.get(&folded) {
            if first.destination != plan.destination {
                diagnostics.push(at(
                    Diagnostic::new(
                        Code::DestinationClash,
                        format!(
                            "`{}` and `{}` differ only in case and are one destination",
                            first.destination, plan.destination
                        ),
                    )
                    .note("the file is written on one filesystem and applied on another, which may fold case")
                    .help("rename one of the two"),
                    plan.span.or(first.span),
                ));
            }
        } else {
            spellings.insert(folded, plan);
        }
    }
    for plan in destinations {
        let folded = plan.destination.folded();
        let above = folded
            .match_indices('/')
            .filter_map(|(slash, _)| folded.get(..slash))
            .find_map(|prefix| spellings.get(prefix));
        if let Some(outer) = above {
            diagnostics.push(at(
                Diagnostic::new(
                    Code::DestinationClash,
                    format!(
                        "`{}` lies inside `{}`, which is a destination itself",
                        plan.destination, outer.destination
                    ),
                )
                .help("a destination is a file or a link, never a directory with destinations below it: remove one of the two"),
                plan.span.or(outer.span),
            ));
        }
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

/// The hooks of the environment, each with its interpreter.
fn hooks(
    m: &Manifest,
    env: &resolve::ResolvedEnv,
    listing: &WorkspaceListing,
    diagnostics: &mut Vec<Diagnostic>,
) -> Vec<HookPlan> {
    let mut plans = Vec::new();
    for supplied in layers::hooks(m, env.name.as_ref()) {
        let (name, hook): (&HookName, &Spanned<Hook>) = (supplied.key, supplied.value);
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
            continue;
        };
        let interpreter = match interpreter(env, name, hook.span, line) {
            Ok(interpreter) => interpreter,
            Err(diagnostic) => {
                diagnostics.push(diagnostic);
                continue;
            }
        };
        let variables = hook
            .value
            .env
            .iter()
            .map(|(variable, value)| {
                let value = match &value.value {
                    HookValue::Literal(value) => HookVar::Literal(value.clone()),
                    HookValue::Tool { tool, path } => HookVar::Tool {
                        tool: tool.value.clone(),
                        path: tool_path(path.as_ref()),
                    },
                };
                (variable.clone(), value)
            })
            .collect();
        plans.push(HookPlan {
            name: name.clone(),
            script: script.clone(),
            interpreter,
            env: variables,
            watch: hook
                .value
                .watch
                .iter()
                .map(|glob| glob.value.clone())
                .collect(),
            layer: supplied.layer,
        });
    }
    plans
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
        if let Content::Tool { tool, .. } = &plan.content {
            named.insert(tool);
        }
    }
    for hook in hooks {
        if let Interpreter::Environment { tool, .. } = &hook.interpreter {
            named.insert(tool);
        }
        for (_, value) in &hook.env {
            if let HookVar::Tool { tool, .. } = value {
                named.insert(tool);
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
    let (_, mut diagnostics) = file_destinations(m, env, listing);
    diagnostics.retain(|diagnostic| diagnostic.code == Code::FilesSource);
    Report::new(diagnostics)
}

/// Expand and merge the workspace files before adding any tool commands.
fn file_destinations(
    m: &Manifest,
    env: Option<&EnvName>,
    listing: &WorkspaceListing,
) -> (Vec<DestinationPlan>, Vec<Diagnostic>) {
    let layers = Layers {
        order: layers::order(m, env),
    };
    let mut diagnostics = Vec::new();
    let count = u32::try_from(layers.order.len()).unwrap_or(u32::MAX);

    // The merged home tree: the later layer's file at each path.
    let mut files = home_files(m, &layers, listing, &mut diagnostics);
    let tree = latest(&mut files, |file| file.layer);

    // The merged table: the later layer's entry at each destination.
    let mut entries: Vec<(Destination, Ruled)> = (0..count)
        .flat_map(|layer| ruled(m, &layers, layer, listing, &mut diagnostics))
        .collect();
    let table = latest(&mut entries, |entry| entry.layer);

    let mut destinations: Vec<DestinationPlan> = Vec::new();
    for (destination, entry) in &table {
        match &entry.content {
            Some(content) => {
                // Its own source hides the home file of the same or a later
                // layer, which would then be dead.
                if let Some(file) = tree.get(destination)
                    && file.layer >= entry.layer
                {
                    diagnostics.push(hidden(&layers, destination, file, entry));
                }
                destinations.push(DestinationPlan {
                    destination: destination.clone(),
                    mode: entry.mode,
                    content: content.clone(),
                    command: false,
                    layer: layers.name(entry.layer),
                    span: Some(entry.span),
                });
            }
            None => match tree.get(destination) {
                Some(file) => destinations.push(DestinationPlan {
                    destination: destination.clone(),
                    mode: entry.mode,
                    content: Content::File {
                        path: file.path.clone(),
                        leaf: file.leaf,
                    },
                    command: false,
                    layer: layers.name(file.layer),
                    span: Some(entry.span),
                }),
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
    // Every other home file is a link.
    for (destination, file) in &tree {
        if !table.contains_key(destination) {
            destinations.push(DestinationPlan {
                destination: destination.clone(),
                mode: Mode::Link,
                content: Content::File {
                    path: file.path.clone(),
                    leaf: file.leaf,
                },
                command: false,
                layer: layers.name(file.layer),
                span: None,
            });
        }
    }
    (destinations, diagnostics)
}

fn resolved_home_plan(
    m: &Manifest,
    lock: &Lock,
    env: Option<&EnvName>,
    listing: &WorkspaceListing,
    declared: resolve::ResolvedEnv,
) -> Result<HomePlan, Report> {
    let (mut destinations, mut diagnostics) = file_destinations(m, env, listing);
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
        if let Some(taken) = destinations
            .iter()
            .find(|plan| plan.destination == destination)
        {
            diagnostics.push(at(
                Diagnostic::new(
                    Code::DestinationClash,
                    format!(
                        "`{destination}` is given twice: it is the command `{command}` of `{}`",
                        program.tool
                    ),
                )
                .help(format!(
                    "remove the entry, or expose the command under another name with `bin` in `{}`",
                    program.tool
                )),
                taken.span,
            ));
            continue;
        }
        destinations.push(DestinationPlan {
            destination,
            mode: Mode::Link,
            content: Content::Tool {
                tool: program.tool.clone(),
                path: ToolPath::Path(program.path.clone()),
            },
            command: true,
            layer: supplied.and_then(|supplied| supplied.layer.clone()),
            span: supplied.map(|supplied| supplied.value.span),
        });
    }
    destinations.sort_by(|a, b| a.destination.cmp(&b.destination));
    clashes(&destinations, &mut diagnostics);

    let hooks = hooks(m, &declared, listing, &mut diagnostics);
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
        bin,
        vars: declared.vars,
        mirrors: layers::mirrors(m, env)
            .into_iter()
            .map(|supplied| (supplied.key.clone(), supplied.value.value.clone()))
            .collect(),
        warnings: unmatched(m, listing),
    })
}
