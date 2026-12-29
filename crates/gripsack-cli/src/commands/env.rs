//! Spec: docs/spec/env.md
//!
//! `grip sync`, `grip run` and `grip shell`: find the workspace, complete
//! its lock unless `--locked`, read the file and the lock, `resolve`, and
//! hand the environment to the engine,
//! which prepares it and, for `run` and `shell`, becomes the command.

use super::{Caps, Told, load, lock, not_settled, selected};
use crate::exit::Outcome;
use crate::output::Output;
use gripsack_engine::env::{self, Command, EnvError, LaunchCaps, Place, SyncCaps};
use gripsack_engine::fetch::limits::FetchLimits;
use gripsack_engine::port::{Fs, Locks, Net, Spawn, Spool};
use gripsack_engine::state;
use gripsack_engine::workspace::{self, Kind};
use gripsack_manifest::diag::{Code, Diagnostic, Report, Sources};
use gripsack_manifest::names::CommandName;
use gripsack_manifest::{lock::Lock, model::Manifest, resolve};
use std::convert::Infallible;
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
        .unwrap_or(Code::StateDirectory)
}

/// Why the environment was not prepared or the command not started.
pub(super) fn failure(error: &EnvError) -> Report {
    let owned;
    let help = match error {
        EnvError::CommandNotFound { .. } => {
            "add the tool that has it to `[tools]`, or install it on this machine"
        }
        EnvError::Git { .. } => {
            "check that `git` is installed and that the repository can be reached"
        }
        // What a refused request says about its token (`NET-6`); bytes a
        // mirror served that are not the lock's; else a retry.
        EnvError::Fetch { help, source, .. } => match (help, source.via(), source.code()) {
            (Some(help), _, _) => help.as_str(),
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
        EnvError::NotBuilt { .. } => "this is a development build: the release fetches it",
        EnvError::Exec { .. } => "check that the file is a program this machine can run",
        EnvError::State(state) => {
            owned = super::state_help(state);
            &owned
        }
        EnvError::Io(_) => super::STATE_HELP,
    };
    let code = match error {
        // Not a failure of the state directory: the command was found and
        // the machine refused to start it.
        EnvError::Exec { .. } => Code::CommandNotFound,
        EnvError::Fetch { .. }
        | EnvError::Conda { .. }
        | EnvError::Git { .. }
        | EnvError::Launcher { .. }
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
            Code::StateDirectory,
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
        Code::NoWorkspace,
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
    // Step 1 of the launch protocol: complete the lock if allowed.
    let (manifest, lock) = if told.locked {
        locked(caps.fs, &found, start, out.sources())?
    } else {
        let completed = lock::complete(caps, &found, start, None, out)?;
        (completed.manifest, completed.lock)
    };
    let selected = selected(selected_env).map_err(Report::one)?;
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
                    Code::NotDeclared,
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
                    Code::NotDeclared,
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
            mirrors: &mirrors,
            limits: FetchLimits::default(),
            time: DOWNLOAD_TIME,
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
        Ok(()) => Ok(Outcome::Done),
        Err(error) => Err(failure(&error)),
    }
}
