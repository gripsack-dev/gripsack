//! Spec: docs/spec/env.md
//!
//! How the object of a tool comes into the store: from its block of the
//! lock alone.

use super::{EnvError, SyncCaps, prefetch};
use crate::fetch::FetchCaps;
use crate::fetch::bearer::token_help;
use crate::fetch::checkout::{Git, TreeError};
use crate::fetch::conda::records::LockedPackage;
use crate::fetch::conda::tool::{CondaCaps, ensure_prefix, rebuild_prefix};
use crate::fetch::download::Fetch;
use crate::fetch::github::Repository;
use crate::fetch::mirrors;
use crate::fetch::parts::PartFetch;
use crate::port::{Fs, Name, Net, Spawn, Spool};
use crate::store::{Area, Sha256, StoreError, directory as source, object};
use crate::workspace;
use gripsack_kernel::mirror::Rule;
use gripsack_manifest::lock::Package;
use gripsack_manifest::model::Source;
use gripsack_manifest::names::{GithubHost, RelPath};
use gripsack_manifest::resolve::ResolvedTool;

/// What is not built yet for a tool the driver cannot fetch.
fn not_built(tool: &ResolvedTool, what: &'static str) -> EnvError {
    EnvError::NotBuilt {
        tool: tool.name.to_string(),
        what,
    }
}

/// How a tool's object comes into the store.
pub(super) enum Bring<'a> {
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
    /// A `path:` tool: a directory of the workspace and the tree it held
    /// when it was locked.
    Directory { rel: &'a RelPath, tree: Sha256 },
    /// An `editable:` tool: its tree is the workspace's own, so nothing is
    /// brought.
    Nothing,
}

/// What is to be done for `tool`, from its block of the lock alone and the
/// machine's mirrors.
pub(super) fn bring<'t>(tool: &'t ResolvedTool, mirrors: &[Rule]) -> Result<Bring<'t>, EnvError> {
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
        Source::Path(rel) => {
            let tree = tree.ok_or_else(|| not_built(tool, "locked without a tree"))?;
            return Ok(Bring::Directory { rel, tree });
        }
        Source::Editable(_) => return Ok(Bring::Nothing),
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

/// What a download of this `sync` may use.
pub(super) fn fetch_caps<'a, F: Fs, N, P, L, S>(
    caps: &SyncCaps<'a, F, N, P, L, S>,
) -> FetchCaps<'a, F, N, P> {
    FetchCaps {
        fs: caps.fs,
        net: caps.net,
        spool: caps.spool,
        home: caps.state.home(),
        limits: caps.downloads.limits,
        time: caps.downloads.time,
        mirrors: caps.downloads.mirrors,
    }
}

/// What the packages and the prefix of a `conda:` tool may use.
fn conda_caps<'a, F: Fs, N, P, L, S>(
    tool: &'a ResolvedTool,
    caps: &SyncCaps<'a, F, N, P, L, S>,
) -> CondaCaps<'a, F, N, P> {
    CondaCaps {
        task: caps.progress.task(tool.name.as_str()),
        fetch: fetch_caps(caps),
        helper: caps.helper,
        host: caps.host,
        network: caps.network,
        state: caps.state.path(),
    }
}

/// The lock's package records of a `conda:` tool.
fn locked_packages(packages: &[Package]) -> Vec<LockedPackage> {
    packages
        .iter()
        .map(|package| LockedPackage {
            name: package.name.clone(),
            version: package.version.clone(),
            build: package.build.clone(),
            url: package.url.as_str().to_owned(),
            sha256: Sha256::from_bytes(*package.sha256.as_bytes()),
        })
        .collect()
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

/// The directory of a `path:` tool as the object `tree`. An object the store
/// holds is the answer, and the workspace is not read.
fn directory<F: Fs, N, P, L, S>(
    tool: &ResolvedTool,
    rel: &RelPath,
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
    let sealed = snapshot(tool, rel, tree, caps)?;
    object::publish(sealed, Area::Shared, home, caps.fs).map_err(refused)
}

/// The directory as it is now, sealed only if it is the tree the lock names.
fn snapshot<F: Fs, N, P, L, S>(
    tool: &ResolvedTool,
    rel: &RelPath,
    tree: &Sha256,
    caps: &SyncCaps<'_, F, N, P, L, S>,
) -> Result<object::Sealed<F::Dir>, EnvError> {
    let refused = |why: source::Refused| EnvError::Directory {
        tool: tool.name.to_string(),
        path: caps.workspace.join(rel.as_str()),
        why: Box::new(why),
    };
    let held = workspace::reach(caps.fs, caps.workspace)
        .and_then(|mut reached| {
            let missing = || std::io::Error::from(std::io::ErrorKind::NotFound);
            reached.dirs.pop().ok_or_else(missing)
        })
        .map_err(|error| refused(error.into()))?;
    let from = source::Directory {
        workspace: &held,
        path: caps.workspace,
        rel,
        exclude: &[],
    };
    let (_, entries) = source::read(caps.fs, &from, caps.state.path(), true).map_err(refused)?;
    source::stage(caps.fs, caps.state.home(), &entries)
        .map_err(StoreError::from)
        .and_then(|staged| object::seal(staged, Some(tree), caps.state.home(), caps.fs))
        .map_err(|error| EnvError::Fetch {
            tool: tool.name.to_string(),
            source: Box::new(error),
            help: None,
        })
}

/// Build a fresh candidate for a deployed tool, including a recorded Conda
/// prefix (`#709`). An `editable:` tool is a live reference and has no object.
pub fn replacement<F: Fs, N: Net, P: Spool, L, S: Spawn>(
    tool: &ResolvedTool,
    caps: &SyncCaps<'_, F, N, P, L, S>,
) -> Result<Option<object::Sealed<F::Dir>>, EnvError> {
    match bring(tool, caps.downloads.mirrors)? {
        Bring::Download(request, strip, tree, host) => {
            let fetch = fetch_caps(caps);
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
            let fetch = fetch_caps(caps);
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
            let locked = locked_packages(packages);
            let conda = conda_caps(tool, caps);
            rebuild_prefix(&locked, None, &conda)
                .map(Some)
                .map_err(|source| EnvError::Conda {
                    tool: tool.name.to_string(),
                    source: Box::new(source),
                })
        }
        Bring::Directory { rel, tree } => snapshot(tool, rel, &tree, caps).map(Some),
        Bring::Nothing => Ok(None),
    }
}

/// Bring the object of one tool of the plan into the store, and name in
/// `objects` what a root of the environment pins for it.
pub(super) fn admit<F: Fs, N: Net, P: Spool, L, S: Spawn>(
    tool: &ResolvedTool,
    bring: &Bring<'_>,
    pending: prefetch::Pending<'_, F::Dir>,
    fetch: &FetchCaps<'_, F, N, P>,
    caps: &SyncCaps<'_, F, N, P, L, S>,
    objects: &mut Vec<Sha256>,
) -> Result<(), EnvError> {
    let task = caps.progress.task(tool.name.as_str());
    match bring {
        Bring::Download(request, strip, tree, host) => {
            let digest = pending
                .admit(
                    request,
                    *strip,
                    tree,
                    fetch,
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
            let digest = crate::fetch::parts::fetch_parts(parts, Some(tree), fetch, task).map_err(
                |source| EnvError::Fetch {
                    tool: tool.name.to_string(),
                    help: None,
                    source: Box::new(source),
                },
            )?;
            objects.push(digest);
        }
        Bring::Conda(packages) => {
            let locked = locked_packages(packages);
            let conda = conda_caps(tool, caps);
            let prefix =
                ensure_prefix(&locked, None, &conda).map_err(|source| EnvError::Conda {
                    tool: tool.name.to_string(),
                    source: Box::new(source),
                })?;
            objects.push(prefix);
            // What the prefix is built from: a root keeps them too.
            objects.extend(locked.iter().map(|package| package.sha256));
        }
        Bring::Directory { rel, tree } => {
            objects.push(directory(tool, rel, tree, caps)?);
        }
        Bring::Nothing => {}
    }
    Ok(())
}
