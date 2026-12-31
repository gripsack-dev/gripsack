//! Spec: docs/spec/deploy.md
//!
//! `grip status [PATH]`: reads everything it shows, then renders it.

use super::home::{HomeSummary, home_summary};
use super::location;
use super::lock::{LockSummary, Pin, lock_summary, pins};
use super::owner::owner;
use super::status_json::status_json;
use super::status_text::status_text;
use crate::commands::Told;
use crate::commands::deploy::{failure, home_of};
use crate::exit::Outcome;
use crate::output::Output;
use gripsack_engine::deploy::interpret::Record;
use gripsack_engine::deploy::overview::{self, Overview};
use gripsack_engine::deploy::retained;
use gripsack_engine::deploy::{DeployError, Phase};
use gripsack_engine::lock::driver::{self, Loaded};
use gripsack_engine::port::{FsRead, Host, Locks};
use gripsack_engine::workspace::{self, Scope, Workspace};
use gripsack_manifest::diag::{Report, Sources};
use std::path::Path;

/// What `status` found, before any of it is rendered.
pub(super) struct View {
    /// None when there is no state directory yet.
    pub(super) overview: Option<Overview>,
    pub(super) retained: retained::StatusPaths,
    pub(super) lock: LockSummary,
    /// The pins of that lock.
    pub(super) pins: Vec<Pin>,
    /// None when there is no home workspace, or when a convergence has to
    /// be inspected before it can be planned.
    pub(super) home: Option<HomeSummary>,
}

impl View {
    /// The records of `roots/displaced/`, by destination and generation.
    pub(super) fn records(&self) -> Vec<&Record> {
        let mut records: Vec<&Record> = self
            .overview
            .iter()
            .flat_map(|overview| &overview.records)
            .collect();
        records.sort_by(|a, b| {
            (a.destination.as_str(), a.generation).cmp(&(b.destination.as_str(), b.generation))
        });
        records
    }
}

/// `grip status [PATH]`.
///
/// # Errors
///
/// `E0502` for state another release wrote; `E0509` when the state
/// directory cannot be read.
pub(in crate::commands) fn status<F: FsRead, L: Locks>(
    fs: &F,
    host: &Host,
    told: &Told,
    locks: Option<&L>,
    path: Option<&Path>,
    out: &mut Output<'_>,
) -> Result<Outcome, Report> {
    let (location, locks) = location(host, locks)?;
    let overview = overview::status(fs, &location, locks).map_err(|error| failure(&error))?;
    let retained = retained_paths(fs, host, overview.as_ref())?;
    if let Some(asked) = path {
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
    let found = workspace::discover(fs, host, &told.start, Scope::Home).ok();
    let loaded = found
        .as_ref()
        .map(|found| driver::load(fs, found, &told.start, &mut Sources::new()));
    let lock = lock_summary(loaded.as_ref());
    let pins = pins(loaded.as_ref());
    let home = match (found.as_ref(), loaded.as_ref()) {
        (Some(found), Some(loaded)) if !must_inspect(overview.as_ref(), &retained) => {
            Some(planned_home(
                fs,
                host,
                found,
                loaded,
                overview.as_ref(),
                told.locked,
                (&location, locks),
            )?)
        }
        _ => None,
    };
    let view = View {
        overview,
        retained,
        lock,
        pins,
        home,
    };
    if out.json() {
        out.member("status", status_json(&view));
    } else {
        status_text(&view, out);
    }
    Ok(Outcome::Done)
}

/// The paths the engine retains beside the current generation's destinations.
fn retained_paths<F: FsRead>(
    fs: &F,
    host: &Host,
    overview: Option<&Overview>,
) -> Result<retained::StatusPaths, Report> {
    let Some(overview) = overview else {
        return Ok(retained::StatusPaths::default());
    };
    let generations = overview
        .current
        .iter()
        .map(|(_, generation)| generation)
        .collect::<Vec<_>>();
    retained::status_paths(fs, &home_of(host)?, &overview.path, &generations)
        .map_err(|error| failure(&DeployError::Io(error)))
}

/// A convergence is pending and left paths the user has to look at first.
fn must_inspect(overview: Option<&Overview>, retained: &retained::StatusPaths) -> bool {
    overview.is_some_and(|o| matches!(o.phase, Phase::Converging { .. }))
        && !retained.other.is_empty()
}

/// [`home_summary`] for the environment of the current generation.
fn planned_home<F: FsRead, L: Locks>(
    fs: &F,
    host: &Host,
    found: &Workspace<F::Dir>,
    loaded: &Result<Loaded, Report>,
    overview: Option<&Overview>,
    locked: bool,
    state: (&Path, &L),
) -> Result<HomeSummary, Report> {
    let current_env = overview
        .and_then(|o| o.current.as_ref())
        .and_then(|(_, generation)| generation.env.as_deref());
    home_summary(fs, host, found, loaded, current_env, locked, state)
}
