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
//! `path:` tool has no object, and its commands link into the workspace.

mod prefetch;

use super::vars::resolve_env_vars;
use super::{EnvError, SyncCaps};
use crate::fetch::FetchCaps;
use crate::fetch::bearer::token_help;
use crate::fetch::checkout::{Git, TreeError};
use crate::fetch::conda::records::LockedPackage;
use crate::fetch::conda::tool::{CondaCaps, ensure_prefix, rebuild_prefix};
use crate::fetch::download::Fetch;
use crate::fetch::github::Repository;
use crate::fetch::mirrors;
use crate::fetch::parts::PartFetch;
use crate::port::{Fs, Name, Net, ObjectKind, Permissions, Spawn, Spool};
use crate::session::{ResolvedVar, session};
use crate::store::launcher::{self, MaterializeError};
use crate::store::{Area, Sha256, StoreError, object};
use gripsack_kernel::mirror::Rule;
use gripsack_manifest::lock::Package;
use gripsack_manifest::model::Source;
use gripsack_manifest::names::{CommandName, GithubHost, ToolName};
use gripsack_manifest::resolve::{EnvDigest, ResolvedEnv, ResolvedTool, StorePath};
use std::io;
use std::path::{Path, PathBuf};

/// The directory of an environment's commands.
pub const BIN: &str = "bin";
/// The directory of an environment's tool tree links (`tool_paths = true`, `#687`).
pub const TOOLS: &str = "tools";

const DIRECTORY: Permissions = Permissions::new(0o700);
const FILE: Permissions = Permissions::new(0o600);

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

/// What is not built yet for a tool the driver cannot fetch.
fn not_built(tool: &ResolvedTool, what: &'static str) -> EnvError {
    EnvError::NotBuilt {
        tool: tool.name.to_string(),
        what,
    }
}

/// How a tool's object comes into the store.
enum Bring<'a> {
    /// A download, the leading directories the lock says to strip from it,
    /// the tree that is left, and the tool's `host` when it is on another
    /// GitHub.
    Download(Fetch, u32, Sha256, Option<&'a GithubHost>),
    /// A commit of a repository and the tree it checks out to.
    Git {
        url: &'a str,
        rev: &'a str,
        tree: Sha256,
    },
    /// A `conda:` tool: its packages, from which its prefix is built.
    Conda(&'a [Package]),
    /// A `url:` tool made of parts: each part's download, and the tree
    /// they assemble to (#633).
    Parts(Vec<PartFetch>, Sha256),
    /// A `path:` tool: its tree is the workspace's own, so nothing is
    /// brought.
    Nothing,
}

/// What is to be done for `tool`, from its block of the lock alone and the
/// machine's mirrors.
fn bring<'t>(tool: &'t ResolvedTool, mirrors: &[Rule]) -> Result<Bring<'t>, EnvError> {
    let platform = &tool.locked.platform;
    let tree = platform
        .tree
        .map(|tree| Sha256::from_bytes(*tree.as_bytes()));
    let another = match &tool.locked.source {
        Source::Github { host: None, .. } | Source::Url(_) => None,
        Source::UrlParts(_) => {
            let tree = tree.ok_or_else(|| not_built(tool, "locked without a tree"))?;
            if platform.parts.is_empty() {
                return Err(not_built(tool, "locked without parts"));
            }
            let parts = platform
                .parts
                .iter()
                .map(|part| {
                    let path = part
                        .path
                        .as_str()
                        .split('/')
                        .map(Name::new)
                        .collect::<Result<Vec<Name>, _>>()
                        .map_err(|_| not_built(tool, "locked with a part path it cannot name"))?;
                    let sha256 = Sha256::from_bytes(*part.sha256.as_bytes());
                    Ok(PartFetch {
                        path,
                        fetch: Fetch::direct(part.url.as_str(), sha256).through(mirrors),
                        strip: part.strip,
                    })
                })
                .collect::<Result<Vec<_>, EnvError>>()?;
            return Ok(Bring::Parts(parts, tree));
        }
        Source::Github {
            host: Some(host),
            owner,
            repo,
        } => Some(Repository {
            host: Some(host),
            owner,
            repo,
        }),
        Source::Conda { .. } => {
            if platform.packages.is_empty() {
                return Err(not_built(tool, "locked without packages"));
            }
            return Ok(Bring::Conda(&platform.packages));
        }
        Source::Git { url } => {
            let tree = tree.ok_or_else(|| not_built(tool, "locked without a tree"))?;
            return Ok(Bring::Git {
                url: url.as_str(),
                rev: &tool.locked.version,
                tree,
            });
        }
        Source::Path(_) => return Ok(Bring::Nothing),
    };
    let (Some(url), Some(sha256), Some(tree)) = (&platform.url, platform.sha256, tree) else {
        return Err(not_built(tool, "locked without a download"));
    };
    let sha256 = Sha256::from_bytes(*sha256.as_bytes());
    // Another GitHub serves an asset's bytes from its API, by the asset's
    // id (docs/spec/lock.md, `LOCK-13`); github.com from the URL.
    let fetch = match (another, platform.asset_id) {
        (Some(repository), Some(id)) => {
            Fetch::asset(repository.asset_route(id), url.as_str(), sha256)
        }
        (Some(_), None) => return Err(not_built(tool, "locked without an asset id")),
        (None, _) => Fetch::direct(url.as_str(), sha256),
    }
    .through(mirrors);
    let host = another.and_then(|repository| repository.host);
    Ok(Bring::Download(
        fetch,
        platform.strip.unwrap_or(0),
        tree,
        host,
    ))
}

/// The locked commit of a `git:` tool as the object `tree`: checked out,
/// stripped of git's own directory, and sealed only if it is the tree the
/// lock names. An object the store already holds is the answer and `git` is
/// not started.
fn checkout<F: Fs, N, P, L, S: Spawn>(
    tool: &ResolvedTool,
    url: &str,
    rev: &str,
    tree: &Sha256,
    caps: &SyncCaps<'_, F, N, P, L, S>,
) -> Result<Sha256, EnvError> {
    let home = caps.state.home();
    let refused = |source: StoreError| EnvError::Fetch {
        tool: tool.name.to_string(),
        source: Box::new(source),
        help: None,
    };
    if object::present(tree, Area::Shared, home, caps.fs).map_err(|error| refused(error.into()))? {
        return Ok(*tree);
    }
    let sealed = checkout_sealed(tool, url, rev, tree, caps)?;
    object::publish(sealed, Area::Shared, home, caps.fs).map_err(refused)
}

fn checkout_sealed<F: Fs, N, P, L, S: Spawn>(
    tool: &ResolvedTool,
    url: &str,
    rev: &str,
    tree: &Sha256,
    caps: &SyncCaps<'_, F, N, P, L, S>,
) -> Result<object::Sealed<F::Dir>, EnvError> {
    let refused = |source| EnvError::Fetch {
        tool: tool.name.to_string(),
        source: Box::new(source),
        help: None,
    };
    // The checkout goes through the mirrors like a download; the tree it
    // must seal to is the lock's.
    let via = mirrors::via(caps.downloads.mirrors, url);
    let git = Git::new(
        caps.spawn,
        caps.host,
        caps.network,
        caps.progress.task(tool.name.as_str()),
    );
    let (staged, _commit) = git
        .tree(
            caps.fs,
            caps.state.home(),
            caps.state.path(),
            &mirrors::routed(caps.downloads.mirrors, url),
            rev,
        )
        .map_err(|error| match error {
            TreeError::Git(source) => EnvError::Git {
                tool: tool.name.to_string(),
                url: url.to_owned(),
                source,
                via: via.clone().map(Box::new),
            },
            TreeError::Io(error) => refused(error.into()),
        })?;
    object::seal(staged, Some(tree), caps.state.home(), caps.fs)
        .map_err(|error| refused(error.through(via.as_ref())))
}

/// Build a fresh candidate for a deployed tool, including a recorded Conda
/// prefix (`#709`). `path:` tools are live references, not store objects.
pub fn replacement<F: Fs, N: Net, P: Spool, L, S: Spawn>(
    tool: &ResolvedTool,
    caps: &SyncCaps<'_, F, N, P, L, S>,
) -> Result<Option<object::Sealed<F::Dir>>, EnvError> {
    match bring(tool, caps.downloads.mirrors)? {
        Bring::Download(request, strip, tree, host) => {
            let fetch = FetchCaps {
                fs: caps.fs,
                net: caps.net,
                spool: caps.spool,
                home: caps.state.home(),
                limits: caps.downloads.limits,
                time: caps.downloads.time,
                mirrors: caps.downloads.mirrors,
            };
            crate::fetch::fresh_tree(
                &request,
                strip,
                Some(&tree),
                &fetch,
                caps.progress.task(tool.name.as_str()),
            )
            .map(Some)
            .map_err(|source| EnvError::Fetch {
                tool: tool.name.to_string(),
                help: if let StoreError::Download { url, source, .. } = &source {
                    token_help(caps.net, url, host.map(GithubHost::as_str), source)
                } else {
                    None
                },
                source: Box::new(source),
            })
        }
        Bring::Git { url, rev, tree } => checkout_sealed(tool, url, rev, &tree, caps).map(Some),
        Bring::Parts(parts, tree) => {
            let fetch = FetchCaps {
                fs: caps.fs,
                net: caps.net,
                spool: caps.spool,
                home: caps.state.home(),
                limits: caps.downloads.limits,
                time: caps.downloads.time,
                mirrors: caps.downloads.mirrors,
            };
            crate::fetch::parts::fresh_parts(
                &parts,
                Some(&tree),
                &fetch,
                caps.progress.task(tool.name.as_str()),
            )
            .map(Some)
            .map_err(|source| EnvError::Fetch {
                tool: tool.name.to_string(),
                help: None,
                source: Box::new(source),
            })
        }
        Bring::Conda(packages) => {
            let locked: Vec<LockedPackage> = packages
                .iter()
                .map(|package| LockedPackage {
                    name: package.name.clone(),
                    version: package.version.clone(),
                    build: package.build.clone(),
                    url: package.url.as_str().to_owned(),
                    sha256: Sha256::from_bytes(*package.sha256.as_bytes()),
                })
                .collect();
            let conda_caps = CondaCaps {
                task: caps.progress.task(tool.name.as_str()),
                fetch: FetchCaps {
                    fs: caps.fs,
                    net: caps.net,
                    spool: caps.spool,
                    home: caps.state.home(),
                    limits: caps.downloads.limits,
                    time: caps.downloads.time,
                    mirrors: caps.downloads.mirrors,
                },
                helper: caps.helper,
                host: caps.host,
                network: caps.network,
                state: caps.state.path(),
            };
            rebuild_prefix(&locked, None, &conda_caps)
                .map(Some)
                .map_err(|source| EnvError::Conda {
                    tool: tool.name.to_string(),
                    source: Box::new(source),
                })
        }
        Bring::Nothing => Ok(None),
    }
}

/// Each `path:` tool of `env` with the directory it names in `workspace`,
/// ascending by tool.
pub(crate) fn working_trees<'e>(
    env: &'e ResolvedEnv,
    workspace: &Path,
) -> Vec<(&'e ToolName, PathBuf)> {
    let mut trees: Vec<(&ToolName, PathBuf)> = env
        .tools
        .iter()
        .filter_map(|tool| match &tool.locked.source {
            Source::Path(path) => Some((&tool.name, workspace.join(path.as_str()))),
            Source::Github { .. }
            | Source::Conda { .. }
            | Source::Git { .. }
            | Source::Url(_)
            | Source::UrlParts(_) => None,
        })
        .collect();
    trees.sort();
    trees
}

/// What the link of a command names: its program in the tool's object in
/// the store, or in the tool's working tree. None for a tool that has
/// neither.
fn program(at: &StorePath, store: &Path, trees: &[(&ToolName, PathBuf)]) -> Option<PathBuf> {
    let root = match at.tree {
        Some(tree) => store.join(tree.to_string()),
        None => trees
            .iter()
            .find(|(tool, _)| **tool == at.tool)
            .map(|(_, directory)| directory.clone())?,
    };
    Some(root.join(at.path.as_str()))
}

fn write_file<F: Fs>(fs: &F, dir: &F::Dir, name: &str, text: &str) -> io::Result<()> {
    let mut file = fs.create_file(dir, &Name::new(name)?, FILE)?;
    fs.write(&mut file, text.as_bytes())?;
    fs.set_mode(&file, FILE)?;
    fs.sync_file(&file)
}

/// Fill `root` with what `envs/DIGEST` holds.
fn fill<F: Fs>(
    fs: &F,
    root: &F::Dir,
    env: &ResolvedEnv,
    launchers: &[(CommandName, PathBuf)],
    vars: &[(String, ResolvedVar)],
    store: &Path,
    trees: &[(&ToolName, PathBuf)],
) -> io::Result<()> {
    let bin = Name::new(BIN)?;
    fs.create_dir(root, &bin, DIRECTORY)?;
    let bin = fs.open_dir(root, &bin)?;
    fs.set_dir_mode(&bin, DIRECTORY)?;
    for (command, at) in env.commands.iter() {
        let Some(target) = program(at, store, trees) else {
            continue;
        };
        fs.symlink(&bin, &Name::new(command.as_str())?, &target)?;
    }
    for (command, target) in launchers {
        fs.symlink(&bin, &Name::new(command.as_str())?, target)?;
    }
    fs.sync_dir(&bin)?;
    if env.tool_paths {
        let tools_name = Name::new(TOOLS)?;
        fs.create_dir(root, &tools_name, DIRECTORY)?;
        let tools_dir = fs.open_dir(root, &tools_name)?;
        fs.set_dir_mode(&tools_dir, DIRECTORY)?;
        for tool in &env.tools {
            let target = match tool.tree {
                Some(tree) => store.join(tree.to_string()),
                None => match trees.iter().find(|(name, _)| **name == tool.name) {
                    Some((_, dir)) => dir.clone(),
                    None => continue,
                },
            };
            fs.symlink(&tools_dir, &Name::new(tool.name.as_str())?, &target)?;
        }
        fs.sync_dir(&tools_dir)?;
    }
    for (name, text) in session(vars) {
        write_file(fs, root, name, &text)?;
    }
    fs.sync_dir(root)
}

/// Make `envs/DIGEST` unless it is there: built under `staging/`, then
/// renamed, so the name never holds half a directory.
fn build<F: Fs, N, P, L, S>(
    env: &ResolvedEnv,
    launchers: &[(CommandName, PathBuf)],
    vars: &[(String, ResolvedVar)],
    trees: &[(&ToolName, PathBuf)],
    name: &Name,
    caps: &SyncCaps<'_, F, N, P, L, S>,
) -> io::Result<()> {
    let (fs, state) = (caps.fs, caps.state);
    match fs.metadata(state.envs(), name) {
        Ok(_) => return Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let staged = object::stage(state.home(), fs)?;
    let store = state.path().join("store");
    if let Err(error) = caps.progress.task(env.label()).during("link", || {
        fill(fs, staged.root(), env, launchers, vars, &store, trees)
    }) {
        object::abandon(staged, state.home(), fs);
        return Err(error);
    }
    match fs.rename_noreplace(state.home().staging(), staged.name(), state.envs(), name) {
        Ok(()) => fs.sync_dir(state.envs()),
        Err(error) => {
            object::abandon(staged, state.home(), fs);
            // Someone else prepared the same environment meanwhile.
            if error.kind() == io::ErrorKind::AlreadyExists {
                Ok(())
            } else {
                Err(error)
            }
        }
    }
}

/// Whether every object of `env` and its `envs/DIGEST` directory are already
/// present in `state`, so a warm launch needs no network, no mirrors, and no
/// staging writes (#864).
pub fn is_warm<F: Fs>(
    env: &ResolvedEnv,
    state: &super::State<F::Dir>,
    fs: &F,
    workspace: &Path,
) -> bool {
    let trees = working_trees(env, workspace);
    let digest = env.digest.with_trees(
        trees
            .iter()
            .map(|(tool, directory)| (*tool, directory.as_os_str().as_encoded_bytes())),
    );
    let Ok(name) = Name::new(digest.to_string()) else {
        return false;
    };
    if fs.metadata(state.envs(), &name).is_err() {
        return false;
    }
    let home = state.home();
    for tool in &env.tools {
        match &tool.locked.source {
            Source::Path(_) => {}
            Source::Conda { .. } if tool.locked.platform.packages.is_empty() => return false,
            Source::UrlParts(_) if tool.locked.platform.parts.is_empty() => return false,
            Source::Github { .. }
            | Source::Conda { .. }
            | Source::Git { .. }
            | Source::Url(_)
            | Source::UrlParts(_) => {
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

/// Bring every object of `env` into the store, verified against the lock,
/// and make its `envs/DIGEST`. With a filled store and a directory that is
/// there, nothing is requested, no program is started and nothing is
/// written. The caller holds the store lock, shared.
///
/// The directory of an environment with a `path:` tool is named for the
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
    let digest = env.digest.with_trees(
        trees
            .iter()
            .map(|(tool, directory)| (*tool, directory.as_os_str().as_encoded_bytes())),
    );
    let env_name = Name::new(digest.to_string())?;
    let env_dir_ready = match caps.fs.open_dir(caps.state.envs(), &env_name) {
        Ok(dir) => {
            !env.tool_paths
                || Name::new(TOOLS)
                    .ok()
                    .and_then(|t| caps.fs.metadata(&dir, &t).ok())
                    .is_some_and(|m| m.kind == ObjectKind::Dir)
        }
        Err(_) => false,
    };
    let all_present = env_dir_ready
        && env.tools.iter().all(|tool| match &tool.locked.source {
            Source::Path(_) => true,
            Source::Conda { .. } if tool.locked.platform.packages.is_empty() => false,
            Source::UrlParts(_) if tool.locked.platform.parts.is_empty() => false,
            Source::Github { .. }
            | Source::Conda { .. }
            | Source::Git { .. }
            | Source::Url(_)
            | Source::UrlParts(_) => tool.tree.is_some_and(|tree| {
                let sha = Sha256::from_bytes(*tree.as_bytes());
                object::present(&sha, Area::Shared, caps.state.home(), caps.fs).unwrap_or(false)
            }),
        });
    if all_present {
        let mut warm_launchers = Vec::with_capacity(env.launchers.len());
        let mut launchers_ready = true;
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
                    if object::present(
                        &launcher_digest,
                        Area::Shared,
                        caps.state.home(),
                        caps.fs,
                    )
                    .unwrap_or(false) =>
                {
                    warm_launchers.push(launcher_digest);
                }
                Ok(_) | Err(_) => {
                    launchers_ready = false;
                    break;
                }
            }
        }
        if launchers_ready {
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
            objects.extend(warm_launchers);
            objects.sort();
            objects.dedup();
            let vars = resolve_env_vars(
                caps.fs,
                &env.tools,
                &env.vars,
                caps.state.path(),
                caps.workspace,
            )?;
            return Ok(Prepared {
                name: env.label().to_owned(),
                digest,
                bin: caps
                    .state
                    .path()
                    .join("envs")
                    .join(env_name.as_path())
                    .join(BIN),
                vars,
                objects,
            });
        }
    }

    let fetch_caps = FetchCaps {
        fs: caps.fs,
        net: caps.net,
        spool: caps.spool,
        home: caps.state.home(),
        limits: caps.downloads.limits,
        time: caps.downloads.time,
        mirrors: caps.downloads.mirrors,
    };
    // Every refusal that needs no network comes before the first request.
    let plan = env
        .tools
        .iter()
        .map(|tool| bring(tool, caps.downloads.mirrors).map(|bring| (tool, bring)))
        .collect::<Result<Vec<_>, _>>()?;
    let mut objects = Vec::new();
    prefetch::visit(&plan, &fetch_caps, caps.progress, |tool, bring, pending| {
        let task = caps.progress.task(tool.name.as_str());
        match bring {
            Bring::Download(request, strip, tree, host) => {
                let digest = pending
                    .admit(
                        request,
                        *strip,
                        tree,
                        &fetch_caps,
                        caps.progress,
                        tool.name.as_str(),
                    )
                    .map_err(|source| EnvError::Fetch {
                        tool: tool.name.to_string(),
                        // A request the server refused says which token it
                        // carried, or that it carried none (`NET-6`).
                        help: match &source {
                            StoreError::Download { url, source, .. } => {
                                token_help(caps.net, url, host.map(GithubHost::as_str), source)
                            }
                            StoreError::DownloadDigest { .. }
                            | StoreError::TreeDigest { .. }
                            | StoreError::Unpack(_)
                            | StoreError::StateWritable { .. }
                            | StoreError::StateNotPrivate { .. }
                            | StoreError::Predates { .. }
                            | StoreError::DamagedState
                            | StoreError::Internal(_)
                            | StoreError::Io(_) => None,
                        },
                        source: Box::new(source),
                    })?;
                objects.push(digest);
            }
            Bring::Git { url, rev, tree } => {
                objects.push(checkout(tool, url, rev, tree, caps)?);
            }
            Bring::Parts(parts, tree) => {
                let digest = crate::fetch::parts::fetch_parts(parts, Some(tree), &fetch_caps, task)
                    .map_err(|source| EnvError::Fetch {
                        tool: tool.name.to_string(),
                        help: None,
                        source: Box::new(source),
                    })?;
                objects.push(digest);
            }
            Bring::Conda(packages) => {
                let locked: Vec<LockedPackage> = packages
                    .iter()
                    .map(|package| LockedPackage {
                        name: package.name.clone(),
                        version: package.version.clone(),
                        build: package.build.clone(),
                        url: package.url.as_str().to_owned(),
                        sha256: Sha256::from_bytes(*package.sha256.as_bytes()),
                    })
                    .collect();
                let conda_caps = CondaCaps {
                    task,
                    fetch: FetchCaps {
                        fs: caps.fs,
                        net: caps.net,
                        spool: caps.spool,
                        home: caps.state.home(),
                        limits: caps.downloads.limits,
                        time: caps.downloads.time,
                        mirrors: caps.downloads.mirrors,
                    },
                    helper: caps.helper,
                    host: caps.host,
                    network: caps.network,
                    state: caps.state.path(),
                };
                let prefix = ensure_prefix(&locked, None, &conda_caps).map_err(|source| {
                    EnvError::Conda {
                        tool: tool.name.to_string(),
                        source: Box::new(source),
                    }
                })?;
                objects.push(prefix);
                // What the prefix is built from: a root keeps them too.
                objects.extend(locked.iter().map(|package| package.sha256));
            }
            Bring::Nothing => {}
        }
        caps.progress
            .report(crate::progress::Event::Ready(tool.name.as_str()));
        Ok(())
    })?;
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
    let digest = env.digest.with_trees(
        trees
            .iter()
            .map(|(tool, directory)| (*tool, directory.as_os_str().as_encoded_bytes())),
    );
    let name = Name::new(digest.to_string())?;
    build(env, &launchers, &vars, &trees, &name, caps)?;
    Ok(Prepared {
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
    })
}
