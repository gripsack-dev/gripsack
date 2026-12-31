//! Spec: docs/spec/env.md
//!
//! `grip sync`, `grip run` and `grip shell`: find the workspace, complete
//! its lock unless `--locked`, read the file and the lock, `resolve`, and
//! hand the environment to the engine,
//! which prepares it and, for `run` and `shell`, becomes the command.

use super::{Caps, Told, load, lock, not_settled, selected};
use crate::cli::{EnvShell, HookShellArg};
use crate::exit::Outcome;
use crate::output::Output;
use crate::render;
use gripsack_engine::env::activate::{self, HookShell, Shell};
use gripsack_engine::env::{self, Command, Downloads, EnvError, LaunchCaps, Place, SyncCaps};
use gripsack_engine::fetch::limits::FetchLimits;
use gripsack_engine::port::{Fs, FsRead, Host, Locks, Net, Spawn, Spool};
use gripsack_engine::state;
use gripsack_engine::workspace::{self, Kind, Scope};
use gripsack_manifest::diag::{Code, DeployCode, Diagnostic, Report, Sources, WorkspaceCode};
use gripsack_manifest::model::Purity;
use gripsack_manifest::names::{CommandName, EnvName};
use gripsack_manifest::resolve::ResolvedTool;
use gripsack_manifest::{lock::Lock, model::Manifest, resolve};
use std::convert::Infallible;
use std::ffi::OsStr;
use std::path::Path;
use std::time::Duration;

/// The time one download may take, retries included.
const DOWNLOAD_TIME: Duration = Duration::from_secs(600);

/// What to do with the environment once it is prepared.
pub(super) enum Action {
    /// `grip sync`: nothing more.
    Sync,
    /// `grip run [--declared] -- COMMAND…`: the program and its arguments.
    Run { words: Vec<String>, declared: bool },
    /// `grip shell`: the user's shell.
    Shell,
}

/// The code of an engine failure: the one it names, and `E0509` for what
/// it does not name, which is an effect on the state directory or a lock
/// that failed.
fn code(error: &EnvError) -> Code {
    let named = error.code();
    Code::ALL
        .iter()
        .copied()
        .find(|code| named == Some(code.to_string().as_str()))
        .unwrap_or(Code::Deploy(DeployCode::StateDirectory))
}

/// Why the environment was not prepared or the command not started.
pub(super) fn failure(error: &EnvError) -> Report {
    let owned;
    let help = match error {
        EnvError::CommandNotFound { .. } => {
            "add the tool that has it to `[tools]`, or install it on this machine"
        }
        EnvError::Directory { .. } => {
            "run `grip lock` where the directory is as you want it, and commit `gripsack.lock`"
        }
        EnvError::Git { .. } => {
            "check that `git` is installed and that the repository can be reached"
        }
        // What a refused request says about its token (`NET-6`); bytes a
        // mirror served that are not the lock's; else a retry.
        EnvError::Fetch { help, source, .. } => match (help, source.via(), source.code()) {
            (Some(help), _, _) => help.as_str(),
            (None, _, Some("E0901")) => gripsack_engine::store::INTERNAL_HELP,
            (None, Some(_), Some("E0301" | "E0302")) => {
                "the mirror does not serve upstream's bytes: have it serve them, or remove the rule; upstream is never asked instead"
            }
            (None, _, _) => {
                "run the command again; if it fails the same way, `grip update` moves the pin"
            }
        },
        EnvError::Conda { source, .. } if source.code() == Some("E0303") => {
            gripsack_engine::fetch::conda::tool::UNSAFE_PACKAGE_HELP
        }
        EnvError::Conda { .. } => {
            "check the network, or set `GRIPSACK_CONDA_HELPER` to the `gripsack-conda` of this release; run the command again"
        }
        EnvError::Launcher { .. } => {
            "check that the launcher's program is an executable file and every referenced path exists inside its tool tree"
        }
        EnvError::EnvValue { .. } => {
            "check the tool path glob (it must match one entry) and ensure no list member contains `:`"
        }
        EnvError::ViewConflict { .. } => {
            "remove or move aside the conflicting path in the project, or remove `tool_paths = true`"
        }
        EnvError::NotBuilt { .. } => "this is a development build: the release fetches it",
        EnvError::Exec { .. } => "check that the file is a program this machine can run",
        EnvError::State(gripsack_engine::store::StoreError::Internal(_)) => {
            gripsack_engine::store::INTERNAL_HELP
        }
        EnvError::State(state) => {
            owned = super::state_help(state);
            &owned
        }
        EnvError::Io(_) => super::STATE_HELP,
    };
    let code = match error {
        // Not a failure of the state directory: the command was found and
        // the machine refused to start it.
        EnvError::Exec { .. } => Code::Workspace(WorkspaceCode::CommandNotFound),
        EnvError::Fetch { .. }
        | EnvError::Conda { .. }
        | EnvError::Git { .. }
        | EnvError::Directory { .. }
        | EnvError::Launcher { .. }
        | EnvError::EnvValue { .. }
        | EnvError::ViewConflict { .. }
        | EnvError::NotBuilt { .. }
        | EnvError::CommandNotFound { .. }
        | EnvError::State(_)
        | EnvError::Io(_) => code(error),
    };
    Report::one(Diagnostic::new(code, error.to_string()).help(help))
}

/// `E0509`: the machine names no state directory.
fn no_state() -> Report {
    Report::one(
        Diagnostic::new(
            Code::Deploy(DeployCode::StateDirectory),
            "there is no state directory: neither `GRIPSACK_HOME` nor `HOME` is an absolute path",
        )
        .help("set `GRIPSACK_HOME` to an absolute path of a directory only you can write"),
    )
}

/// The read-only path: retain the readers' diagnostic order and refuse a stale lock.
fn locked<F: gripsack_engine::port::FsRead>(
    fs: &F,
    found: &workspace::Workspace<F::Dir>,
    start: &Path,
    sources: &mut Sources,
) -> Result<(Manifest, Lock), Report> {
    let mut diagnostics = Vec::new();
    let (manifest, lock) = load(fs, found, start, sources, &mut diagnostics);
    let (Some(manifest), Some(lock)) = (manifest, lock) else {
        return Err(Report::in_order(diagnostics).unwrap_or_else(unreadable));
    };
    if let Some(diagnostic) = not_settled(&manifest, &lock) {
        return Err(Report::one(diagnostic));
    }
    Ok((manifest, lock))
}

/// What a workspace that cannot be read says when its readers said nothing.
fn unreadable() -> Report {
    Report::one(Diagnostic::new(
        Code::Workspace(WorkspaceCode::NoWorkspace),
        "the workspace cannot be read",
    ))
}

/// `grip sync`, `grip run`, `grip shell`. A `run` or a `shell` whose
/// command starts does not return. What completing the lock says on the
/// way is progress.
///
/// # Errors
///
/// What the readers, the lock driver and `resolve` refuse, and why the
/// environment was not prepared or the command not started.
pub(super) fn environment<F: Fs, N: Net, P: Spool, S: Spawn, L: Locks>(
    caps: &Caps<'_, F, N, P, S, L>,
    told: &Told,
    selected_env: Option<&str>,
    action: Action,
    out: &mut Output<'_>,
) -> Result<Outcome, Report> {
    let start: &Path = &told.start;
    let found = workspace::discover(caps.fs, caps.host, start, told.scope)?;
    let selected = selected(selected_env).map_err(Report::one)?;
    // Step 1 of the launch protocol: complete the lock if allowed.
    let (manifest, lock) = if told.locked {
        locked(caps.fs, &found, start, out.sources())?
    } else {
        let completed = lock::complete(caps, &found, start, selected.as_ref(), None, out)?;
        (completed.manifest, completed.lock)
    };
    let facts = env::host_facts_for(caps.fs, caps.host, &manifest, &lock, selected.as_ref());
    let environment = resolve::resolve(&manifest, &lock, selected.as_ref(), &facts)?;
    if let Action::Run {
        words,
        declared: true,
    } = &action
    {
        let program = words.first().map(String::as_str).unwrap_or_default();
        let env_name = environment.label();
        if program.contains('/') {
            return Err(Report::one(
                Diagnostic::new(
                    Code::Workspace(WorkspaceCode::NotDeclared),
                    format!(
                        "`{program}` is a path, not a declared command of the environment `{env_name}`"
                    ),
                )
                .help("name a command declared in the environment, or run without `--declared`"),
            ));
        }
        let known = CommandName::new(program)
            .ok()
            .is_some_and(|name| environment.has_command(&name));
        if !known {
            return Err(Report::one(
                Diagnostic::new(
                    Code::Workspace(WorkspaceCode::NotDeclared),
                    format!("`{program}` is not a command of the environment `{env_name}`"),
                )
                .help("add the tool that provides it to `[tools]`, or run without `--declared` to use the caller's PATH"),
            ));
        }
    }
    let (Some(location), Some(state_locks)) = (state::location(caps.host), &caps.state) else {
        return Err(no_state());
    };
    let state = env::open_state(caps.fs, &location).map_err(|error| failure(&error))?;
    // Skip parsing the current home generation manifest for download mirrors
    // when every object and `envs/DIGEST` is already present (#864).
    let mirrors = if env::prepare::is_warm(&environment, &state, caps.fs, &found.path) {
        Vec::new()
    } else {
        lock::machine_mirrors(caps.fs, caps.host)?
    };
    let outcome = (|| -> Result<(), EnvError> {
        let sync = SyncCaps {
            progress: Default::default(),
            fs: caps.fs,
            net: caps.net,
            spool: caps.spool,
            locks: state_locks.locks,
            spawn: caps.spawn,
            helper: caps.helper,
            host: caps.host,
            network: caps.network,
            state: &state,
            workspace: &found.path,
            downloads: Downloads {
                mirrors: &mirrors,
                limits: FetchLimits::default(),
                time: DOWNLOAD_TIME,
            },
        };
        let command = match action {
            Action::Sync => return env::sync(&environment, &sync).map(|_| ()),
            Action::Shell => Command::Shell,
            Action::Run { words, declared } => {
                let mut words = words.into_iter().map(Into::into);
                Command::Run {
                    program: words.next().unwrap_or_default(),
                    args: words.collect(),
                    declared,
                }
            }
        };
        let place = Place {
            workspace: &found.path,
            project: found.kind == Kind::Project,
            name: manifest.name().map(|name| name.value.as_str()),
            dir: start,
        };
        let launch = LaunchCaps {
            sync,
            roots: state_locks.roots,
        };
        let started: Result<Infallible, EnvError> =
            env::run(&environment, command, &place, caps.host, &launch);
        started.map(|never| match never {})
    })();
    match outcome {
        Ok(()) => {
            if out.json() {
                let tools: Vec<String> = environment
                    .tools
                    .iter()
                    .map(|tool| render::quoted(tool.name.as_str()))
                    .collect();
                out.member(
                    "sync",
                    format!(
                        "{{\"format\":1,\"environment\":{},\"tools\":[{}]}}",
                        render::quoted(environment.label()),
                        tools.join(",")
                    ),
                );
            }
            Ok(Outcome::Done)
        }
        Err(error) => Err(failure(&error)),
    }
}

fn to_shell(shell: EnvShell) -> Shell {
    match shell {
        EnvShell::Sh => Shell::Sh,
        EnvShell::Fish => Shell::Fish,
    }
}

fn home_dir(host: &Host) -> Option<&Path> {
    host.var("HOME")
        .map(Path::new)
        .filter(|path| path.is_absolute())
}

fn unprepared_note(kind: Kind, workspace: &Path, env_name: &str) -> String {
    let default = env_name == resolve::DEFAULT;
    let hint = match (kind, default) {
        (Kind::Project, true) => "grip sync".to_owned(),
        (Kind::Project, false) => format!("grip sync -e {env_name}"),
        (Kind::Home, true) => "grip --home sync".to_owned(),
        (Kind::Home, false) => format!("grip --home sync -e {env_name}"),
    };
    format!(
        "grip: environment `{env_name}` in `{}` is not prepared; run `{hint}` to prepare it\n",
        workspace.display()
    )
}

/// `grip hook bash|zsh|fish` (`ENV-9`, `#326`): prints the shell hook snippet.
pub(super) fn hook_cmd(
    host: &Host,
    shell: HookShellArg,
    out: &mut Output<'_>,
) -> Result<Outcome, Report> {
    let hook = match shell {
        HookShellArg::Bash => HookShell::Bash,
        HookShellArg::Zsh => HookShell::Zsh,
        HookShellArg::Fish => HookShell::Fish,
    };
    out.line(&activate::render_hook_init(hook, host));
    Ok(Outcome::Done)
}

/// `grip env [-e ENV] [--shell sh|fish] [--json]` (`ENV-7`, `#326`, `#796`, `#797`).
///
/// Takes `FsRead` and `Host` only: never fetches, writes, runs a child, or
/// creates a root.
pub(super) fn env_cmd<F: FsRead>(
    fs: &F,
    host: &Host,
    told: &Told,
    selected_env: Option<&str>,
    shell: EnvShell,
    json: bool,
    out: &mut Output<'_>,
) -> Result<Outcome, Report> {
    let shell = to_shell(shell);
    let hook_mode = !json && host.var("GRIPSACK_HOOK") == Some(OsStr::new("1"));
    if hook_mode {
        return env_hook(fs, host, told, shell, out);
    }
    out.set_json(json);
    let start: &Path = &told.start;
    let found = workspace::discover(fs, host, start, told.scope)?;
    let mut diagnostics = Vec::new();
    let (manifest, lock) = load(fs, &found, start, out.sources(), &mut diagnostics);
    let (Some(manifest), Some(lock)) = (manifest, lock) else {
        return Err(Report::in_order(diagnostics).unwrap_or_else(unreadable));
    };
    let auto_env: Option<EnvName> =
        if selected_env.is_none() && found.kind == Kind::Home && told.scope != Scope::Home {
            let phys = workspace::physical_path(fs, start).unwrap_or_else(|| start.to_path_buf());
            activate::match_activate_in(&manifest, home_dir(host), &phys)
        } else {
            None
        };
    let selected = match selected_env {
        Some(name) => selected(Some(name)).map_err(Report::one)?,
        None => auto_env,
    };
    if told.locked
        && let Some(diagnostic) = not_settled(&manifest, &lock)
    {
        return Err(Report::one(diagnostic));
    }
    let facts = env::host_facts_for(fs, host, &manifest, &lock, selected.as_ref());
    let resolved = resolve::resolve(&manifest, &lock, selected.as_ref(), &facts)?;
    let state_path = state::location(host).ok_or_else(no_state)?;
    let digest = activate::env_digest(&resolved, &found.path);
    let prepared = activate::is_prepared(fs, &state_path, digest);
    let place = Place {
        workspace: &found.path,
        project: found.kind == Kind::Project,
        name: manifest.name().map(|name| name.value.as_str()),
        dir: start,
    };
    let vars = if prepared {
        activate::resolve_vars(fs, &resolved, &state_path, &found.path).map_err(|e| failure(&e))?
    } else {
        Vec::new()
    };
    let act = activate::activation(&resolved, &place, &state_path, prepared, vars);
    if json {
        out.member("environment", render::quoted(&act.environment));
        out.member("id", render::quoted(&act.id));
        out.member(
            "prepared",
            if act.prepared { "true" } else { "false" }.to_owned(),
        );
        out.member("root", render::quoted(&act.root.to_string_lossy()));
        let purity = |tool: &ResolvedTool| tool.locked.source.purity();
        let all = resolved.tools.iter().map(purity).max();
        out.member(
            "purity",
            render::quoted(all.unwrap_or(Purity::Hermetic).word()),
        );
        let tools: Vec<String> = resolved
            .tools
            .iter()
            .map(|tool| {
                format!(
                    "{{\"name\":{},\"purity\":{}}}",
                    render::quoted(tool.name.as_str()),
                    render::quoted(purity(tool).word()),
                )
            })
            .collect();
        out.member("tools", format!("[{}]", tools.join(",")));
        let commands: Vec<String> = act
            .commands
            .iter()
            .map(|cmd| {
                format!(
                    "{{\"name\":{},\"tool\":{},\"path\":{}}}",
                    render::quoted(&cmd.name),
                    render::quoted(&cmd.tool),
                    render::quoted(&cmd.path),
                )
            })
            .collect();
        out.member("commands", format!("[{}]", commands.join(",")));
        return Ok(Outcome::Done);
    }
    if act.prepared {
        out.line(&activate::render_env(&act, shell));
    } else {
        out.say(&unprepared_note(found.kind, &found.path, &act.environment));
    }
    Ok(Outcome::Done)
}

/// Directory-change activation for `GRIPSACK_HOOK=1 grip env` (`#326`).
///
/// Only activates a project workspace (walking up from `start`) or a home
/// environment whose `activate_in` matches `start`; ordinary directories
/// restore any previously active environment and otherwise stay silent.
fn env_hook<F: FsRead>(
    fs: &F,
    host: &Host,
    told: &Told,
    shell: Shell,
    out: &mut Output<'_>,
) -> Result<Outcome, Report> {
    let start: &Path = &told.start;
    let active_key = host
        .var("GRIPSACK_ACTIVE_KEY")
        .and_then(OsStr::to_str)
        .filter(|value| !value.is_empty());
    let phys = workspace::physical_path(fs, start).unwrap_or_else(|| start.to_path_buf());
    let mut temp_sources = Sources::new();

    // 1. Project workspace beats `activate_in`.
    let target: Option<(workspace::Workspace<F::Dir>, Option<EnvName>)> =
        match workspace::discover(fs, host, start, Scope::ProjectOrHome) {
            Ok(found) if found.kind == Kind::Project => Some((found, None)),
            Ok(home_ws) => {
                let mut diags = Vec::new();
                let (manifest, _) = load(fs, &home_ws, start, &mut temp_sources, &mut diags);
                manifest
                    .and_then(|m| activate::match_activate_in(&m, home_dir(host), &phys))
                    .map(|env_name| (home_ws, Some(env_name)))
            }
            Err(_) => None,
        };

    let Some((found, env_name)) = target else {
        let script = activate::render_hook_switch(None, active_key, shell);
        if !script.is_empty() {
            out.line(&script);
        }
        return Ok(Outcome::Done);
    };

    let label = env_name
        .as_ref()
        .map_or(resolve::DEFAULT, EnvName::as_str)
        .to_owned();
    let mut diags = Vec::new();
    let (manifest, lock) = load(fs, &found, start, &mut temp_sources, &mut diags);
    let resolved = manifest.zip(lock).and_then(|(manifest, lock)| {
        let facts = env::host_facts_for(fs, host, &manifest, &lock, env_name.as_ref());
        let resolved = resolve::resolve(&manifest, &lock, env_name.as_ref(), &facts).ok()?;
        Some((manifest, resolved))
    });
    let Some((manifest, resolved)) = resolved else {
        let script = activate::render_hook_switch(None, active_key, shell);
        if !script.is_empty() {
            out.line(&script);
        }
        out.say(&unprepared_note(found.kind, &found.path, &label));
        return Ok(Outcome::Done);
    };
    let Some(state_path) = state::location(host) else {
        let script = activate::render_hook_switch(None, active_key, shell);
        if !script.is_empty() {
            out.line(&script);
        }
        out.say(&unprepared_note(found.kind, &found.path, &label));
        return Ok(Outcome::Done);
    };
    let digest = activate::env_digest(&resolved, &found.path);
    let prepared = activate::is_prepared(fs, &state_path, digest);
    let place = Place {
        workspace: &found.path,
        project: found.kind == Kind::Project,
        name: manifest.name().map(|name| name.value.as_str()),
        dir: start,
    };
    let vars = if prepared {
        activate::resolve_vars(fs, &resolved, &state_path, &found.path).map_err(|e| failure(&e))?
    } else {
        Vec::new()
    };
    let act = activate::activation(&resolved, &place, &state_path, prepared, vars);
    let script = activate::render_hook_switch(Some(&act), active_key, shell);
    if !script.is_empty() {
        out.line(&script);
    }
    if !act.prepared {
        out.say(&unprepared_note(found.kind, &found.path, &act.environment));
    }
    Ok(Outcome::Done)
}
