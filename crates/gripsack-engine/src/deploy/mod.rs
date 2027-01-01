//! Spec: docs/spec/deploy.md
//!
//! Stage, commit and converge: the driver of `kernel::deploy` and
//! `kernel::converge`. `apply`, `rollback` and recovery are the same three
//! steps. The phase is on disk (`current`, `pending`), so a process that
//! starts after a crash knows where it is; within one process the tokens
//! [`Settled`], [`Staged`] and [`Converging`] can only be had in order.
//!
//! The engine decides nothing about a destination: stage observes and asks
//! `deploy::decide` whether consent is needed, and converge performs exactly
//! the commands `converge::step` returns ([`interpret`]).
pub mod commit;
pub mod generation;
pub mod hooks;
pub mod inputs;
pub mod interpret;
pub mod keys;
pub mod observe;
pub mod origins;
pub mod overview;
pub mod release;
pub mod retained;
pub mod stage;

use crate::fetch::mirrors;
use crate::port::{Fs, FsRead, Host, Locks, Name, Spawn};
use crate::progress::Task;
use crate::state::home::State;
use crate::store::{self, Sha256, StoreError};
use crate::workspace;
use generation::Generation;
use origins::Origins;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

pub use commit::{Phase, phase};
pub use release::{Unreleasable, release};
pub use stage::{
    Consent, Drifted, Planned, Preview, StageOutcome, listing, preview, stage, stage_observed,
};

/// The name of the lifecycle lock under `locks/`.
pub const LIFECYCLE: &str = "lifecycle";

/// What deployment reaches the world through.
#[derive(Debug)]
pub struct DeployCaps<'a, F: Fs, S> {
    /// The filesystem, from its root.
    pub fs: &'a F,
    /// The hooks.
    pub spawn: &'a S,
    /// The state directory, opened.
    pub state: &'a State<F::Dir>,
    /// The machine: `$HOME` and what a hook is given.
    pub host: &'a Host,
    /// `$HOME`, absolute.
    pub home: &'a Path,
    /// The workspace, without a link in its path: nothing is deployed into it.
    pub workspace: &'a Path,
}

/// Why a path does not make way (`E0518`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InTheWay {
    /// Its origin would return; `--take-over` keeps that in the state
    /// directory instead.
    Origin,
    /// A file of the user's, an edit, or a file that held a block.
    Theirs,
    /// The two may or may not be the same directory.
    Spelling,
}

/// Why a file is not patched (`E0519`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unpatched {
    /// It is no document of its format, or a key has no place in it.
    Document(String),
    /// A link, a directory or a special file is there.
    NotAFile,
    /// The path comes from, or goes to, another way of deploying a file.
    Mode { from: String, to: String },
}

/// Why a deployment stopped. [`DeployError::code`] is the diagnostic's code.
#[derive(Debug)]
pub enum DeployError {
    /// `E0503`.
    NoSuchGeneration(u64),
    /// `E0503`: a plain `rollback` with no generation before the current one.
    NoEarlierGeneration,
    /// `E0504`: a destination's block cannot be placed.
    MalformedBlock(String),
    /// `E0506`: a directory or a special file stands at a destination.
    NotAFile(String),
    /// `E0507`: a destination's directory is inside the workspace or the
    /// state directory.
    Inside(String),
    /// `E0508`: a generation names an object the store does not hold.
    MissingObject { generation: u64, object: Sha256 },
    /// `E0513`: a hook's program is not an executable file of this machine.
    NoInterpreter { hook: String, program: String },
    /// `E0516`: an external link names itself or the state directory.
    ExternalTarget {
        destination: String,
        target: String,
        why: &'static str,
    },
    /// `E0518`: `path` stays where a directory above `destination`, or
    /// `destination` itself, has to be (`DEP-52`).
    Blocked {
        path: String,
        destination: String,
        why: InTheWay,
    },
    /// `E0519`: the file at a destination of `patch` cannot be patched.
    Unpatched { destination: String, why: Unpatched },
    /// `E0709`: `grip release` cannot leave this path as it is.
    Unreleasable {
        destination: String,
        why: Unreleasable,
    },
    /// `E0303`: a whole-directory source tree contains an absolute, escaping,
    /// unresolvable, or cyclic symlink (`#612`).
    UnsafeWholeTree { source: String, why: String },
    /// `E0106`: a whole-directory source tree contains a nondisplayable path (`#612`).
    InvalidWholePath { source: String, why: String },
    /// `E0214`: a command launcher's program is missing/non-executable or a
    /// referenced path is missing or escapes its tool tree (`#611`).
    Launcher { command: String, why: String },
    /// `E0126`: a `{ tool, as = "copy" }` entry has no matching source or yields no files (`#711`).
    ToolCopySource { tool: String, why: String },
    /// `E0129`: two paths inside a `{ tool, as = "copy" }` tree differ only in ASCII case (`#711`).
    ToolCopyClash {
        tool: String,
        first: String,
        second: String,
    },
    /// `E0126`: the file of a `patch` holds no keys in its format (#948).
    PatchSource { path: String, why: String },
    /// `E0126`: a typed `[env]` tool path glob failed to match one entry, or a
    /// resolved list member contains `:` (`#539`).
    EnvValue { var: String, why: String },
    /// `E0509`.
    State(StoreError),
    /// Converge stopped: `pending` stands and the next command recovers.
    Halted(&'static str),
    /// `E0901`: an internal invariant failed; this is a bug in grip.
    Internal(String),
    /// `E0509`: an effect failed.
    Io(io::Error),
}

impl DeployError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::NoSuchGeneration(_) | Self::NoEarlierGeneration => "E0503",
            Self::MalformedBlock(_) => "E0504",
            Self::NotAFile(_) => "E0506",
            Self::Inside(_) => "E0507",
            Self::MissingObject { .. } => "E0508",
            Self::NoInterpreter { .. } => "E0513",
            Self::ExternalTarget { .. } => "E0516",
            Self::Blocked { .. } => "E0518",
            Self::Unpatched { .. } => "E0519",
            Self::Unreleasable { .. } => "E0709",
            Self::UnsafeWholeTree { .. } => "E0303",
            Self::InvalidWholePath { .. } => "E0106",
            Self::Launcher { .. } => "E0214",
            Self::ToolCopySource { .. } | Self::PatchSource { .. } | Self::EnvValue { .. } => {
                "E0126"
            }
            Self::ToolCopyClash { .. } => "E0129",
            Self::State(error) => error.code().unwrap_or("E0509"),
            Self::Internal(_) => "E0901",
            Self::Halted(_) | Self::Io(_) => "E0509",
        }
    }

    /// The underlying failure of an effect, for a caller that tells a crash
    /// from a refusal.
    pub fn io(&self) -> Option<&io::Error> {
        match self {
            Self::Io(error) => Some(error),
            Self::State(StoreError::Io(error)) => Some(error),
            _ => None,
        }
    }
}

impl fmt::Display for DeployError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSuchGeneration(number) => write!(f, "generation {number} does not exist"),
            Self::NoEarlierGeneration => {
                write!(f, "there is no earlier generation to roll back to")
            }
            Self::MalformedBlock(destination) => write!(
                f,
                "the Gripsack block of `{destination}` is malformed: its markers cannot be placed"
            ),
            Self::Unpatched { destination, why } => match why {
                Unpatched::Document(why) => {
                    write!(f, "the file at `{destination}` cannot be patched: {why}")
                }
                Unpatched::NotAFile => write!(
                    f,
                    "`{destination}` cannot be patched: a link, a directory or a special file is there"
                ),
                Unpatched::Mode { from, to } => write!(
                    f,
                    "`{destination}` cannot go from `{from}` to `{to}` in one step"
                ),
            },
            Self::Unreleasable { destination, why } => write!(
                f,
                "`{destination}` cannot be released: it is {}",
                match why {
                    Unreleasable::Command => "a command of a tool",
                    Unreleasable::Directory => "a link to a directory",
                }
            ),
            Self::PatchSource { path, why } => {
                write!(f, "`{path}` cannot be used as a patch: {why}")
            }
            Self::NotAFile(destination) => write!(
                f,
                "a directory or a special file stands at `{destination}`; it cannot be installed over as requested"
            ),
            Self::Inside(destination) => write!(
                f,
                "the directory of `{destination}` is inside the workspace or the state directory"
            ),
            Self::MissingObject { generation, object } => write!(
                f,
                "generation {generation} names the object {object}, which the store does not hold"
            ),
            Self::NoInterpreter { hook, program } => write!(
                f,
                "hook `{hook}` runs `{program}`, and this machine has no executable file there"
            ),
            Self::ExternalTarget {
                destination,
                target,
                why,
            } => write!(f, "`{destination}` cannot be a link to `{target}`: {why}"),
            Self::Blocked {
                path,
                destination,
                why,
            } => {
                write!(f, "`{path}` is in the way of `{destination}`: ")?;
                f.write_str(match why {
                    InTheWay::Origin => "what stood there before gripsack would return",
                    InTheWay::Theirs => "what is there is not gripsack's to remove",
                    InTheWay::Spelling => "they spell one directory with different case",
                })
            }
            Self::UnsafeWholeTree { source, why } => {
                write!(f, "whole-directory source `{source}` is unsafe: {why}")
            }
            Self::InvalidWholePath { source, why } => {
                write!(
                    f,
                    "whole-directory source `{source}` has an invalid path: {why}"
                )
            }
            Self::Launcher { command, why } => write!(f, "launcher `{command}`: {why}"),
            Self::ToolCopySource { tool, why } => write!(f, "tool `{tool}` copy source: {why}"),
            Self::EnvValue { var, why } => write!(f, "variable `{var}`: {why}"),
            Self::ToolCopyClash {
                tool,
                first,
                second,
            } => write!(
                f,
                "tool `{tool}` has `{first}` and `{second}`, which differ only in case and are one destination"
            ),
            Self::State(error) => error.fmt(f),
            Self::Halted(why) => write!(f, "converge stopped: {why}"),
            Self::Internal(why) => write!(f, "internal invariant failed: {why}"),
            Self::Io(error) => write!(f, "io: {error}"),
        }
    }
}

impl std::error::Error for DeployError {}

impl From<io::Error> for DeployError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<StoreError> for DeployError {
    fn from(error: StoreError) -> Self {
        match error {
            StoreError::Io(error) => Self::Io(error),
            other => Self::State(other),
        }
    }
}

/// The exclusive lifecycle lock, held while the phase may change.
#[derive(Debug)]
pub struct Lifecycle<G>(G);

/// Take the lifecycle lock of `locks/`, exclusive.
///
/// # Errors
///
/// What the lock refuses.
pub fn lifecycle<L: Locks>(locks: &L) -> io::Result<Lifecycle<L::Guard>> {
    Ok(Lifecycle(locks.exclusive(&Name::new(LIFECYCLE)?)?))
}

/// Settled on `current`: no convergence is pending.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settled {
    current: Option<u64>,
}

impl Settled {
    /// The generation `current` names.
    pub fn current(&self) -> Option<u64> {
        self.current
    }
}

/// `generations/N` is written; `current` still names the old one.
#[derive(Debug, PartialEq, Eq)]
pub struct Staged {
    from: Option<u64>,
    to: u64,
    captures: Vec<retained::Request>,
    entering: origins::Entering,
}

impl Staged {
    pub fn number(&self) -> u64 {
        self.to
    }
}

/// `pending` names the generation being left (`0` for none) and `current`
/// the one being entered.
#[derive(Debug, PartialEq, Eq)]
pub struct Converging {
    from: u64,
    to: u64,
    /// True when recovered from an existing `pending` marker on disk (`#860`).
    recovered: bool,
}

/// One warning of a convergence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Warning {
    /// `W0510`: an object nobody expected came out and is kept.
    Displaced { destination: String, copy: PathBuf },
    /// `W0512`: what stood there before Gripsack could not be put back, and
    /// is kept.
    Unrestored { destination: String, copy: PathBuf },
    /// What `--take-over` replaced at a path that was managed already: an
    /// edit, which no unmanaging puts back.
    TakenOver { destination: String, copy: PathBuf },
    /// `W0511`: the destination's filesystem has no atomic exchange.
    NoExchange { destination: String },
    /// The destination's filesystem keeps no permission bits: its bytes
    /// alone are compared (#416).
    NoBits { directory: PathBuf },
    /// Exact visible path and private archive for a completed directory Keep.
    Visible { path: PathBuf, archive: PathBuf },
}

/// A destination converge left as it found it, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Left {
    /// A foreign object stands there.
    Drift(String),
    /// It changed under every attempt.
    Raced(String),
}

/// What kind of object converge put back at a destination (#817).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestoredKind {
    /// A regular file.
    File,
    /// A symbolic link, with its target as text from the kept object.
    Link(PathBuf),
}

/// One destination where converge put its origin back (#817).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Restored {
    pub destination: String,
    pub kind: RestoredKind,
}

/// What a convergence did that the user is told.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConvergeReport {
    pub warnings: Vec<Warning>,
    pub left: Vec<Left>,
    pub restored: Vec<Restored>,
}

/// The state directory as deployment uses it, opened.
#[derive(Debug)]
pub struct Layout<D> {
    /// Its path, without a link.
    pub path: PathBuf,
    pub dir: D,
    pub generations: D,
    /// `roots/displaced/`.
    pub displaced: D,
    /// Owner-private public-path receipts.
    pub captures: D,
    /// `hooks/`.
    pub hooks: D,
}

/// Open what deployment keeps in the state directory, making what is
/// missing with its mode.
///
/// # Errors
///
/// `E0509` when a directory has lost its mode or cannot be made.
pub fn layout<F: Fs>(fs: &F, state: &State<F::Dir>) -> Result<Layout<F::Dir>, DeployError> {
    let path = state.path().to_path_buf();
    let mut reached = workspace::reach(fs, &path)?;
    let dir = reached
        .dirs
        .pop()
        .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
    let name = |text: &str| Name::new(text).map_err(io::Error::from);
    let generations = fs.open_dir(&dir, &name("generations")?)?;
    let private = |parent: &F::Dir, holder: &Path, text: &str| {
        store::private_dir(fs, parent, &name(text)?).map_err(|error| error.under(holder))
    };
    let roots = private(&dir, &path, "roots")?;
    let displaced = private(&roots, &path.join("roots"), "displaced")?;
    let captures = private(&dir, &path, retained::DIRECTORY)?;
    let hooks = private(&dir, &path, "hooks")?;
    Ok(Layout {
        path,
        dir,
        generations,
        displaced,
        captures,
        hooks,
    })
}

/// The manifest of generation `number`.
///
/// # Errors
///
/// `E0503` when the generation does not exist; `E0509` when its manifest
/// cannot be read.
pub fn read_generation<F: FsRead>(
    fs: &F,
    generations: &F::Dir,
    number: u64,
) -> Result<Generation, DeployError> {
    let dir = match fs.open_dir(
        generations,
        &Name::new(number.to_string()).map_err(io::Error::from)?,
    ) {
        Ok(dir) => dir,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(DeployError::NoSuchGeneration(number));
        }
        Err(error) => return Err(error.into()),
    };
    let bytes = fs.read(&dir, &Name::new(stage::MANIFEST).map_err(io::Error::from)?)?;
    Ok(Generation::decode(&bytes)?)
}

/// Converge if a convergence is pending: the first thing every command that
/// takes the lifecycle lock does.
///
/// # Errors
///
/// What [`converge`] refuses.
pub fn recover<F: Fs, S: Spawn, G, L: Locks>(
    _lifecycle: &Lifecycle<G>,
    locks: &L,
    caps: &DeployCaps<'_, F, S>,
) -> Result<(Settled, ConvergeReport), DeployError> {
    let layout = layout(caps.fs, caps.state)?;
    let recovered = match phase(caps.fs, &layout.dir)? {
        Phase::Settled { current } => (Settled { current }, ConvergeReport::default()),
        Phase::Converging { from, to } => {
            if from == 0 && commit::current(caps.fs, &layout.dir)?.is_none() {
                commit::point(caps.fs, &layout.dir, to)?;
            }
            converge(
                Converging {
                    from,
                    to,
                    recovered: true,
                },
                caps,
            )?
        }
    };
    // What a killed stage or `Keep` left under `staging/`, a copy of a
    // user's file included, goes now: under the store lock held
    // exclusively, no process is staging (`DEP-18`, D-0076).
    let home = caps.state.home();
    if store::object::leftovers(home, caps.fs)? {
        let store = locks.exclusive(&Name::new(store::STORE_LOCK).map_err(io::Error::from)?)?;
        store::object::sweep(home, caps.fs, &[&layout.generations, caps.state.envs()])?;
        drop(store);
    }
    Ok(recovered)
}

/// Make `$HOME` match `current`, one command of the kernel's machine at a
/// time, and remove `pending`.
///
/// # Errors
///
/// `E0509` when an effect failed or the machine refused: `pending` stands and
/// the next command converges again.
pub fn converge<F: Fs, S: Spawn>(
    converging: Converging,
    caps: &DeployCaps<'_, F, S>,
) -> Result<(Settled, ConvergeReport), DeployError> {
    converge_observed(converging, caps, Task::default())
}

/// [`converge`], timing each command under its destination's kind
/// (`--verbose`).
///
/// # Errors
///
/// What [`converge`] refuses.
pub fn converge_observed<F: Fs, S: Spawn>(
    converging: Converging,
    caps: &DeployCaps<'_, F, S>,
    task: Task<'_>,
) -> Result<(Settled, ConvergeReport), DeployError> {
    let layout = layout(caps.fs, caps.state)?;
    let from = match converging.from {
        0 => None,
        number => Some(read_generation(caps.fs, &layout.generations, number)?),
    };
    let to = read_generation(caps.fs, &layout.generations, converging.to)?;
    let report = interpret::run(
        caps,
        &layout,
        from.as_ref(),
        &to,
        converging.to,
        converging.recovered,
        task,
    )?;
    Ok((
        Settled {
            current: Some(converging.to),
        },
        report,
    ))
}

/// Switch to an existing generation, `to`, or the one before `current`.
///
/// # Errors
///
/// `E0503` when there is no such generation, or none before `current`; `E0508` when it names an
/// object the store does not hold, before anything is switched.
pub fn rollback<F: Fs, S>(
    settled: &Settled,
    to: Option<u64>,
    caps: &DeployCaps<'_, F, S>,
) -> Result<Converging, DeployError> {
    let layout = layout(caps.fs, caps.state)?;
    let numbers = commit::numbers(caps.fs, &layout.generations)?;
    let target = match to {
        Some(number) => number,
        None => {
            let current = settled.current.unwrap_or(0);
            numbers
                .iter()
                .copied()
                .filter(|number| *number < current)
                .max()
                .ok_or(DeployError::NoEarlierGeneration)?
        }
    };
    if !numbers.contains(&target) {
        return Err(DeployError::NoSuchGeneration(target));
    }
    let from = match settled.current {
        Some(number) => Some(read_generation(caps.fs, &layout.generations, number)?),
        None => None,
    };
    let generation = read_generation(caps.fs, &layout.generations, target)?;
    stage::present(caps.fs, caps.state, &generation, target)?;
    let entering = stage::reentering(caps, &layout, from.as_ref(), &generation)?;
    crate::state::upgrade_format(caps.fs, &layout.dir)?;
    commit::switch(caps.fs, &layout, settled.current, target, entering)
}

/// What an apply did.
#[derive(Debug, PartialEq, Eq)]
pub enum Applied {
    /// The manifest equals the current one and every destination is `met`:
    /// nothing was written (`T7`).
    Unchanged(Settled),
    /// The manifest equals the current one, no destination writes, and at
    /// least one is drifted: nothing was written, no hook records were
    /// forgotten, and the drift is reported (#805, D-0113).
    Drifted {
        settled: Settled,
        report: ConvergeReport,
    },
    /// A generation was staged and entered, or an equal one repaired.
    Converged {
        settled: Settled,
        report: ConvergeReport,
        /// The generation that was staged, if one was.
        staged: Option<u64>,
    },
    /// Foreign objects stand where nothing consented: `E0501`, and nothing
    /// outside the state directory changed.
    Refused(Vec<Drifted>),
}

/// Stage, commit and converge the generation `planned` asks for. The hooks
/// are the caller's: they run after this returns `Settled`.
///
/// # Errors
///
/// What [`stage`], the commit and [`converge`] refuse.
pub fn apply<F: Fs, S: Spawn>(
    settled: &Settled,
    planned: Planned,
    consent: &Consent,
    caps: &DeployCaps<'_, F, S>,
) -> Result<Applied, DeployError> {
    apply_observed(settled, planned, consent, caps, Task::default())
}

/// [`apply`], reporting where its time goes under `--verbose`: observing
/// destinations, admitting objects, writing and committing the generation,
/// and converging each kind of destination. Observation only.
///
/// # Errors
///
/// What [`apply`] refuses.
pub fn apply_observed<F: Fs, S: Spawn>(
    settled: &Settled,
    planned: Planned,
    consent: &Consent,
    caps: &DeployCaps<'_, F, S>,
    task: Task<'_>,
) -> Result<Applied, DeployError> {
    match stage_observed(settled, planned, consent, caps, task)? {
        StageOutcome::Unchanged(settled) => Ok(Applied::Unchanged(settled)),
        StageOutcome::Drifted { settled, left } => Ok(Applied::Drifted {
            settled,
            report: ConvergeReport {
                left,
                ..ConvergeReport::default()
            },
        }),
        StageOutcome::Refused(drifted) => Ok(Applied::Refused(drifted)),
        StageOutcome::Repair(converging) => {
            let (settled, report) = converge_observed(converging, caps, task)?;
            Ok(Applied::Converged {
                settled,
                report,
                staged: None,
            })
        }
        StageOutcome::Staged(staged) => {
            let number = staged.number();
            let converging = task.during("deploy commit", || {
                let layout = layout(caps.fs, caps.state)?;
                commit::commit(staged, caps.fs, &layout)
            })?;
            let (settled, report) = converge_observed(converging, caps, task)?;
            Ok(Applied::Converged {
                settled,
                report,
                staged: Some(number),
            })
        }
    }
}

/// The generation `current` names, or the one a pending convergence goes
/// to, read without writing anything: what `plan` compares with, and the
/// environment `plan` and `apply` deploy when none is named. `None` when
/// there is no state directory or no generation.
///
/// # Errors
///
/// `E0502` when another release wrote the state directory; `E0509` when it
/// or the manifest cannot be read.
pub fn current<F: FsRead>(fs: &F, state: &Path) -> Result<Option<(u64, Generation)>, DeployError> {
    let dir = match workspace::reach(fs, state) {
        Ok(mut reached) => match reached.dirs.pop() {
            Some(dir) => dir,
            None => return Ok(None),
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    crate::state::check(fs, &dir)?;
    let number = match phase(fs, &dir)? {
        Phase::Settled { current: None } => return Ok(None),
        Phase::Settled {
            current: Some(number),
        }
        | Phase::Converging { to: number, .. } => number,
    };
    let generations = fs.open_dir(&dir, &Name::new("generations").map_err(io::Error::from)?)?;
    let generation = read_generation(fs, &generations, number)?;
    let origins = Origins::of(fs, &dir, [&generation])?;
    Ok(Some((number, origins.joined(generation))))
}

/// The mirrors of this machine: those of the home's current generation, or
/// of the generation a pending convergence goes to. None without a state
/// directory or a generation. Read without writing anything.
///
/// # Errors
///
/// `E0509` when the state directory or the manifest cannot be read.
pub fn machine_mirrors<F: FsRead>(
    fs: &F,
    state: &Path,
) -> Result<Vec<gripsack_kernel::mirror::Rule>, DeployError> {
    Ok(match current(fs, state)? {
        Some((_, generation)) => mirrors::rules(
            generation
                .mirrors
                .iter()
                .map(|(from, to)| (from.as_str(), to.as_str())),
        ),
        None => Vec::new(),
    })
}
