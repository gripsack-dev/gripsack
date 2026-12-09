//! Spec: docs/spec/architecture.md
//!
//! The `Host` snapshot of this machine: the environment of this process, the
//! loader's directories that exist, and the glibc version `ldd` reports. `ldd`
//! is a process, so it is run when a command first asks for the version and
//! not when the snapshot is taken: `check`, `init`, `--version` and a `lock`
//! that already answers start nothing (#548).

use crate::proc::{
    Control, FrameByteLimit, InputByteLimit, Limits, RetainedStderrLimit, StderrByteLimit,
    StdoutByteLimit, StopReason,
};
use gripsack_engine::fetch::platform::GNU_LIBRARY_DIRECTORIES;
use gripsack_engine::port::Host;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// Take the snapshot. Call it once, in `main`. The glibc version is asked
/// of `ldd` when it is first needed.
pub fn host_facts() -> Host {
    let mut host = Host::deferred(std::env::vars_os(), glibc, library_directories());
    host.running_as_root = rustix::process::geteuid().is_root();
    host
}

fn library_directories() -> Vec<PathBuf> {
    GNU_LIBRARY_DIRECTORIES
        .iter()
        .map(PathBuf::from)
        .filter(|directory| directory.is_dir())
        .collect()
}

/// The first line of `ldd --version` carries the version. `ldd` is taken
/// from fixed system locations, never from `PATH`: a shadow in the user's
/// `PATH` must not run whenever `grip` starts. musl's `ldd` prints no such
/// line, so a musl host has no glibc version.
fn glibc() -> Option<(u32, u32)> {
    let ldd = ["/usr/bin/ldd", "/bin/ldd"]
        .into_iter()
        .find(|path| Path::new(path).is_file())?;
    let mut command = Command::new(ldd);
    command.arg("--version").env_clear();
    let limits = Limits {
        timeout: Duration::from_secs(10),
        operation_deadline: None,
        input_bytes: InputByteLimit::new(0),
        line_bytes: FrameByteLimit::new(1024),
        stdout_bytes: StdoutByteLimit::new(4096),
        stderr_bytes: StderrByteLimit::new(4096),
        retained_stderr_bytes: RetainedStderrLimit::new(0),
    };
    let mut first = None;
    let outcome = crate::proc::run(&mut command, &[], limits, |line| {
        first = Some(parse_ldd_line(&String::from_utf8_lossy(line)));
        Control::Response
    })
    .ok()?;
    matches!(outcome.reason, StopReason::Exited)
        .then_some(first)
        .flatten()
        .flatten()
}

/// `ldd (Ubuntu GLIBC 2.39-0ubuntu8) 2.39` is `(2, 39)`: the last word, when
/// it is `MAJOR.MINOR` and the line names glibc.
fn parse_ldd_line(line: &str) -> Option<(u32, u32)> {
    if !line.contains("GLIBC") && !line.contains("GNU libc") {
        return None;
    }
    let (major, minor) = line.split_whitespace().next_back()?.split_once('.')?;
    Some((major.parse().ok()?, minor.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_glibc_version_is_read_from_both_ldd_wordings() {
        for (line, want) in [
            ("ldd (GNU libc) 2.36", Some((2, 36))),
            ("ldd (Ubuntu GLIBC 2.39-0ubuntu8.4) 2.39", Some((2, 39))),
            ("ldd (musl compat) nonsense", None),
            ("ldd (GNU libc) 2", None),
            ("musl libc (x86_64)", None),
            ("", None),
        ] {
            assert_eq!(parse_ldd_line(line), want, "{line}");
        }
    }

    #[test]
    fn the_snapshot_of_this_machine_names_directories_that_exist() {
        let host = host_facts();
        assert!(host.library_directories().iter().all(|path| path.is_dir()));
        assert_eq!(
            host.var("PATH").map(|path| path.to_owned()),
            std::env::var_os("PATH")
        );
    }
}
