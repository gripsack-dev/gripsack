//! Spec: docs/spec/cli.md
//!
//! Durable self-update for release installs; other channels retain delegation.

mod http;
mod installation;
mod payload;
mod verified;

use gripsack_cli::cli::SelfUpdateArgs;
use gripsack_cli::exit;
use gripsack_cli::output::Output;
use std::path::Path;

fn requested_version(value: &str) -> Result<String, String> {
    let Some(Version {
        core: (major, minor, patch),
        stable: true,
        ..
    }) = parse_version(value)
    else {
        return Err("expected a stable version such as 0.47.0".into());
    };
    let canonical = format!("{major}.{minor}.{patch}");
    if canonical != value {
        return Err("version must use canonical major.minor.patch spelling".into());
    }
    Ok(canonical)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Channel {
    Tarball,
    Cargo,
    Mise,
    Other,
}

fn channel(exe: &Path) -> Channel {
    let s = exe.to_string_lossy();
    if s.contains(".cargo/bin") {
        Channel::Cargo
    } else if s.contains("/mise/") {
        Channel::Mise
    } else if s.contains("/.local/") || s.contains("/usr/local/") {
        Channel::Tarball
    } else {
        Channel::Other
    }
}

/// A release version: `X.Y.Z` or a pre-release `X.Y.Z-PRE` (PRE is ASCII
/// alphanumerics and dots). Ordered as semver for these forms: a pre-release
/// sorts before its release, so `1.0.0-dev < 1.0.0`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Version {
    core: (u64, u64, u64),
    /// `true` for a release; `false` sorts a pre-release first.
    stable: bool,
    pre: String,
}

/// Retain the existing release ordering contract, extended to pre-releases.
fn parse_version(v: &str) -> Option<Version> {
    let v = v.trim_start_matches('v');
    let (core, pre) = match v.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (v, None),
    };
    if let Some(pre) = pre
        && (pre.is_empty() || !pre.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.'))
    {
        return None;
    }
    let mut it = core.split('.');
    let parsed = (
        it.next()?.parse().ok()?,
        it.next()?.parse().ok()?,
        it.next()?.parse().ok()?,
    );
    it.next().is_none().then(|| Version {
        core: parsed,
        stable: pre.is_none(),
        pre: pre.unwrap_or_default().to_owned(),
    })
}

fn should_replace(args: &SelfUpdateArgs, selected: &str, current: &str) -> Result<bool, String> {
    let selected_version = parse_version(selected).ok_or("selected release version is invalid")?;
    let current_version = parse_version(current).ok_or("installed version is invalid")?;
    if args.version.is_some() && selected_version < current_version {
        return Err(format!(
            "refusing to replace {current} with older state reader {selected}; self-update does not downgrade"
        ));
    }
    Ok(selected_version > current_version
        || (args.reinstall && selected_version == current_version))
}

/// What a self-update that did not fail found.
struct Answer {
    /// The line that says it.
    line: String,
    /// A newer release exists and was not installed: what `--check` asks.
    newer: bool,
}

impl Answer {
    fn current(line: String) -> Self {
        Self { line, newer: false }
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
    let check = args.check;
    let checked = match args.version.as_deref().map(requested_version).transpose() {
        Ok(version) => SelfUpdateArgs { version, ..args },
        Err(why) => return failed(out, &why),
    };
    match run(&checked) {
        Ok(answer) => {
            let line = out.result_palette().good(&answer.line);
            out.line(&format!("{line}\n"));
            if check && answer.newer {
                exit::DIFFERENCE
            } else {
                exit::SUCCESS
            }
        }
        Err(why) => failed(out, &why),
    }
}

fn run(args: &SelfUpdateArgs) -> Result<Answer, String> {
    // Resolve symlink installations to their actual target and capture before
    // any network activity, including the Linux deleted-executable case.
    let exe = installation::current_target().map_err(|e| e.to_string())?;
    let channel = channel(&exe);
    let direct = matches!(channel, Channel::Tarball | Channel::Other);
    if args.reinstall && !direct {
        return Err("--reinstall applies only to direct release installations; use the installation manager's repair operation".into());
    }
    // Check-only and delegated installs do not lock or stage an executable.
    let pinned = if direct && !args.check {
        Some(installation::Installation::pin(&exe).map_err(|e| e.to_string())?)
    } else {
        None
    };
    let staging = tempfile::Builder::new()
        .prefix("grip-self-update-")
        .tempdir()
        .map_err(|e| format!("cannot stage self-update: {e}"))?;
    let latest = verified::resolve(args.version.as_deref())?;
    if !direct || args.check {
        let current = env!("CARGO_PKG_VERSION");
        if !should_replace(args, &latest, current)? {
            return Ok(Answer::current(format!("grip {current} is current")));
        }
        let delegated = match channel {
            Channel::Cargo => Some(("cargo", "cargo install gripsack")),
            Channel::Mise => Some(("mise", "mise up gripsack")),
            _ => None,
        };
        let line = match delegated {
            Some((how, cmd)) => {
                format!("{current} → {latest} — you installed via {how}: run `{cmd}`")
            }
            None => format!("{current} → {latest} available (run `grip self-update`)"),
        };
        return Ok(Answer { line, newer: true });
    }

    let Some(installed) = pinned else {
        return Err("internal error: a direct installation was not pinned".into());
    };
    let _lock = installed
        .lock()
        .map_err(|e| format!("cannot lock executable: {e}"))?;
    // The running process's build version is not evidence of what is now at
    // the install path. Probe and compare stable installed metadata under lock.
    let before = installed.snapshot().map_err(|e| e.to_string())?;
    let current = payload::version(&exe)?;
    installed
        .require_snapshot(&before)
        .map_err(|e| e.to_string())?;
    if !should_replace(args, &latest, &current)? {
        return Ok(Answer::current(format!("grip {current} is current")));
    }

    verified::stage(&latest, staging.path())?;
    let candidate = payload::select(staging.path()).map_err(|e| e.to_string())?;
    let candidate_version = payload::version(&candidate)?;
    if candidate_version.trim_start_matches('v') != latest.trim_start_matches('v') {
        return Err(format!(
            "release binary reports {candidate_version}, expected {latest}"
        ));
    }
    let mut source = std::fs::File::open(&candidate).map_err(|e| e.to_string())?;
    installed
        .require_snapshot(&before)
        .map_err(|e| e.to_string())?;
    if let Err(e) = installed.publish(&mut source) {
        if gripsack_host::fs::publication_occurred(&e) {
            return Err(format!(
                "executable changed to {latest}, but publication durability could not be confirmed: {e}; no rollback attempted"
            ));
        }
        if e.kind() == std::io::ErrorKind::PermissionDenied {
            return Err(format!(
                "cannot replace {}: {e} — rerun with sudo, or reinstall via install.sh",
                exe.display()
            ));
        }
        return Err(format!("cannot replace {}: {e}", exe.display()));
    }
    if args.reinstall && parse_version(&latest) == parse_version(&current) {
        return Ok(Answer::current(format!(
            "reinstalled {latest} — replacement takes effect on next launch"
        )));
    }
    Ok(Answer::current(format!(
        "updated {current} → {latest} — takes effect on next launch · what's new: https://github.com/gripsack-dev/gripsack/blob/main/CHANGELOG.md"
    )))
}

#[cfg(test)]
mod version_tests {
    use super::parse_version;

    #[test]
    fn pre_releases_parse_and_sort_before_their_release() {
        let dev = parse_version("1.0.0-dev").unwrap();
        let rel = parse_version("1.0.0").unwrap();
        assert!(dev < rel);
        assert!(parse_version("0.6.9").unwrap() < dev);
        assert!(rel < parse_version("1.1.0-rc.1").unwrap());
        for bad in ["1.0.0-", "1.0.0-de v", "1.0.0-dev/x", "1.0", "1.0.0.1"] {
            assert!(parse_version(bad).is_none(), "{bad:?}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(version: Option<&str>, reinstall: bool) -> SelfUpdateArgs {
        SelfUpdateArgs {
            check: false,
            reinstall,
            version: version.map(str::to_owned),
        }
    }

    #[test]
    fn same_version_replacement_requires_explicit_reinstall() {
        assert!(!should_replace(&options(None, false), "0.47.0", "0.47.0").unwrap());
        assert!(should_replace(&options(Some("0.47.0"), true), "0.47.0", "0.47.0").unwrap());
        assert!(should_replace(&options(None, false), "0.48.0", "0.47.0").unwrap());
    }

    #[test]
    fn explicit_old_reader_is_never_a_reinstall() {
        for reinstall in [false, true] {
            assert!(
                should_replace(&options(Some("0.46.0"), reinstall), "0.46.0", "0.47.0").is_err()
            );
        }
        assert!(!should_replace(&options(None, false), "0.46.0", "0.47.0").unwrap());
    }

    #[test]
    fn requested_versions_cannot_be_paths_refs_or_noncanonical_aliases() {
        for invalid in [
            "../0.47.0",
            "v0.47.0",
            "00.47.0",
            "0.47.0-beta",
            "0.47.0\n",
            "0.47",
            "0.47.0.1",
        ] {
            assert!(requested_version(invalid).is_err(), "{invalid:?}");
        }
    }
}
