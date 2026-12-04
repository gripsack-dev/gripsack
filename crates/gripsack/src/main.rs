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
use gripsack_cli::exit;
use gripsack_cli::output::{Output, Terminal};
use gripsack_engine::fetch::conda::helper::HelperProcess;
use gripsack_engine::fetch::conda::locate;
use gripsack_host::fs::RealFs;
use gripsack_host::locks::FlockLocks;
use gripsack_host::net::spool::TempSpool;
use gripsack_host::net::{NetEnv, RealNet};
use gripsack_host::proc::conda::PinnedHelper;
use gripsack_host::proc::{Limits, RealSpawn};
use gripsack_manifest::diag::{Code, Diagnostic};
use std::io::IsTerminal;
use std::process::ExitCode;

struct Carried;

impl gripsack_cli::commands::Carried for Carried {
    fn self_update(&self, args: SelfUpdateArgs, out: &mut Output<'_>) -> u8 {
        commands::self_update::self_update(args, out)
    }
}

/// What the two streams are: terminals or not, and whether colour is wanted
/// (`NO_COLOR` unset or empty, no-color.org).
fn terminal() -> Terminal {
    Terminal {
        stdout: std::io::stdout().is_terminal(),
        stderr: std::io::stderr().is_terminal(),
        colour: std::env::var_os("NO_COLOR").is_none_or(|value| value.is_empty()),
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    // The one place that names the streams of the process: every command
    // writes to the `Output` over them.
    let (mut stdout, mut stderr) = (std::io::stdout(), std::io::stderr());
    let mut out = Output::new(&mut stdout, &mut stderr, terminal());
    // The adapters: the filesystem from its root, the snapshot of this
    // machine, and where `grip` was started.
    let cwd = match std::env::current_dir() {
        Ok(cwd) => cwd,
        Err(error) => {
            out.diagnostics(&[Diagnostic::new(
                Code::NoWorkspace,
                format!("the current directory cannot be read: {error}"),
            )
            .help("start `grip` in a directory that exists, or name one with `-C DIR`")]);
            out.finish();
            return exit::code(exit::FAILURE);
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
    // A release starts only the pinned Conda helper. A development build
    // also runs the one `GRIPSACK_CONDA_HELPER` names, which it was built
    // with and which was never measured.
    let unpinned = cfg!(debug_assertions)
        .then(|| host.var(locate::VARIABLE).map(std::path::PathBuf::from))
        .flatten();
    let helper = PinnedHelper::new(unpinned, Limits::default());
    let caps = Caps {
        fs: &RealFs::new("/"),
        host: &host,
        cwd: &cwd,
        net: &RealNet::from_env(&network),
        network: &network.settings(),
        spool: &TempSpool,
        spawn: &RealSpawn::default(),
        helper: HelperProcess(&helper),
        state: state
            .as_ref()
            .map(|(locks, roots)| StateLocks { locks, roots }),
    };
    gripsack_cli::commands::dispatch(cli, &Carried, &caps, &mut out)
}
