//! Spec: docs/spec/env.md
//!
//! `launch_plan` says, as a value, what `grip run` and `grip shell` start:
//! the program, its arguments and the variables set over the caller's
//! environment. `launch` is the one effect: it passes the root's lock on
//! and replaces this process. `grip` does not stay behind.

use super::EnvError;
use super::prepare::Prepared;
use super::roots::ProcessRoot;
use crate::port::{Host, Launch, Locks, Spawn};
use crate::session::{ResolvedPart, ResolvedVar};
use std::convert::Infallible;
use std::ffi::OsString;
use std::io;
use std::path::Path;

/// The environment's name: `default` when unnamed. Written, never read.
pub const GRIP_ENV: &str = "GRIP_ENV";
/// What a prompt shows: the environment's name, after the project's.
pub const GRIPSACK_SHELL: &str = "GRIPSACK_SHELL";
/// The workspace's directory.
pub const GRIPSACK_ROOT: &str = "GRIPSACK_ROOT";
/// The opaque versioned identity of the managed environment (`#797`, D-0117).
pub const GRIPSACK_ENV_ID: &str = "GRIPSACK_ENV_ID";
/// The shell of a host that names none.
pub const FALLBACK_SHELL: &str = "/bin/sh";

/// What to start in the environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// `grip run [--declared] -- PROGRAM ARGS…`.
    Run {
        /// A path, or a name looked up in the launch's `PATH`.
        program: OsString,
        /// What follows the program's name.
        args: Vec<OsString>,
        /// When true (`--declared`, `#798`), execute the exact prepared entry
        /// under `prepared.bin` and never fall through to the caller's `PATH`.
        declared: bool,
    },
    /// `grip shell`: the user's `$SHELL`.
    Shell,
}

/// Where a command is started from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place<'a> {
    /// The workspace's directory: `GRIPSACK_ROOT`.
    pub workspace: &'a Path,
    /// Whether the workspace is a project; the home workspace has no name
    /// in `GRIPSACK_SHELL`.
    pub project: bool,
    /// Optional manifest `name` for a project (`#690`), overriding the
    /// workspace directory's name in `GRIPSACK_SHELL`.
    pub name: Option<&'a str>,
    /// The directory the command starts in.
    pub dir: &'a Path,
}

/// `NAME` for the default environment of the project `NAME`, `NAME:ENV` for
/// its environment `ENV`; in the home workspace the environment's name alone.
#[tauten::pure]
pub fn shell_label(prepared_name: &str, place: &Place<'_>) -> OsString {
    let project = if place.project {
        place
            .name
            .map(std::ffi::OsStr::new)
            .or_else(|| place.workspace.file_name())
    } else {
        None
    };
    match project {
        None => prepared_name.to_owned().into(),
        Some(project) if prepared_name == gripsack_manifest::resolve::DEFAULT => project.to_owned(),
        Some(project) => {
            let mut label = project.to_owned();
            label.push(":");
            label.push(prepared_name);
            label
        }
    }
}

/// What is started and with which variables, decided before anything is.
/// `PATH` is the environment's commands, then the caller's `PATH`. Beside
/// the variables of the file, only `PATH`, `GRIP_ENV`, `GRIPSACK_SHELL`,
/// `GRIPSACK_ROOT` and `GRIPSACK_ENV_ID` are set; they come last, so they
/// are what the command sees, also inside another `grip shell`.
#[tauten::pure]
pub fn launch_plan(
    prepared: &Prepared,
    command: Command,
    place: &Place<'_>,
    host: &Host,
) -> Launch {
    let mut env: Vec<(OsString, OsString)> = prepared
        .vars
        .iter()
        .map(|(name, value)| {
            let expand_home = |rest: &str| match host.var("HOME") {
                Some(home) => Path::new(home).join(rest).into(),
                None => format!("~/{rest}").into(),
            };
            let value: OsString = match value {
                ResolvedVar::Literal(text) => OsString::from(text),
                ResolvedVar::UnderHome(rest) => expand_home(rest),
                ResolvedVar::Joined(parts) => {
                    let mut joined = OsString::new();
                    for (idx, part) in parts.iter().enumerate() {
                        if idx > 0 {
                            joined.push(":");
                        }
                        match part {
                            ResolvedPart::Literal(text) => joined.push(text),
                            ResolvedPart::UnderHome(rest) => joined.push(expand_home(rest)),
                        }
                    }
                    joined
                }
            };
            (OsString::from(name), value)
        })
        .collect();
    let mut path = prepared.bin.clone().into_os_string();
    if let Some(callers) = host.var("PATH").filter(|path| !path.is_empty()) {
        path.push(":");
        path.push(callers);
    }
    env.push(("PATH".into(), path));
    env.push((GRIP_ENV.into(), prepared.name.clone().into()));
    env.push((GRIPSACK_SHELL.into(), shell_label(&prepared.name, place)));
    env.push((GRIPSACK_ROOT.into(), place.workspace.into()));
    env.push((GRIPSACK_ENV_ID.into(), prepared.digest.id().into()));
    let (program, args) = match command {
        Command::Run {
            program,
            args,
            declared: true,
        } => (prepared.bin.join(&program).into_os_string(), args),
        Command::Run {
            program,
            args,
            declared: false,
        } => (program, args),
        Command::Shell => (
            host.var("SHELL")
                .filter(|shell| !shell.is_empty())
                .map_or_else(|| FALLBACK_SHELL.into(), OsString::from),
            Vec::new(),
        ),
    };
    Launch {
        program,
        args,
        env,
        dir: place.dir.to_path_buf(),
        input: Vec::new(),
    }
}

/// Step 4 of the launch protocol, after the store lock is released: pass the
/// root's lock on and `exec`. It returns only when the command was not
/// started; the root file it leaves is one whose lock `gc` can take.
///
/// # Errors
///
/// [`EnvError::Io`] when the lock cannot be passed on;
/// [`EnvError::CommandNotFound`] when no such program exists; [`EnvError::Exec`]
/// for any other failure of `exec`.
pub fn launch<S: Spawn, L: Locks>(
    plan: Launch,
    prepared: &Prepared,
    root: ProcessRoot<L::Guard>,
    spawn: &S,
    locks: &L,
) -> Result<Infallible, EnvError> {
    locks.pass_on(root.into_guard())?;
    let program = plan.program.to_string_lossy().into_owned();
    spawn.exec(&plan).map_err(|source| {
        if source.kind() == io::ErrorKind::NotFound {
            EnvError::CommandNotFound {
                program,
                env: prepared.name.clone(),
            }
        } else {
            EnvError::Exec { program, source }
        }
    })
}
