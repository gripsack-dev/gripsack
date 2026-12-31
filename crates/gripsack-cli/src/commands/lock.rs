//! Spec: docs/spec/lock.md
//!
//! `grip lock` and `grip update`: find the workspace, hand the request to
//! the engine's lock driver and say what it resolved. `--locked` and
//! `lock --check` read the two files and nothing else; every other form
//! opens the state directory, because a download is unpacked into it.
//! `sync`, `run` and `shell` complete the lock here too, before they
//! resolve their environment.

use super::Caps;
use crate::exit;
use crate::output::{Output, observing};
use crate::render::{self, Palette};
use gripsack_engine::env;
use gripsack_engine::fetch::limits::FetchLimits;
use gripsack_engine::lock::driver::{self, DownloadPolicy, Line, Loaded, LockCaps, Mode, Outcome};
use gripsack_engine::port::{Fs, FsRead, Host, Locks, Net, Spawn, Spool};
use gripsack_engine::state;
use gripsack_engine::workspace::{self, Workspace};
use gripsack_kernel::lock::Action;
use gripsack_kernel::mirror::Rule;
use gripsack_manifest::diag::{Code, DeployCode, Diagnostic, Report};
use gripsack_manifest::lock::Trust;
use gripsack_manifest::names::EnvName;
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

/// The verb of a line, right-aligned as Cargo's are.
pub(super) fn verb(palette: Palette, word: &str) -> String {
    palette.good(&format!("{word:>12}"))
}

/// A release tag as it is, a commit by its first twelve digits.
pub(super) fn short(version: &str) -> &str {
    let commit =
        matches!(version.len(), 40 | 64) && version.bytes().all(|byte| byte.is_ascii_hexdigit());
    match version.get(..12) {
        Some(prefix) if commit => prefix,
        Some(_) | None => version,
    }
}

/// Show only as much of the locked record as it takes to distinguish the pins.
fn package_pin(
    package: &gripsack_manifest::lock::Package,
    peer: &gripsack_manifest::lock::Package,
) -> String {
    if package.version != peer.version {
        package.version.clone()
    } else if package.build != peer.build {
        format!("{} ({})", package.version, package.build)
    } else if package.sha256 != peer.sha256 {
        format!("{} ({})", package.version, package.sha256)
    } else {
        format!("{} ({})", package.version, package.url.as_str())
    }
}

/// `NAME VERSION (DETAIL)   COMMANDS` for a tool that was resolved, or
/// `NAME OLD → NEW` for a pin an update moved. `None` for a pin that an
/// update found where it was.
pub(crate) fn line(resolved: &Line, palette: Palette, would: bool) -> Option<String> {
    let name = palette.bold(resolved.name.as_str());
    let version = short(&resolved.version);
    let mut text = match &resolved.moved_from {
        Some(old) if old == &resolved.version => {
            if resolved.packages.rows.is_empty() && resolved.parts.is_empty() {
                return None;
            }
            let word = if would { "Would update" } else { "Updated" };
            if version.is_empty() {
                format!("{} {name}\n", verb(palette, word))
            } else {
                format!("{} {name} {version}\n", verb(palette, word))
            }
        }
        Some(old) => {
            let word = if would { "Would update" } else { "Updated" };
            format!(
                "{} {name} {} → {version}\n",
                verb(palette, word),
                short(old)
            )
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
            text
        }
    };
    for change in &resolved.packages.rows {
        use driver::PackageChange;
        let row = match change {
            PackageChange::Added(new) => format!("{} - → {}", new.name, new.version),
            PackageChange::Removed(old) => format!("{} {} → -", old.name, old.version),
            PackageChange::Changed(old, new) => format!(
                "{} {} → {}",
                new.name,
                package_pin(old, new),
                package_pin(new, old)
            ),
        };
        text.push_str(&format!("             {row}\n"));
    }
    // A tool made of parts: each part whose bytes moved, by its digest.
    for change in &resolved.parts {
        let digest = |sha256: &Option<gripsack_manifest::names::Sha256>| {
            sha256.map_or_else(
                || "-".to_owned(),
                |sha256| sha256.to_string().get(..12).unwrap_or_default().to_owned(),
            )
        };
        text.push_str(&format!(
            "             {}: {} → {}\n",
            change.path,
            digest(&change.old),
            digest(&change.new)
        ));
    }
    let more = resolved.packages.omitted;
    if more != 0 {
        text.push_str(&format!("             and {more} more\n"));
    }
    Some(text)
}

/// One `Held` line per `github:` tool held behind a newer eligible release
/// (`#799`), ordered by tool name.
fn held_lines(outcome: &Outcome, palette: Palette) -> String {
    let mut items: Vec<&Line> = outcome
        .resolved
        .iter()
        .filter(|item| item.held.is_some())
        .collect();
    items.sort_by(|a, b| a.name.cmp(&b.name));
    let mut text = String::new();
    for item in items {
        let Some(held) = &item.held else {
            continue;
        };
        text.push_str(&format!(
            "{} {} {} (newest {}; the file says @{})\n",
            palette.warn(&format!("{:>12}", "Held")),
            palette.bold(item.name.as_str()),
            short(&item.version),
            short(&held.newest),
            held.requirement,
        ));
    }
    text
}

/// What the driver did, or under `--check` would do, as lines.
fn outcome_lines(outcome: &Outcome, palette: Palette, would: bool, streamed: bool) -> String {
    let mut text = if streamed {
        String::new()
    } else {
        outcome
            .resolved
            .iter()
            .filter_map(|resolved| line(resolved, palette, would))
            .collect()
    };
    let word = if would { "Would drop" } else { "Dropped" };
    for name in &outcome.dropped {
        text.push_str(&format!(
            "{} {}\n",
            verb(palette, word),
            palette.bold(name.as_str())
        ));
    }
    for name in &outcome.changed_environments {
        text.push_str(&format!("Project environment `{name}` changed; reconfigure its build directories (`cmake -B build --fresh` or a new build directory).\n"));
    }
    text
}

/// What locking noted and did not refuse, after the lines: `W0308`.
fn warnings(outcome: &Outcome) -> Vec<Diagnostic> {
    outcome
        .resolved
        .iter()
        .flat_map(|resolved| resolved.warnings.iter().cloned())
        .collect()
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
pub(super) fn no_state(why: &dyn std::fmt::Display) -> Report {
    Report::one(
        Diagnostic::new(
            Code::Deploy(DeployCode::StateDirectory),
            format!("the state directory cannot be used: {why}"),
        )
        .help("set `GRIPSACK_HOME` to an absolute path of a directory only you can write"),
    )
}

/// The download mirrors of this machine: those of the home's current
/// generation (docs/spec/store.md, "Download mirrors"). None without a
/// state directory or a generation.
///
/// # Errors
///
/// `E0509` when the state directory or the generation cannot be read.
pub(super) fn machine_mirrors<F: FsRead>(fs: &F, host: &Host) -> Result<Vec<Rule>, Report> {
    let Some(location) = state::location(host) else {
        return Ok(Vec::new());
    };
    gripsack_engine::deploy::machine_mirrors(fs, &location).map_err(|error| {
        if let gripsack_engine::deploy::DeployError::State(state) = &error
            && let Some(report) = super::marker_report(state)
        {
            return report;
        }
        no_state(&error)
    })
}

/// What the lock driver is run for.
struct Run<'a> {
    request: &'a driver::Request,
    mode: Mode,
    /// Its tools have to run on this machine; `None` is the default.
    environment: Option<&'a EnvName>,
}

/// Run the lock driver with what this machine gives it, each request routed
/// through `mirrors`.
///
/// # Errors
///
/// The driver's report; `E0509` when the state directory cannot be opened.
fn ensure<F: Fs, N: Net, P: Spool, S: Spawn, L: Locks>(
    caps: &Caps<'_, F, N, P, S, L>,
    found: &Workspace<F::Dir>,
    start: &Path,
    run: &Run<'_>,
    mirrors: &[Rule],
    out: &mut Output<'_>,
) -> Result<(Outcome, Loaded), Report> {
    let (Some(location), Some(state_locks)) = (state::location(caps.host), &caps.state) else {
        return Err(no_state(
            &"neither `GRIPSACK_HOME` nor `HOME` is an absolute path",
        ));
    };
    let state = env::open_state(caps.fs, &location).map_err(|error| {
        if let env::EnvError::State(state) = &error {
            if let Some(report) = super::marker_report(state) {
                return report;
            }
            if state.chmod().is_some() {
                return super::opened(&error);
            }
        }
        no_state(&error)
    })?;
    observing(out, caps.clock, |progress, sources| {
        let lock_caps = LockCaps {
            progress,
            fs: caps.fs,
            net: caps.net,
            spawn: caps.spawn,
            helper: caps.helper,
            spool: caps.spool,
            locks: state_locks.locks,
            host: caps.host,
            network: caps.network,
            state: &state,
            environment: run.environment,
            downloads: DownloadPolicy {
                mirrors,
                limits: FetchLimits::default(),
                time: REQUEST_TIME,
            },
        };
        driver::ensure(found, start, run.request, run.mode, &lock_caps, sources)
    })
}

/// Step 1 of a launch (docs/spec/env.md): complete the lock of `found`
/// unless it already answers the file, and say what was locked as
/// progress. The plan is read first, so a settled lock costs no lock on the
/// workspace and no state directory. `mirrors` are those requests go
/// through; `None` is this machine's, read only when something is locked.
///
/// # Errors
///
/// What the readers refuse, and every tool that cannot be resolved.
pub(super) fn complete<F: Fs, N: Net, P: Spool, S: Spawn, L: Locks>(
    caps: &Caps<'_, F, N, P, S, L>,
    found: &Workspace<F::Dir>,
    start: &Path,
    environment: Option<&EnvName>,
    mirrors: Option<&[Rule]>,
    out: &mut Output<'_>,
) -> Result<Loaded, Report> {
    let request = driver::Request::Complete;
    let observed = driver::load(caps.fs, found, start, out.sources())?;
    let pending = driver::pending_in(&observed, &request)?;
    if pending.is_empty() {
        return Ok(observed);
    }
    drop(observed);
    let machine;
    let mirrors = match mirrors {
        Some(mirrors) => mirrors,
        None => {
            machine = machine_mirrors(caps.fs, caps.host)?;
            &machine
        }
    };
    let palette = out.palette();
    out.progress(&locking(&pending, palette));
    // The files are read again under the workspace's lock: their text is
    // registered once more, and the report speaks of the second reading.
    let run = Run {
        request: &request,
        mode: Mode::Write,
        environment,
    };
    let (outcome, completed) = ensure(caps, found, start, &run, mirrors, out)?;
    out.progress(&outcome_lines(&outcome, palette, false, out.live_tools));
    out.diagnostics(&warnings(&outcome));
    Ok(completed)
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

fn nullable_str(text: Option<&str>) -> String {
    text.map_or_else(|| "null".to_owned(), render::quoted)
}

fn action_word(action: &Action) -> &'static str {
    match action {
        Action::Keep => "keep",
        Action::Resolve => "lock",
        Action::Move => "update",
        Action::Drop => "drop",
    }
}

fn lock_pending_json(check: bool, pending: &[(String, Action)]) -> String {
    let mut rows: Vec<(&str, &Action)> = pending
        .iter()
        .filter(|(_, action)| !matches!(action, Action::Keep))
        .map(|(name, action)| (name.as_str(), action))
        .collect();
    rows.sort_by_key(|(name, _)| *name);
    let tools: Vec<String> = rows
        .iter()
        .filter(|(_, action)| !matches!(action, Action::Drop))
        .map(|(name, action)| {
            format!(
                "{{\"name\":{},\"action\":\"{}\",\"old\":null,\"new\":null,\"detail\":null,\"commands\":[],\"packages\":[],\"packages_omitted\":0,\"parts\":[],\"trust_grade\":null}}",
                render::quoted(name),
                action_word(action),
            )
        })
        .collect();
    let dropped: Vec<String> = rows
        .iter()
        .filter(|(_, action)| matches!(action, Action::Drop))
        .map(|(name, _)| render::quoted(name))
        .collect();
    let changed = !rows.is_empty();
    format!(
        "{{\"format\":1,\"check\":{check},\"changed\":{changed},\"tools\":[{}],\"dropped\":[{}],\"held\":[],\"changed_environments\":[]}}",
        tools.join(","),
        dropped.join(","),
    )
}

fn lock_outcome_json(check: bool, outcome: &Outcome) -> String {
    let mut resolved: Vec<&Line> = outcome.resolved.iter().collect();
    resolved.sort_by(|a, b| a.name.cmp(&b.name));
    let held: Vec<String> = resolved
        .iter()
        .filter_map(|item| {
            let held = item.held.as_ref()?;
            Some(format!(
                "{{\"name\":{},\"version\":{},\"newest\":{},\"requirement\":{}}}",
                render::quoted(item.name.as_str()),
                render::quoted(&item.version),
                render::quoted(&held.newest),
                render::quoted(&held.requirement),
            ))
        })
        .collect();
    let tools: Vec<String> = resolved
        .into_iter()
        .map(|item| {
            let action = match &item.moved_from {
                Some(old)
                    if old == &item.version
                        && item.packages.rows.is_empty()
                        && item.parts.is_empty() =>
                {
                    "unchanged"
                }
                Some(_) => "update",
                None => "lock",
            };
            let commands: Vec<String> = item
                .commands
                .iter()
                .map(|cmd| render::quoted(cmd.as_str()))
                .collect();
            let packages: Vec<String> = item
                .packages
                .rows
                .iter()
                .map(|change| {
                    use driver::PackageChange;
                    match change {
                        PackageChange::Added(new) => format!(
                            "{{\"name\":{},\"old\":null,\"new\":{}}}",
                            render::quoted(&new.name),
                            render::quoted(&new.version),
                        ),
                        PackageChange::Removed(old) => format!(
                            "{{\"name\":{},\"old\":{},\"new\":null}}",
                            render::quoted(&old.name),
                            render::quoted(&old.version),
                        ),
                        PackageChange::Changed(old, new) => format!(
                            "{{\"name\":{},\"old\":{},\"new\":{}}}",
                            render::quoted(&new.name),
                            render::quoted(&package_pin(old, new)),
                            render::quoted(&package_pin(new, old)),
                        ),
                    }
                })
                .collect();
            let parts: Vec<String> = item
                .parts
                .iter()
                .map(|part| {
                    let old = part.old.map(|s| s.to_string());
                    let new = part.new.map(|s| s.to_string());
                    format!(
                        "{{\"path\":{},\"old\":{},\"new\":{}}}",
                        render::quoted(part.path.as_str()),
                        nullable_str(old.as_deref()),
                        nullable_str(new.as_deref()),
                    )
                })
                .collect();
            let detail = (!item.detail.is_empty()).then_some(item.detail.as_str());
            let new_ver = (!item.version.is_empty()).then_some(item.version.as_str());
            format!(
                "{{\"name\":{},\"action\":\"{action}\",\"old\":{},\"new\":{},\"detail\":{},\"commands\":[{}],\"packages\":[{}],\"packages_omitted\":{},\"parts\":[{}],\"trust_grade\":{}}}",
                render::quoted(item.name.as_str()),
                nullable_str(item.moved_from.as_deref()),
                nullable_str(new_ver),
                nullable_str(detail),
                commands.join(","),
                packages.join(","),
                item.packages.omitted,
                parts.join(","),
                nullable_str(item.trust.map(Trust::as_str)),
            )
        })
        .collect();
    let dropped: Vec<String> = outcome
        .dropped
        .iter()
        .map(|name| render::quoted(name.as_str()))
        .collect();
    let changed_envs: Vec<String> = outcome
        .changed_environments
        .iter()
        .map(|name| render::quoted(name))
        .collect();
    format!(
        "{{\"format\":1,\"check\":{check},\"changed\":{},\"tools\":[{}],\"dropped\":[{}],\"held\":[{}],\"changed_environments\":[{}]}}",
        outcome.changed,
        tools.join(","),
        dropped.join(","),
        held.join(","),
        changed_envs.join(","),
    )
}

/// `grip lock [--check]` and `grip update [NAME…] [--check]`. The line of
/// each tool is what the command has to say, on a terminal or not;
/// `Locking N tools` is progress.
///
/// # Errors
///
/// What the readers and the driver refuse; `E0220` under `--locked`.
pub(super) fn lock<F: Fs, N: Net, P: Spool, S: Spawn, L: Locks>(
    caps: &Caps<'_, F, N, P, S, L>,
    told: &super::Told,
    asked: &Asked,
    check: bool,
    out: &mut Output<'_>,
) -> Result<exit::Outcome, Report> {
    let key = match asked {
        Asked::Lock => "lock",
        Asked::Update(_) => "update",
    };
    let request = match asked {
        Asked::Lock => driver::Request::Complete,
        Asked::Update(names) if names.is_empty() => driver::Request::UpdateAll,
        Asked::Update(names) => driver::Request::Update(names.clone()),
    };
    let start = told.start.as_path();
    let found = workspace::discover(caps.fs, caps.host, start, told.scope)?;
    if told.locked {
        // `--locked` forbids a change, so there is nothing to check
        // beyond it: the lock answers, or `E0220`.
        driver::ensure_locked(caps.fs, &found, start, &request, out.sources())?;
        if out.json() {
            out.member(key, lock_pending_json(check, &[]));
        }
        return Ok(exit::Outcome::Done);
    }
    let observed = driver::load(caps.fs, &found, start, out.sources())?;
    let pending = driver::pending_in(&observed, &request)?;
    // `grip lock` writes a settled lock of version 1 as version 2, and
    // `--check` asks only whether the pins answer the file.
    if pending.is_empty() && (check || !observed.lock.outdated) {
        if out.json() {
            out.member(key, lock_pending_json(check, &[]));
        }
        return Ok(exit::Outcome::Done);
    }
    let palette = out.palette();
    if check && request == driver::Request::Complete {
        // `lock --check` stops after the plan.
        if out.json() {
            out.member(key, lock_pending_json(true, &pending));
        } else {
            out.say(&pending_lines(&pending, palette));
        }
        return Ok(exit::Outcome::Difference);
    }
    out.progress(&locking(&pending, palette));
    let mode = if check { Mode::Check } else { Mode::Write };
    let mirrors = machine_mirrors(caps.fs, caps.host)?;
    let run = Run {
        request: &request,
        mode,
        environment: None,
    };
    let (outcome, _) = ensure(caps, &found, start, &run, &mirrors, out)?;
    if out.json() {
        out.member(key, lock_outcome_json(check, &outcome));
    } else {
        out.say(&outcome_lines(&outcome, palette, check, out.live_tools));
        if outcome.written && observed.lock.outdated {
            out.say("gripsack.lock is written as version 2\n");
        }
        if check && matches!(asked, Asked::Update(_)) {
            out.say(&held_lines(&outcome, palette));
        }
    }
    out.diagnostics(&warnings(&outcome));
    Ok(if check && outcome.changed {
        exit::Outcome::Difference
    } else {
        exit::Outcome::Done
    })
}
