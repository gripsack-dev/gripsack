//! Spec: docs/spec/deploy.md
//!
//! The state directory as it is shown. [`read`] lists each generation and
//! whether a rollback reaches it. [`status`] needs only the current manifest.
//! Both observe the phase and `roots/displaced/` through `FsRead` under the
//! shared lifecycle lock.

use super::generation::Generation;
use super::interpret::{self, Record};
use super::origins::Origins;
use super::{DeployError, Phase, stage};
use crate::port::{FsRead, Locks, Name};
use crate::state::check;
use crate::store::Sha256;
use crate::workspace;
use std::io;
use std::path::{Path, PathBuf};

/// Whether a rollback can reach a generation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reach {
    /// Every object it names is in the store.
    Whole,
    /// The first object it names that the store does not hold: a rollback
    /// is refused with `E0508`.
    Missing(Sha256),
    /// Its manifest cannot be read (`E0602`).
    Unreadable(String),
}

/// One generation as `grip generations` lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub number: u64,
    /// Its environment; `None` is the default. `None` too when the manifest
    /// cannot be read.
    pub env: Option<String>,
    /// When its manifest was written, in seconds since the epoch, where the
    /// filesystem keeps a time.
    pub made: Option<i64>,
    /// `current` names it.
    pub current: bool,
    /// A convergence that is not finished is leaving it (`pending`).
    pub left: bool,
    pub reach: Reach,
}

/// The state directory as `generations` and `status` show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Overview {
    /// The state directory.
    pub path: PathBuf,
    /// Where it is between two generations.
    pub phase: Phase,
    /// Every generation, ascending, for [`read`]; empty for [`status`].
    pub generations: Vec<Listed>,
    /// Modification time of the current manifest, where available.
    pub current_made: Option<i64>,
    /// The manifest of the generation `current` names, when it can be read.
    pub current: Option<(u64, Generation)>,
    /// The records of `roots/displaced/`, in the order of their names.
    pub records: Vec<Record>,
}

impl Overview {
    /// The generation of `number`, if it is listed.
    pub fn listed(&self, number: u64) -> Option<&Listed> {
        self.generations
            .iter()
            .find(|listed| listed.number == number)
    }
}

/// The directory `text` of `parent`, `None` when there is none.
fn optional<F: FsRead>(fs: &F, parent: &F::Dir, text: &str) -> io::Result<Option<F::Dir>> {
    match fs.open_dir(parent, &Name::new(text)?) {
        Ok(dir) => Ok(Some(dir)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Read the state directory at `location` under the lifecycle lock held
/// shared, so that no apply, rollback or gc changes it meanwhile: the
/// phase, every generation with its environment, its time and whether a
/// rollback reaches it, the current manifest, and the records of
/// `roots/displaced/`. `None` when there is no state directory, or one with
/// nothing in it yet. Nothing is written: the only port that could is the
/// lock's, which may make `locks/`.
///
/// # Errors
///
/// `E0502` for state another release wrote; `E0509` when the phase or a
/// directory cannot be read.
pub fn read<F: FsRead, L: Locks>(
    fs: &F,
    location: &Path,
    locks: &L,
) -> Result<Option<Overview>, DeployError> {
    snapshot(fs, location, locks, View::Generations)
}

/// The current generation and displaced records, without the history or
/// rollback checks. The phase may name a target before `current` exists.
///
/// # Errors
///
/// As for [`read`], for the directories and phase that status observes.
pub fn status<F: FsRead, L: Locks>(
    fs: &F,
    location: &Path,
    locks: &L,
) -> Result<Option<Overview>, DeployError> {
    snapshot(fs, location, locks, View::Status)
}

#[derive(Clone, Copy)]
enum View {
    Generations,
    Status,
}

fn snapshot<F: FsRead, L: Locks>(
    fs: &F,
    location: &Path,
    locks: &L,
    view: View,
) -> Result<Option<Overview>, DeployError> {
    let (dir, path) = match workspace::reach(fs, location) {
        Ok(mut reached) => match reached.dirs.pop() {
            Some(dir) => (dir, reached.path()),
            None => return Ok(None),
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if !check(fs, &dir)? {
        return Ok(None);
    }
    let _lifecycle = locks.shared(&Name::new(super::LIFECYCLE).map_err(io::Error::from)?)?;
    let phase = super::phase(fs, &dir)?;
    let (current, left) = match phase {
        Phase::Settled { current } => (current, None),
        Phase::Converging { from, to } => (Some(to), Some(from)),
    };
    let mut generations = Vec::new();
    let mut manifest = None;
    let mut current_made = None;
    let state = dir;
    if let Some(dir) = optional(fs, &state, "generations")? {
        let numbers = match view {
            View::Generations => super::commit::numbers(fs, &dir)?,
            View::Status => current.into_iter().collect(),
        };
        for number in numbers {
            let made = Name::new(number.to_string())
                .map_err(io::Error::from)
                .and_then(|name| fs.open_dir(&dir, &name))
                .and_then(|generation| {
                    fs.metadata(
                        &generation,
                        &Name::new(stage::MANIFEST).map_err(io::Error::from)?,
                    )
                })
                .ok()
                .and_then(|meta| meta.modified);
            let decoded = super::read_generation(fs, &dir, number);
            if let View::Generations = view {
                let (env, reach) = match &decoded {
                    Ok(generation) => {
                        let reach = match stage::missing(fs, &path, generation)? {
                            None => Reach::Whole,
                            Some(object) => Reach::Missing(object),
                        };
                        (generation.env.clone(), reach)
                    }
                    Err(error) => (None, Reach::Unreadable(error.to_string())),
                };
                generations.push(Listed {
                    number,
                    env,
                    made,
                    current: current == Some(number),
                    left: left.is_some_and(|from| from == number),
                    reach,
                });
            }
            if current == Some(number)
                && let Ok(generation) = decoded
            {
                current_made = made;
                let origins = Origins::of(fs, &state, [&generation])?;
                manifest = Some((number, origins.joined(generation)));
            }
        }
    }
    let records = match optional(fs, &state, "roots")? {
        Some(roots) => match optional(fs, &roots, "displaced")? {
            Some(displaced) => interpret::records(fs, &displaced)?,
            None => Vec::new(),
        },
        None => Vec::new(),
    };
    Ok(Some(Overview {
        path,
        phase,
        generations,
        current: manifest,
        current_made,
        records,
    }))
}
