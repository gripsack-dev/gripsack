//! Spec: docs/spec/deploy.md
//!
//! `grip release PATH...`: recovers, checks that the workspace can do without
//! the paths, converges to the current generation without them, and then takes
//! them out of the workspace. It runs no hook.

use super::Place;
use super::failure::{engine, failure};
use super::said::said;
use crate::commands::{Caps, Told, opened, selected};
use crate::exit::Outcome;
use crate::output::Output;
use gripsack_engine::author::release::{ReleaseRequest, prepare};
use gripsack_engine::deploy::{self, DeployCaps, DeployError, Left};
use gripsack_engine::env;
use gripsack_engine::lock::driver;
use gripsack_engine::port::{Fs, Locks, Net, Spawn, Spool};
use gripsack_engine::workspace::{self, Scope};
use gripsack_manifest::diag::Report;
use std::path::PathBuf;

pub(super) fn release<F: Fs, N: Net, P: Spool, S: Spawn, L: Locks>(
    caps: &Caps<'_, F, N, P, S, L>,
    told: &Told,
    place: &Place<'_, L>,
    paths: &[PathBuf],
    out: &mut Output<'_>,
) -> Result<Outcome, Report> {
    let found = workspace::discover(caps.fs, caps.host, &told.start, Scope::Home)?;
    let state = env::open_state(caps.fs, &place.location).map_err(|error| opened(&error))?;
    let deploy_caps = DeployCaps {
        fs: caps.fs,
        spawn: caps.spawn,
        state: &state,
        host: caps.host,
        home: &place.home,
        workspace: &found.path,
    };
    // Held to the end: the home and the workspace change together.
    let _workspace = driver::lock_workspace(&found.path, &place.location, place.locks)?;
    let held = deploy::lifecycle(place.locks).map_err(|error| failure(&DeployError::Io(error)))?;
    let (settled, recovered) = engine(deploy::recover(&held, place.locks, &deploy_caps))?;
    said(&recovered, out);

    let current = engine(deploy::current(caps.fs, &place.location))?.map(|(_, current)| current);
    let label = current.as_ref().and_then(|current| current.env.as_deref());
    let environment = selected(label).map_err(Report::one)?;
    let managed: Vec<String> = current
        .iter()
        .flat_map(|current| &current.slots)
        .map(|slot| slot.destination.clone())
        .collect();
    let request = ReleaseRequest {
        start: &told.start,
        paths,
        home: &place.home,
        state: &place.location,
        env: environment.as_ref(),
        managed: &managed,
    };
    let prepared = prepare(caps.fs, &found, &request, out.sources())?;

    let covers = |destination: &str| prepared.covers(destination);
    let mut released = Vec::new();
    if let Some((converging, going)) = engine(deploy::release(&settled, &covers, &deploy_caps))? {
        let (_, mut report) = engine(deploy::converge(converging, &deploy_caps))?;
        // The drift of other paths is for `status` and `apply` to say.
        report.left.retain(|left| {
            let (Left::Drift(destination) | Left::Raced(destination)) = left;
            going.contains(destination)
        });
        said(&report, out);
        released = going;
    }
    prepared.write(caps.fs, &found)?;

    let verb = out.palette().good("Released");
    for destination in &released {
        out.say(&format!("{verb} {destination}\n"));
    }
    let removed = out.palette().good("Removed");
    if prepared.edits_manifest() {
        out.say(&format!("{removed} its entry from gripsack.toml\n"));
    }
    for file in prepared.files() {
        out.say(&format!("{removed} {file} from the workspace\n"));
    }
    Ok(Outcome::Done)
}
