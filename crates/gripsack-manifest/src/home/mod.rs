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

use crate::diag::{Code, DeclarationCode, Diagnostic, Report};
use crate::layers;
use crate::lock::Lock;
use crate::model::Manifest;
use crate::names::{Destination, EnvName};
use crate::resolve;

/// The directory of a workspace whose files are deployed at the same path
/// under `~`. A layer's own is `home.NAME`.
pub const HOME_TREE: &str = "home";

/// The directory commands are linked into unless an environment names
/// another with `bin` (docs/spec/env.md).
pub const COMMANDS: &str = "~/.local/bin";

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
                Code::Declaration(DeclarationCode::UnmatchedHomeDirectory),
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
#[tauten::pure]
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
#[tauten::pure]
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
    diagnostics
        .retain(|diagnostic| diagnostic.code == Code::Declaration(DeclarationCode::FilesSource));
    Report::new(diagnostics)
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
                private: false,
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
                private: false,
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

mod candidates;
mod destinations;
mod files;
mod hooks;
mod interpreter;
mod listing;
mod pattern;
mod plan;
mod removed;
mod stack;
mod tools;
mod tree;

pub use listing::{Leaf, Wanted, WholeSource, WorkspaceListing, wanted};
pub use pattern::{is_excluded, matches};
pub use plan::{
    Content, DestinationPlan, HomePlan, HookPlan, Interpreter, Mode, ResolvedHookInput, ToolPath,
};
pub use removed::unused_removals;

use candidates::{Candidate, CandidateSource, file_candidates};
use destinations::resolve_candidates;
use hooks::hooks;
use listing::lossy;
use tools::tools;
