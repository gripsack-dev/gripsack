//! Spec: docs/spec/deploy.md
//!
//! `grip plan`, `grip apply`, `grip rollback` and `grip release`, always on the home
//! workspace (docs/spec/cli.md). `plan` reads the workspace and the home and
//! performs nothing; `apply` completes the lock unless `--locked`, prepares
//! the tools, and hands the home plan to the engine, which recovers, stages,
//! commits and converges under the lifecycle lock and then runs the hooks
//! that are due; `rollback` converges to an existing generation, and
//! `release` to the current one without some paths.

mod apply;
mod failure;
mod json;
mod load;
mod plan;
mod plan_json;
mod plan_text;
mod release;
mod rollback;
mod said;

use super::{Caps, Told};
use crate::exit::Outcome;
use crate::output::Output;
use gripsack_engine::port::{Fs, Locks, Net, Spawn, Spool};
use gripsack_engine::state;
use gripsack_manifest::diag::Report;
use std::path::PathBuf;

pub(super) use failure::{failure, home_of, no_state};
pub(super) use load::{home_plan, home_plan_loaded};
pub(super) use plan::shared_lifecycle;
pub(super) use said::said;

/// What `plan`, `apply`, `rollback` and `release` are asked.
pub(super) enum Asked {
    /// `grip plan [ENV] [--check] [--rollback [N]]`.
    Plan {
        env: Option<String>,
        check: bool,
        rollback: Option<Option<u64>>,
    },
    /// `grip apply [ENV] [--take-over [PATH]...]`.
    Apply {
        env: Option<String>,
        take_over: Option<Vec<PathBuf>>,
    },
    /// `grip rollback [N]`.
    Rollback { generation: Option<u64> },
    /// `grip release PATH...`.
    Release { paths: Vec<PathBuf> },
}

/// Where a deployment is made: the state directory, `$HOME` and the locks of
/// the state directory.
struct Place<'a, L> {
    location: PathBuf,
    home: PathBuf,
    locks: &'a L,
}

/// `grip plan`, `grip apply`, `grip rollback` and `grip release`.
///
/// # Errors
///
/// What the readers and the lock driver refuse, a refused take-over
/// (`E0501`), what the engine refuses, and a hook that failed (`E0505`).
pub(super) fn deploy<F: Fs, N: Net, P: Spool, S: Spawn, L: Locks>(
    caps: &Caps<'_, F, N, P, S, L>,
    told: &Told,
    asked: Asked,
    out: &mut Output<'_>,
) -> Result<Outcome, Report> {
    let (Some(location), Some(state_locks)) = (state::location(caps.host), &caps.state) else {
        return Err(no_state());
    };
    let place = Place {
        location,
        home: home_of(caps.host)?,
        locks: state_locks.locks,
    };
    match asked {
        Asked::Plan {
            env: _,
            check: _,
            rollback: Some(target),
        } => plan::rollback(caps.fs, &place, target, out),
        Asked::Plan {
            env,
            check,
            rollback: None,
        } => plan::plan(caps, told, &place, env.as_deref(), check, out),
        Asked::Apply { env, take_over } => apply::apply(
            caps,
            told,
            &place,
            env.as_deref(),
            take_over.as_deref(),
            out,
        ),
        Asked::Rollback { generation } => rollback::rollback(caps, told, &place, generation, out),
        Asked::Release { paths } => release::release(caps, told, &place, &paths, out),
    }
}
