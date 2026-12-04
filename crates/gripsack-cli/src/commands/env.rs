//! Spec: docs/spec/env.md
//!
//! `grip sync`, `grip run` and `grip shell`: find the workspace, complete
//! its lock unless `--locked`, read the file and the lock, `resolve`, and
//! hand the environment to the engine,
//! which prepares it and, for `run` and `shell`, becomes the command.

use super::{Caps, load, lock, not_settled, rendered, selected};
use crate::exit;
use crate::render::Palette;
use gripsack_engine::env::{self, Command, EnvError, LaunchCaps, Place, SyncCaps};
use gripsack_engine::fetch::limits::FetchLimits;
use gripsack_engine::port::{Fs, Locks, Net, Spawn, Spool};
use gripsack_engine::state;
use gripsack_engine::workspace::{self, Kind, Scope};
use gripsack_manifest::diag::{Diagnostic, Sources};
use gripsack_manifest::resolve::{self, ResolvedEnv};
use std::convert::Infallible;
use std::path::Path;
use std::time::Duration;

/// The time one download may take, retries included.
const DOWNLOAD_TIME: Duration = Duration::from_secs(600);

/// What to do with the environment once it is prepared.
pub(super) enum Action {
    /// `grip sync`: nothing more.
    Sync,
    /// `grip run -- COMMAND…`: the program and its arguments.
    Run(Vec<String>),
    /// `grip shell`: the user's shell.
    Shell,
}

/// One `sync`, `run` or `shell` as the command line gave it.
pub(super) struct Request<'a> {
    /// Where the command was started: the current directory, or `-C DIR`.
    pub start: &'a Path,
    /// `--home` skips the search for a project.
    pub scope: Scope,
    /// `--locked`: the lock must already answer the file.
    pub locked: bool,
    /// `-e ENV`, as it was written.
    pub selected: Option<&'a str>,
    pub action: Action,
}

/// Why the environment was not prepared or the command not started, as text.
fn failure(error: &EnvError, palette: Palette) -> String {
    let headline = match error.code() {
        Some(code) => format!("error[{code}]"),
        None => String::from("error"),
    };
    let help = match error {
        EnvError::CommandNotFound { .. } => {
            "add the tool that has it to `[tools]`, or install it on this machine"
        }
        EnvError::Git { .. } => {
            "check that `git` is installed and that the repository can be reached"
        }
        // What a refused request says about its token (`NET-6`).
        EnvError::Fetch { help, .. } => help.as_deref().unwrap_or_default(),
        EnvError::NotBuilt { .. }
        | EnvError::Exec { .. }
        | EnvError::State(_)
        | EnvError::Io(_) => "",
    };
    let help = match help {
        "" => String::new(),
        help => format!("\n  = help: {help}"),
    };
    format!("{}: {error}{help}\n", palette.error(&headline))
}

/// The file and the lock of the workspace, joined for the environment the
/// request names.
fn resolved<F: Fs>(
    fs: &F,
    host: &gripsack_engine::port::Host,
    found: &workspace::Workspace<F::Dir>,
    request: &Request<'_>,
    sources: &mut Sources,
) -> Result<ResolvedEnv, Vec<Diagnostic>> {
    let mut diagnostics = Vec::new();
    let (manifest, lock) = load(fs, found, request.start, sources, &mut diagnostics);
    let (Some(manifest), Some(lock)) = (manifest, lock) else {
        return Err(diagnostics);
    };
    // Under `--locked` a lock that is not settled is refused here;
    // otherwise it was completed before this, and `resolve` refuses what
    // the environment still lacks.
    if request.locked
        && let Some(diagnostic) = not_settled(&manifest, &lock)
    {
        return Err(vec![diagnostic]);
    }
    let environment = selected(request.selected).map_err(|diagnostic| vec![diagnostic])?;
    let facts = env::host_facts(fs, host, &lock);
    resolve::resolve(&manifest, &lock, environment.as_ref(), &facts)
        .map_err(|report| report.diagnostics().to_vec())
}

/// `grip sync`, `grip run`, `grip shell`: the exit status and the text for
/// stderr. A `run` or a `shell` whose command starts does not return.
pub(super) fn environment<F: Fs, N: Net, P: Spool, S: Spawn, L: Locks>(
    caps: &Caps<'_, F, N, P, S, L>,
    request: Request<'_>,
    palette: Palette,
    say: &mut dyn FnMut(&str),
) -> (u8, String) {
    let mut sources = Sources::new();
    let said = |diagnostics: &[Diagnostic], sources: &Sources| {
        (exit::FAILURE, rendered(diagnostics, sources, palette))
    };
    let found = match workspace::discover(caps.fs, caps.host, request.start, request.scope) {
        Ok(found) => found,
        Err(report) => return said(report.diagnostics(), &sources),
    };
    // Step 1 of the launch protocol: complete the lock if allowed.
    if !request.locked
        && let Err(report) = lock::complete(caps, &found, request.start, palette, &mut sources, say)
    {
        return said(report.diagnostics(), &sources);
    }
    let environment = match resolved(caps.fs, caps.host, &found, &request, &mut sources) {
        Ok(environment) => environment,
        Err(diagnostics) => return said(&diagnostics, &sources),
    };
    let (Some(location), Some(state_locks)) = (state::location(caps.host), &caps.state) else {
        let error = palette.error("error");
        return (
            exit::FAILURE,
            format!(
                "{error}: there is no state directory: neither `GRIPSACK_HOME` nor `HOME` is an absolute path\n"
            ),
        );
    };
    let outcome = env::open_state(caps.fs, &location).and_then(|state| {
        let sync = SyncCaps {
            fs: caps.fs,
            net: caps.net,
            spool: caps.spool,
            locks: state_locks.locks,
            spawn: caps.spawn,
            host: caps.host,
            network: caps.network,
            state: &state,
            workspace: &found.path,
            limits: FetchLimits::default(),
            time: DOWNLOAD_TIME,
        };
        let command = match request.action {
            Action::Sync => return env::sync(&environment, &sync).map(|_| ()),
            Action::Shell => Command::Shell,
            Action::Run(words) => {
                let mut words = words.into_iter().map(Into::into);
                Command::Run {
                    program: words.next().unwrap_or_default(),
                    args: words.collect(),
                }
            }
        };
        let place = Place {
            workspace: &found.path,
            project: found.kind == Kind::Project,
            dir: request.start,
        };
        let launch = LaunchCaps {
            sync,
            roots: state_locks.roots,
        };
        let started: Result<Infallible, EnvError> =
            env::run(&environment, command, &place, caps.host, &launch);
        started.map(|never| match never {})
    });
    match outcome {
        Ok(()) => (exit::SUCCESS, String::new()),
        Err(error) => (exit::FAILURE, failure(&error, palette)),
    }
}
