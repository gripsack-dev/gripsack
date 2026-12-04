//! Spec: docs/spec/cli.md
//!
//! `grip`: parses arguments, builds the host adapters and wires the ports into
//! `gripsack-cli`. Nothing else lives here, except `self-update`, which still
//! carries its own I/O until it moves behind the engine's `Net` and `Fs` ports
//! (#501).

mod commands;

use clap::Parser;
use gripsack_cli::cli::{Cli, SelfUpdateArgs};
use gripsack_cli::render::Palette;
use std::io::{self, IsTerminal};
use std::path::Path;
use std::process::ExitCode;

struct Carried;

impl gripsack_cli::commands::Carried for Carried {
    fn self_update(&self, palette: Palette, args: SelfUpdateArgs) -> ExitCode {
        commands::self_update::self_update(palette, args)
    }

    /// Reads `DIR/gripsack.toml` as it is. Discovery through the engine's
    /// `FsRead` port replaces this with #475.
    fn manifest_text(&self, dir: Option<&Path>) -> io::Result<String> {
        std::fs::read_to_string(dir.unwrap_or(Path::new(".")).join("gripsack.toml"))
    }
}

/// Colour on a terminal stdout unless `NO_COLOR` is set (no-color.org).
fn palette() -> Palette {
    let wanted = std::env::var_os("NO_COLOR").is_none_or(|value| value.is_empty());
    Palette::new(std::io::stdout().is_terminal() && wanted)
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    gripsack_cli::commands::dispatch(cli, palette(), &Carried)
}
