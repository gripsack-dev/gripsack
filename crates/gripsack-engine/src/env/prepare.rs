//! Spec: docs/spec/env.md
//!
//! `prepare`: every object of a resolved environment is in the store,
//! fetched and verified against the lock when it was missing, and
//! `envs/DIGEST` exists: `bin/NAME`, a link to each command's program in the
//! store, and `env.sh` and `env.fish` with the variables. The directory is
//! built under `staging/` and renamed into place, and it is never edited: a
//! different environment is a different directory.
//!
//! A download is requested and unpacked; a `git:` tool is its locked commit,
//! checked out by `fetch/checkout.rs` as it was when it was locked; a `conda:`
//! tool is its prefix, built from its packages (`fetch/conda/tool.rs`); a
//! `editable:` tool has no object, and its commands link into the workspace.

mod bring;
mod directory;
mod prefetch;
mod warm;

pub use bring::replacement;
pub(crate) use directory::working_trees;
pub use warm::is_warm;

use self::bring::{Bring, admit, bring, fetch_caps};
use self::directory::{build, env_digest};
use super::vars::resolve_env_vars;
use super::{EnvError, SyncCaps};
use crate::fetch::FetchCaps;
use crate::fetch::download::Fetch;
use crate::port::{Fs, Name, Net, Spawn, Spool};
use crate::session::ResolvedVar;
use crate::store::Sha256;
use crate::store::launcher::{self, MaterializeError};
use gripsack_manifest::names::CommandName;
use gripsack_manifest::resolve::{EnvDigest, ResolvedEnv, ResolvedTool};
use std::path::PathBuf;

/// The directory of an environment's commands.
pub const BIN: &str = "bin";

/// The directory of an environment's tool tree links (`tool_paths = true`, `#687`).
pub const TOOLS: &str = "tools";

/// An environment that can be launched: its objects are in the store and
/// its directory exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prepared {
    /// The environment's name; `default` for the default.
    pub name: String,
    /// The name of its directory under `envs/`.
    pub digest: EnvDigest,
    /// `envs/DIGEST/bin`, from the root: what goes first on `PATH`.
    pub bin: PathBuf,
    /// Its variables, ascending by name, resolved for launch and shell scripts.
    pub vars: Vec<(String, ResolvedVar)>,
    /// The store objects it names, ascending: what a root of it pins.
    pub objects: Vec<Sha256>,
}

impl Prepared {
    /// `env` as prepared in `envs/NAME`.
    fn of<F: Fs, N, P, L, S>(
        env: &ResolvedEnv,
        digest: EnvDigest,
        name: &Name,
        vars: Vec<(String, ResolvedVar)>,
        objects: Vec<Sha256>,
        caps: &SyncCaps<'_, F, N, P, L, S>,
    ) -> Self {
        Self {
            name: env.label().to_owned(),
            digest,
            bin: caps
                .state
                .path()
                .join("envs")
                .join(name.as_path())
                .join(BIN),
            vars,
            objects,
        }
    }
}

/// Bring every object of `env` into the store, verified against the lock,
/// and make its `envs/DIGEST`. With a filled store and a directory that is
/// there, nothing is requested, no program is started and nothing is
/// written. The caller holds the store lock, shared.
///
/// The directory of an environment with an `editable:` tool is named for the
/// workspace too ([`EnvDigest::with_trees`]): its links leave the store.
///
/// # Errors
///
/// [`EnvError::NotBuilt`] for a tool this build cannot fetch, before anything
/// is requested; [`EnvError::Fetch`] when a download or a tree is not what
/// the lock names, or a download did not arrive; [`EnvError::Git`] when a
/// commit did not arrive; [`EnvError::Io`] when the directory cannot be
/// built.
pub fn prepare<F: Fs, N: Net, P: Spool, L, S: Spawn>(
    env: &ResolvedEnv,
    caps: &SyncCaps<'_, F, N, P, L, S>,
) -> Result<Prepared, EnvError> {
    // Warm fast-path (#864): when `envs/DIGEST` and every tool's store tree are
    // already present under the shared store lock, skip `bring`/`prefetch` and
    // `prefix_digest` recomputation entirely.
    let trees = working_trees(env, caps.workspace);
    let digest = env_digest(env, &trees);
    let env_name = Name::new(digest.to_string())?;
    if let Some(prepared) = warm::prepared(env, digest, &env_name, caps)? {
        return Ok(prepared);
    }

    let fetch = fetch_caps(caps);
    // Every refusal that needs no network comes before the first request.
    let plan = env
        .tools
        .iter()
        .map(|tool| bring(tool, caps.downloads.mirrors).map(|bring| (tool, bring)))
        .collect::<Result<Vec<_>, _>>()?;
    let mut objects = Vec::new();
    prefetch::visit(&plan, &fetch, caps.progress, |tool, bring, pending| {
        admit(tool, bring, pending, &fetch, caps, &mut objects)?;
        caps.progress
            .report(crate::progress::Event::Ready(tool.name.as_str()));
        Ok(())
    })?;
    let launchers = launchers(env, caps, &mut objects)?;
    objects.sort();
    objects.dedup();
    let vars = resolve_env_vars(
        caps.fs,
        &env.tools,
        &env.vars,
        caps.state.path(),
        caps.workspace,
    )?;
    let trees = working_trees(env, caps.workspace);
    let digest = env_digest(env, &trees);
    let name = Name::new(digest.to_string())?;
    build(env, &launchers, &vars, &trees, &name, caps)?;
    Ok(Prepared::of(env, digest, &name, vars, objects, caps))
}

/// Publish each launcher of `env`, name its object in `objects`, and give
/// each command with the script it starts.
fn launchers<F: Fs, N, P, L, S>(
    env: &ResolvedEnv,
    caps: &SyncCaps<'_, F, N, P, L, S>,
    objects: &mut Vec<Sha256>,
) -> Result<Vec<(CommandName, PathBuf)>, EnvError> {
    let mut launchers = Vec::with_capacity(env.launchers.len());
    for (command, spec) in env.launchers.iter() {
        let (launcher_digest, launcher_path) = launcher::materialize(
            caps.fs,
            caps.state.home(),
            caps.state.path(),
            caps.workspace,
            command,
            spec,
            &env.tools,
        )
        .map_err(|error| match error {
            MaterializeError::Invalid(why) => EnvError::Launcher {
                tool: spec.owner.to_string(),
                command: command.to_string(),
                why,
            },
            MaterializeError::Store(source) => EnvError::Fetch {
                tool: spec.owner.to_string(),
                source: Box::new(source),
                help: None,
            },
            MaterializeError::Io(source) => EnvError::Io(source),
        })?;
        objects.push(launcher_digest);
        launchers.push((command.clone(), launcher_path));
    }
    Ok(launchers)
}
