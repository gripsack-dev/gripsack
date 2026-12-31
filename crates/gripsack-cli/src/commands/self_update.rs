//! Spec: docs/spec/cli.md
//!
//! `grip self-update [--check] [--reinstall] [--version VERSION]`: the
//! engine's `update` over the ports of [`Caps`]: the filesystem, the
//! network, the `Spawn` bounded for a `--version` probe, the clock and the
//! locks of the installation's directory. The result is one line on stdout;
//! a failure is one `grip: MESSAGE` line on stderr and no diagnostic
//! (docs/spec/cli.md, D-0083).

use super::{Caps, Installation};
use crate::cli::SelfUpdateArgs;
use crate::exit;
use crate::output::Output;
use gripsack_engine::port::{Fs, LockDirs, Net, Spawn};
use gripsack_engine::update::{self, Ports, Request, Version};

/// `grip self-update`: the exit status, 1 when `--check` finds a newer
/// release.
pub(super) fn self_update<F: Fs, N: Net, P, S: Spawn, L, D: LockDirs>(
    args: SelfUpdateArgs,
    caps: &Caps<'_, F, N, P, S, L>,
    installation: &Installation<'_, S, D>,
    out: &mut Output<'_>,
) -> u8 {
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
    match run(&request, caps, installation) {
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

fn run<F: Fs, N: Net, P, S: Spawn, L, D: LockDirs>(
    request: &Request,
    caps: &Caps<'_, F, N, P, S, L>,
    installation: &Installation<'_, S, D>,
) -> Result<update::Answer, String> {
    let running = Version::parse(env!("CARGO_PKG_VERSION"))
        .ok_or("this build's version is not a release version")?;
    let exe = installation
        .exe
        .ok_or("the path of the running binary cannot be found")?;
    let ports = Ports {
        fs: caps.fs,
        net: caps.net,
        spawn: installation.probe,
        clock: &caps.clock,
    };
    update::self_update(&ports, installation.locks, exe, &running, request)
}
