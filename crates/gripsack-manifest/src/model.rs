//! Spec: docs/spec/manifest.md
//!
//! The typed manifest: what a `gripsack.toml` says, with every name, path and
//! reference already valid and a span on every node. A `Manifest` is built
//! only by [`read`](crate::read): it cannot be made or changed from outside
//! this crate, so holding one is the proof that it was checked.

use crate::diag::{Span, Spanned};
use crate::names::{
    Channel, CommandName, Destination, EnvName, ExternalTarget, GitUrl, GithubHost, Glob, HookName,
    HttpsUrl, MatchSpec, Owner, PackageName, ProjectName, RelPath, Repo, ToolName, UrlPrefix,
    VarName, Version, VersionReq,
};
use std::collections::BTreeMap;

/// An ordered map keyed by a newtype. Only this crate can insert.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Map<K, V>(BTreeMap<K, V>);

impl<K: Ord, V> Map<K, V> {
    pub(crate) fn new() -> Self {
        Map(BTreeMap::new())
    }

    pub(crate) fn insert(&mut self, key: K, value: V) -> Option<V> {
        self.0.insert(key, value)
    }

    /// The value under `key`, if the table has it.
    pub fn get(&self, key: &K) -> Option<&V> {
        self.0.get(key)
    }

    /// The key as stored, with its value, if the table has `key`.
    pub fn get_key_value(&self, key: &K) -> Option<(&K, &V)> {
        self.0.get_key_value(key)
    }

    /// Whether the table has an entry for `key`.
    pub fn contains_key(&self, key: &K) -> bool {
        self.0.contains_key(key)
    }

    /// The entries, ascending by key.
    pub fn iter(&self) -> impl Iterator<Item = (&K, &V)> {
        self.0.iter()
    }

    /// The keys, ascending.
    pub fn keys(&self) -> impl Iterator<Item = &K> {
        self.0.keys()
    }

    /// The values, in the order of their keys.
    pub fn values(&self) -> impl Iterator<Item = &V> {
        self.0.values()
    }

    /// How many entries the table has.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether the table has no entry.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// A whole `gripsack.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub(crate) name: Option<Spanned<ProjectName>>,
    pub(crate) tool_paths: Option<Spanned<bool>>,
    pub(crate) defaults: Defaults,
    pub(crate) tools: Map<ToolName, Spanned<Tool>>,
    pub(crate) env: Map<VarName, Spanned<EnvValue>>,
    pub(crate) environments: Map<EnvName, Environment>,
    pub(crate) files: Map<Destination, Spanned<FileRule>>,
    pub(crate) files_exclude: Vec<Spanned<Glob>>,
    pub(crate) mirrors: Map<UrlPrefix, Spanned<UrlPrefix>>,
    pub(crate) hooks: Map<HookName, Spanned<Hook>>,
    pub(crate) home: HomeSettings,
}

impl Manifest {
    /// Top-level `name`: project prompt label for `GRIPSACK_SHELL` (`#690`).
    pub fn name(&self) -> Option<&Spanned<ProjectName>> {
        self.name.as_ref()
    }

    /// Top-level `tool_paths`: opt into `.gripsack/tools/NAME` stable links in a project (`#687`).
    pub fn tool_paths(&self) -> bool {
        self.tool_paths.as_ref().is_some_and(|flag| flag.value)
    }

    /// Span of top-level `tool_paths` when written in the file (`#687`, `E0134` in home).
    pub fn tool_paths_span(&self) -> Option<Span> {
        self.tool_paths.as_ref().map(|flag| flag.span)
    }

    /// `[defaults]`.
    pub fn defaults(&self) -> &Defaults {
        &self.defaults
    }

    /// `[tools]`: the tools of the default environment.
    pub fn tools(&self) -> &Map<ToolName, Spanned<Tool>> {
        &self.tools
    }

    /// `[env]`.
    pub fn env(&self) -> &Map<VarName, Spanned<EnvValue>> {
        &self.env
    }

    /// `[environments.NAME]`.
    pub fn environments(&self) -> &Map<EnvName, Environment> {
        &self.environments
    }

    /// `[files]`.
    pub fn files(&self) -> &Map<Destination, Spanned<FileRule>> {
        &self.files
    }

    /// `[files] exclude`: globs left out of every workspace-directory `[files]` tree (`#713`).
    pub fn files_exclude(&self) -> &[Spanned<Glob>] {
        &self.files_exclude
    }

    /// `[mirrors]`: upstream prefix to mirror prefix.
    pub fn mirrors(&self) -> &Map<UrlPrefix, Spanned<UrlPrefix>> {
        &self.mirrors
    }

    /// `[hooks]`.
    pub fn hooks(&self) -> &Map<HookName, Spanned<Hook>> {
        &self.hooks
    }

    /// `[home]`.
    pub fn home(&self) -> &HomeSettings {
        &self.home
    }

    /// A tool by name, from whichever environment declares it. Names are
    /// unique in the file.
    pub fn tool(&self, name: &ToolName) -> Option<&Spanned<Tool>> {
        self.tools.get(name).or_else(|| {
            self.environments
                .values()
                .find_map(|environment| environment.tools.get(name))
        })
    }

    /// Every tool of the file, in every environment, ascending by name: what
    /// the lock holds.
    pub fn declared(&self) -> Vec<(&ToolName, &Spanned<Tool>)> {
        let mut all: Vec<_> = self
            .tools
            .iter()
            .chain(self.environments.values().flat_map(|e| e.tools.iter()))
            .collect();
        all.sort_by_key(|(name, _)| *name);
        all
    }
}

/// `[defaults]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Defaults {
    /// `libc`: the build preferred when a release has both, or `None` when the file does not say.
    pub libc: Option<Spanned<Libc>>,
    /// `glibc`: the glibc the lock is made for, or `None` when the file does not say.
    pub glibc: Option<Spanned<Version>>,
}

impl Defaults {
    /// The build preferred when a release has both: `musl` unless stated.
    pub fn effective_libc(&self) -> Libc {
        self.libc.as_ref().map_or(Libc::Musl, |libc| libc.value)
    }
}

/// The C library a `github:` release is preferred for, as `[defaults] libc` says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Libc {
    /// `"musl"`: the statically linked build.
    Musl,
    /// `"gnu"`: the build for glibc.
    Gnu,
}

/// One tool, the same value for the short and the table form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tool {
    /// Where the tool comes from: the kind key (`github`, `conda`, `git`, `url` or `path`) and its location.
    pub source: Source,
    /// `version`: what limits the release, the Conda solve or the Git ref, or `None` for the latest.
    pub version: Option<VersionReq>,
    /// `asset`: the glob that picks the release asset of a `github:` or `url:` tool, or `None` to select by platform.
    pub asset: Option<Glob>,
    /// `None`: the commands are inferred. `Some(vec![])`: none is exposed.
    pub bin: Option<Vec<Bin>>,
    /// `with`: extra Conda packages solved into the tool's environment.
    pub with: Vec<MatchSpec>,
    /// Empty: `conda-forge`.
    pub channels: Vec<Channel>,
    /// `glibc`: the glibc the tool is made for, or `None` for the one the
    /// environments that contain it state (`layers::stated_glibc`).
    pub glibc: Option<Version>,
}

/// Where a tool is fetched from: the kind key of a `[tools]` entry and its location.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// `github = "OWNER/REPO"`: a release of a GitHub repository.
    Github {
        /// `host`: the GitHub Enterprise Server, or `None` for `github.com`.
        host: Option<GithubHost>,
        /// The account part of `OWNER/REPO`.
        owner: Owner,
        /// The repository part of `OWNER/REPO`.
        repo: Repo,
    },
    /// `conda = "PACKAGE"`: a package from Conda channels.
    Conda {
        /// The Conda package name.
        package: PackageName,
    },
    /// `git = "URL"`: a Git repository, taken as a working tree.
    Git {
        /// The repository URL.
        url: GitUrl,
    },
    /// `url = "URL"`: a download over `https`.
    Url(HttpsUrl),
    /// `url = { PATH = "URL", … }`: one tree made of several downloads over
    /// `https`, each placed at its path (#633). Never empty, and no two
    /// paths clash (`gripsack_kernel::overlay::resolve_overlay`).
    UrlParts(Map<RelPath, HttpsUrl>),
    /// `path = "PATH"`: a directory or file of the workspace.
    Path(RelPath),
}

/// One entry of `bin`: a command under its own name, an alias, or a command
/// launcher with a fixed argument vector (`#611`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Bin {
    /// A command exposed under its own name.
    Name(CommandName),
    /// A command exposed under another name than its file.
    Alias {
        /// The command name, as the user runs it.
        name: CommandName,
        /// The file of the tool's tree that the command runs.
        path: RelPath,
    },
    /// A command exposed as a launcher `{ name = { run = [PROGRAM, ARG, …] } }` (`#611`).
    Launcher {
        /// The command name, as the user runs it.
        name: CommandName,
        /// The program and fixed argument words.
        run: LaunchSpec,
    },
}

/// A declared launcher recipe: `{ run = [PROGRAM, ARG, …] }` (`#611`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchSpec {
    /// The executable program to invoke.
    pub program: LaunchProgram,
    /// Fixed arguments passed before caller arguments.
    pub args: Vec<LaunchArg>,
}

/// The program word of a launcher recipe: `{ path = REL [, tool = NAME] }` (`#611`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchProgram {
    /// Another tool of the resolved environment, or `None` for the declaring tool.
    pub tool: Option<ToolName>,
    /// Path to the executable inside the tool's tree.
    pub path: RelPath,
}

/// One fixed argument word of a launcher recipe (`#611`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchArg {
    /// A literal argument string (no NUL byte).
    Literal(String),
    /// A file or directory inside a tool's tree, optionally prefixed.
    Path {
        /// Another tool of the resolved environment, or `None` for the declaring tool.
        tool: Option<ToolName>,
        /// Relative path inside the tool's tree.
        path: RelPath,
        /// Non-empty literal prefix joined directly before the resolved path.
        prefix: Option<String>,
    },
    /// A relative path joined to the invoking process's absolute `HOME` at launch.
    Home {
        /// Relative path under `HOME`.
        path: RelPath,
        /// Non-empty literal prefix joined directly before `$HOME/<path>`.
        prefix: Option<String>,
    },
}

/// One element of a colon-joined `[env]` list (`#539`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnvPart {
    /// A literal string, used as written.
    Literal(String),
    /// What follows `~/`.
    UnderHome(String),
    /// `{ tool = "NAME" [, path = "GLOB"] }`: a path inside a tool's tree.
    Tool {
        /// The tool whose tree is named.
        tool: Spanned<ToolName>,
        /// Optional relative path or single-match glob inside the tool's tree.
        path: Option<Glob>,
    },
}

/// A variable's value: literal, path under `~/`, typed tool path, or
/// colon-joined list of strings and tool paths (`#539`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnvValue {
    /// A literal string, used as written.
    Literal(String),
    /// What follows `~/`.
    UnderHome(String),
    /// `{ tool = "NAME" [, path = "GLOB"] }`: a path inside a tool's tree (`#539`).
    Tool {
        /// The tool whose tree is named.
        tool: Spanned<ToolName>,
        /// Optional relative path or single-match glob inside the tool's tree.
        path: Option<Glob>,
    },
    /// Colon-joined ordered list of strings and tool references (`#539`), never empty.
    List(Vec<EnvPart>),
}

/// `[environments.NAME]`: what NAME has on top of the default.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Environment {
    /// Where the name is written first.
    pub span: Span,
    /// `extends`: the other environments whose tools, files and variables this one also has, in the order written.
    /// They may extend others, never this one (`layers::order`).
    pub extends: Vec<Spanned<EnvName>>,
    /// `glibc`: the glibc of the machines that apply this environment (1.1,
    /// #632). The tools it contains are held to it (`layers::stated_glibc`).
    pub glibc: Option<Spanned<Version>>,
    /// `[environments.NAME.tools]`: the tools this environment adds.
    pub tools: Map<ToolName, Spanned<Tool>>,
    /// `[environments.NAME.env]`: the variables this environment sets.
    pub env: Map<VarName, Spanned<EnvValue>>,
    /// `[environments.NAME.files]`: the files this environment deploys.
    pub files: Map<Destination, Spanned<FileRule>>,
    /// `[environments.NAME.hooks]`: the hooks this environment runs.
    pub hooks: Map<HookName, Spanned<Hook>>,
    /// `[environments.NAME.mirrors]`: the mirror rules this environment adds.
    pub mirrors: Map<UrlPrefix, Spanned<UrlPrefix>>,
    /// `bin`: the directory this layer links the commands into (1.1, #610).
    pub bin: Option<Spanned<Destination>>,
    /// `activate_in`: directories (not projects) where `grip hook` / `grip env`
    /// activates this home environment (#326).
    pub activate_in: Vec<Spanned<Destination>>,
    /// `KEY = { remove = true }`: what this layer takes from the layers before it.
    pub removed: Removals,
}

/// Every `KEY = { remove = true }` of an `[environments.NAME]`, each key with
/// the place of its value (#941).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removals {
    /// In `[environments.NAME.tools]`.
    pub tools: Map<ToolName, Span>,
    /// In `[environments.NAME.env]`.
    pub env: Map<VarName, Span>,
    /// In `[environments.NAME.files]`: the destination and all below it.
    pub files: Map<Destination, Span>,
    /// In `[environments.NAME.hooks]`.
    pub hooks: Map<HookName, Span>,
    /// In `[environments.NAME.mirrors]`.
    pub mirrors: Map<UrlPrefix, Span>,
}

impl Removals {
    /// Whether the layer removes nothing.
    pub fn is_empty(&self) -> bool {
        self.tools.is_empty()
            && self.env.is_empty()
            && self.files.is_empty()
            && self.hooks.is_empty()
            && self.mirrors.is_empty()
    }
}

/// How a `{ tool = "NAME" }` `[files]` entry deploys (`#711`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolMode {
    /// Symlink into the tool's store tree (the default).
    Link,
    /// Copy file or expanded tree as managed copy slots.
    Copy,
}

/// A `[files]` entry: what the destination is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileRule {
    /// `link`: the destination is a symlink to the content.
    Link(Origin),
    /// `{ link = "dir/", whole = true }` (#612): deploy one workspace real
    /// directory as a single read-only link to a shared store tree.
    WholeLink {
        /// The real directory, relative to the workspace (trailing `/` canonicalized away).
        path: RelPath,
        /// Globs, relative to `path`, left out before hashing and publishing.
        exclude: Vec<Glob>,
    },
    /// `copy`: the destination is a copy of the content.
    Copy(Origin),
    /// `block`: the content is spliced into the destination as a marked block.
    Block(Origin),
    /// `{ tool = "NAME" }`: the destination is the tree of a tool, or one entry of it.
    Tool {
        /// The tool whose tree is deployed.
        tool: Spanned<ToolName>,
        /// `path`: the glob that picks one entry of the tool's tree, or `None` for the whole tree.
        path: Option<Glob>,
        /// `as`: `"link"` (default) or `"copy"` (`#711`).
        mode: ToolMode,
        /// `exclude`: globs relative to the copied root, accepted only with `as = "copy"` (`#711`).
        exclude: Vec<Glob>,
    },
    /// `{ symlink = "/PATH" }` (1.1, #613): the destination is a link that
    /// names an absolute path Gripsack does not manage; the target is never
    /// read.
    Symlink(ExternalTarget),
}

/// Where a file's content comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// The file at the same path under `home/`.
    Mirror,
    /// A file or tree elsewhere in the workspace.
    Workspace {
        /// The file or directory, relative to the workspace.
        path: RelPath,
        /// Globs, relative to `path`, that are left out.
        exclude: Vec<Glob>,
    },
}

/// A hook: a script of the workspace, its projected variables and its declared inputs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hook {
    /// `run`: the script of the workspace that the hook runs.
    pub run: RelPath,
    /// `[hooks.NAME.env]`: the variables the script sees.
    pub env: Map<VarName, Spanned<HookValue>>,
    /// `inputs`: declared inputs across the five closed namespaces (`#795`).
    /// Empty when absent.
    pub inputs: Vec<Spanned<InputSelector>>,
}

/// One declared input selector of a hook (`#795`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputSelector {
    /// A glob over workspace files (`rel/…`).
    Workspace(Glob),
    /// A glob over resolved overlay destinations (`~/…` or `/…`).
    Destination(Glob),
    /// A manifest `[env]` variable (`{ env = "NAME" }`).
    Variable(VarName),
    /// A tool or matching entries in its tree (`{ tool = "NAME" [, path = "GLOB"] }`).
    Tool {
        /// The tool whose tree or matched entries enter the hook's digest.
        tool: Spanned<ToolName>,
        /// Optional glob over entries of the tool's tree (`None` for the whole tree).
        path: Option<Glob>,
    },
    /// A predecessor hook (`{ hook = "NAME" }`): orders execution and folds its digest.
    Hook(HookName),
}

/// The value of a variable of a hook.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookValue {
    /// A literal string, or a path under the home directory.
    Literal(EnvValue),
    /// A tool's tree, or the one entry of it the glob matches.
    Tool {
        /// The tool whose tree the variable points at.
        tool: Spanned<ToolName>,
        /// `path`: the glob that picks one entry of the tool's tree, or `None` for the whole tree.
        path: Option<Glob>,
    },
    /// A deployed overlay destination (`{ dest = "~/…" | "/…" }`, `#795`).
    Destination(Spanned<Destination>),
}

/// `[home]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeSettings {
    /// `keep_generations`: how many past generations are kept, or `None` for the default.
    pub keep_generations: Option<Spanned<u32>>,
    /// Globs under `home/` that are not deployed.
    pub exclude: Vec<Spanned<Glob>>,
    /// `bin`: the directory the default layer links the commands into
    /// (1.1, #610); `None` is `~/.local/bin`.
    pub bin: Option<Spanned<Destination>>,
}

impl HomeSettings {
    /// The number of generations kept when `keep_generations` is not set.
    pub const KEEP_GENERATIONS: u32 = 5;

    /// How many generations are kept: 5 unless stated.
    pub fn effective_keep_generations(&self) -> u32 {
        self.keep_generations
            .as_ref()
            .map_or(Self::KEEP_GENERATIONS, |keep| keep.value)
    }
}
