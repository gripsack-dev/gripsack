//! Spec: docs/spec/lock.md
//!
//! The lock model: for each tool, everything needed to fetch and use the same
//! bytes again. It holds no clock, host name or absolute path, so none can
//! enter the file (`LOCK-6`).

use crate::model::{LaunchSpec, Source, ValueAtom};
use crate::names::{
    Channel, CommandName, HttpsUrl, RelPath, Sha256, ToolName, Version, VersionReq,
};
use crate::spec::SpecDigest;
use std::collections::BTreeMap;

/// The platform this `grip` locks for. A pin's other platforms are its
/// [`Sibling`]s.
pub const PLATFORM: &str = "linux-x86_64";

/// Refined `gripsack.lock` schema version (`#856`): only version `2` is
/// written. Version 1 is read (`read::Format`).
#[tauten::refined(value == 2)]
pub struct LockFormatVersion(u32);

/// The lock schema version written.
pub const FORMAT_VERSION: LockFormatVersion = LockFormatVersion::lit::<2>();

/// A piece of the file as it was written: a `[[pin]]` block with its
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
    /// Sorted by name and spec; the two together occur once.
    pub tools: Vec<LockedTool>,
    /// Top-level keys this version does not know, as written.
    pub keys: Vec<RawBlock>,
    /// Top-level tables this version does not know, as written.
    pub foreign: Vec<RawBlock>,
    /// The file is of version 1: whoever writes it writes version 2.
    pub outdated: bool,
}

impl Lock {
    /// The pin that answers for `name` declared with `spec`, if the lock has it.
    pub fn pin(&self, name: &ToolName, spec: SpecDigest) -> Option<&LockedTool> {
        self.tools
            .iter()
            .find(|tool| tool.name == *name && tool.spec == spec)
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

/// Who vouches for the bytes of a pin besides whoever locked it (#943).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Trust {
    /// The publisher's own checksum for the file.
    Attested,
    /// A digest the upstream service gives with the file: the release API's,
    /// the channel index's, or the commit itself.
    UpstreamDigest,
    /// Nobody: the bytes are those that were served when it was locked.
    MirrorTofu,
}

impl Trust {
    /// Every grade, the strongest first.
    pub const ALL: [Trust; 3] = [Trust::Attested, Trust::UpstreamDigest, Trust::MirrorTofu];

    /// The word of `trust_grade`.
    pub fn as_str(self) -> &'static str {
        match self {
            Trust::Attested => "attested",
            Trust::UpstreamDigest => "upstream_digest",
            Trust::MirrorTofu => "mirror_tofu",
        }
    }

    /// The most that can be said of a pin of version 1, which records no
    /// grade: a commit and a channel's index always gave a digest, and a
    /// download may have had none. None for a tool without a download.
    pub(crate) fn unrecorded(source: &Source) -> Option<Self> {
        match source {
            Source::Conda { .. } | Source::Git { .. } => Some(Trust::UpstreamDigest),
            Source::Github { .. } | Source::Url(_) | Source::UrlParts(_) => Some(Trust::MirrorTofu),
            Source::Path(_) | Source::Editable(_) => None,
        }
    }
}

/// What a pin says of another platform, as written: every table below
/// `[pin.PLATFORM]`. This `grip` does not read it and never drops it from a
/// pin that stays.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sibling {
    pub platform: String,
    pub raw: RawBlock,
}

/// One `[[pin]]` block: a tool's name with the spec digest of a declaration.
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
    /// (written as `rev`). Empty for a `url:`, `path:` or `editable:` tool without one.
    pub version: String,
    /// The facts that were worked out when the tool was locked and not written by the user.
    pub inferred: Vec<Fact>,
    /// Who vouches for the bytes; none for a directory of the workspace, which nobody upstream
    /// has.
    pub trust: Option<Trust>,
    /// The channels of a `conda:` tool.
    pub channels: Vec<Channel>,
    /// What was locked for `linux-x86_64`.
    pub platform: Platform,
    /// What another `grip` locked for other platforms.
    pub siblings: Vec<Sibling>,
    /// The block as it was read. While it is `Some`, [`write`](super::write)
    /// writes these bytes and not the fields, so a tool that was not resolved
    /// again keeps what a newer `grip` wrote into it (`LOCK-7`, `LOCK-8`).
    /// Whoever changes a field sets it to `None`.
    pub raw: Option<RawBlock>,
}

/// `[pin.linux-x86_64]`: the facts of one platform.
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
    /// Command launchers (`[pin.linux-x86_64.launch]`, `#611`), sorted by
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

/// One canonical launcher recipe in `[pin.linux-x86_64.launch]` (`#611`).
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
                .map(|arg| match &arg.value {
                    ValueAtom::Literal(text) => LockedLaunchArg::Literal(text.clone()),
                    ValueAtom::Tool(at) => LockedLaunchArg::Path {
                        tool: at.tool.clone().unwrap_or_else(|| owner.clone()),
                        path: at.path.clone(),
                        prefix: arg.prefix.as_ref().filter(|p| !p.is_empty()).cloned(),
                    },
                    ValueAtom::Home(path) => LockedLaunchArg::Home {
                        path: path.clone(),
                        prefix: arg.prefix.as_ref().filter(|p| !p.is_empty()).cloned(),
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
