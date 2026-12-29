//! Spec: docs/spec/env.md
//!
//! Environments: [`prepare`] brings an environment's objects into the store
//! and builds its `envs/DIGEST`, [`roots`] pins it for one process,
//! [`launch`] says what is started and starts it. [`sync`] and [`run`] are
//! the launch protocol of docs/spec/env.md, in the order `models/Launch.tla`
//! checks: the store lock, shared; prepare; write the root and lock it;
//! release the store lock; `exec`.
pub mod activate;
pub mod launch;
pub mod launcher;
pub mod prepare;
pub mod roots;
pub mod view;

pub use launch::{Command, Place, launch_plan};
pub use prepare::{Prepared, prepare};
pub use roots::ProcessRoot;

use crate::fetch::conda::helper::HelperProcess;
use crate::fetch::conda::tool::CondaError;
use crate::fetch::limits::FetchLimits;
use crate::fetch::mirrors::{Through, Via};
use crate::lock::git::GitRunError;
use crate::port::{
    Fs, FsRead, Host, Locks, Name, Net, NetSettings, ObjectKind, Permissions, Spawn, Spool,
};
use crate::store::{self, Home, StoreError};
use crate::workspace::reach;
use gripsack_kernel::mirror::Rule;
use gripsack_manifest::lock::Lock;
use gripsack_manifest::resolve::{HostFacts, ResolvedEnv};
use std::convert::Infallible;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The third lock of "Locks and concurrency": shared by whoever reads the
/// store, exclusive for the delete phase of `gc`.
pub const STORE_LOCK: &str = "store";

/// Why an environment was not prepared or its command not started.
/// [`EnvError::code`] is the diagnostic's code in docs/spec/cli.md.
#[derive(Debug, thiserror::Error)]
pub enum EnvError {
    /// A tool's download or tree is not what the lock names, or did not
    /// arrive: the code is the store's (`E0301` to `E0306`).
    #[error("`{tool}` was not fetched: {source}")]
    Fetch {
        /// The tool's name in the file.
        tool: String,
        /// Why the store refused it.
        #[source]
        source: Box<StoreError>,
        /// What a refused request says about its token (`NET-6`): the help
        /// line of the diagnostic.
        help: Option<String>,
    },
    /// The commit of a `git:` tool did not arrive: `git` could not be run,
    /// or one of its steps failed (`E0305`).
    #[error("`{tool}` was not fetched from `{url}`{}: {source}", Through(via.as_deref()))]
    Git {
        /// The tool's name in the file.
        tool: String,
        /// The repository, as the file names it.
        url: String,
        /// What `git` answered.
        #[source]
        source: GitRunError,
        /// The mirror rule that routed the checkout, when one did.
        via: Option<Box<Via>>,
    },
    /// A Conda tool's packages or prefix did not arrive: the code is the
    /// cause's (`E0301` to `E0307`).
    #[error("`{tool}` was not prepared: {source}")]
    Conda {
        /// The tool's name in the file.
        tool: String,
        #[source]
        source: Box<CondaError>,
    },
    /// A kind of tool the fetch driver does not bring in yet.
    #[error("`{tool}` is {what}, which this development build does not fetch yet")]
    NotBuilt {
        /// The tool's name in the file.
        tool: String,
        /// What it is, with the issue that brings it.
        what: &'static str,
    },
    /// `E0214`: a command launcher's program is missing/non-executable or a
    /// referenced path is missing or escapes its tool tree (`#611`).
    #[error("launcher `{command}` of `{tool}`: {why}")]
    Launcher {
        /// The tool declaring the launcher.
        tool: String,
        /// The launcher command name.
        command: String,
        /// Why verification failed.
        why: String,
    },
    /// `E0126`: a typed `[env]` tool path glob failed to match one entry, or a
    /// resolved list member contains `:` (`#539`).
    #[error("variable `{var}`: {why}")]
    EnvValue {
        /// The variable name.
        var: String,
        /// Why resolution failed.
        why: String,
    },
    /// `E0501`: a project `tool_paths` binding (`.gripsack/...`) is occupied by
    /// an unowned file, directory, or foreign symlink (`#687`, `VIEW-1`).
    #[error("project tool view `{}` cannot be written: {why}", path.display())]
    ViewConflict { path: PathBuf, why: String },
    /// `E0403`: nothing of that name in the environment or on the caller's `PATH`.
    #[error("`{program}` is not a command of the environment `{env}` and is not on `PATH`")]
    CommandNotFound {
        /// The first word of the command.
        program: String,
        /// The environment's name; `default` for the default.
        env: String,
    },
    /// `exec` failed for another reason than a missing program.
    #[error("`{program}` cannot be started: {source}")]
    Exec {
        /// The first word of the command.
        program: String,
        /// What `exec` answered.
        #[source]
        source: io::Error,
    },
    /// The state directory cannot be used as it is (`E0509`).
    #[error(transparent)]
    State(StoreError),
    /// An effect on the state directory or a lock failed.
    #[error("io: {0}")]
    Io(#[from] io::Error),
}

impl From<crate::port::InvalidName> for EnvError {
    fn from(error: crate::port::InvalidName) -> Self {
        Self::Io(error.into())
    }
}

impl EnvError {
    /// The code of the diagnostic, when the failure has one.
    pub fn code(&self) -> Option<&'static str> {
        match self {
            Self::Fetch { source, .. } => source.code(),
            Self::Conda { source, .. } => source.code(),
            Self::State(source) => source.code(),
            Self::Git { .. } => Some("E0305"),
            Self::Launcher { .. } => Some("E0214"),
            Self::EnvValue { .. } => Some("E0126"),
            Self::ViewConflict { .. } => Some("E0501"),
            Self::CommandNotFound { .. } => Some("E0403"),
            Self::NotBuilt { .. } | Self::Exec { .. } | Self::Io(_) => None,
        }
    }
}

/// The state directory, opened for environments: the store, `envs/` and
/// `roots/processes/`, pinned, and the path the links of an environment
/// resolve through. `locks/` is made and checked with them, so the adapter
/// that locks its files finds a directory only its owner opens.
#[derive(Debug)]
pub struct State<D> {
    path: PathBuf,
    home: Home<D>,
    envs: D,
    roots: D,
    projects: D,
}

impl<D> State<D> {
    /// The directory's path from the root, without a link in it.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Its `store/`, `private/` and `staging/`.
    pub fn home(&self) -> &Home<D> {
        &self.home
    }

    /// `envs/`: one directory per prepared environment.
    pub fn envs(&self) -> &D {
        &self.envs
    }

    /// `roots/processes/`: one file per launched process.
    pub fn roots(&self) -> &D {
        &self.roots
    }

    /// `roots/projects/`: one file per workspace that prepared an
    /// environment.
    pub fn projects(&self) -> &D {
        &self.projects
    }
}

/// The directory `path`, made with its parents when it is missing, and its
/// path without a link in it.
fn ensure_dir<F: Fs>(fs: &F, path: &Path) -> io::Result<(F::Dir, PathBuf)> {
    match reach(fs, path) {
        Ok(mut reached) => {
            let resolved = reached.path();
            let dir = reached.dirs.pop().ok_or(io::ErrorKind::NotFound)?;
            Ok((dir, resolved))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
                return Err(error);
            };
            let (parent, resolved) = ensure_dir(fs, parent)?;
            let name = Name::new(name)?;
            match fs.create_dir(&parent, &name, Permissions::new(0o755)) {
                Ok(()) => fs.sync_dir(&parent)?,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
            Ok((fs.open_dir(&parent, &name)?, resolved.join(name.as_path())))
        }
        Err(error) => Err(error),
    }
}

/// More links than any real path has: a cycle.
const LINKS: usize = 40;

/// The directory that will hold the state directory, made when missing, its
/// path without a link in it, and the state directory's name in it. A
/// location that is a link, also to a directory that does not exist yet, is
/// the directory the link names.
fn state_place<F: Fs>(fs: &F, location: &Path) -> io::Result<(F::Dir, PathBuf, Name)> {
    let mut location = location.to_path_buf();
    for _ in 0..LINKS {
        let (Some(parent), Some(name)) = (location.parent(), location.file_name()) else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the state directory cannot be the root of the filesystem",
            ));
        };
        let (dir, resolved) = ensure_dir(fs, parent)?;
        let name = Name::new(name)?;
        match fs.metadata(&dir, &name) {
            Ok(found) if found.kind == ObjectKind::Symlink => {
                location = resolved.join(fs.read_link(&dir, &name)?);
            }
            Ok(_) => return Ok((dir, resolved, name)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok((dir, resolved, name));
            }
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        "too many links to follow",
    ))
}

/// Open the state directory at `location` (`state::location`), making it and
/// what environments keep in it when they are missing.
///
/// # Errors
///
/// [`EnvError::State`] when group or others can write the directory, its
/// `store/` or its `generations/`, or have any bit on one of its private
/// directories (`E0509`); [`EnvError::Io`] when it cannot be reached or made.
pub fn open_state<F: Fs>(fs: &F, location: &Path) -> Result<State<F::Dir>, EnvError> {
    let (parent, resolved, name) = state_place(fs, location)?;
    let path = resolved.join(name.as_path());
    // `E0509` names the directory by its path, so its help is the `chmod`.
    let home = store::open_home(fs, &parent, &name)
        .map_err(|error| EnvError::State(error.under(&path)))?;
    let dir = fs.open_dir(&parent, &name)?;
    let private = |parent: &F::Dir, holder: &Path, name: &str| {
        store::private_dir(fs, parent, &Name::new(name)?)
            .map_err(|error| EnvError::State(error.under(holder)))
    };
    // A lock another user can open can be held against `apply` and `gc`
    // for ever.
    private(&dir, &path, "locks")?;
    let envs = private(&dir, &path, "envs")?;
    let roots = private(&dir, &path, "roots")?;
    let projects = private(&roots, &path.join("roots"), "projects")?;
    let roots = private(&roots, &path.join("roots"), "processes")?;
    Ok(State {
        path,
        home,
        envs,
        roots,
        projects,
    })
}

/// What `resolve` is told about this machine: its glibc, and which of the
/// libraries `lock` asks of a host one of the loader's directories holds.
/// A directory that cannot be read holds none.
///
/// Lazy (#864): skips opening `GNU_LIBRARY_DIRECTORIES` when no tool declares
/// `host_libraries`. Use [`host_facts_for`] to also skip probing `host.glibc()`
/// when the selected environment's tools declare no glibc floor.
pub fn host_facts<F: FsRead>(fs: &F, host: &Host, lock: &Lock) -> HostFacts {
    host_facts_filtered(fs, host, lock.tools.iter(), true)
}

/// [`host_facts`] scoped to the tools of one environment (`#864`), so a warm
/// `grip run` in an environment with only musl/static tools never probes glibc
/// or scans host library directories for tools belonging to other environments.
pub fn host_facts_for<F: FsRead>(
    fs: &F,
    host: &Host,
    manifest: &gripsack_manifest::model::Manifest,
    lock: &Lock,
    env: Option<&gripsack_manifest::names::EnvName>,
) -> HostFacts {
    let selected: std::collections::BTreeSet<&gripsack_manifest::names::ToolName> =
        gripsack_manifest::layers::tools(manifest, env)
            .into_iter()
            .map(|supplied| supplied.key)
            .collect();
    host_facts_filtered(
        fs,
        host,
        lock.tools
            .iter()
            .filter(|tool| selected.contains(&tool.name)),
        false,
    )
}

fn host_facts_filtered<'a, F: FsRead>(
    fs: &F,
    host: &Host,
    tools: impl Iterator<Item = &'a gripsack_manifest::lock::LockedTool> + Clone,
    always_glibc: bool,
) -> HostFacts {
    let needs_glibc = always_glibc || tools.clone().any(|tool| tool.platform.glibc.is_some());
    let needs_libs = tools
        .clone()
        .any(|tool| !tool.platform.host_libraries.is_empty());
    let libraries = if needs_libs {
        let directories: Vec<F::Dir> = host
            .library_directories()
            .iter()
            .filter_map(|directory| reach(fs, directory).ok()?.dirs.pop())
            .collect();
        let present = |library: &String| {
            Name::new(library.as_str()).is_ok_and(|name| {
                directories
                    .iter()
                    .any(|directory| fs.metadata(directory, &name).is_ok())
            })
        };
        tools
            .flat_map(|tool| &tool.platform.host_libraries)
            .filter(|library| present(library))
            .cloned()
            .collect()
    } else {
        std::collections::BTreeSet::new()
    };
    HostFacts {
        glibc: if needs_glibc { host.glibc() } else { None },
        libraries,
    }
}

/// What `sync` may use: the ports, the opened state directory, the locks of
/// `locks/`, the bounds of one download, and where the workspace is.
#[derive(Debug)]
pub struct SyncCaps<'a, F: Fs, N, P, L, S> {
    pub progress: crate::progress::Progress<'a>,
    /// The filesystem, from its root.
    pub fs: &'a F,
    /// Bounded HTTPS, for an object the store lacks.
    pub net: &'a N,
    /// Scratch files for decoder output.
    pub spool: &'a P,
    /// The locks of `$GRIPSACK_HOME/locks/`.
    pub locks: &'a L,
    /// `git`, for a `git:` tool the store lacks; `exec`, for `run` and
    /// `shell`.
    pub spawn: &'a S,
    /// The Conda helper, for a package the store lacks.
    pub helper: HelperProcess<'a>,
    /// The snapshot of the machine: `git` gets its `PATH` and `HOME`.
    pub host: &'a Host,
    /// The proxy and the certificates, for `git`.
    pub network: &'a NetSettings,
    /// The state directory, opened.
    pub state: &'a State<F::Dir>,
    /// The workspace's directory, without a link in it: a `path:` tool's
    /// tree is below it.
    pub workspace: &'a Path,
    /// The download mirrors a missing object is fetched through: the
    /// current generation's, or for `apply` those of the environment it
    /// applies (docs/spec/store.md, "Download mirrors").
    pub mirrors: &'a [Rule],
    /// The bounds of one download and of what it unpacks to.
    pub limits: FetchLimits,
    /// The time one download may take, retries included.
    pub time: Duration,
}

/// What `run` and `shell` may use beyond `sync`: the locks whose files are
/// the process roots, `$GRIPSACK_HOME/roots/processes/`.
#[derive(Debug)]
pub struct LaunchCaps<'a, F: Fs, N, P, L, S> {
    /// What preparing the environment uses, and `exec`.
    pub sync: SyncCaps<'a, F, N, P, L, S>,
    /// The locks on the files of `$GRIPSACK_HOME/roots/processes/`.
    pub roots: &'a L,
}

fn store_lock() -> io::Result<Name> {
    Ok(Name::new(STORE_LOCK)?)
}

/// `grip sync`: prepare the environment under the shared store lock, and
/// launch nothing.
///
/// # Errors
///
/// What [`prepare`] refuses, and [`EnvError::Io`] when the store lock cannot
/// be taken.
pub fn sync<F: Fs, N: Net, P: Spool, L: Locks, S: Spawn>(
    env: &ResolvedEnv,
    caps: &SyncCaps<'_, F, N, P, L, S>,
) -> Result<Prepared, EnvError> {
    let store = caps.locks.shared(&store_lock()?)?;
    let prepared = prepare(env, caps)?;
    // Under the store lock, so `gc` reads the root whole or not at all.
    if env.tool_paths {
        view::publish(&prepared, caps.workspace, caps.state, caps.fs)?;
    } else {
        roots::record(&prepared, caps.workspace, caps.state, caps.fs)?;
    }
    drop(store);
    Ok(prepared)
}

/// `grip run` and `grip shell`: steps 2 to 4 of the launch protocol. It
/// returns only the reason the command was not started; started, the command
/// is this process and holds the root's lock until it and its heirs exit.
///
/// # Errors
///
/// What [`prepare`] refuses; [`EnvError::Io`] when a lock cannot be taken or
/// the root cannot be written; [`EnvError::CommandNotFound`] and
/// [`EnvError::Exec`] when `exec` fails.
pub fn run<F: Fs, N: Net, P: Spool, L: Locks, S: Spawn>(
    env: &ResolvedEnv,
    command: Command,
    place: &Place<'_>,
    host: &Host,
    caps: &LaunchCaps<'_, F, N, P, L, S>,
) -> Result<Infallible, EnvError> {
    // Step 2: the store lock, shared, so that `gc` deletes nothing meanwhile.
    let store = caps.sync.locks.shared(&store_lock()?)?;
    let prepared = prepare(env, &caps.sync)?;
    // The workspace keeps its environment after the process ends.
    if env.tool_paths {
        view::publish(
            &prepared,
            caps.sync.workspace,
            caps.sync.state,
            caps.sync.fs,
        )?;
    } else {
        roots::record(
            &prepared,
            caps.sync.workspace,
            caps.sync.state,
            caps.sync.fs,
        )?;
    }
    // Step 3: the root names what is in use, and its lock says for how long.
    let root = roots::pin(&prepared, caps.sync.state, caps.sync.fs, caps.roots)?;
    // Step 4: from here the root alone keeps the objects.
    drop(store);
    let plan = launch_plan(&prepared, command, place, host);
    launch::launch(plan, &prepared, root, caps.sync.spawn, caps.roots)
}
