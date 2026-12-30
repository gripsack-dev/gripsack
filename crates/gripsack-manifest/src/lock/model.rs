//! Spec: docs/spec/lock.md
//!
//! The lock model: for each tool, everything needed to fetch and use the same
//! bytes again. It holds no clock, host name or absolute path, so none can
//! enter the file (`LOCK-6`).

use crate::model::{LaunchArg, LaunchSpec, Source};
use crate::names::{
    Channel, CommandName, HttpsUrl, RelPath, Sha256, ToolName, Version, VersionReq,
};
use crate::spec::SpecDigest;
use std::collections::BTreeMap;

/// The one platform of 1.0. Another platform adds a sibling table.
pub const PLATFORM: &str = "linux-x86_64";

/// Refined `gripsack.lock` schema version (`#856`): only version `1` is valid.
#[tauten::refined(value == 1)]
pub struct LockFormatVersion(u32);

/// The only lock schema version spoken.
pub const FORMAT_VERSION: LockFormatVersion = LockFormatVersion::lit::<1>();

/// A piece of the file as it was written: a `[[tool]]` block with its
/// tables, an unknown top-level table, or an unknown top-level key. Only
/// [`read`](super::read) makes one, so it is always text that parsed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawBlock(pub(super) String);

impl RawBlock {
    /// The text of the piece, byte for byte as the file had it.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A whole `gripsack.lock`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Lock {
    /// Sorted by name; a name occurs once.
    pub tools: Vec<LockedTool>,
    /// Top-level keys this version does not know, as written.
    pub keys: Vec<RawBlock>,
    /// Top-level tables this version does not know, as written.
    pub foreign: Vec<RawBlock>,
}

impl Lock {
    /// The block of the tool called `name`, if the lock has one.
    pub fn tool(&self, name: &ToolName) -> Option<&LockedTool> {
        self.tools.iter().find(|tool| &tool.name == name)
    }
}

/// What a tool's `inferred` list may name: the facts that were worked out
/// when it was locked, not written by the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Fact {
    /// Which asset of the release is downloaded; the block then has a `url`.
    Asset,
    /// How many leading directories of the archive are dropped; the block then has a `strip`.
    Strip,
    /// Which programs of the tree are commands; the block then has a `bin`.
    Bin,
    /// The libc the programs are built for, read from the loader their ELF headers name; it has no key of its own.
    Abi,
}

impl Fact {
    /// Every fact, in the order the `inferred` list is written.
    pub const ALL: [Fact; 4] = [Fact::Asset, Fact::Strip, Fact::Bin, Fact::Abi];

    /// The word that stands for the fact in the `inferred` list.
    pub fn as_str(self) -> &'static str {
        match self {
            Fact::Asset => "asset",
            Fact::Strip => "strip",
            Fact::Bin => "bin",
            Fact::Abi => "abi",
        }
    }
}

/// One `[[tool]]` block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockedTool {
    /// The name the tool is declared under; it joins the block to the declaration.
    pub name: ToolName,
    /// With the `host` of another GitHub in it.
    pub source: Source,
    /// The `@VERSION` of the declaration, as `source` carries it.
    pub requirement: Option<VersionReq>,
    /// The spec digest of the declaration this block was locked for; another digest makes the block stale.
    pub spec: SpecDigest,
    /// The release tag, the Conda version, or the commit of a `git:` tool
    /// (written as `rev`). Empty for a `url:` or `path:` tool without one.
    pub version: String,
    /// The facts that were worked out when the tool was locked and not written by the user.
    pub inferred: Vec<Fact>,
    /// The channels of a `conda:` tool.
    pub channels: Vec<Channel>,
    /// What was locked for `linux-x86_64`, the one platform of 1.0.
    pub platform: Platform,
    /// The block as it was read. While it is `Some`, [`write`](super::write)
    /// writes these bytes and not the fields, so a tool that was not resolved
    /// again keeps what a newer `grip` wrote into it (`LOCK-7`, `LOCK-8`).
    /// Whoever changes a field sets it to `None`.
    pub raw: Option<RawBlock>,
}

/// `[tool.linux-x86_64]`: the facts of one platform.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Platform {
    /// Upstream's URL of the download, never a mirror's.
    pub url: Option<HttpsUrl>,
    /// The number another GitHub's API gave the asset: a route, like a
    /// mirror. A TOML integer, so less than 2^63.
    pub asset_id: Option<u64>,
    /// Of the download.
    pub sha256: Option<Sha256>,
    /// Of the unpacked tree.
    pub tree: Option<Sha256>,
    /// How many leading directories of the archive are dropped when it is unpacked.
    pub strip: Option<u32>,
    /// Each command and the path of its program inside the tree.
    pub bin: BTreeMap<CommandName, RelPath>,
    /// Command launchers (`[tool.linux-x86_64.launch]`, `#611`), sorted by
    /// command name. Every tool-relative word carries its concrete tool name,
    /// and empty prefixes are omitted.
    pub launch: BTreeMap<CommandName, LockedLaunch>,
    /// The most glibc the tool needs; none for a static program.
    pub glibc: Option<Version>,
    /// The shared libraries the programs take from the host and not from the tree, by soname.
    pub host_libraries: Vec<String>,
    /// Every package of a Conda solve.
    pub packages: Vec<Package>,
    /// The parts of a `url:` tool made of parts (#633), in ascending order
    /// of path; empty for every other tool.
    pub parts: Vec<Part>,
}

/// One canonical launcher recipe in `[tool.linux-x86_64.launch]` (`#611`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockedLaunch {
    /// Executable program word, with `tool` always explicit.
    pub program: LockedLaunchProgram,
    /// Fixed argument words, preserving declared order.
    pub args: Vec<LockedLaunchArg>,
}

impl LockedLaunch {
    /// Canonicalize a manifest [`LaunchSpec`] for the declaring tool `owner`:
    /// every implicit self tool becomes `owner`, and empty prefixes are omitted.
    #[tauten::pure]
    pub fn from_spec(owner: &ToolName, spec: &LaunchSpec) -> Self {
        Self {
            program: LockedLaunchProgram {
                tool: spec.program.tool.clone().unwrap_or_else(|| owner.clone()),
                path: spec.program.path.clone(),
            },
            args: spec
                .args
                .iter()
                .map(|arg| match arg {
                    LaunchArg::Literal(text) => LockedLaunchArg::Literal(text.clone()),
                    LaunchArg::Path { tool, path, prefix } => LockedLaunchArg::Path {
                        tool: tool.clone().unwrap_or_else(|| owner.clone()),
                        path: path.clone(),
                        prefix: prefix.as_ref().filter(|p| !p.is_empty()).cloned(),
                    },
                    LaunchArg::Home { path, prefix } => LockedLaunchArg::Home {
                        path: path.clone(),
                        prefix: prefix.as_ref().filter(|p| !p.is_empty()).cloned(),
                    },
                })
                .collect(),
        }
    }
}

/// The executable program word of a locked launcher (`#611`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockedLaunchProgram {
    /// Concrete tool supplying the program.
    pub tool: ToolName,
    /// Relative path inside `tool`'s tree.
    pub path: RelPath,
}

/// One fixed argument word of a locked launcher (`#611`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LockedLaunchArg {
    /// Literal argument string (no NUL).
    Literal(String),
    /// Path inside a concrete tool's tree, optionally prefixed.
    Path {
        /// Concrete tool supplying the file or directory.
        tool: ToolName,
        /// Relative path inside `tool`'s tree.
        path: RelPath,
        /// Non-empty literal prefix joined directly before the resolved path.
        prefix: Option<String>,
    },
    /// Relative path joined to `$HOME` at launch, optionally prefixed.
    Home {
        /// Relative path under `HOME`.
        path: RelPath,
        /// Non-empty literal prefix joined directly before `$HOME/<path>`.
        prefix: Option<String>,
    },
}

/// One part of a `url:` tool made of parts: a download placed at `path` in
/// the tool's tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    /// Where the part is placed in the tree.
    pub path: RelPath,
    /// Upstream's URL of the download, never a mirror's.
    pub url: HttpsUrl,
    /// Of the download.
    pub sha256: Sha256,
    /// How many leading directories of the archive are dropped.
    pub strip: u32,
}

/// One package of a Conda solve.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Package {
    /// The package's name in its channel.
    pub name: String,
    /// The version the solve chose.
    pub version: String,
    /// The build string, which tells apart two builds of one version.
    pub build: String,
    /// Where the channel serves the package file.
    pub url: HttpsUrl,
    /// Of the package file.
    pub sha256: Sha256,
}
