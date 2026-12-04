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
use std::io::IsTerminal;
use std::process::ExitCode;

struct Carried;

impl gripsack_cli::commands::Carried for Carried {
    fn self_update(&self, palette: Palette, args: SelfUpdateArgs) -> ExitCode {
        commands::self_update::self_update(palette, args)
    }
}

/// Colour on a terminal stdout unless `NO_COLOR` is set (no-color.org).
fn palette() -> Palette {
    let wanted = std::env::var_os("NO_COLOR").is_none_or(|value| value.is_empty());
    Palette::new(std::io::stdout().is_terminal() && wanted)
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    gripsack_cli::commands::dispatch(cli.command, palette(), &Carried)
}
