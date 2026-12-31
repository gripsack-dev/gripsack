//! Spec: docs/spec/env.md
//!
//! `resolve`: the one place where the file and the lock meet. A pure join of
//! a manifest, a lock, the name of an environment and what the host is. Every
//! fact about a tool comes from the lock (`MAN-8`): a tool the lock does not
//! answer for is refused, never guessed. Nothing here has a port (`ENV-1`).

use crate::diag::Report;
use crate::layers;
use crate::lock::{Lock, LockedLaunch, LockedTool};
use crate::model::{EnvExpr, Manifest, Map};
use crate::names::{CommandName, EnvName, RelPath, Sha256, ToolName, VarName};
use std::collections::{BTreeMap, BTreeSet};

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
    /// None for an `editable:` tool, which has no object.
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
    /// The canonical recipe from `[pin.linux-x86_64.launch]`.
    pub launch: LockedLaunch,
    /// The resolved store tree (or `None` for an `editable:` tool) for every tool
    /// referenced by `launch.program` and `launch.args`.
    pub trees: BTreeMap<ToolName, Option<Sha256>>,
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
    pub vars: Map<VarName, EnvExpr>,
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
#[tauten::pure]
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
#[tauten::pure]
pub fn declared(m: &Manifest, lock: &Lock, env: Option<&EnvName>) -> Result<ResolvedEnv, Report> {
    joined(m, lock, env, None)
}

/// The environment names for reconfiguration advice after a project update.
/// Both sides use exactly the launch projection, without a host check or a
/// preparation. The path-tool directories for this workspace/manifest do not
/// move between locks. A missing or invalid side has no digest to compare.
#[tauten::pure]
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
    let mut diagnostics = Vec::new();
    let mut tools = Vec::new();
    let mut tool_trees: BTreeMap<&ToolName, Option<Sha256>> = BTreeMap::new();
    let mut claims = CommandClaims::default();
    for supplied in layers::tools(m, env) {
        let (name, tool) = (supplied.key, supplied.value);
        let declaration = supplied.declaration();
        let locked = match answer(m, lock, &declaration) {
            Ok(locked) => locked,
            Err(diagnostic) => {
                diagnostics.push(diagnostic);
                continue;
            }
        };
        diagnostics.extend(stated_glibc(m, &declaration, locked));
        diagnostics.extend(host.and_then(|host| host_check(name, tool, locked, host)));
        let tree = object_of(locked);
        tool_trees.insert(name, tree);
        claims.expose(name, tool, locked, tree);
        tools.push(ResolvedTool {
            name: name.clone(),
            tree,
            locked: locked.clone(),
        });
    }
    let (commands, launchers) = claims.settle(&tool_trees, &mut diagnostics);
    if let Some(report) = Report::new(diagnostics) {
        return Err(report);
    }
    let mut vars: Map<VarName, EnvExpr> = Map::new();
    for variable in layers::variables(m, env) {
        vars.insert(variable.name.clone(), variable.value);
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

mod checks;
mod commands;
mod digest;

pub(crate) use checks::answer;
use checks::{host_check, no_such_environment, stated_glibc};
use commands::CommandClaims;
use digest::digest;
pub(crate) use digest::object_of;
pub use digest::{EnvDigest, prefix_digest};
