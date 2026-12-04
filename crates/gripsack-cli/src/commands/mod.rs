//! Spec: docs/spec/cli.md
//!
//! One function per command. `self-update` is carried from 0.63 and runs in
//! the binary, which owns its I/O until it moves behind the engine's ports
//! (#501); every other command answers `not yet implemented` until its issue
//! lands.

use crate::cli::{Command, SelfUpdateArgs};
use crate::exit;
use crate::render::Palette;
use std::process::ExitCode;

/// Commands that exist in the grammar and in the RFC but have no implementation
/// in this development build.
pub const NOT_YET_IMPLEMENTED: &str = "not yet implemented in this 0.7 development build";

/// The release that first ships a reserved command (docs/spec/cli.md, E0701).
fn reserved(command: &Command) -> Option<(&'static str, &'static str)> {
    match command {
        Command::Add { .. } => Some(("add", "0.7.1")),
        Command::Remove { .. } => Some(("remove", "0.7.1")),
        Command::Adopt { .. } => Some(("adopt", "0.7.1")),
        Command::Env => Some(("env", "0.7.2")),
        Command::Hook { .. } => Some(("hook", "0.7.2")),
        _ => None,
    }
}

fn name(command: &Command) -> &'static str {
    match command {
        Command::Init { .. } => "init",
        Command::Check { .. } => "check",
        Command::Lock { .. } => "lock",
        Command::Update { .. } => "update",
        Command::Sync(_) => "sync",
        Command::Run { .. } => "run",
        Command::Shell(_) => "shell",
        Command::Plan { .. } => "plan",
        Command::Apply { .. } => "apply",
        Command::Rollback { .. } => "rollback",
        Command::Generations => "generations",
        Command::Status { .. } => "status",
        Command::Gc { .. } => "gc",
        Command::Doctor { .. } => "doctor",
        Command::SelfUpdate(_) => "self-update",
        Command::Add { .. } => "add",
        Command::Remove { .. } => "remove",
        Command::Adopt { .. } => "adopt",
        Command::Env => "env",
        Command::Hook { .. } => "hook",
    }
}

/// The commands whose effects are not behind a port yet. The binary
/// implements them and passes itself in.
pub trait Carried {
    fn self_update(&self, palette: Palette, args: SelfUpdateArgs) -> ExitCode;
}

pub fn dispatch(command: Command, palette: Palette, carried: &impl Carried) -> ExitCode {
    if let Command::SelfUpdate(args) = command {
        return carried.self_update(palette, args);
    }
    if let Some((reserved_name, release)) = reserved(&command) {
        eprintln!(
            "{}: `grip {reserved_name}` is reserved and arrives in {release}",
            palette.error("error[E0701]")
        );
        return exit::code(exit::FAILURE);
    }
    eprintln!(
        "{}: `grip {}` is {NOT_YET_IMPLEMENTED}",
        palette.error("error"),
        name(&command)
    );
    exit::code(exit::FAILURE)
}
