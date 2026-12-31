//! Spec: docs/spec/deploy.md
//!
//! `grip apply`: completes the lock unless `--locked`, prepares the tools and
//! hands the home plan to the engine, which recovers, stages, commits and
//! converges under the lifecycle lock and then runs the hooks that are due.

use super::Place;
use super::failure::{engine, failure, unreadable};
use super::json::apply_json;
use super::load::{applied_mirrors, home_plan_loaded};
use super::said::{finish, refused, said, together};
use crate::commands::{Caps, Told, gc, init, load, lock, not_settled, opened, selected};
use crate::exit::Outcome;
use crate::output::{Output, observing};
use gripsack_engine::deploy::stage::{self, Planned};
use gripsack_engine::deploy::{
    self, Applied, Consent, ConvergeReport, DeployCaps, DeployError, Settled,
};
use gripsack_engine::env::{self, Downloads, SyncCaps};
use gripsack_engine::fetch::limits::FetchLimits;
use gripsack_engine::fetch::mirrors;
use gripsack_engine::gc as engine_gc;
use gripsack_engine::lock::driver::{self, Request};
use gripsack_engine::port::{Fs, Locks, Net, Spawn, Spool};
use gripsack_engine::workspace::{self, Workspace};
use gripsack_manifest::diag::Report;
use gripsack_manifest::home::HomePlan;
use gripsack_manifest::lock::Lock;
use gripsack_manifest::model::Manifest;
use gripsack_manifest::resolve::ResolvedEnv;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The time one download may take, retries included.
const DOWNLOAD_TIME: Duration = Duration::from_secs(600);

/// Where a convergence ended, for the lines and the object of `apply`.
struct Landed {
    settled: Settled,
    outcome: &'static str,
    staged: Option<u64>,
    pruned: Vec<u64>,
    report: ConvergeReport,
}

impl Landed {
    /// Nothing was staged and no generation was pruned.
    fn kept(settled: Settled, outcome: &'static str, report: ConvergeReport) -> Self {
        Self {
            settled,
            outcome,
            staged: None,
            pruned: Vec::new(),
            report,
        }
    }
}

pub(super) fn apply<F: Fs, N: Net, P: Spool, S: Spawn, L: Locks>(
    caps: &Caps<'_, F, N, P, S, L>,
    told: &Told,
    place: &Place<'_, L>,
    named: Option<&str>,
    take_over: Option<&[PathBuf]>,
    out: &mut Output<'_>,
) -> Result<Outcome, Report> {
    let found = home_workspace(caps, told, out)?;
    // Read the current generation environment once, only when `env` is omitted (#864).
    let current_env = if named.is_none() {
        engine(deploy::current(caps.fs, &place.location))?
            .and_then(|(_, generation)| generation.env)
    } else {
        None
    };
    let (manifest, lock) = inputs(caps, told, &found, named, current_env.as_deref(), out)?;
    let (plan, resolved, keep) = home_plan_loaded(
        caps.fs,
        caps.host,
        &found,
        &manifest,
        &lock,
        named.or(current_env.as_deref()),
        out,
    )?;
    let state = env::open_state(caps.fs, &place.location).map_err(|error| opened(&error))?;
    // The tools the plan links to or runs.
    if !resolved.tools.is_empty() {
        sync_tools(caps, place, &state, &found.path, &plan, &resolved, out)?;
    }
    let consent = consent(take_over, &told.start);
    let deploy_caps = DeployCaps {
        fs: caps.fs,
        spawn: caps.spawn,
        state: &state,
        host: caps.host,
        home: &place.home,
        workspace: &found.path,
    };
    let held = deploy::lifecycle(place.locks).map_err(|error| failure(&DeployError::Io(error)))?;
    let (settled, recovered) = engine(deploy::recover(&held, place.locks, &deploy_caps))?;
    said(&recovered, out);
    let planned: Planned = engine(observing(out, caps.clock, |progress, _| {
        progress.task("home").during("plan", || {
            stage::planned(caps.fs, &plan, &place.location, &place.home, &found.path)
        })
    }))?;
    let applied = engine(observing(out, caps.clock, |progress, _| {
        progress.task("home").during("deploy", || {
            deploy::apply_observed(
                &settled,
                planned,
                &consent,
                &deploy_caps,
                progress.task("home"),
            )
        })
    }))?;
    let applied_env = resolved.label().to_owned();
    let landed = landed(caps, &state, applied, keep, out)?;
    let (ran, outcome) = finish(&landed.settled, &deploy_caps, caps.clock, out)?;
    if out.json() {
        let both = together(recovered, landed.report);
        out.member(
            "apply",
            apply_json(
                &applied_env,
                landed.outcome,
                landed.settled.current(),
                landed.staged,
                &landed.pruned,
                &both.restored,
                &both.left,
                &ran,
            ),
        );
    }
    Ok(outcome)
}

/// The home workspace; a project found under `--yes` is made one first.
fn home_workspace<F: Fs, N: Net, P: Spool, S: Spawn, L: Locks>(
    caps: &Caps<'_, F, N, P, S, L>,
    told: &Told,
    out: &mut Output<'_>,
) -> Result<Workspace<F::Dir>, Report> {
    let mut found = workspace::discover(caps.fs, caps.host, &told.start, told.scope)?;
    if found.kind == workspace::Kind::Project {
        init(caps.fs, caps.host, &found.path, true, out)?;
        found.kind = workspace::Kind::Home;
    }
    Ok(found)
}

/// Load `(Manifest, Lock)` once on a settled apply; only run `lock::complete`
/// when `!told.locked` and the lock is not already settled (#864).
fn inputs<F: Fs, N: Net, P: Spool, S: Spawn, L: Locks>(
    caps: &Caps<'_, F, N, P, S, L>,
    told: &Told,
    found: &Workspace<F::Dir>,
    named: Option<&str>,
    current_env: Option<&str>,
    out: &mut Output<'_>,
) -> Result<(Manifest, Lock), Report> {
    if told.locked {
        let mut diagnostics = Vec::new();
        let (manifest, lock) = load(caps.fs, found, &told.start, out.sources(), &mut diagnostics);
        let (Some(manifest), Some(lock)) = (manifest, lock) else {
            return Err(Report::in_order(diagnostics).unwrap_or_else(unreadable));
        };
        if let Some(diagnostic) = not_settled(&manifest, &lock) {
            return Err(Report::one(diagnostic));
        }
        return Ok((manifest, lock));
    }
    let loaded = driver::load(caps.fs, found, &told.start, out.sources())?;
    if driver::pending_in(&loaded, &Request::Complete)?.is_empty() {
        out.diagnostics(&loaded.warnings);
        return Ok((loaded.manifest, loaded.lock));
    }
    // `apply` fetches through the mirrors of the environment it applies
    // (docs/spec/store.md, "Download mirrors").
    let mirrors = applied_mirrors(&loaded.manifest, named, current_env);
    let applied = selected(named.or(current_env)).ok().flatten();
    let completed = lock::complete(
        caps,
        found,
        &told.start,
        applied.as_ref(),
        Some(&mirrors),
        out,
    )?;
    Ok((completed.manifest, completed.lock))
}

/// Prepares the tools of `resolved` in the store.
fn sync_tools<F: Fs, N: Net, P: Spool, S: Spawn, L: Locks>(
    caps: &Caps<'_, F, N, P, S, L>,
    place: &Place<'_, L>,
    state: &env::State<F::Dir>,
    workspace: &Path,
    plan: &HomePlan,
    resolved: &ResolvedEnv,
    out: &mut Output<'_>,
) -> Result<(), Report> {
    observing(out, caps.clock, |progress, _| {
        let sync = SyncCaps {
            progress,
            fs: caps.fs,
            net: caps.net,
            spool: caps.spool,
            locks: place.locks,
            spawn: caps.spawn,
            host: caps.host,
            network: caps.network,
            state,
            workspace,
            helper: caps.helper,
            downloads: Downloads {
                mirrors: &mirrors::rules(
                    plan.mirrors
                        .iter()
                        .map(|(from, to)| (from.as_str(), to.as_str())),
                ),
                limits: FetchLimits::default(),
                time: DOWNLOAD_TIME,
            },
        };
        env::sync(resolved, &sync)
    })
    .map_err(|error| crate::commands::env::failure(&error))?;
    Ok(())
}

/// What `--take-over` allows.
fn consent(take_over: Option<&[PathBuf]>, start: &Path) -> Consent {
    match take_over {
        None => Consent::default(),
        Some(paths) => Consent {
            all: paths.is_empty(),
            // As written (`~/.bashrc`) and from where grip started.
            paths: paths
                .iter()
                .flat_map(|path| {
                    [
                        path.to_string_lossy().into_owned(),
                        start.join(path).to_string_lossy().into_owned(),
                    ]
                })
                .collect(),
        },
    }
}

/// Says what the engine did and, after a new convergence, prunes.
fn landed<F: Fs, N: Net, P: Spool, S: Spawn, L: Locks>(
    caps: &Caps<'_, F, N, P, S, L>,
    state: &env::State<F::Dir>,
    applied: Applied,
    keep: usize,
    out: &mut Output<'_>,
) -> Result<Landed, Report> {
    match applied {
        Applied::Refused(drifted) => Err(refused(&drifted)),
        Applied::Unchanged(settled) => Ok(Landed::kept(
            settled,
            "unchanged",
            ConvergeReport::default(),
        )),
        Applied::Drifted { settled, report } => {
            said(&report, out);
            Ok(Landed::kept(settled, "drifted", report))
        }
        Applied::Converged {
            settled,
            report,
            staged,
        } => {
            said(&report, out);
            if !out.json() {
                let done = out.palette().good("Applied");
                match (staged, settled.current()) {
                    (Some(number), _) => out.say(&format!("{done} generation {number}\n")),
                    (None, Some(number)) => {
                        out.say(&format!("{done} generation {number} again\n"));
                    }
                    (None, None) => {}
                }
            }
            // Generations beyond `keep_generations` go with the same
            // plan as `gc`'s, and no object (#438).
            let pruned = observing(out, caps.clock, |progress, _| {
                progress
                    .task("home")
                    .during("prune", || engine_gc::prune(&settled, keep, caps.fs, state))
            })
            .map_err(|error| gc::failure(&error))?;
            if !out.json() {
                gc::said_pruned(&pruned, false, out);
            }
            Ok(Landed {
                settled,
                outcome: "applied",
                staged,
                pruned,
                report,
            })
        }
    }
}
