//! Spec: docs/spec/architecture.md
//!
//! The `Host` snapshot of this machine: the environment of this process, the
//! loader's directories that exist, and the glibc version. Its probe
//! starts a process, so it is run when a command first asks for the version and
//! not when the snapshot is taken: `check`, `init`, `--version` and a `lock`
//! that already answers start nothing (#548).

use crate::authority::{Authority, Processes, ReadRoot};
use crate::proc::{
    Control, FrameByteLimit, InputByteLimit, Limits, RetainedStderrLimit, StderrByteLimit,
    StdoutByteLimit, StopReason,
};
use gripsack_engine::fetch::platform::GNU_LIBRARY_DIRECTORIES;
use gripsack_engine::port::{GlibcProbe, Host};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// Take the snapshot. Call it once, in `main`. The glibc version is asked
/// of the system when it is first needed.
pub fn host_facts(authority: &Authority) -> Host {
    let mut host = Host::deferred(
        authority
            .environment()
            .iter()
            .map(|(name, value)| (name.to_owned(), value.to_owned())),
        Arc::new(authority.processes()),
        library_directories(&authority.system()),
    );
    host.running_as_root = authority.identity().effective_uid() == 0;
    host
}

impl GlibcProbe for Processes {
    fn ask(&self) -> Option<(u32, u32)> {
        glibc(self)
    }
}

fn library_directories(root: &ReadRoot) -> Vec<PathBuf> {
    GNU_LIBRARY_DIRECTORIES
        .iter()
        .map(PathBuf::from)
        .filter(|directory| root.is_directory(directory))
        .collect()
}

/// Read max `GLIBC_MAJOR.MINOR` directly from `libc.so.6`'s ELF `DT_VERDEF`
/// (~20 µs, zero subprocess spawn; `#864`). Falls back to `/usr/bin/getconf`
/// and `/usr/bin/ldd` when `libc.so.6` is absent or unreadable.
fn glibc_from_libc(processes: &Processes) -> Option<(u32, u32)> {
    for directory in GNU_LIBRARY_DIRECTORIES {
        let candidate = Path::new(directory).join("libc.so.6");
        let Ok(mut file) = processes.root.read(&candidate) else {
            continue;
        };
        if let Some(version) = gripsack_engine::fetch::elf::max_glibc_verdef(&mut file) {
            return Some(version);
        }
    }
    None
}

/// Never run a probe from the caller's PATH or with its loader environment.
fn glibc(processes: &Processes) -> Option<(u32, u32)> {
    glibc_from_libc(processes)
        .or_else(|| {
            probe(
                processes,
                ["/usr/bin/getconf", "/bin/getconf"],
                "GNU_LIBC_VERSION",
                |line| version(line.strip_prefix("glibc ")?),
            )
        })
        .or_else(|| {
            probe(
                processes,
                ["/usr/bin/ldd", "/bin/ldd"],
                "--version",
                parse_ldd_line,
            )
        })
}

fn probe(
    processes: &Processes,
    paths: [&str; 2],
    arg: &str,
    parse: fn(&str) -> Option<(u32, u32)>,
) -> Option<(u32, u32)> {
    let path = paths
        .into_iter()
        .find(|path| processes.root.is_file(Path::new(path)))?;
    let mut command = processes.command(path.as_ref()).ok()?;
    command.arg(arg).env_clear();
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
    let outcome = crate::proc::run(&mut command, &[], limits, processes.clock, |line| {
        first = parse(&String::from_utf8_lossy(line));
        Control::Response
    })
    .ok()?;
    if matches!(outcome.reason, StopReason::Exited) && outcome.status?.success() {
        first
    } else {
        None
    }
}

/// `ldd (Ubuntu GLIBC 2.39-0ubuntu8) 2.39` is `(2, 39)`: the last word, when
/// it is `MAJOR.MINOR` and the line names glibc.
fn parse_ldd_line(line: &str) -> Option<(u32, u32)> {
    if !line.contains("GLIBC") && !line.contains("GNU libc") {
        return None;
    }
    version(line.split_whitespace().next_back()?)
}

fn version(text: &str) -> Option<(u32, u32)> {
    let (major, minor) = text.split_once('.')?;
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
        let host = host_facts(&crate::authority::authority());
        assert!(host.library_directories().iter().all(|path| path.is_dir()));
        assert_eq!(
            host.var("PATH").map(|path| path.to_owned()),
            std::env::var_os("PATH")
        );
    }

    #[test]
    fn elf_verdef_matches_getconf_when_both_are_present() {
        let processes = crate::authority::authority().processes();
        let from_elf = glibc_from_libc(&processes);
        let from_getconf = probe(
            &processes,
            ["/usr/bin/getconf", "/bin/getconf"],
            "GNU_LIBC_VERSION",
            |line| version(line.strip_prefix("glibc ")?),
        );
        if from_elf.is_some() && from_getconf.is_some() {
            assert_eq!(from_elf, from_getconf);
        }
    }
}
