//! Spec: docs/spec/env.md
//!
//! Whether an environment is already there, so that a launch needs no
//! network, no mirrors and no staging writes (#864).

use super::directory::{env_digest, working_trees};
use super::{Prepared, TOOLS};
use crate::env::vars::resolve_env_vars;
use crate::env::{EnvError, State, SyncCaps};
use crate::port::{Fs, Name, ObjectKind};
use crate::store::launcher;
use crate::store::{Area, Sha256, object};
use gripsack_manifest::model::Source;
use gripsack_manifest::resolve::{EnvDigest, ResolvedEnv};
use std::path::Path;

/// Whether every object of `env` and its `envs/DIGEST` directory are already
/// present in `state`, so a warm launch needs no network, no mirrors, and no
/// staging writes (#864).
pub fn is_warm<F: Fs>(env: &ResolvedEnv, state: &State<F::Dir>, fs: &F, workspace: &Path) -> bool {
    let trees = working_trees(env, workspace);
    let digest = env_digest(env, &trees);
    let Ok(name) = Name::new(digest.to_string()) else {
        return false;
    };
    if fs.metadata(state.envs(), &name).is_err() {
        return false;
    }
    let home = state.home();
    for tool in &env.tools {
        match &tool.locked.source {
            Source::Editable(_) => {}
            Source::Conda { .. } if tool.locked.platform.packages.is_empty() => return false,
            Source::UrlParts(_) if tool.locked.platform.parts.is_empty() => return false,
            Source::Github { .. }
            | Source::Conda { .. }
            | Source::Git { .. }
            | Source::Url(_)
            | Source::UrlParts(_)
            | Source::Path(_) => {
                let Some(tree) = tool.tree else {
                    return false;
                };
                let sha = Sha256::from_bytes(*tree.as_bytes());
                if !object::present(&sha, Area::Shared, home, fs).unwrap_or(false) {
                    return false;
                }
            }
        }
    }
    for (command, spec) in env.launchers.iter() {
        let Ok((_, launcher_digest)) =
            launcher::build_script(fs, command, spec, &env.tools, state.path(), workspace, true)
        else {
            return false;
        };
        if !object::present(&launcher_digest, Area::Shared, home, fs).unwrap_or(false) {
            return false;
        }
    }
    true
}

/// The warm fast path (#864): when `envs/DIGEST`, every tool's store tree
/// and every launcher are present under the shared store lock, the prepared
/// environment, without `bring`/`prefetch` and `prefix_digest`
/// recomputation. `None` when something is missing.
pub(super) fn prepared<F: Fs, N, P, L, S>(
    env: &ResolvedEnv,
    digest: EnvDigest,
    env_name: &Name,
    caps: &SyncCaps<'_, F, N, P, L, S>,
) -> Result<Option<Prepared>, EnvError> {
    if !(env_dir_ready(env, env_name, caps) && trees_present(env, caps)) {
        return Ok(None);
    }
    let Some(launchers) = present_launchers(env, caps) else {
        return Ok(None);
    };
    let mut objects = Vec::new();
    for tool in &env.tools {
        if let Some(tree) = tool.tree {
            objects.push(Sha256::from_bytes(*tree.as_bytes()));
        }
        if matches!(tool.locked.source, Source::Conda { .. }) {
            objects.extend(
                tool.locked
                    .platform
                    .packages
                    .iter()
                    .map(|pkg| Sha256::from_bytes(*pkg.sha256.as_bytes())),
            );
        }
        caps.progress
            .report(crate::progress::Event::Ready(tool.name.as_str()));
    }
    objects.extend(launchers);
    objects.sort();
    objects.dedup();
    let vars = resolve_env_vars(
        caps.fs,
        &env.tools,
        &env.vars,
        caps.state.path(),
        caps.workspace,
    )?;
    Ok(Some(Prepared::of(
        env, digest, env_name, vars, objects, caps,
    )))
}

fn env_dir_ready<F: Fs, N, P, L, S>(
    env: &ResolvedEnv,
    env_name: &Name,
    caps: &SyncCaps<'_, F, N, P, L, S>,
) -> bool {
    match caps.fs.open_dir(caps.state.envs(), env_name) {
        Ok(dir) => {
            !env.tool_paths
                || Name::new(TOOLS)
                    .ok()
                    .and_then(|t| caps.fs.metadata(&dir, &t).ok())
                    .is_some_and(|m| m.kind == ObjectKind::Dir)
        }
        Err(_) => false,
    }
}

fn trees_present<F: Fs, N, P, L, S>(env: &ResolvedEnv, caps: &SyncCaps<'_, F, N, P, L, S>) -> bool {
    env.tools.iter().all(|tool| match &tool.locked.source {
        Source::Editable(_) => true,
        Source::Conda { .. } if tool.locked.platform.packages.is_empty() => false,
        Source::UrlParts(_) if tool.locked.platform.parts.is_empty() => false,
        Source::Github { .. }
        | Source::Conda { .. }
        | Source::Git { .. }
        | Source::Url(_)
        | Source::UrlParts(_)
        | Source::Path(_) => tool.tree.is_some_and(|tree| {
            let sha = Sha256::from_bytes(*tree.as_bytes());
            object::present(&sha, Area::Shared, caps.state.home(), caps.fs).unwrap_or(false)
        }),
    })
}

/// The launchers' objects, when the store holds every one.
fn present_launchers<F: Fs, N, P, L, S>(
    env: &ResolvedEnv,
    caps: &SyncCaps<'_, F, N, P, L, S>,
) -> Option<Vec<Sha256>> {
    let mut warm_launchers = Vec::with_capacity(env.launchers.len());
    for (command, spec) in env.launchers.iter() {
        match launcher::build_script(
            caps.fs,
            command,
            spec,
            &env.tools,
            caps.state.path(),
            caps.workspace,
            true,
        ) {
            Ok((_, launcher_digest))
                if object::present(&launcher_digest, Area::Shared, caps.state.home(), caps.fs)
                    .unwrap_or(false) =>
            {
                warm_launchers.push(launcher_digest);
            }
            Ok(_) | Err(_) => {
                return None;
            }
        }
    }
    Some(warm_launchers)
}
