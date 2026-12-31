//! Spec: docs/spec/cli.md
//!
//! `grip`: parses arguments, builds the host adapters (`RealFs` from the root,
//! the `Host` snapshot, the current directory, the network, `exec` and the
//! locks of the state directory, and for `self-update` the clock, the locks
//! of a directory, the running binary's path and a `Spawn` bounded for a
//! `--version` probe) and wires them into `gripsack-cli`. Nothing else lives
//! here.

use clap::Parser;
use gripsack_cli::cli::Cli;
use gripsack_cli::commands::{Caps, Installation, StateLocks};
use gripsack_cli::exit;
use gripsack_cli::output::{Output, Terminal};
use gripsack_engine::fetch::conda::helper::HelperProcess;
use gripsack_engine::fetch::conda::locate;
use gripsack_engine::port::LockDirs as _;
use gripsack_host::authority::Authority;
use gripsack_host::clock::MonotonicClock;
use gripsack_host::fs::RealFs;
use gripsack_host::locks::{FlockDirs, FlockLocks};
use gripsack_host::net::spool::TempSpool;
use gripsack_host::net::{NetEnv, RealNet};
use gripsack_host::proc::conda::PinnedHelper;
use gripsack_host::proc::{
    FrameByteLimit, InputByteLimit, Limits, RealSpawn, RetainedStderrLimit, StderrByteLimit,
    StdoutByteLimit,
};
use gripsack_manifest::diag::{Code, Diagnostic, WorkspaceCode};
use std::io::IsTerminal;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

/// Static musl builds use jemalloc instead of musl's `mallocng` (#811):
/// faster on every benchmarked command (-3.4% to -13.1%), lower short-command
/// peak RSS, and byte-identical across clean release builds.
#[cfg(target_env = "musl")]
#[global_allocator]
static GLOBAL: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

/// What a binary's `--version` may take and print: `self-update` asks the
/// installed binary and the one it downloaded.
fn probe() -> Limits {
    Limits {
        timeout: Duration::from_secs(10),
        operation_deadline: None,
        input_bytes: InputByteLimit::new(0),
        line_bytes: FrameByteLimit::new(1024),
        stdout_bytes: StdoutByteLimit::new(4096),
        stderr_bytes: StderrByteLimit::new(4096),
        retained_stderr_bytes: RetainedStderrLimit::new(1024),
    }
}

/// What the two streams are: terminals or not, and whether colour is wanted
/// (`NO_COLOR` unset or empty, no-color.org).
fn terminal(colour: bool) -> Terminal {
    Terminal {
        stdout: std::io::stdout().is_terminal(),
        stderr: std::io::stderr().is_terminal(),
        colour,
    }
}

#[tauten::startup]
fn main() -> ExitCode {
    let cli = Cli::parse();
    // The one place that names the streams of the process: every command
    // writes to the `Output` over them.
    let (mut stdout, mut stderr) = (std::io::stdout(), std::io::stderr());
    // What the system gives this process is taken here only (`TAU-S050`, #856).
    let authority = Authority::acquire();
    let no_colour = match &authority {
        Ok(authority) => authority
            .environment()
            .var("NO_COLOR")
            .is_some_and(|value| !value.is_empty()),
        Err(_) => false,
    };
    let mut out = Output::new(&mut stdout, &mut stderr, terminal(!no_colour));
    let authority = match authority {
        Ok(authority) => authority,
        Err(error) => {
            out.diagnostics(&[Diagnostic::new(
                Code::Workspace(WorkspaceCode::NoWorkspace),
                format!("the filesystem root cannot be opened: {error}"),
            )
            .help("ensure `/` is readable and searchable before running `grip`")]);
            out.finish();
            return exit::code(exit::FAILURE);
        }
    };
    // The adapters: the filesystem from its root, the snapshot of this
    // machine, and where `grip` was started.
    let cwd = match std::env::current_dir() {
        Ok(cwd) => cwd,
        Err(error) => {
            out.diagnostics(&[Diagnostic::new(
                Code::Workspace(WorkspaceCode::NoWorkspace),
                format!("the current directory cannot be read: {error}"),
            )
            .help("start `grip` in a directory that exists, or name one with `-C DIR`")]);
            out.finish();
            return exit::code(exit::FAILURE);
        }
    };
    let host = gripsack_host::host::host_facts(&authority);
    let locks = FlockDirs::new(authority.tree());
    let state = state_locks(&locks, gripsack_engine::state::location(&host));
    let network = NetEnv::capture(authority.environment());
    // A release starts only the pinned Conda helper. A development build
    // also runs the one `GRIPSACK_CONDA_HELPER` names, which it was built
    // with and which was never measured.
    let unpinned = cfg!(debug_assertions)
        .then(|| host.var(locate::VARIABLE).map(std::path::PathBuf::from))
        .flatten();
    let helper = PinnedHelper::new(authority.processes(), unpinned, Limits::default());
    // Taken before any request: Linux names the file this process runs.
    let exe = std::env::current_exe().ok();
    let caps = Caps {
        fs: &RealFs::new(authority.files()),
        host: &host,
        cwd: &cwd,
        net: &RealNet::from_env(authority.clocks(), &authority.system(), &network),
        network: &network.settings(),
        spool: &TempSpool,
        spawn: &RealSpawn::new(authority.processes(), Limits::default()),
        helper: HelperProcess(&helper),
        state: state
            .as_ref()
            .map(|(locks, roots)| StateLocks { locks, roots }),
        clock: &MonotonicClock::from_cap(authority.clocks().monotonic),
    };
    let installation = Installation {
        locks: &locks,
        exe: exe.as_deref(),
        probe: &RealSpawn::new(authority.processes(), probe()),
    };
    gripsack_cli::commands::dispatch(cli, &caps, &installation, &mut out)
}

/// The locks of the two directories of the state directory whose files are
/// locks. A function, because a closure would hold the tree, which is the
/// right to write to it, and `main` has no such effect.
fn state_locks(locks: &FlockDirs, state: Option<PathBuf>) -> Option<(FlockLocks, FlockLocks)> {
    let state = state?;
    Some((
        locks.at(&state.join("locks")),
        locks.at(&state.join("roots/processes")),
    ))
}
