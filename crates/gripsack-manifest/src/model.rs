//! Spec: docs/spec/manifest.md
//!
//! The typed manifest: what a `gripsack.toml` says, with every name, path and
//! reference already valid and a span on every node. A `Manifest` is built
//! only by [`read`](crate::read): it cannot be made or changed from outside
//! this crate, so holding one is the proof that it was checked.

use crate::diag::{Span, Spanned};
use crate::names::{
    Channel, CommandName, Destination, EnvName, GitUrl, GithubHost, Glob, HookName, HttpsUrl,
    MatchSpec, Owner, PackageName, RelPath, Repo, ToolName, UrlPrefix, VarName, Version,
    VersionReq,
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

    pub fn get(&self, key: &K) -> Option<&V> {
        self.0.get(key)
    }

    pub fn get_key_value(&self, key: &K) -> Option<(&K, &V)> {
        self.0.get_key_value(key)
    }

    pub fn contains_key(&self, key: &K) -> bool {
        self.0.contains_key(key)
    }

    /// The entries, ascending by key.
    pub fn iter(&self) -> impl Iterator<Item = (&K, &V)> {
        self.0.iter()
    }

    pub fn keys(&self) -> impl Iterator<Item = &K> {
        self.0.keys()
    }

    pub fn values(&self) -> impl Iterator<Item = &V> {
        self.0.values()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// A whole `gripsack.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub(crate) defaults: Defaults,
    pub(crate) tools: Map<ToolName, Spanned<Tool>>,
    pub(crate) env: Map<VarName, Spanned<EnvValue>>,
    pub(crate) environments: Map<EnvName, Environment>,
    pub(crate) files: Map<Destination, Spanned<FileRule>>,
    pub(crate) mirrors: Map<UrlPrefix, Spanned<UrlPrefix>>,
    pub(crate) hooks: Map<HookName, Spanned<Hook>>,
    pub(crate) home: HomeSettings,
}

impl Manifest {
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
    pub libc: Option<Spanned<Libc>>,
    pub glibc: Option<Spanned<Version>>,
}

impl Defaults {
    /// The build preferred when a release has both: `musl` unless stated.
    pub fn effective_libc(&self) -> Libc {
        self.libc.as_ref().map_or(Libc::Musl, |libc| libc.value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Libc {
    Musl,
    Gnu,
}

/// One tool, the same value for the short and the table form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tool {
    pub source: Source,
    pub version: Option<VersionReq>,
    pub asset: Option<Glob>,
    /// `None`: the commands are inferred. `Some(vec![])`: none is exposed.
    pub bin: Option<Vec<Bin>>,
    pub with: Vec<MatchSpec>,
    /// Empty: `conda-forge`.
    pub channels: Vec<Channel>,
    pub glibc: Option<Version>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Github {
        host: Option<GithubHost>,
        owner: Owner,
        repo: Repo,
    },
    Conda {
        package: PackageName,
    },
    Git {
        url: GitUrl,
    },
    Url(HttpsUrl),
    Path(RelPath),
}

/// One entry of `bin`: a command under its own name, or under another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Bin {
    Name(CommandName),
    Alias { name: CommandName, path: RelPath },
}

/// A variable's value: literal, or a path under the home directory when it
/// was written with a leading `~/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnvValue {
    Literal(String),
    /// What follows `~/`.
    UnderHome(String),
}

/// `[environments.NAME]`: what NAME has on top of the default.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Environment {
    /// Where the name is written first.
    pub span: Span,
    pub extends: Vec<Spanned<EnvName>>,
    pub tools: Map<ToolName, Spanned<Tool>>,
    pub env: Map<VarName, Spanned<EnvValue>>,
    pub files: Map<Destination, Spanned<FileRule>>,
    pub hooks: Map<HookName, Spanned<Hook>>,
    pub mirrors: Map<UrlPrefix, Spanned<UrlPrefix>>,
}

/// A `[files]` entry: what the destination is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileRule {
    Link(Origin),
    Copy(Origin),
    Block(Origin),
    Tool {
        tool: Spanned<ToolName>,
        path: Option<Glob>,
    },
}

/// Where a file's content comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// The file at the same path under `home/`.
    Mirror,
    /// A file or tree elsewhere in the workspace.
    Workspace { path: RelPath, exclude: Vec<Glob> },
}

/// A hook: a script of the workspace and its own variables.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hook {
    pub run: RelPath,
    pub env: Map<VarName, Spanned<HookValue>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookValue {
    Literal(EnvValue),
    /// A tool's tree, or the one entry of it the glob matches.
    Tool {
        tool: Spanned<ToolName>,
        path: Option<Glob>,
    },
}

/// `[home]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeSettings {
    pub keep_generations: Option<Spanned<u32>>,
    /// Globs under `home/` that are not deployed.
    pub exclude: Vec<Spanned<Glob>>,
}

impl HomeSettings {
    pub const KEEP_GENERATIONS: u32 = 5;

    /// How many generations are kept: 5 unless stated.
    pub fn effective_keep_generations(&self) -> u32 {
        self.keep_generations
            .as_ref()
            .map_or(Self::KEEP_GENERATIONS, |keep| keep.value)
    }
}
