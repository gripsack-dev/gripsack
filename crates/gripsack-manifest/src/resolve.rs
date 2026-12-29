//! Spec: docs/spec/env.md
//!
//! `resolve`: the one place where the file and the lock meet. A pure join of
//! a manifest, a lock, the name of an environment and what the host is. Every
//! fact about a tool comes from the lock (`MAN-8`): a tool the lock does not
//! answer for is refused, never guessed. Nothing here has a port (`ENV-1`).

use crate::diag::{Code, Diagnostic, Report, Spanned};
use crate::layers::{self, Bound};
use crate::lock::{Lock, LockedLaunch, LockedLaunchArg, LockedTool};
use crate::model::{EnvPart, EnvValue, Manifest, Map, Source, Tool};
use crate::names::{CommandName, EnvName, RelPath, Sha256, ToolName, VarName, Version};
use crate::spec;
use gripsack_kernel::env_admit::{self, HostCaps, HostNeeds, Missing};
use gripsack_kernel::overlay::{EntryKind, OverlayClaim, OverlayError, resolve_overlay_sorted};
use gripsack_kernel::version;
use sha2::Digest as _;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// What `resolve` is told about the machine, as data: its glibc and which of
/// the libraries the lock names its loader finds. It has no host name, user
/// name or machine identifier, so none can select anything (`MACH-6`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HostFacts {
    /// The glibc of the host as `(major, minor)`; none if the version could not be determined.
    pub glibc: Option<(u32, u32)>,
    /// The sonames the host provides, among those the lock asks of a host.
    pub libraries: BTreeSet<String>,
}

/// One tool of the environment with the block of the lock that answers for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedTool {
    /// The name the tool is declared under.
    pub name: ToolName,
    /// The name of the tool's object in the store: the tree the lock names,
    /// or for a `conda:` tool its prefix, [`prefix_digest`] of its packages.
    /// None for a `path:` tool, which has no object.
    pub tree: Option<Sha256>,
    /// Everything else: the tool's block of the lock, as it was read.
    pub locked: LockedTool,
}

/// Where a command's program is: a path inside the object of one tool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorePath {
    /// The tool that exposes the command.
    pub tool: ToolName,
    /// The name of that tool's object, as [`ResolvedTool::tree`] has it.
    pub tree: Option<Sha256>,
    /// The program's path inside the object.
    pub path: RelPath,
}

/// A resolved command launcher in an environment (`#611`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedLauncher {
    /// The tool declaring this launcher in `bin`.
    pub owner: ToolName,
    /// The canonical recipe from `[tool.linux-x86_64.launch]`.
    pub launch: LockedLaunch,
    /// The resolved store tree (or `None` for a `path:` tool) for every tool
    /// referenced by `launch.program` and `launch.args`.
    pub trees: BTreeMap<ToolName, Option<Sha256>>,
}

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
    /// working trees are at `trees`: each `path:` tool with the directory it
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

/// An environment with every fact it needs to be prepared and launched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedEnv {
    /// The environment's name; `None` is the default.
    pub name: Option<EnvName>,
    /// Its tools, ascending by name.
    pub tools: Vec<ResolvedTool>,
    /// Every direct command of the environment and where its program is.
    pub commands: Map<CommandName, StorePath>,
    /// Every command launcher of the environment (`#611`).
    pub launchers: Map<CommandName, ResolvedLauncher>,
    /// Its variables as written: the later layer's value for each name.
    pub vars: Map<VarName, EnvValue>,
    /// Whether the project opted into stable `.gripsack/tools/NAME` links (`#687`).
    pub tool_paths: bool,
    /// What names the prepared environment.
    pub digest: EnvDigest,
}

impl ResolvedEnv {
    /// The name `GRIP_ENV` and `-e` know the environment by: `default` for
    /// the default.
    pub fn label(&self) -> &str {
        self.name.as_ref().map_or(DEFAULT, EnvName::as_str)
    }

    /// Whether `name` is declared as a command (direct export, alias, or
    /// command launcher) of this resolved environment (`#798`, `ENV-15`).
    pub fn has_command(&self, name: &CommandName) -> bool {
        self.commands.contains_key(name) || self.launchers.contains_key(name)
    }
}

/// The name of the default environment on the command line.
pub const DEFAULT: &str = "default";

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
        | Source::Path(_) => locked.platform.tree,
    }
}

/// Intern a sorted slice of library names into stable `u32` IDs for `env_admit`.
fn glibc_parts(version: Version) -> Vec<u64> {
    vec![u64::from(version.major()), u64::from(version.minor())]
}

fn frame(hash: &mut sha2::Sha256, tag: u8, bytes: &[u8]) {
    hash.update([tag]);
    hash.update(u64::try_from(bytes.len()).unwrap_or(u64::MAX).to_le_bytes());
    hash.update(bytes);
}

fn frame_tool_ref(
    hash: &mut sha2::Sha256,
    tool: &ToolName,
    path: Option<&crate::names::Glob>,
    tool_trees: &BTreeMap<&ToolName, Option<Sha256>>,
) {
    frame(hash, b'T', tool.as_str().as_bytes());
    match tool_trees.get(tool).copied().flatten() {
        Some(tree) => frame(hash, b't', tree.as_bytes()),
        None => frame(hash, b'n', tool.as_str().as_bytes()),
    }
    if let Some(glob) = path {
        frame(hash, b'p', glob.as_str().as_bytes());
    }
}

fn digest(
    commands: &Map<CommandName, StorePath>,
    launchers: &Map<CommandName, ResolvedLauncher>,
    vars: &Map<VarName, EnvValue>,
    tool_trees: &BTreeMap<&ToolName, Option<Sha256>>,
    tool_paths: bool,
) -> EnvDigest {
    let mut hash = sha2::Sha256::new();
    hash.update(TAG);
    for (name, at) in commands.iter() {
        frame(&mut hash, b'c', name.as_str().as_bytes());
        match &at.tree {
            Some(tree) => frame(&mut hash, b't', tree.as_bytes()),
            None => frame(&mut hash, b'n', at.tool.as_str().as_bytes()),
        }
        frame(&mut hash, b'p', at.path.as_str().as_bytes());
    }
    for (name, value) in vars.iter() {
        frame(&mut hash, b'v', name.as_str().as_bytes());
        match value {
            EnvValue::Literal(text) => frame(&mut hash, b'l', text.as_bytes()),
            EnvValue::UnderHome(rest) => frame(&mut hash, b'h', rest.as_bytes()),
            EnvValue::Tool { tool, path } => {
                frame_tool_ref(&mut hash, &tool.value, path.as_ref(), tool_trees);
            }
            EnvValue::List(parts) => {
                let count = u64::try_from(parts.len()).unwrap_or(u64::MAX).to_le_bytes();
                frame(&mut hash, b'A', &count);
                for part in parts {
                    match part {
                        EnvPart::Literal(text) => frame(&mut hash, b'l', text.as_bytes()),
                        EnvPart::UnderHome(rest) => frame(&mut hash, b'h', rest.as_bytes()),
                        EnvPart::Tool { tool, path } => {
                            frame_tool_ref(&mut hash, &tool.value, path.as_ref(), tool_trees);
                        }
                    }
                }
            }
        }
    }
    // Hash launchers ONLY when present so environments without launchers keep
    // byte-identical 1.0 EnvDigests (#611).
    if !launchers.is_empty() {
        for (name, launcher) in launchers.iter() {
            frame(&mut hash, b'L', name.as_str().as_bytes());
            frame(&mut hash, b'o', launcher.owner.as_str().as_bytes());
            let prog = &launcher.launch.program;
            frame(&mut hash, b'P', prog.tool.as_str().as_bytes());
            match launcher.trees.get(&prog.tool).copied().flatten() {
                Some(tree) => frame(&mut hash, b't', tree.as_bytes()),
                None => frame(&mut hash, b'n', prog.tool.as_str().as_bytes()),
            }
            frame(&mut hash, b'p', prog.path.as_str().as_bytes());
            for arg in &launcher.launch.args {
                match arg {
                    LockedLaunchArg::Literal(text) => frame(&mut hash, b's', text.as_bytes()),
                    LockedLaunchArg::Path { tool, path, prefix } => {
                        frame(&mut hash, b'r', tool.as_str().as_bytes());
                        match launcher.trees.get(tool).copied().flatten() {
                            Some(tree) => frame(&mut hash, b't', tree.as_bytes()),
                            None => frame(&mut hash, b'n', tool.as_str().as_bytes()),
                        }
                        frame(&mut hash, b'p', path.as_str().as_bytes());
                        if let Some(prefix) = prefix {
                            frame(&mut hash, b'x', prefix.as_bytes());
                        }
                    }
                    LockedLaunchArg::Home { path, prefix } => {
                        frame(&mut hash, b'h', path.as_str().as_bytes());
                        if let Some(prefix) = prefix {
                            frame(&mut hash, b'x', prefix.as_bytes());
                        }
                    }
                }
            }
        }
    }
    // Hash full tool membership (including `bin = []` tools) ONLY when
    // `tool_paths = true` so opt-out environments keep byte-identical 1.0
    // EnvDigests (`#687`, `VIEW-2`).
    if tool_paths {
        frame(&mut hash, b'V', b"tool-paths-v1");
        for (name, tree) in tool_trees {
            frame(&mut hash, b'M', name.as_str().as_bytes());
            match tree {
                Some(tree) => frame(&mut hash, b't', tree.as_bytes()),
                None => frame(&mut hash, b'n', name.as_str().as_bytes()),
            }
        }
    }
    EnvDigest(hash.finalize().into())
}

/// `E0402`, with the names the file has.
fn no_such_environment(m: &Manifest, name: &EnvName) -> Diagnostic {
    let names: Vec<String> = m
        .environments()
        .keys()
        .map(|name| format!("`{name}`"))
        .collect();
    let suggestion = crate::diag::did_you_mean(
        name.as_str(),
        std::iter::once(DEFAULT).chain(m.environments().keys().map(EnvName::as_str)),
    );
    let help = match (suggestion, names.is_empty()) {
        (Some(hint), true) => format!(
            "did you mean `{hint}`?; the file has no `[environments.{name}]`; leave out `-e` for the default"
        ),
        (Some(hint), false) => format!(
            "did you mean `{hint}`?; the file has `default`, {}",
            names.join(", ")
        ),
        (None, true) => {
            format!("the file has no `[environments.{name}]`; leave out `-e` for the default")
        }
        (None, false) => format!("the file has `default`, {}", names.join(", ")),
    };
    Diagnostic::new(
        Code::NoSuchEnvironment,
        format!("unknown environment `{name}`"),
    )
    .help(help)
}

/// The block of the lock that answers for `tool` as it is declared now, or
/// `E0220`: nothing is taken from a block locked for another declaration.
pub(crate) fn answer<'l>(
    m: &Manifest,
    lock: &'l Lock,
    name: &ToolName,
    tool: &Spanned<Tool>,
) -> Result<&'l LockedTool, Diagnostic> {
    let stale = |what: &str| {
        Diagnostic::new(
            Code::LockNotSettled,
            format!("the lock does not answer for `{name}`: it is {what}"),
        )
        .at(tool.span)
        .help("run `grip lock` and commit `gripsack.lock`")
    };
    let locked = lock.tool(name).ok_or_else(|| stale("not in the lock"))?;
    if locked.spec == spec::digest(m, name, &tool.value) {
        Ok(locked)
    } else {
        Err(stale("changed since it was locked"))
    }
}

/// `E0401` when the host cannot run what was locked for `name`, decided by
/// `gripsack_kernel::env_admit::admits` (`#511`).
fn host_check(
    name: &ToolName,
    tool: &Spanned<Tool>,
    locked: &LockedTool,
    host: &HostFacts,
) -> Option<Diagnostic> {
    let mut table: Vec<&str> = locked
        .platform
        .host_libraries
        .iter()
        .map(String::as_str)
        .collect();
    let req_ids: Vec<u32> = (0..table.len())
        .filter_map(|index| u32::try_from(index).ok())
        .collect();
    let host_ids: Vec<u32> = table
        .iter()
        .enumerate()
        .filter(|(_, lib)| host.libraries.contains(**lib))
        .filter_map(|(index, _)| u32::try_from(index).ok())
        .collect();
    let needs = HostNeeds {
        glibc: locked.platform.glibc.map(glibc_parts),
        libraries: req_ids,
    };
    let caps = HostCaps {
        glibc: host
            .glibc
            .map(|(major, minor)| vec![u64::from(major), u64::from(minor)]),
        libraries: host_ids,
    };
    let refuse = |why: String| {
        Diagnostic::new(
            Code::HostCannotRun,
            format!("this machine cannot run `{name}`: {why}"),
        )
        .at(tool.span)
    };
    match env_admit::admits(&needs, &caps) {
        Ok(()) => None,
        Err(Missing::GlibcTooOld) => {
            let needs_v = locked.platform.glibc?;
            let (major, minor) = host.glibc?;
            Some(
                refuse(format!(
                    "it needs glibc {needs_v}, and this machine has {major}.{minor}"
                ))
                .help(format!(
                    "lock for this machine: `glibc = \"{major}.{minor}\"` under `[defaults]`, then `grip update {name}`"
                )),
            )
        }
        Err(Missing::GlibcUnknown) => {
            let needs_v = locked.platform.glibc?;
            Some(
                refuse(format!(
                    "it needs glibc {needs_v}, and this machine's glibc version could not be determined"
                ))
                .help("restore the system's `getconf` or `ldd` in /usr/bin or /bin; on a machine without glibc, `libc = \"musl\"` under `[defaults]` prefers a static build"),
            )
        }
        Err(Missing::Libraries(missing_ids)) => {
            let missing: Vec<&str> = missing_ids
                .into_iter()
                .filter_map(|id| {
                    usize::try_from(id)
                        .ok()
                        .and_then(|idx| table.get(idx))
                        .copied()
                })
                .collect();
            table.clear();
            Some(
                refuse(format!("this machine does not have {}", missing.join(", ")))
                    .help("install the libraries with the system's package manager"),
            )
        }
    }
}

/// `E0224` when the lock records for `name` a glibc greater than the one
/// the file states for it: its own `glibc`, else the least of the
/// environments that contain it (`layers::stated_glibc`; docs/spec/lock.md,
/// "A stated glibc is checked again by `resolve`").
/// The same on every machine, and offline: no glibc of the host enters it.
fn stated_glibc(
    m: &Manifest,
    name: &ToolName,
    tool: &Spanned<Tool>,
    locked: &LockedTool,
) -> Option<Diagnostic> {
    let needs = locked.platform.glibc?;
    let held = layers::stated_glibc(m, name)?;
    let stated = held.version;
    let parts = |version: Version| [u64::from(version.major()), u64::from(version.minor())];
    if version::admits(&parts(stated), &parts(needs)) {
        return None;
    }
    let diagnostic = Diagnostic::new(
        Code::GlibcTooNew,
        format!("`{name}` is locked for glibc {needs}, and the file states glibc {stated} for it"),
    )
    .at(tool.span);
    let raise = match &held.bound {
        Bound::Environment(env, _) => format!("raise `glibc` in `[environments.{env}]`"),
        Bound::Tool | Bound::Defaults(_) => "raise the stated `glibc`".to_owned(),
    };
    let diagnostic = diagnostic.help(format!(
        "`grip update {name}` locks a build for glibc {stated} or older; or {raise}"
    ));
    Some(match held.bound {
        Bound::Tool => diagnostic,
        Bound::Defaults(span) => diagnostic.label(span, "the glibc stated for every tool"),
        Bound::Environment(env, span) => diagnostic.label(
            span,
            format!("the glibc of `{env}`, which contains `{name}`"),
        ),
    })
}

/// `E0215`: the command `command` of `second` is already `first`'s.
fn clash(
    command: &CommandName,
    path: Option<&RelPath>,
    first: &Spanned<Tool>,
    first_name: &ToolName,
    second: &Spanned<Tool>,
    second_name: &ToolName,
) -> Diagnostic {
    let help = match path {
        Some(path) => format!(
            "give one of them another name: `bin = [{{ NAME = \"{path}\" }}]` in `{second_name}`, or `bin = []` to expose none"
        ),
        None => format!(
            "give the launcher another name in `{second_name}`, or rename the command in `{first_name}`"
        ),
    };
    Diagnostic::new(
        Code::CommandClash,
        format!("`{first_name}` and `{second_name}` both expose the command `{command}`"),
    )
    .at(second.span)
    .label(
        first.span,
        format!("`{command}` is also a command of this tool"),
    )
    .help(help)
}

/// The environment `env` (`None` is the default) with every fact about its
/// tools taken from `lock`.
///
/// # Errors
///
/// Every finding, sorted by position: `E0402` when the file has no such
/// environment; `E0220` for a tool the lock does not hold or holds for another
/// declaration; `E0224` for a tool locked for a newer glibc than the file
/// states for it; `E0401` for a tool `host` cannot run; `E0215` when two
/// tools expose one command.
pub fn resolve(
    m: &Manifest,
    lock: &Lock,
    env: Option<&EnvName>,
    host: &HostFacts,
) -> Result<ResolvedEnv, Report> {
    joined(m, lock, env, Some(host))
}

/// The environment as the file and the lock give it, on whatever machine:
/// [`resolve`] without the host check, for the home plan, which `grip check`
/// makes for every environment (`MACH-10`).
///
/// # Errors
///
/// `E0402`, `E0220`, `E0224` and `E0215`, as [`resolve`] reports them.
pub fn declared(m: &Manifest, lock: &Lock, env: Option<&EnvName>) -> Result<ResolvedEnv, Report> {
    joined(m, lock, env, None)
}

/// The environment names for reconfiguration advice after a project update.
/// Both sides use exactly the launch projection, without a host check or a
/// preparation. The path-tool directories for this workspace/manifest do not
/// move between locks. A missing or invalid side has no digest to compare.
pub fn changed_environments(m: &Manifest, old: &Lock, new: &Lock) -> Vec<String> {
    use gripsack_kernel::ids::Digest;
    std::iter::once(None)
        .chain(m.environments().keys().map(Some))
        .filter_map(|name| {
            let before = declared(m, old, name).ok()?.digest;
            let after = declared(m, new, name).ok()?.digest;
            let same =
                Digest::from_bytes(*before.as_bytes()).same(&Digest::from_bytes(*after.as_bytes()));
            (!same).then(|| name.map_or("default", EnvName::as_str).to_owned())
        })
        .collect()
}

fn joined(
    m: &Manifest,
    lock: &Lock,
    env: Option<&EnvName>,
    host: Option<&HostFacts>,
) -> Result<ResolvedEnv, Report> {
    if let Some(name) = env
        && !m.environments().contains_key(name)
    {
        return Err(Report::one(no_such_environment(m, name)));
    }
    enum CandidateKind<'a> {
        Direct(&'a RelPath),
        Launcher(&'a LockedLaunch),
    }

    struct CommandCandidate<'a> {
        command: &'a CommandName,
        kind: CandidateKind<'a>,
        tool_name: &'a ToolName,
        tool: &'a Spanned<Tool>,
        tree: Option<Sha256>,
    }

    let mut diagnostics = Vec::new();
    let mut tools = Vec::new();
    let mut tool_trees: BTreeMap<&ToolName, Option<Sha256>> = BTreeMap::new();
    // Every command (direct and launcher) exposed by tools of this environment,
    // resolved through `gripsack_kernel::overlay::resolve_overlay_sorted` (`ENV-2`, `#511`, `#611`).
    let mut cmd_ids: BTreeMap<&str, u32> = BTreeMap::new();
    let mut cmd_candidates: Vec<CommandCandidate<'_>> = Vec::new();
    let mut cmd_claims: Vec<OverlayClaim> = Vec::new();
    for supplied in layers::tools(m, env) {
        let (name, tool) = (supplied.key, supplied.value);
        let locked = match answer(m, lock, name, tool) {
            Ok(locked) => locked,
            Err(diagnostic) => {
                diagnostics.push(diagnostic);
                continue;
            }
        };
        diagnostics.extend(stated_glibc(m, name, tool, locked));
        diagnostics.extend(host.and_then(|host| host_check(name, tool, locked, host)));
        let tree = object_of(locked);
        tool_trees.insert(name, tree);
        for (command, path) in &locked.platform.bin {
            let next_id = u32::try_from(cmd_ids.len()).unwrap_or(u32::MAX);
            let id = *cmd_ids.entry(command.as_str()).or_insert(next_id);
            let payload = u32::try_from(cmd_candidates.len()).unwrap_or(u32::MAX);
            cmd_candidates.push(CommandCandidate {
                command,
                kind: CandidateKind::Direct(path),
                tool_name: name,
                tool,
                tree,
            });
            cmd_claims.push(OverlayClaim {
                path: vec![id],
                case_key: vec![id],
                layer: 0,
                kind: EntryKind::Command,
                payload,
            });
        }
        for (command, launch) in &locked.platform.launch {
            let next_id = u32::try_from(cmd_ids.len()).unwrap_or(u32::MAX);
            let id = *cmd_ids.entry(command.as_str()).or_insert(next_id);
            let payload = u32::try_from(cmd_candidates.len()).unwrap_or(u32::MAX);
            cmd_candidates.push(CommandCandidate {
                command,
                kind: CandidateKind::Launcher(launch),
                tool_name: name,
                tool,
                tree,
            });
            cmd_claims.push(OverlayClaim {
                path: vec![id],
                case_key: vec![id],
                layer: 0,
                kind: EntryKind::Command,
                payload,
            });
        }
        tools.push(ResolvedTool {
            name: name.clone(),
            tree,
            locked: locked.clone(),
        });
    }
    cmd_claims.sort_by(|a, b| {
        a.case_key
            .cmp(&b.case_key)
            .then_with(|| a.payload.cmp(&b.payload))
    });
    let resolved_cmds = loop {
        match resolve_overlay_sorted(&cmd_claims) {
            Ok(entries) => break entries,
            Err(OverlayError::PathClash { first, second }) => {
                if let (Some(first_cand), Some(second_cand)) = (
                    usize::try_from(first)
                        .ok()
                        .and_then(|i| cmd_candidates.get(i)),
                    usize::try_from(second)
                        .ok()
                        .and_then(|i| cmd_candidates.get(i)),
                ) {
                    let second_path = match second_cand.kind {
                        CandidateKind::Direct(path) => Some(path),
                        CandidateKind::Launcher(_) => None,
                    };
                    diagnostics.push(clash(
                        second_cand.command,
                        second_path,
                        first_cand.tool,
                        first_cand.tool_name,
                        second_cand.tool,
                        second_cand.tool_name,
                    ));
                }
                let before = cmd_claims.len();
                cmd_claims.retain(|claim| claim.payload != second);
                if cmd_claims.len() == before {
                    break Vec::new();
                }
            }
            Err(OverlayError::HiddenLeaf { .. }) => break Vec::new(),
        }
    };
    let mut commands: Map<CommandName, StorePath> = Map::new();
    let mut launchers: Map<CommandName, ResolvedLauncher> = Map::new();
    for entry in resolved_cmds {
        if let Some(cand) = usize::try_from(entry.payload)
            .ok()
            .and_then(|i| cmd_candidates.get(i))
        {
            match cand.kind {
                CandidateKind::Direct(path) => {
                    commands.insert(
                        cand.command.clone(),
                        StorePath {
                            tool: cand.tool_name.clone(),
                            tree: cand.tree,
                            path: path.clone(),
                        },
                    );
                }
                CandidateKind::Launcher(launch) => {
                    let mut trees = BTreeMap::new();
                    let mut missing_tool = false;
                    let refs = std::iter::once(&launch.program.tool).chain(
                        launch.args.iter().filter_map(|arg| match arg {
                            LockedLaunchArg::Path { tool, .. } => Some(tool),
                            LockedLaunchArg::Literal(_) | LockedLaunchArg::Home { .. } => None,
                        }),
                    );
                    for ref_tool in refs {
                        match tool_trees.get(ref_tool) {
                            Some(ref_tree) => {
                                trees.insert(ref_tool.clone(), *ref_tree);
                            }
                            None => {
                                missing_tool = true;
                                diagnostics.push(
                                    Diagnostic::new(
                                        Code::UnknownTool,
                                        format!(
                                            "launcher `{}` in `{}` references tool `{ref_tool}`, which is not in this environment",
                                            cand.command, cand.tool_name
                                        ),
                                    )
                                    .at(cand.tool.span)
                                    .help("declare the referenced tool in this environment and re-lock"),
                                );
                            }
                        }
                    }
                    if !missing_tool {
                        launchers.insert(
                            cand.command.clone(),
                            ResolvedLauncher {
                                owner: cand.tool_name.clone(),
                                launch: launch.clone(),
                                trees,
                            },
                        );
                    }
                }
            }
        }
    }
    if let Some(report) = Report::new(diagnostics) {
        return Err(report);
    }
    let mut vars: Map<VarName, EnvValue> = Map::new();
    for supplied in layers::variables(m, env) {
        vars.insert(supplied.key.clone(), supplied.value.value.clone());
    }
    let tool_paths = m.tool_paths();
    let digest = digest(&commands, &launchers, &vars, &tool_trees, tool_paths);
    Ok(ResolvedEnv {
        name: env.cloned(),
        tools,
        commands,
        launchers,
        vars,
        tool_paths,
        digest,
    })
}
