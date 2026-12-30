//! Spec: docs/spec/deploy.md
//!
//! `grip rollback [N]`: recovers, converges to an existing generation and runs
//! the hooks that are due, under the lifecycle lock.

use super::Place;
use super::failure::{engine, failure};
use super::json::rollback_json;
use super::said::{finish, said, together};
use crate::commands::{Caps, Told, opened};
use crate::exit::Outcome;
use crate::output::Output;
use gripsack_engine::deploy::{self, DeployCaps, DeployError};
use gripsack_engine::env;
use gripsack_engine::port::{Fs, Locks, Net, Spawn, Spool};
use gripsack_engine::workspace::{self, Scope};
use gripsack_manifest::diag::Report;

pub(super) fn rollback<F: Fs, N: Net, P: Spool, S: Spawn, L: Locks>(
    caps: &Caps<'_, F, N, P, S, L>,
    told: &Told,
    place: &Place<'_, L>,
    generation: Option<u64>,
    out: &mut Output<'_>,
) -> Result<Outcome, Report> {
    let state = env::open_state(caps.fs, &place.location).map_err(|error| opened(&error))?;
    let found = workspace::discover(caps.fs, caps.host, &told.start, Scope::Home)
        .map(|found| found.path)
        .unwrap_or_else(|_| place.home.clone());
    let deploy_caps = DeployCaps {
        fs: caps.fs,
        spawn: caps.spawn,
        state: &state,
        host: caps.host,
        home: &place.home,
        workspace: &found,
    };
    let held = deploy::lifecycle(place.locks).map_err(|error| failure(&DeployError::Io(error)))?;
    let (settled, recovered) = engine(deploy::recover(&held, place.locks, &deploy_caps))?;
    said(&recovered, out);
    let converging = engine(deploy::rollback(&settled, generation, &deploy_caps))?;
    let (settled, report) = engine(deploy::converge(converging, &deploy_caps))?;
    said(&report, out);
    if !out.json()
        && let Some(number) = settled.current()
    {
        let done = out.palette().good("Rolled back");
        out.say(&format!("{done} to generation {number}\n"));
    }
    let (ran, outcome) = finish(&settled, &deploy_caps, caps.clock, out)?;
    if out.json() {
        let both = together(recovered, report);
        out.member(
            "rollback",
            rollback_json(settled.current(), &both.restored, &both.left, &ran),
        );
    }
    Ok(outcome)
}
