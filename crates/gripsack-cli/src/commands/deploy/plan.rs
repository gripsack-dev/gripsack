//! Spec: docs/spec/deploy.md
//!
//! `grip plan [ENV]` and `grip plan --rollback [N]`: they read the workspace
//! and the home and perform nothing.

use super::Place;
use super::failure::{engine, failure};
use super::load::home_plan;
use super::plan_json::plan_json;
use super::plan_text::{planned_text, rollback_planned_text};
use crate::commands::{Caps, Told};
use crate::exit::Outcome;
use crate::output::Output;
use gripsack_engine::deploy::{self, DeployError, stage};
use gripsack_engine::port::{Fs, FsRead, Locks, Name, Net, Spawn, Spool};
use gripsack_engine::workspace::{self, Scope};
use gripsack_manifest::diag::Report;
use std::path::Path;

/// The lifecycle lock, shared, for a command that reads the state directory.
/// Without a state directory there is nothing to hold, and taking a lock
/// would make one.
pub(in crate::commands) fn shared_lifecycle<F: FsRead, L: Locks>(
    fs: &F,
    location: &Path,
    locks: &L,
) -> Result<Option<L::Guard>, Report> {
    let lifecycle =
        Name::new(deploy::LIFECYCLE).map_err(|error| failure(&DeployError::Io(error.into())))?;
    let made = engine(stage::there(fs, location).map_err(DeployError::Io))?;
    if !made {
        return Ok(None);
    }
    locks
        .shared(&lifecycle)
        .map(Some)
        .map_err(|error| failure(&DeployError::Io(error)))
}

/// `grip plan --rollback [N]`.
pub(super) fn rollback<F: FsRead, L: Locks>(
    fs: &F,
    place: &Place<'_, L>,
    target: Option<u64>,
    out: &mut Output<'_>,
) -> Result<Outcome, Report> {
    let held = shared_lifecycle(fs, &place.location, place.locks)?;
    let rb = engine(stage::preview_rollback(
        fs,
        &place.location,
        &place.home,
        target,
    ))?;
    drop(held);
    if out.json() {
        out.member("plan", plan_json(&rb.preview, None, Some(rb.target)));
    } else {
        rollback_planned_text(&rb, out);
    }
    Ok(Outcome::Done)
}

/// `grip plan [ENV] [--check]`.
pub(super) fn plan<F: Fs, N: Net, P: Spool, S: Spawn, L: Locks>(
    caps: &Caps<'_, F, N, P, S, L>,
    told: &Told,
    place: &Place<'_, L>,
    env: Option<&str>,
    check: bool,
    out: &mut Output<'_>,
) -> Result<Outcome, Report> {
    let found = workspace::discover(caps.fs, caps.host, &told.start, Scope::Home)?;
    let (plan, _, _) = home_plan(caps.fs, caps.host, &found, told, env, &place.location, out)?;
    // `plan` writes nothing.
    let held = shared_lifecycle(caps.fs, &place.location, place.locks)?;
    let planned = engine(stage::preview_plan(
        caps.fs,
        &plan,
        &place.location,
        &place.home,
        &found.path,
    ))?;
    let preview = engine(planned.preview(caps.fs, &place.location, &place.home))?;
    drop(held);
    if out.json() {
        out.member("plan", plan_json(&preview, Some(&plan), None));
    } else {
        planned_text(&preview, Some(&plan), out);
    }
    if check && !preview.nothing() {
        return Ok(Outcome::Difference);
    }
    Ok(Outcome::Done)
}
