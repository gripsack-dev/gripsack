//! Spec: docs/spec/deploy.md
//!
//! The home plan of one environment, with the tools it needs, and the download
//! mirrors that environment is fetched through.

use super::Told;
use super::failure::{engine, unreadable};
use crate::commands::{load, not_settled, selected};
use crate::output::Output;
use gripsack_engine::deploy::{self, DeployError, stage};
use gripsack_engine::env;
use gripsack_engine::fetch::mirrors;
use gripsack_engine::port::{FsRead, Host};
use gripsack_engine::workspace::Workspace;
use gripsack_kernel::mirror::Rule;
use gripsack_manifest::diag::Report;
use gripsack_manifest::home::{self, HomePlan};
use gripsack_manifest::layers;
use gripsack_manifest::lock::Lock;
use gripsack_manifest::model::Manifest;
use gripsack_manifest::resolve::{self, ResolvedEnv};
use std::path::Path;

/// Plan an already-loaded `(Manifest, Lock)` without reopening either file or
/// re-reading the current generation manifest (#864).
pub(in crate::commands) fn home_plan_loaded<F: FsRead>(
    fs: &F,
    host: &Host,
    found: &Workspace<F::Dir>,
    manifest: &Manifest,
    lock: &Lock,
    named: Option<&str>,
    out: &mut Output<'_>,
) -> Result<(HomePlan, ResolvedEnv, usize), Report> {
    let environment = selected(named).map_err(Report::one)?;
    let listing = engine(stage::listing(fs, &found.path, manifest).map_err(DeployError::Io))?;
    let plan = home::home_plan(manifest, lock, environment.as_ref(), &listing)?;
    let facts = env::host_facts_for(fs, host, manifest, lock, environment.as_ref());
    let mut resolved = resolve::resolve(manifest, lock, environment.as_ref(), &facts)?;
    // The tools a `[files]` entry or a hook names are fetched too.
    resolved.tools.clone_from(&plan.tools);
    out.diagnostics(&plan.warnings);
    let keep = usize::try_from(manifest.home().effective_keep_generations()).unwrap_or(usize::MAX);
    Ok((plan, resolved, keep))
}

/// The home workspace's plan for the environment named, or the current
/// generation's, and the environment `resolve` gives for its tools. It reads
/// and writes nothing.
pub(in crate::commands) fn home_plan<F: FsRead>(
    fs: &F,
    host: &Host,
    found: &Workspace<F::Dir>,
    told: &Told,
    named: Option<&str>,
    state: &Path,
    out: &mut Output<'_>,
) -> Result<(HomePlan, ResolvedEnv, usize), Report> {
    let mut diagnostics = Vec::new();
    let (manifest, lock) = load(fs, found, &told.start, out.sources(), &mut diagnostics);
    let (Some(manifest), Some(lock)) = (manifest, lock) else {
        return Err(Report::in_order(diagnostics).unwrap_or_else(unreadable));
    };
    if told.locked
        && let Some(diagnostic) = not_settled(&manifest, &lock)
    {
        return Err(Report::one(diagnostic));
    }
    // With no name, the environment of the current generation.
    let current_env = if named.is_none() {
        engine(deploy::current(fs, state))?.and_then(|(_, generation)| generation.env)
    } else {
        None
    };
    home_plan_loaded(
        fs,
        host,
        found,
        &manifest,
        &lock,
        named.or(current_env.as_deref()),
        out,
    )
}

/// The download mirrors of the environment `apply` applies, derived from an
/// already-loaded manifest without reopening the workspace (#864).
pub(super) fn applied_mirrors(
    manifest: &Manifest,
    named: Option<&str>,
    current_env: Option<&str>,
) -> Vec<Rule> {
    let Ok(environment) = selected(named.or(current_env)) else {
        return Vec::new();
    };
    let folded = layers::mirrors(manifest, environment.as_ref());
    mirrors::rules(
        folded
            .iter()
            .map(|supplied| (supplied.key.as_str(), supplied.value.value.as_str())),
    )
}
