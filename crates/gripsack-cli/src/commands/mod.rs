//! Spec: docs/spec/cli.md
//!
//! One function per command. `self-update` is carried from 0.63 and runs in
//! the binary, which owns its I/O until it moves behind the engine's ports
//! (#501). `check` reads `gripsack.toml`. Every other command answers `not yet
//! implemented` until its issue lands.

use crate::cli::{Cli, Command, SelfUpdateArgs};
use crate::exit;
use crate::render::{self, Palette};
use gripsack_manifest::diag::{Code, Diagnostic, Severity, Sources};
use std::io;
use std::path::Path;
use std::process::ExitCode;

/// Commands that exist in the grammar and in the RFC but have no implementation
/// in this development build.
pub const NOT_YET_IMPLEMENTED: &str = "not yet implemented in this 1.0 development build";

/// The release that first ships a reserved command (docs/spec/cli.md, E0701).
fn reserved(command: &Command) -> Option<(&'static str, &'static str)> {
    match command {
        Command::Add { .. } => Some(("add", "1.1.0")),
        Command::Remove { .. } => Some(("remove", "1.1.0")),
        Command::Adopt { .. } => Some(("adopt", "1.1.0")),
        Command::Env => Some(("env", "1.2.0")),
        Command::Hook { .. } => Some(("hook", "1.2.0")),
        Command::Init { .. }
        | Command::Check { .. }
        | Command::Lock { .. }
        | Command::Update { .. }
        | Command::Sync(_)
        | Command::Run { .. }
        | Command::Shell(_)
        | Command::Plan { .. }
        | Command::Apply { .. }
        | Command::Rollback { .. }
        | Command::Generations
        | Command::Status { .. }
        | Command::Gc { .. }
        | Command::Doctor { .. }
        | Command::SelfUpdate(_) => None,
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

/// What is not behind a port yet. The binary implements it and passes itself
/// in.
pub trait Carried {
    fn self_update(&self, palette: Palette, args: SelfUpdateArgs) -> ExitCode;

    /// The text of the `gripsack.toml` in `dir`, or in the current directory.
    /// Workspace discovery (#475) replaces this: it finds the nearest file
    /// above the directory, or the home workspace, through `FsRead` and `Host`.
    fn manifest_text(&self, dir: Option<&Path>) -> io::Result<String>;
}

/// The name a diagnostic shows for the file.
const MANIFEST: &str = "gripsack.toml";

#[expect(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "until a command writes to the `Output` it is given (docs/spec/cli.md, #483)"
)]
pub fn dispatch(cli: Cli, palette: Palette, carried: &impl Carried) -> ExitCode {
    let command = cli.command;
    if let Command::SelfUpdate(args) = command {
        return carried.self_update(palette, args);
    }
    if let Command::Check { json } = command {
        let (status, said) = check(carried.manifest_text(cli.dir.as_deref()), json, palette);
        match said {
            Checked::Text(text) => eprint!("{text}"),
            Checked::Json(object) => println!("{object}"),
        }
        return exit::code(status);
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

/// What `check` has to say: text for stderr, or one JSON object for stdout.
enum Checked {
    Text(String),
    Json(String),
}

/// `grip check`: validates the file, offline, and prints nothing itself. The lock and `resolve` join it with
/// #473 and #476.
fn check(text: io::Result<String>, json: bool, palette: Palette) -> (u8, Checked) {
    let mut sources = Sources::new();
    let diagnostics = match text {
        Ok(text) => {
            let file = sources.add(MANIFEST, text.as_str());
            match gripsack_manifest::read(file, &text) {
                Ok(_) => Vec::new(),
                Err(report) => report.diagnostics().to_vec(),
            }
        }
        Err(error) => vec![unreadable(&error)],
    };
    let failed = diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity() == Severity::Error);
    let rendered = if json {
        Checked::Json(render::json(&diagnostics, &sources))
    } else {
        let texts: Vec<String> = diagnostics
            .iter()
            .map(|diagnostic| render::text(diagnostic, &sources, palette))
            .collect();
        Checked::Text(texts.join("\n"))
    };
    (if failed { exit::FAILURE } else { exit::SUCCESS }, rendered)
}

/// Why there is no text to check.
fn unreadable(error: &io::Error) -> Diagnostic {
    let kind = error.kind();
    if kind == io::ErrorKind::NotFound {
        Diagnostic::new(
            Code::NoWorkspace,
            format!("no workspace found: there is no `{MANIFEST}` here"),
        )
        .help(format!(
            "run `grip check` in the directory of a `{MANIFEST}`, or name it with `-C DIR`"
        ))
    } else if kind == io::ErrorKind::InvalidData {
        Diagnostic::new(Code::TomlSyntax, format!("`{MANIFEST}` is not UTF-8 text"))
    } else {
        Diagnostic::new(
            Code::NoWorkspace,
            format!("no workspace found: `{MANIFEST}` cannot be read: {error}"),
        )
    }
}
