//! Spec: docs/spec/cli.md
//!
//! `grip self-update`: replace the running binary with a verified release.
//! Every effect goes through a port: the release and its checksum through
//! `Net`, so the proxy, the certificates and a token reach them as they reach
//! every other request (docs/spec/store.md); the installed file through `Fs`;
//! the `--version` of a binary through `Spawn`; the time it may take through
//! `Clock`. The binary builds the adapters and says what it found.
//!
//! The steps are those of `install.sh`. The newest release is what the
//! GitHub API's `releases/latest` names, which is never a pre-release; one
//! that `--version` names must have a published checksum. The archive is
//! downloaded with its `.sha256` sidecar and compared, and its `grip` is
//! written beside the installed one, asked for its version and renamed over
//! it, under a lock on a file in the installation's directory. A release
//! older than the installed one is never installed.

use crate::port::{Clock, Fs, Launch, LockDirs, Locks, Metadata, Name, Net, Permissions, Spawn};
use serde::Deserialize;
use std::ffi::OsString;
use std::fmt;
use std::io;
use std::path::Path;
use std::time::Duration;

mod installed;
mod release;
mod version;

pub use installed::Installed;
pub use release::{asset, resolve};
use release::{download, fetch, refusal, remaining};
pub use version::{Version, requested};

/// The platform the release archives are built for.
pub const TARGET: &str = "x86_64-unknown-linux-musl";
/// The newest release that is not a pre-release.
pub const LATEST: &str = "https://api.github.com/repos/gripsack-dev/gripsack/releases/latest";
/// Where a release's assets are downloaded from.
pub const DOWNLOADS: &str = "https://github.com/gripsack-dev/gripsack/releases/download";
/// What `updated` points to.
const CHANGES: &str = "https://github.com/gripsack-dev/gripsack/blob/main/CHANGELOG.md";

const ANSWER_BYTES: u64 = 1024 * 1024;
const SIDECAR_BYTES: u64 = 4096;
const TARBALL_BYTES: u64 = 512 * 1024 * 1024;
const BINARY_BYTES: u64 = 512 * 1024 * 1024;
/// More links than an installation path has: a cycle.
const LINKS: usize = 40;
/// The whole time a self-update may take.
pub const TIME: Duration = Duration::from_secs(15 * 60);

/// How `grip` was installed, read from where it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    /// `install.sh`, or a release archive unpacked by hand.
    Tarball,
    Cargo,
    Mise,
    Other,
}

impl Channel {
    pub fn of(exe: &Path) -> Self {
        let path = exe.to_string_lossy();
        if path.contains(".cargo/bin") {
            Self::Cargo
        } else if path.contains("/mise/") {
            Self::Mise
        } else if path.contains("/.local/") || path.contains("/usr/local/") {
            Self::Tarball
        } else {
            Self::Other
        }
    }

    /// A release archive was unpacked here: self-update replaces it.
    pub fn direct(self) -> bool {
        matches!(self, Self::Tarball | Self::Other)
    }
}

/// What a self-update asks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// Only say whether a newer release exists.
    pub check: bool,
    /// Replace the installed release with itself.
    pub reinstall: bool,
    /// The release `--version` names.
    pub version: Option<Version>,
}

/// Whether `selected` replaces `current`. A release older than the installed
/// one is never installed: asked for by `--version`, it is refused.
pub fn should_replace(
    request: &Request,
    selected: &Version,
    current: &Version,
) -> Result<bool, String> {
    if request.version.is_some() && selected < current {
        return Err(format!(
            "refusing to replace {current} with older state reader {selected}; self-update does not downgrade"
        ));
    }
    Ok(selected > current || (request.reinstall && selected == current))
}

/// What a self-update that did not fail found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    /// The line that says it.
    pub line: String,
    /// A newer release exists and was not installed: what `--check` asks.
    pub newer: bool,
}

impl Answer {
    fn done(line: String) -> Self {
        Self { line, newer: false }
    }
}

#[derive(Deserialize)]
struct Latest {
    tag_name: String,
    #[serde(default)]
    prerelease: bool,
}

/// The newest release: the one the API's `releases/latest` names.
fn latest<N: Net>(net: &N, time: Duration) -> Result<Version, String> {
    let body =
        fetch(net, LATEST, ANSWER_BYTES, time).map_err(|error| refusal(net, LATEST, &error))?;
    let latest: Latest = serde_json::from_slice(&body)
        .map_err(|error| format!("the answer is not a release: {error}"))?;
    let version = latest
        .tag_name
        .strip_prefix("core-v")
        .and_then(Version::parse)
        .ok_or_else(|| format!("unexpected latest release: {}", latest.tag_name))?;
    if latest.prerelease || !version.stable() {
        return Err(format!(
            "the latest release {} is a pre-release",
            latest.tag_name
        ));
    }
    Ok(version)
}

/// What `grip --version` printed: one line, `grip VERSION`.
fn reported(stdout: &[u8]) -> Option<Version> {
    let text = std::str::from_utf8(stdout).ok()?;
    let mut lines = text.lines();
    let line = lines.next()?;
    if lines.next().is_some() {
        return None;
    }
    let mut words = line.split_whitespace();
    if words.next()? != "grip" {
        return None;
    }
    let version = Version::parse(words.next()?)?;
    words.next().is_none().then_some(version)
}

/// The version the binary at `program` reports. It is started in `dir`
/// with an empty environment.
pub fn probe<S: Spawn>(spawn: &S, program: &Path, dir: &Path) -> Result<Version, String> {
    let status = spawn
        .run(&Launch {
            program: program.as_os_str().to_owned(),
            args: vec![OsString::from("--version")],
            env: Vec::new(),
            unset: Vec::new(),
            dir: dir.to_owned(),
            input: Vec::new(),
        })
        .map_err(|error| format!("cannot execute {} --version: {error}", program.display()))?;
    if !status.success() {
        return Err(format!(
            "{} --version failed: {}",
            program.display(),
            String::from_utf8_lossy(&status.stderr)
        ));
    }
    reported(&status.stdout)
        .ok_or_else(|| format!("{} returned an invalid grip version", program.display()))
}

/// Why a replacement did not finish.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// The installed binary is as it was.
    Kept(String),
    /// The new binary is in place, but it may not survive a power loss.
    Unconfirmed(String),
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Kept(why) | Self::Unconfirmed(why) => f.write_str(why),
        }
    }
}

/// The ports a self-update uses.
pub struct Ports<'a, F, N, S, C> {
    pub fs: &'a F,
    pub net: &'a N,
    pub spawn: &'a S,
    pub clock: &'a C,
}

/// `grip self-update` for the binary at `exe`, a build of `running`. A
/// binary another tool installed is never replaced: the answer says how to
/// update it. `locks` gives the locks of the installation's directory.
pub fn self_update<F: Fs, N: Net, S: Spawn, C: Clock, D: LockDirs>(
    ports: &Ports<'_, F, N, S, C>,
    locks: &D,
    exe: &Path,
    running: &Version,
    request: &Request,
) -> Result<Answer, String> {
    let deadline = ports.clock.now().saturating_add(TIME);
    let channel = Channel::of(exe);
    let direct = channel.direct();
    if request.reinstall && !direct {
        return Err("--reinstall applies only to direct release installations; use the installation manager's repair operation".into());
    }
    // Found before any request, and only where a binary is replaced.
    let installed = if direct && !request.check {
        Some(Installed::find(ports.fs, exe).map_err(|error| error.to_string())?)
    } else {
        None
    };
    let latest = resolve(ports.net, ports.clock, deadline, request.version.as_ref())?;
    let Some(installed) = installed else {
        if !should_replace(request, &latest, running)? {
            return Ok(Answer::done(format!("grip {running} is current")));
        }
        let line = match channel {
            Channel::Cargo => format!(
                "{running} → {latest} — you installed via cargo: run `cargo install gripsack`"
            ),
            Channel::Mise => {
                format!("{running} → {latest} — you installed via mise: run `mise up gripsack`")
            }
            Channel::Tarball | Channel::Other => {
                format!("{running} → {latest} available (run `grip self-update`)")
            }
        };
        return Ok(Answer { line, newer: true });
    };
    let locks = locks.at(installed.parent());
    let lock = installed.lock_name().map_err(|error| error.to_string())?;
    let _held = locks
        .exclusive(&lock)
        .map_err(|error| format!("cannot lock executable: {error}"))?;
    // The running build is not evidence of what is at the path now: ask the
    // installed binary, under the lock, and see it unchanged afterwards.
    let before = installed
        .snapshot(ports.fs)
        .map_err(|error| error.to_string())?;
    let current = probe(ports.spawn, &installed.path(), installed.parent())?;
    installed
        .unchanged(ports.fs, &before)
        .map_err(|error| error.to_string())?;
    if !should_replace(request, &latest, &current)? {
        return Ok(Answer::done(format!("grip {current} is current")));
    }
    replace_binary(ports, &installed, &before, &latest, deadline)
        .map_err(|failure| failure.to_string())?;
    if request.reinstall && latest == current {
        return Ok(Answer::done(format!(
            "reinstalled {latest} — replacement takes effect on next launch"
        )));
    }
    Ok(Answer::done(format!(
        "updated {current} → {latest} — takes effect on next launch · what's new: {CHANGES}"
    )))
}

/// The failure of a write next to the installed binary.
fn refused(path: &Path, error: &io::Error) -> Failure {
    if error.kind() == io::ErrorKind::PermissionDenied {
        Failure::Kept(format!(
            "cannot replace {}: {error} — rerun with sudo, or reinstall via install.sh",
            path.display()
        ))
    } else {
        Failure::Kept(format!("cannot replace {}: {error}", path.display()))
    }
}

/// Write the verified binary of `version` beside the installed one, ask it
/// for its version and rename it over the installed one, which must still
/// be `before`. The caller holds the installation's lock.
pub fn replace_binary<F: Fs, N: Net, S: Spawn, C: Clock>(
    ports: &Ports<'_, F, N, S, C>,
    installed: &Installed<F::Dir>,
    before: &Metadata,
    version: &Version,
    deadline: Duration,
) -> Result<(), Failure> {
    let fs = ports.fs;
    let path = installed.path();
    let staged = installed
        .staged()
        .map_err(|error| Failure::Kept(error.to_string()))?;
    // What an earlier self-update left; the lock says none is running.
    match fs.unlink(&installed.dir, &staged) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            return Err(refused(&path, &error));
        }
        _ => {}
    }
    let written = stage(ports, installed, &staged, version, deadline).and_then(|()| {
        let staged_path = installed.parent().join(staged.as_path());
        let reports =
            probe(ports.spawn, &staged_path, installed.parent()).map_err(Failure::Kept)?;
        if reports != *version {
            return Err(Failure::Kept(format!(
                "release binary reports {reports}, expected {version}"
            )));
        }
        installed
            .unchanged(fs, before)
            .map_err(|error| Failure::Kept(error.to_string()))?;
        fs.rename(&installed.dir, &staged, &installed.dir, &installed.name)
            .map_err(|error| refused(&path, &error))
    });
    if let Err(failure) = written {
        // Best effort: the failure is the one reported, and the next
        // self-update removes a leftover.
        let _ = fs.unlink(&installed.dir, &staged);
        return Err(failure);
    }
    fs.sync_dir(&installed.dir).map_err(|error| {
        Failure::Unconfirmed(format!(
            "executable changed to {version}, but publication durability could not be confirmed: {error}; no rollback attempted"
        ))
    })
}

/// Write the verified binary under `staged`, executable and durable. The
/// handle is closed on return, before the binary is started: a file open
/// for writing cannot be executed (`ETXTBSY`).
fn stage<F: Fs, N: Net, S: Spawn, C: Clock>(
    ports: &Ports<'_, F, N, S, C>,
    installed: &Installed<F::Dir>,
    staged: &Name,
    version: &Version,
    deadline: Duration,
) -> Result<(), Failure> {
    let fs = ports.fs;
    let path = installed.path();
    let time = remaining(ports.clock, deadline).map_err(Failure::Kept)?;
    let mut file = fs
        .create_file(&installed.dir, staged, Permissions::new(0o700))
        .map_err(|error| refused(&path, &error))?;
    download(ports.net, version, time, |chunk| fs.write(&mut file, chunk))
        .map_err(Failure::Kept)?;
    fs.set_mode(&file, Permissions::new(0o755))
        .map_err(|error| refused(&path, &error))?;
    fs.sync_file(&file).map_err(|error| refused(&path, &error))
}

#[cfg(test)]
mod tests;
