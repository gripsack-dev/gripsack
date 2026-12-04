//! Spec: docs/spec/env.md
//!
//! `prepare`: every object of a resolved environment is in the store,
//! fetched and verified against the lock when it was missing, and
//! `envs/DIGEST` exists: `bin/NAME`, a link to each command's program in the
//! store, and `env.sh` and `env.fish` with the variables. The directory is
//! built under `staging/` and renamed into place, and it is never edited: a
//! different environment is a different directory.

use super::{EnvError, SyncCaps};
use crate::fetch::download::Fetch;
use crate::fetch::{FetchCaps, fetch_stripped};
use crate::lock::github::Repository;
use crate::port::{Fs, Name, Net, Permissions, Spool};
use crate::store::{Sha256, object};
use gripsack_manifest::model::{EnvValue, Source};
use gripsack_manifest::resolve::{EnvDigest, ResolvedEnv, ResolvedTool};
use std::io;
use std::path::PathBuf;

/// The variables of an environment for a POSIX shell.
pub const ENV_SH: &str = "env.sh";
/// The variables of an environment for fish.
pub const ENV_FISH: &str = "env.fish";
/// The directory of an environment's commands.
pub const BIN: &str = "bin";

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
    /// Its variables, ascending by name, as the file has them.
    pub vars: Vec<(String, EnvValue)>,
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

/// The request for a tool's download, the leading directories the lock
/// says to strip from it, and the tree that is left.
fn request(tool: &ResolvedTool) -> Result<(Fetch, u32, Sha256), EnvError> {
    let platform = &tool.locked.platform;
    let another = match &tool.locked.source {
        Source::Github { host: None, .. } | Source::Url(_) => None,
        Source::Github {
            host: Some(host),
            owner,
            repo,
        } => Some(Repository {
            host: Some(host),
            owner,
            repo,
        }),
        Source::Conda { .. } => return Err(not_built(tool, "a `conda:` tool (#495)")),
        Source::Git { .. } => return Err(not_built(tool, "a `git:` tool")),
        Source::Path(_) => return Err(not_built(tool, "a `path:` tool")),
    };
    let (Some(url), Some(sha256), Some(tree)) = (&platform.url, platform.sha256, platform.tree)
    else {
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
    };
    Ok((
        fetch,
        platform.strip.unwrap_or(0),
        Sha256::from_bytes(*tree.as_bytes()),
    ))
}

/// `'text'` for a POSIX shell.
fn sh_quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// `'text'` for fish.
fn fish_quoted(text: &str) -> String {
    format!("'{}'", text.replace('\\', r"\\").replace('\'', r"\'"))
}

/// One line per variable; a value under the home directory keeps `$HOME`.
fn script(
    vars: &[(String, EnvValue)],
    quoted: fn(&str) -> String,
    line: fn(&str, &str) -> String,
) -> String {
    vars.iter()
        .map(|(name, value)| match value {
            EnvValue::Literal(text) => line(name, &quoted(text)),
            EnvValue::UnderHome(rest) => line(name, &format!("\"$HOME\"/{}", quoted(rest))),
        })
        .collect()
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
    vars: &[(String, EnvValue)],
    store: &std::path::Path,
) -> io::Result<()> {
    let bin = Name::new(BIN)?;
    fs.create_dir(root, &bin, DIRECTORY)?;
    let bin = fs.open_dir(root, &bin)?;
    fs.set_dir_mode(&bin, DIRECTORY)?;
    for (command, at) in env.commands.iter() {
        let Some(tree) = at.tree else { continue };
        let target = store.join(tree.to_string()).join(at.path.as_str());
        fs.symlink(&bin, &Name::new(command.as_str())?, &target)?;
    }
    fs.sync_dir(&bin)?;
    let sh = script(vars, sh_quoted, |name, value| {
        format!("export {name}={value}\n")
    });
    write_file(fs, root, ENV_SH, &sh)?;
    let fish = script(vars, fish_quoted, |name, value| {
        format!("set -gx {name} {value}\n")
    });
    write_file(fs, root, ENV_FISH, &fish)?;
    fs.sync_dir(root)
}

/// Make `envs/DIGEST` unless it is there: built under `staging/`, then
/// renamed, so the name never holds half a directory.
fn build<F: Fs, N, P, L>(
    env: &ResolvedEnv,
    vars: &[(String, EnvValue)],
    name: &Name,
    caps: &SyncCaps<'_, F, N, P, L>,
) -> io::Result<()> {
    let (fs, state) = (caps.fs, caps.state);
    match fs.metadata(state.envs(), name) {
        Ok(_) => return Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let staged = object::stage(state.home(), fs)?;
    let store = state.path().join("store");
    if let Err(error) = fill(fs, staged.root(), env, vars, &store) {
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

/// Bring every object of `env` into the store, verified against the lock,
/// and make its `envs/DIGEST`. With a filled store and a directory that is
/// there, nothing is requested and nothing is written. The caller holds the
/// store lock, shared.
///
/// # Errors
///
/// [`EnvError::NotBuilt`] for a tool this build cannot fetch, before anything
/// is requested; [`EnvError::Fetch`] when a download or its tree is not what
/// the lock names, or did not arrive; [`EnvError::Io`] when the directory
/// cannot be built.
pub fn prepare<F: Fs, N: Net, P: Spool, L>(
    env: &ResolvedEnv,
    caps: &SyncCaps<'_, F, N, P, L>,
) -> Result<Prepared, EnvError> {
    let fetch_caps = FetchCaps {
        fs: caps.fs,
        net: caps.net,
        spool: caps.spool,
        home: caps.state.home(),
        limits: caps.limits,
        time: caps.time,
    };
    // Every refusal that needs no network comes before the first request.
    let requests = env
        .tools
        .iter()
        .map(|tool| request(tool).map(|request| (tool, request)))
        .collect::<Result<Vec<_>, _>>()?;
    let mut objects = Vec::new();
    for (tool, (request, strip, tree)) in requests {
        let digest =
            fetch_stripped(&request, strip, Some(&tree), &fetch_caps).map_err(|source| {
                EnvError::Fetch {
                    tool: tool.name.to_string(),
                    source,
                }
            })?;
        objects.push(digest);
    }
    objects.sort();
    objects.dedup();
    let vars: Vec<(String, EnvValue)> = env
        .vars
        .iter()
        .map(|(name, value)| (name.as_str().to_owned(), value.clone()))
        .collect();
    let name = Name::new(env.digest.to_string())?;
    build(env, &vars, &name, caps)?;
    Ok(Prepared {
        name: env.label().to_owned(),
        digest: env.digest,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_is_one_word_in_both_shells() {
        let vars = [
            ("PLAIN".to_owned(), EnvValue::Literal("a b".into())),
            (
                "QUOTE".to_owned(),
                EnvValue::Literal(r"it's a \ here".into()),
            ),
            ("CACHE".to_owned(), EnvValue::UnderHome(".cache/x y".into())),
        ];
        let sh = script(&vars, sh_quoted, |name, value| {
            format!("export {name}={value}\n")
        });
        assert_eq!(
            sh,
            "export PLAIN='a b'\nexport QUOTE='it'\\''s a \\ here'\nexport CACHE=\"$HOME\"/'.cache/x y'\n"
        );
        let fish = script(&vars, fish_quoted, |name, value| {
            format!("set -gx {name} {value}\n")
        });
        assert_eq!(
            fish,
            "set -gx PLAIN 'a b'\nset -gx QUOTE 'it\\'s a \\\\ here'\nset -gx CACHE \"$HOME\"/'.cache/x y'\n"
        );
    }
}
