//! Spec: docs/spec/cli.md
//!
//! `grip self-update`: the adapters for `gripsack_engine::update`, which
//! does the work through the ports, and its one line of result.

use gripsack_cli::cli::SelfUpdateArgs;
use gripsack_cli::exit;
use gripsack_cli::output::Output;
use gripsack_engine::update::{self, Ports, Request, Version};
use gripsack_host::clock::MonotonicClock;
use gripsack_host::fs::RealFs;
use gripsack_host::locks::FlockLocks;
use gripsack_host::net::{NetEnv, RealNet};
use gripsack_host::proc::{
    FrameByteLimit, InputByteLimit, Limits, RealSpawn, RetainedStderrLimit, StderrByteLimit,
    StdoutByteLimit,
};
use std::path::Path;
use std::time::Duration;

/// What a binary's `--version` may take and print.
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

/// `grip self-update`: the result on stdout, a failure as one line on
/// stderr, and the exit status: 1 when `--check` finds a newer release.
pub fn self_update(args: SelfUpdateArgs, out: &mut Output<'_>) -> u8 {
    let failed = |out: &mut Output<'_>, why: &str| {
        let grip = out.palette().error("grip:");
        out.say(&format!("{grip} {why}\n"));
        exit::FAILURE
    };
    let version = match args.version.as_deref().map(update::requested).transpose() {
        Ok(version) => version,
        Err(why) => return failed(out, &why),
    };
    let request = Request {
        check: args.check,
        reinstall: args.reinstall,
        version,
    };
    match run(&request) {
        Ok(answer) => {
            let line = out.result_palette().good(&answer.line);
            out.line(&format!("{line}\n"));
            if request.check && answer.newer {
                exit::DIFFERENCE
            } else {
                exit::SUCCESS
            }
        }
        Err(why) => failed(out, &why),
    }
}

fn run(request: &Request) -> Result<update::Answer, String> {
    let running = Version::parse(env!("CARGO_PKG_VERSION"))
        .ok_or("this build's version is not a release version")?;
    // Taken before any request: Linux names the file this process runs.
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let network = NetEnv::capture();
    let ports = Ports {
        fs: &RealFs::new("/"),
        net: &RealNet::from_env(&network),
        spawn: &RealSpawn { limits: probe() },
        clock: &MonotonicClock::start(),
    };
    update::self_update(
        &ports,
        |dir: &Path| FlockLocks::new(dir),
        &exe,
        &running,
        request,
    )
}
