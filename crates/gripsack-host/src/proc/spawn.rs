//! Spec: docs/spec/env.md
//!
//! The `Spawn` adapter. `run` is the bounded supervisor of this module with
//! the launch's own environment and directory; `exec` is `execvp` with the
//! launch's variables set over the environment of this process.

use super::{Control, Limits, StopReason};
use crate::authority::Processes;
use gripsack_engine::port::{Launch, Spawn, Status};
use std::convert::Infallible;
use std::io;
use std::os::unix::process::CommandExt;
use std::process::Command;

/// Starts programs on this machine. `run` stops one that exceeds `limits`.
#[derive(Debug, Clone)]
pub struct RealSpawn {
    processes: Processes,
    limits: Limits,
}

impl RealSpawn {
    pub fn new(processes: Processes, limits: Limits) -> Self {
        Self { processes, limits }
    }
}

/// The launch as a command that inherits the environment of this process,
/// with the launch's variables set over it.
fn command(processes: &Processes, launch: &Launch) -> io::Result<Command> {
    if !launch.dir.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a launch needs an absolute directory",
        ));
    }
    let mut command = processes.command(&launch.program)?;
    command
        .args(&launch.args)
        .envs(launch.env.iter().map(|(name, value)| (name, value)))
        .current_dir(&launch.dir);
    for name in &launch.unset {
        command.env_remove(name);
    }
    Ok(command)
}

impl Spawn for RealSpawn {
    fn run(&self, launch: &Launch) -> io::Result<Status> {
        let mut command = command(&self.processes, launch)?;
        // Nothing is inherited: the launch is the whole environment.
        command
            .env_clear()
            .envs(launch.env.iter().map(|(name, value)| (name, value)));
        let mut stdout = Vec::new();
        let outcome = super::run_raw(
            &mut command,
            &launch.input,
            self.limits,
            self.processes.clock,
            |bytes| {
                stdout.extend_from_slice(bytes);
                Control::Continue
            },
        )?;
        match outcome.reason {
            StopReason::Exited => Ok(Status {
                code: outcome.status.and_then(|status| status.code()),
                stdout,
                stderr: outcome.stderr,
            }),
            StopReason::Deadline => Err(io::ErrorKind::TimedOut.into()),
            StopReason::InputLimit
            | StopReason::LineLimit
            | StopReason::StdoutLimit
            | StopReason::StderrLimit => Err(io::ErrorKind::FileTooLarge.into()),
            StopReason::Io(error) | StopReason::Cleanup { error, .. } => Err(error),
        }
    }

    fn exec(&self, launch: &Launch) -> io::Result<Infallible> {
        Err(command(&self.processes, launch)?.exec())
    }
}
