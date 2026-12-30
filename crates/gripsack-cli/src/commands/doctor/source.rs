//! Spec: docs/spec/store.md
//!
//! Supply a sealed candidate, never a published object. The doctor holds
//! the lifecycle and store locks: no sync, lock completion or hooks here.

use super::super::{Caps, StateLocks, Told, deploy, env};
use crate::output::Output;
use gripsack_engine::deploy::{generation::Generation, stage};
use gripsack_engine::env::{Downloads, State, SyncCaps, prepare};
use gripsack_engine::fetch::limits::FetchLimits;
use gripsack_engine::port::{Fs, Locks, Net, Spawn, Spool};
use gripsack_engine::store::{Area, Sha256, object::Sealed};
use gripsack_engine::workspace::{self, Scope};
use gripsack_manifest::diag::Report;
use std::time::Duration;

pub(super) fn candidate<F: Fs, N: Net, P: Spool, S: Spawn, L: Locks>(
    caps: &Caps<'_, F, N, P, S, L>,
    state: &State<F::Dir>,
    generation: &Generation,
    object: Sha256,
    area: Area,
    out: &mut Output<'_>,
) -> Result<Option<Sealed<F::Dir>>, Report> {
    let home = deploy::home_of(caps.host)?;
    let found = workspace::discover(caps.fs, caps.host, &home, Scope::Home)?;
    let told = Told {
        start: found.path.clone(),
        scope: Scope::Home,
        locked: false,
    };
    let (plan, resolved, _) = deploy::home_plan(
        caps.fs,
        caps.host,
        &found,
        &told,
        generation.env.as_deref(),
        state.path(),
        out,
    )?;
    if area == Area::Shared
        && let Some(tool) = resolved.tools.iter().find(|tool| {
            tool.tree
                .as_ref()
                .is_some_and(|tree| tree.as_bytes() == object.as_bytes())
        })
    {
        let Some(StateLocks { locks, .. }) = &caps.state else {
            return Err(deploy::no_state());
        };
        let routes = gripsack_engine::deploy::machine_mirrors(caps.fs, state.path())
            .map_err(|error| deploy::failure(&error))?;
        let sync = SyncCaps {
            fs: caps.fs,
            net: caps.net,
            spool: caps.spool,
            locks: *locks,
            spawn: caps.spawn,
            helper: caps.helper,
            host: caps.host,
            network: caps.network,
            state,
            workspace: &found.path,
            progress: Default::default(),
            downloads: Downloads {
                mirrors: &routes,
                limits: FetchLimits::default(),
                time: Duration::from_secs(600),
            },
        };
        return prepare::replacement(tool, &sync).map_err(|error| env::failure(&error));
    }
    let planned = stage::planned(caps.fs, &plan, state.path(), &home, &found.path)
        .map_err(|error| deploy::failure(&error))?;
    planned
        .publish
        .iter()
        .find(|source| source.area == area && source.digest() == object)
        .map(|source| stage::seal_source(caps.fs, state.home(), source))
        .transpose()
        .map_err(|error| deploy::failure(&error))
}
