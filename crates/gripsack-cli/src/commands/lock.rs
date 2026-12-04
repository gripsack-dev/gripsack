//! Spec: docs/spec/lock.md
//!
//! `grip lock` and `grip update`: find the workspace, hand the request to
//! the engine's lock driver and say what it resolved. `--locked` and
//! `lock --check` read the two files and nothing else; every other form
//! opens the state directory, because a download is unpacked into it.
//! `sync`, `run` and `shell` complete the lock here too, before they
//! resolve their environment.

use super::{Caps, rendered};
use crate::exit;
use crate::render::Palette;
use gripsack_engine::env;
use gripsack_engine::fetch::limits::FetchLimits;
use gripsack_engine::lock::driver::{self, Line, LockCaps, Mode, Outcome};
use gripsack_engine::port::{Fs, Locks, Net, Spawn, Spool};
use gripsack_engine::state;
use gripsack_engine::workspace::{self, Scope, Workspace};
use gripsack_kernel::lock::Action;
use gripsack_manifest::diag::{Code, Diagnostic, Report, Sources};
use std::path::Path;
use std::time::Duration;

/// The time one request may take, retries included.
const REQUEST_TIME: Duration = Duration::from_secs(600);

/// Which of the two commands was typed.
pub(super) enum Asked {
    /// `grip lock`: complete the lock.
    Lock,
    /// `grip update [NAME…]`: move every pin, or the pins of the named tools.
    Update(Vec<String>),
}

/// One `lock` or `update` as the command line gave it.
pub(super) struct Request<'a> {
    /// Where the command was started: the current directory, or `-C DIR`.
    pub start: &'a Path,
    /// `--home` skips the search for a project.
    pub scope: Scope,
    /// `--locked`: refuse unless the lock already answers.
    pub locked: bool,
    /// `--check`: write nothing and exit 1 on a difference.
    pub check: bool,
    pub asked: Asked,
}

/// The verb of a line, right-aligned as Cargo's are.
fn verb(palette: Palette, word: &str) -> String {
    palette.good(&format!("{word:>12}"))
}

/// A release tag as it is, a commit by its first twelve digits.
fn short(version: &str) -> &str {
    let commit =
        matches!(version.len(), 40 | 64) && version.bytes().all(|byte| byte.is_ascii_hexdigit());
    match version.get(..12) {
        Some(prefix) if commit => prefix,
        Some(_) | None => version,
    }
}

/// `NAME VERSION (DETAIL)   COMMANDS` for a tool that was resolved, or
/// `NAME OLD → NEW` for a pin an update moved. `None` for a pin that an
/// update found where it was.
fn line(resolved: &Line, palette: Palette, would: bool) -> Option<String> {
    let name = palette.bold(resolved.name.as_str());
    let version = short(&resolved.version);
    match &resolved.moved_from {
        Some(old) if old == &resolved.version => None,
        Some(old) => {
            let word = if would { "Would update" } else { "Updated" };
            Some(format!(
                "{} {name} {} → {version}\n",
                verb(palette, word),
                short(old)
            ))
        }
        None => {
            let word = if would { "Would lock" } else { "Locked" };
            let commands: Vec<&str> = resolved
                .commands
                .iter()
                .map(|command| command.as_str())
                .collect();
            let mut text = format!("{} {name}", verb(palette, word));
            if !version.is_empty() {
                text.push(' ');
                text.push_str(version);
            }
            if !resolved.detail.is_empty() {
                text.push_str(&format!(" ({})", resolved.detail));
            }
            if !commands.is_empty() {
                text.push_str(&format!("   {}", commands.join(", ")));
            }
            text.push('\n');
            Some(text)
        }
    }
}

/// What the driver did, or under `--check` would do, as lines.
fn outcome_lines(outcome: &Outcome, palette: Palette, would: bool) -> String {
    let mut text: String = outcome
        .resolved
        .iter()
        .filter_map(|resolved| line(resolved, palette, would))
        .collect();
    let word = if would { "Would drop" } else { "Dropped" };
    for name in &outcome.dropped {
        text.push_str(&format!(
            "{} {}\n",
            verb(palette, word),
            palette.bold(name.as_str())
        ));
    }
    text
}

/// What a plan that is not settled names, one line per tool: the answer of
/// `lock --check`.
fn pending_lines(pending: &[(String, Action)], palette: Palette) -> String {
    pending
        .iter()
        .filter_map(|(name, action)| {
            let word = match action {
                Action::Keep => return None,
                Action::Resolve => "Would lock",
                Action::Move => "Would update",
                Action::Drop => "Would drop",
            };
            Some(format!("{} {}\n", verb(palette, word), palette.bold(name)))
        })
        .collect()
}

/// `E0509`: locking needs the state directory, and this machine has none
/// that can be used.
fn no_state(why: &dyn std::fmt::Display) -> Report {
    Report::one(
        Diagnostic::new(
            Code::StateDirectory,
            format!("the state directory cannot be used: {why}"),
        )
        .help("set `GRIPSACK_HOME` to an absolute path of a directory only you can write"),
    )
}

/// Run the lock driver for `request` with what this machine gives it.
///
/// # Errors
///
/// The driver's report; `E0509` when the state directory cannot be opened.
pub(super) fn ensure<F: Fs, N: Net, P: Spool, S: Spawn, L: Locks>(
    caps: &Caps<'_, F, N, P, S, L>,
    found: &Workspace<F::Dir>,
    start: &Path,
    request: &driver::Request,
    mode: Mode,
    sources: &mut Sources,
) -> Result<Outcome, Report> {
    let (Some(location), Some(state_locks)) = (state::location(caps.host), &caps.state) else {
        return Err(no_state(
            &"neither `GRIPSACK_HOME` nor `HOME` is an absolute path",
        ));
    };
    let state = env::open_state(caps.fs, &location).map_err(|error| no_state(&error))?;
    let lock_caps = LockCaps {
        fs: caps.fs,
        net: caps.net,
        spawn: caps.spawn,
        spool: caps.spool,
        locks: state_locks.locks,
        host: caps.host,
        network: caps.network,
        state: &state,
        // The mirrors of a machine are those of its current generation
        // (docs/spec/store.md), which `apply` writes (#479).
        mirrors: &[],
        limits: FetchLimits::default(),
        time: REQUEST_TIME,
    };
    driver::ensure(found, start, request, mode, &lock_caps, sources)
}

/// Step 1 of a launch (docs/spec/env.md): complete the lock of `found`
/// unless it already answers the file, and say what was locked through
/// `say`. The plan is read first, so a settled lock costs no lock on the
/// workspace and no state directory.
///
/// # Errors
///
/// What the readers refuse, and every tool that cannot be resolved.
pub(super) fn complete<F: Fs, N: Net, P: Spool, S: Spawn, L: Locks>(
    caps: &Caps<'_, F, N, P, S, L>,
    found: &Workspace<F::Dir>,
    start: &Path,
    palette: Palette,
    sources: &mut Sources,
    say: &mut dyn FnMut(&str),
) -> Result<(), Report> {
    let request = driver::Request::Complete;
    let pending = driver::pending(caps.fs, found, start, &request, sources)?;
    if pending.is_empty() {
        return Ok(());
    }
    say(&locking(&pending, palette));
    // The files are read again under the workspace's lock: their text is
    // registered once more, and the report speaks of the second reading.
    let outcome = ensure(caps, found, start, &request, Mode::Write, sources)?;
    say(&outcome_lines(&outcome, palette, false));
    Ok(())
}

/// `Locking N tools`, when the plan resolves any.
fn locking(pending: &[(String, Action)], palette: Palette) -> String {
    let count = pending
        .iter()
        .filter(|(_, action)| matches!(action, Action::Resolve | Action::Move))
        .count();
    match count {
        0 => String::new(),
        1 => format!("{} 1 tool\n", verb(palette, "Locking")),
        more => format!("{} {more} tools\n", verb(palette, "Locking")),
    }
}

/// `grip lock [--check]` and `grip update [NAME…] [--check]`: the exit
/// status. What the command has to say goes through `say` as it happens.
pub(super) fn lock<F: Fs, N: Net, P: Spool, S: Spawn, L: Locks>(
    caps: &Caps<'_, F, N, P, S, L>,
    request: &Request<'_>,
    palette: Palette,
    say: &mut dyn FnMut(&str),
) -> u8 {
    let mut sources = Sources::new();
    let asked = match &request.asked {
        Asked::Lock => driver::Request::Complete,
        Asked::Update(names) if names.is_empty() => driver::Request::UpdateAll,
        Asked::Update(names) => driver::Request::Update(names.clone()),
    };
    let result = workspace::discover(caps.fs, caps.host, request.start, request.scope).and_then(
        |found| -> Result<u8, Report> {
            let start = request.start;
            if request.locked {
                // `--locked` forbids a change, so there is nothing to check
                // beyond it: the lock answers, or `E0220`.
                driver::ensure_locked(caps.fs, &found, start, &asked, &mut sources)?;
                return Ok(exit::SUCCESS);
            }
            let pending = driver::pending(caps.fs, &found, start, &asked, &mut sources)?;
            if pending.is_empty() {
                return Ok(exit::SUCCESS);
            }
            if request.check && asked == driver::Request::Complete {
                // `lock --check` stops after the plan.
                say(&pending_lines(&pending, palette));
                return Ok(exit::DIFFERENCE);
            }
            say(&locking(&pending, palette));
            let mode = if request.check {
                Mode::Check
            } else {
                Mode::Write
            };
            let outcome = ensure(caps, &found, start, &asked, mode, &mut sources)?;
            say(&outcome_lines(&outcome, palette, request.check));
            Ok(if request.check && outcome.changed {
                exit::DIFFERENCE
            } else {
                exit::SUCCESS
            })
        },
    );
    match result {
        Ok(status) => status,
        Err(report) => {
            say(&rendered(report.diagnostics(), &sources, palette));
            exit::FAILURE
        }
    }
}
