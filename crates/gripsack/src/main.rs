//! Spec: docs/spec/cli.md
//!
//! `grip`: parses arguments, builds the host adapters (`RealFs` from the root,
//! the `Host` snapshot, the current directory, the network, `exec` and the
//! locks of the state directory) and wires them into `gripsack-cli`. Nothing else lives here, except `self-update`, which still
//! carries its own I/O until it moves behind the engine's `Net` and `Fs` ports
//! (#501).

mod commands;

use clap::Parser;
use gripsack_cli::cli::{Cli, SelfUpdateArgs};
use gripsack_cli::commands::{Caps, StateLocks};
use gripsack_cli::render::Palette;
use gripsack_host::fs::RealFs;
use gripsack_host::locks::FlockLocks;
use gripsack_host::net::spool::TempSpool;
use gripsack_host::net::{NetEnv, RealNet};
use gripsack_host::proc::RealSpawn;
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
    let palette = palette();
    // The adapters: the filesystem from its root, the snapshot of this
    // machine, and where `grip` was started.
    let cwd = match std::env::current_dir() {
        Ok(cwd) => cwd,
        Err(error) => {
            eprintln!(
                "{}: the current directory cannot be read: {error}",
                palette.error("error[E0404]")
            );
            return gripsack_cli::exit::code(gripsack_cli::exit::FAILURE);
        }
    };
    let host = gripsack_host::host::host_facts();
    // The two directories of the state directory whose files are locks.
    let state = gripsack_engine::state::location(&host).map(|state| {
        (
            FlockLocks::new(state.join("locks")),
            FlockLocks::new(state.join("roots/processes")),
        )
    });
    let network = NetEnv::capture();
    let caps = Caps {
        fs: &RealFs::new("/"),
        host: &host,
        cwd: &cwd,
        net: &RealNet::from_env(&network),
        network: &network.settings(),
        spool: &TempSpool,
        spawn: &RealSpawn::default(),
        state: state
            .as_ref()
            .map(|(locks, roots)| StateLocks { locks, roots }),
    };
    gripsack_cli::commands::dispatch(cli, palette, &Carried, &caps)
}
