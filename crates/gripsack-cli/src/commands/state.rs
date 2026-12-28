//! Spec: docs/spec/deploy.md
//!
//! `grip generations` and `grip status [PATH]`, always on the home
//! workspace (docs/spec/cli.md). Both read the state directory through
//! `state::read` or `state::status` using `FsRead`: neither can
//! change what it reports. What they show is a result, on stdout.
//!
//! - `generations`: each generation with its number, when it was made, its
//!   environment, whether `current` names it or a convergence is leaving
//!   it, and whether a rollback can reach it (every object it names is in
//!   the store; otherwise `rollback` refuses with `E0508`).
//! - `status`: the current generation, a convergence that is not finished,
//!   whether the lock answers the file (`lock --check`'s question), whether
//!   `apply` would change anything (one call of `PreviewPlan::preview`, the same
//!   as `plan --check`; the destinations themselves are `plan`'s, and drift
//!   per destination comes with 1.3.0, #325), and every record of
//!   `roots/displaced/` with the path to copy the file from (`DEP-22`).
//! - `status PATH`: whether the path is a destination of the current
//!   generation, its mode, the layer of the workspace that supplies it, what
//!   it displaced, and the records kept from it.

use super::deploy::{failure, home_of, home_plan_loaded, no_state};
use super::{Told, load, not_settled};
use crate::exit::Outcome;
use crate::output::Output;
use gripsack_engine::deploy::generation::Generation;
use gripsack_engine::deploy::interpret::{Kind, Record};
use gripsack_engine::deploy::retained::{self, Captured};
use gripsack_engine::deploy::{self, DeployError, Phase, stage};
use gripsack_engine::lock::driver::{self, Loaded, Request};
use gripsack_engine::port::{FsRead, Host, Locks, Name};
use gripsack_engine::state::{self, Listed, Overview, Reach};
use gripsack_engine::workspace::{self, Scope};
use gripsack_kernel::lock::Action;
use gripsack_manifest::diag::{Report, Sources};
use gripsack_manifest::resolve;
use std::path::{Component, Path, PathBuf};

/// The state directory and its locks, for either view.
fn location<'a, L: Locks>(host: &Host, locks: Option<&'a L>) -> Result<(PathBuf, &'a L), Report> {
    state::location(host).zip(locks).ok_or_else(no_state)
}

/// `YYYY-MM-DD HH:MM UTC` for a time in seconds since the epoch.
fn when(seconds: i64) -> Option<String> {
    let days = seconds.checked_div_euclid(86_400)?;
    let rest = seconds.checked_rem_euclid(86_400)?;
    let (hour, minute) = (
        rest.checked_div(3600)?,
        rest.checked_rem(3600)?.checked_div(60)?,
    );
    // Days to a civil date (H. Hinnant, "chrono-Compatible Low-Level Date
    // Algorithms").
    let z = days.checked_add(719_468)?;
    let era = z.checked_div_euclid(146_097)?;
    let doe = z.checked_sub(era.checked_mul(146_097)?)?;
    let yoe = doe
        .checked_sub(doe.checked_div(1460)?)?
        .checked_add(doe.checked_div(36_524)?)?
        .checked_sub(doe.checked_div(146_096)?)?
        .checked_div(365)?;
    let doy = doe.checked_sub(
        yoe.checked_mul(365)?
            .checked_add(yoe.checked_div(4)?)?
            .checked_sub(yoe.checked_div(100)?)?,
    )?;
    let mp = doy.checked_mul(5)?.checked_add(2)?.checked_div(153)?;
    let day = doy
        .checked_sub(mp.checked_mul(153)?.checked_add(2)?.checked_div(5)?)?
        .checked_add(1)?;
    let month = if mp < 10 {
        mp.checked_add(3)?
    } else {
        mp.checked_sub(9)?
    };
    let year = yoe
        .checked_add(era.checked_mul(400)?)?
        .checked_add(i64::from(month <= 2))?;
    Some(format!(
        "{year:04}-{month:02}-{day:02} {hour:02}:{minute:02} UTC"
    ))
}

/// When a generation was made, as `generations` shows it.
fn made(listed: &Listed) -> String {
    listed
        .made
        .and_then(when)
        .unwrap_or_else(|| String::from("time unknown"))
}

/// An environment's name as the user writes it.
fn env_name(env: Option<&str>) -> &str {
    env.unwrap_or(resolve::DEFAULT)
}

/// A digest as a line shows it: its first twelve digits.
fn short(text: &str) -> &str {
    text.get(..12).unwrap_or(text)
}

/// `grip generations`.
///
/// # Errors
///
/// `E0502` for state another release wrote; `E0509` when it cannot be read.
pub(super) fn generations<F: FsRead, L: Locks>(
    fs: &F,
    host: &Host,
    locks: Option<&L>,
    out: &mut Output<'_>,
) -> Result<Outcome, Report> {
    let (location, locks) = location(host, locks)?;
    let overview = state::read(fs, &location, locks).map_err(|error| failure(&error))?;
    let listed = overview
        .as_ref()
        .map(|overview| overview.generations.as_slice())
        .unwrap_or_default();
    if listed.is_empty() {
        out.line("No generation yet: `grip apply` makes the first\n");
        return Ok(Outcome::Done);
    }
    let width = listed
        .iter()
        .map(|listed| env_name(listed.env.as_deref()).len())
        .max()
        .unwrap_or(0);
    for listed in listed.iter().rev() {
        let mut marks = Vec::new();
        if listed.current {
            marks.push(String::from("current"));
        }
        if listed.left {
            marks.push(String::from("being left"));
        }
        match &listed.reach {
            Reach::Whole => {}
            Reach::Missing(object) => marks.push(format!(
                "cannot be rolled back to: the store lacks {}",
                short(&object.to_string())
            )),
            Reach::Unreadable(_) => marks.push(String::from("its manifest cannot be read")),
        }
        let env = env_name(listed.env.as_deref());
        let marks = if marks.is_empty() {
            String::new()
        } else {
            format!("  ({})", marks.join("; "))
        };
        let line = format!(
            "{:>4}  {}  {env:<width$}{marks}",
            listed.number,
            made(listed)
        );
        out.line(&format!("{}\n", line.trim_end()));
    }
    Ok(Outcome::Done)
}

/// Where the user copies a record's file from, and why it is kept.
fn copy_from(record: &Record, state: &Path) -> String {
    let why = match record.kind {
        Kind::Displaced => "it came out unexpectedly",
        Kind::Unrestored => "it could not be put back",
    };
    format!(
        "copy it from {} ({why}, generation {})",
        record.copy(state).display(),
        record.generation
    )
}

/// A record as `status` lists it: a completed `--take-over` directory is one
/// concise `destination → visible copy (taken over, generation N)` line, with
/// its private archive and caveat under `--verbose` (#660); other records keep
/// their archive path and reason.
fn kept(record: &Record, state: &Path, captured: &[Captured], verbose: bool) -> String {
    let archive = record.copy(state);
    if let Some(taken) = captured.iter().find(|item| item.archive == archive) {
        if verbose {
            format!(
                "{} → {} (taken over, generation {}; private archive {}; the archived and captured occupants may differ; inspect by hand)",
                record.destination,
                taken.aside.display(),
                record.generation,
                taken.archive.display()
            )
        } else {
            format!(
                "{} → {} (taken over, generation {})",
                record.destination,
                taken.aside.display(),
                record.generation
            )
        }
    } else {
        format!("{}: {}", record.destination, copy_from(record, state))
    }
}

/// What the lock of the home workspace says, from an already-loaded pair (#864).
fn lock_line(loaded: Option<&Result<Loaded, Report>>) -> String {
    let Some(loaded) = loaded else {
        return String::from("Workspace: none; `grip init --home DIR` makes one");
    };
    let Ok(loaded) = loaded else {
        return String::from("Lock: the workspace cannot be read; `grip check` says why");
    };
    match driver::pending_in(loaded, &Request::Complete) {
        Err(_) => String::from("Lock: the workspace cannot be read; `grip check` says why"),
        Ok(pending) if pending.is_empty() => String::from("Lock: it answers gripsack.toml"),
        Ok(pending) => {
            let names: Vec<String> = pending
                .iter()
                .map(|(name, action)| match action {
                    Action::Drop => format!("`{name}` (dropped)"),
                    Action::Keep | Action::Resolve | Action::Move => format!("`{name}`"),
                })
                .collect();
            format!("Lock: `grip lock` would change {}", names.join(", "))
        }
    }
}

/// Whether `apply` would change anything: one call of `PreviewPlan::preview`,
/// as `plan --check` makes it, reusing the already-loaded workspace files and
/// current generation environment (#864).
fn home_line<F: FsRead, L: Locks>(
    fs: &F,
    host: &Host,
    found: &workspace::Workspace<F::Dir>,
    loaded: &Result<Loaded, Report>,
    current_env: Option<&str>,
    locked: bool,
    state: (&Path, &L),
) -> Result<String, Report> {
    let (location, locks) = state;
    let home = home_of(host)?;
    let Ok(loaded) = loaded else {
        return Ok(String::from(
            "Home: the workspace cannot be planned; `grip plan` says why",
        ));
    };
    if locked && not_settled(&loaded.manifest, &loaded.lock).is_some() {
        return Ok(String::from(
            "Home: the workspace cannot be planned; `grip plan` says why",
        ));
    }
    // Its warnings are `plan`'s to say.
    let mut quiet = Vec::new();
    let mut sink = Vec::new();
    let mut out = Output::new(&mut quiet, &mut sink, crate::output::Terminal::default());
    let Ok((plan, _, _)) = home_plan_loaded(
        fs,
        host,
        found,
        &loaded.manifest,
        &loaded.lock,
        current_env,
        &mut out,
    ) else {
        return Ok(String::from(
            "Home: the workspace cannot be planned; `grip plan` says why",
        ));
    };
    let lifecycle =
        Name::new(deploy::LIFECYCLE).map_err(|error| failure(&DeployError::Io(error.into())))?;
    // Without a state directory there is nothing to hold, and taking a lock
    // would make one: `status` writes nothing.
    let made = stage::there(fs, location).map_err(|error| failure(&DeployError::Io(error)))?;
    let _held = if made {
        Some(
            locks
                .shared(&lifecycle)
                .map_err(|error| failure(&DeployError::Io(error)))?,
        )
    } else {
        None
    };
    let Ok(planned) = stage::preview_plan(fs, &plan, location, &home, &found.path) else {
        return Ok(String::from(
            "Home: the workspace cannot be planned; `grip plan` says why",
        ));
    };
    let preview = planned
        .preview(fs, location, &home)
        .map_err(|error| failure(&error))?;
    if preview.nothing() {
        return Ok(String::from("Home: `grip apply` would change nothing"));
    }
    let changed = preview
        .decided
        .iter()
        .filter(|decided| !matches!(decided.action, gripsack_kernel::deploy::Action::Nothing))
        .count();
    let mut parts = Vec::new();
    if !preview.same {
        parts.push(String::from("make a generation"));
    }
    if preview.pending {
        parts.push(String::from("finish the apply that was interrupted"));
    }
    if changed > 0 {
        let s = if changed == 1 { "" } else { "s" };
        parts.push(format!("change {changed} destination{s}"));
    }
    if !preview.due.is_empty() {
        let count = preview.due.len();
        let s = if count == 1 { "" } else { "s" };
        parts.push(format!("run {count} hook{s}"));
    }
    Ok(format!(
        "Home: `grip apply` would {}; `grip plan` lists it",
        parts.join(", ")
    ))
}

/// `PATH` as a destination is written: `~/P` below `$HOME`, `/P` otherwise,
/// from where `grip` started. No link is followed: a destination is the
/// path the manifest names.
fn destination(path: &Path, start: &Path, home: &Path) -> String {
    let text = path.to_string_lossy();
    let absolute = match text.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None if text == "~" => home.to_path_buf(),
        None => start.join(path),
    };
    let mut clean = PathBuf::from("/");
    for component in absolute.components() {
        match component {
            Component::Normal(part) => clean.push(part),
            Component::ParentDir => {
                clean.pop();
            }
            Component::RootDir | Component::CurDir | Component::Prefix(_) => {}
        }
    }
    match clean.strip_prefix(home) {
        Ok(rest) if rest.as_os_str().is_empty() => String::from("~"),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => clean.display().to_string(),
    }
}

/// `grip status PATH`: who owns a path.
fn owner<F: FsRead>(
    fs: &F,
    host: &Host,
    told: &Told,
    overview: &Overview,
    captured: &[Captured],
    asked: &Path,
    out: &mut Output<'_>,
) -> Result<Outcome, Report> {
    let home = home_of(host)?;
    let destination = destination(asked, &told.start, &home);
    let verbose = out.is_verbose();
    let records: Vec<&Record> = overview
        .records
        .iter()
        .filter(|record| record.destination == destination)
        .collect();
    let format_record = |record: &Record| {
        let archive = record.copy(&overview.path);
        if let Some(taken) = captured.iter().find(|item| item.archive == archive) {
            if verbose {
                format!(
                    "{} (taken over, generation {}; private archive {}; the archived and captured occupants may differ; inspect by hand)",
                    taken.aside.display(),
                    record.generation,
                    taken.archive.display()
                )
            } else {
                format!(
                    "{} (taken over, generation {})",
                    taken.aside.display(),
                    record.generation
                )
            }
        } else {
            copy_from(record, &overview.path)
        }
    };
    let Some((number, generation)) = &overview.current else {
        out.line(&format!(
            "{destination} is not managed: there is no generation\n"
        ));
        for record in records {
            out.line(&format!(
                "  gripsack kept what stood there: {}\n",
                format_record(record)
            ));
        }
        return Ok(Outcome::Done);
    };
    let Some(slot) = generation.slot(&destination) else {
        out.line(&format!(
            "{destination} is not a destination of generation {number}\n"
        ));
        for record in records {
            out.line(&format!(
                "  gripsack kept what stood there: {}\n",
                format_record(record)
            ));
        }
        return Ok(Outcome::Done);
    };
    out.line(&format!(
        "{destination} is a destination of generation {number}: {}\n",
        slot.mode.word()
    ));
    if let Some(layer) = layer(fs, host, told, generation, &destination) {
        out.line(&format!("  supplied by the layer `{layer}`\n"));
    }
    if let Some(displaced) = slot.displaced {
        let leaf = destination.rsplit('/').next().unwrap_or(&destination);
        out.line(&format!(
            "  it displaced what stood there, kept at {}\n",
            overview
                .path
                .join("private")
                .join(displaced.object.to_string())
                .join(leaf)
                .display()
        ));
    }
    for record in records {
        out.line(&format!(
            "  gripsack kept what stood there: {}\n",
            format_record(record)
        ));
    }
    Ok(Outcome::Done)
}

/// The layer of the home workspace that supplies `destination` in the
/// environment of `generation`, as the workspace is now; `None` when it
/// cannot be planned or no longer has the destination.
fn layer<F: FsRead>(
    fs: &F,
    host: &Host,
    told: &Told,
    generation: &Generation,
    destination: &str,
) -> Option<String> {
    let found = workspace::discover(fs, host, &told.start, Scope::Home).ok()?;
    let mut sources = Sources::new();
    let mut diagnostics = Vec::new();
    let (Some(manifest), Some(lock)) =
        load(fs, &found, &told.start, &mut sources, &mut diagnostics)
    else {
        return None;
    };
    let environment = super::selected(generation.env.as_deref()).ok()?;
    let listing = stage::listing(fs, &found.path, &manifest).ok()?;
    let plan = gripsack_manifest::home::home_plan(&manifest, &lock, environment.as_ref(), &listing)
        .ok()?;
    plan.destinations
        .iter()
        .find(|planned| planned.destination.as_str() == destination)
        .map(|planned| {
            planned
                .layer
                .as_ref()
                .map_or(resolve::DEFAULT, |name| name.as_str())
                .to_owned()
        })
}

/// `grip status [PATH]`.
///
/// # Errors
///
/// `E0502` for state another release wrote; `E0509` when the state
/// directory cannot be read.
pub(super) fn status<F: FsRead, L: Locks>(
    fs: &F,
    host: &Host,
    told: &Told,
    locks: Option<&L>,
    path: Option<&Path>,
    out: &mut Output<'_>,
) -> Result<Outcome, Report> {
    let (location, locks) = location(host, locks)?;
    let overview = state::status(fs, &location, locks).map_err(|error| failure(&error))?;
    if let Some(asked) = path {
        let retained = match &overview {
            Some(overview) => {
                let generations = overview
                    .current
                    .iter()
                    .map(|(_, generation)| generation)
                    .collect::<Vec<_>>();
                retained::status_paths(fs, &home_of(host)?, &overview.path, &generations)
                    .map_err(|error| failure(&DeployError::Io(error)))?
            }
            None => retained::StatusPaths::default(),
        };
        let overview = overview.unwrap_or_else(|| Overview {
            path: location,
            current_made: None,
            phase: Phase::Settled { current: None },
            generations: Vec::new(),
            current: None,
            records: Vec::new(),
        });
        return owner(fs, host, told, &overview, &retained.captured, asked, out);
    }
    match overview
        .as_ref()
        .and_then(|overview| overview.current.as_ref())
    {
        Some((number, generation)) => {
            let made = overview
                .as_ref()
                .and_then(|overview| overview.current_made)
                .and_then(when)
                .map(|time| format!(", made {time}"))
                .unwrap_or_default();
            out.line(&format!(
                "Generation {number} of `{}`{made}\n",
                env_name(generation.env.as_deref())
            ));
        }
        None => out.line("No generation yet: `grip apply` makes the first\n"),
    }
    let retained = match &overview {
        Some(overview) => {
            let generations = overview
                .current
                .iter()
                .map(|(_, generation)| generation)
                .collect::<Vec<_>>();
            retained::status_paths(fs, &home_of(host)?, &overview.path, &generations)
                .map_err(|error| failure(&DeployError::Io(error)))?
        }
        None => retained::StatusPaths::default(),
    };
    if let Some(Phase::Converging { from, to }) = overview.as_ref().map(|overview| overview.phase) {
        let left = match from {
            0 => String::from("no generation"),
            number => format!("generation {number}"),
        };
        let next = if retained.other.is_empty() {
            "the next `grip apply`, `grip rollback` or `grip gc` finishes it"
        } else {
            "inspect the paths below before retrying"
        };
        out.line(&format!(
            "Converging from {left} to generation {to}: {next}\n"
        ));
    }
    for (path, detail) in &retained.other {
        out.line(&format!("{detail}: {}\n", path.display()));
    }
    let found = workspace::discover(fs, host, &told.start, Scope::Home).ok();
    let loaded = found
        .as_ref()
        .map(|found| driver::load(fs, found, &told.start, &mut Sources::new()));
    out.line(&format!("{}\n", lock_line(loaded.as_ref())));
    if let (Some(found), Some(loaded)) = (found.as_ref(), loaded.as_ref())
        && !(overview
            .as_ref()
            .is_some_and(|o| matches!(o.phase, Phase::Converging { .. }))
            && !retained.other.is_empty())
    {
        let current_env = overview
            .as_ref()
            .and_then(|o| o.current.as_ref())
            .and_then(|(_, generation)| generation.env.as_deref());
        let line = home_line(
            fs,
            host,
            found,
            loaded,
            current_env,
            told.locked,
            (&location, locks),
        )?;
        out.line(&format!("{line}\n"));
    }
    let records = overview
        .as_ref()
        .map(|overview| overview.records.as_slice())
        .unwrap_or_default();
    if let Some(overview) = &overview
        && !records.is_empty()
    {
        let count = records.len();
        let any_captured = records.iter().any(|record| {
            let archive = record.copy(&overview.path);
            retained.captured.iter().any(|item| item.archive == archive)
        });
        let noun = match (any_captured, count) {
            (true, 1) => "item",
            (true, _) => "items",
            (false, 1) => "file",
            (false, _) => "files",
        };
        out.line(&format!("Kept by gripsack: {count} {noun} of yours\n"));
        let mut sorted: Vec<&Record> = records.iter().collect();
        sorted.sort_by(|a, b| {
            (a.destination.as_str(), a.generation).cmp(&(b.destination.as_str(), b.generation))
        });
        let verbose = out.is_verbose();
        for record in sorted {
            out.line(&format!(
                "  {}\n",
                kept(record, &overview.path, &retained.captured, verbose)
            ));
        }
    }
    Ok(Outcome::Done)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_reads_as_a_date_in_utc() {
        assert_eq!(when(0).as_deref(), Some("1970-01-01 00:00 UTC"));
        assert_eq!(when(951_782_400).as_deref(), Some("2000-02-29 00:00 UTC"));
        assert_eq!(when(1_796_469_720).as_deref(), Some("2026-12-05 11:22 UTC"));
        assert_eq!(when(-1).as_deref(), Some("1969-12-31 23:59 UTC"));
    }

    #[test]
    fn a_path_is_spelled_as_a_destination() {
        let home = Path::new("/home/u");
        let start = Path::new("/home/u/dots");
        for (asked, want) in [
            ("~/.bashrc", "~/.bashrc"),
            ("../.config/app.toml", "~/.config/app.toml"),
            ("/home/u/.profile", "~/.profile"),
            ("/etc/hosts", "/etc/hosts"),
            ("./x/../y", "~/dots/y"),
        ] {
            assert_eq!(destination(Path::new(asked), start, home), want, "{asked}");
        }
    }
}
