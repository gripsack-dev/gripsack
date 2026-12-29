//! Spec: docs/spec/deploy.md
//!
//! The state directory `$GRIPSACK_HOME`: where it is, and its `format`
//! (#480). The file holds `1`; it is written when the directory is made and
//! read by every command that opens the directory, so state another release
//! wrote is refused with `E0502` and nothing in it is changed (D8). The rest
//! of the layout is opened by `store::open_home`, `env::open_state` and
//! `deploy::layout`.
//!
//! [`read`] lists each generation and whether a rollback reaches it.
//! [`status`] needs only the current manifest. Both observe the phase and
//! `roots/displaced/` through `FsRead` under the shared lifecycle lock.

use crate::deploy::generation::Generation;
use crate::deploy::interpret::{self, Record};
use crate::deploy::{self, DeployError, Phase, stage};
use crate::port::{Fs, FsRead, Host, Locks, Name};
use crate::store::{Sha256, StoreError};
use crate::workspace;
use std::io;
use std::path::{Path, PathBuf};

/// The name of the marker.
pub const FORMAT: &str = "format";

/// Refined state-directory `format` schema version (`#906`): `1` or `2` (D-0116).
#[tauten::refined(value == 1 || value == 2)]
pub struct StateFormatVersion(u32);

/// What `format` holds by default, a line.
const VERSION: &str = "1";

/// Format written before any generation that carries a `mode: "whole"` slot
/// (D-0116, #736). Older 1.0–1.4 binaries refuse it upfront with `E0502`.
const VERSION_WHOLE: &str = "2";

/// What a state directory without `format` may hold and still be new: the
/// lock files' directory, which the adapter makes on the first lock, and a
/// marker whose write was cut short.
const BEFORE_FORMAT: [&str; 2] = ["locks", "format.new"];

/// Whether the state directory `dir` is one this release reads: its
/// `format` is `1` or `2`, or it has none and holds nothing yet (`Ok(false)`:
/// the caller that makes the directory writes it).
///
/// # Errors
///
/// `E0502` for a directory with another `format`, or with none and
/// legacy entries; `E0514` if 1.0 layout entries remain without `format`;
/// what the port refuses.
pub fn check<F: FsRead>(fs: &F, dir: &F::Dir) -> Result<bool, StoreError> {
    match fs.read(dir, &Name::new(FORMAT).map_err(io::Error::from)?) {
        Ok(bytes) => {
            let text = String::from_utf8_lossy(&bytes);
            let trimmed = text.trim_end_matches('\n');
            if trimmed
                .parse::<u32>()
                .ok()
                .and_then(StateFormatVersion::try_new)
                .is_some()
                && matches!(trimmed, VERSION | VERSION_WHOLE)
            {
                Ok(true)
            } else {
                Err(StoreError::Predates {
                    format: Some(text.trim().chars().take(40).collect()),
                })
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let entries = fs.read_dir(dir)?;
            if entries.iter().any(|name| {
                matches!(
                    name.as_os_str().as_encoded_bytes(),
                    b"store" | b"generations" | b"roots"
                )
            }) {
                return Err(StoreError::DamagedState);
            }
            let earlier = entries.iter().any(|name| {
                !BEFORE_FORMAT
                    .iter()
                    .any(|allowed| name.as_os_str() == *allowed)
            });
            if earlier {
                Err(StoreError::Predates { format: None })
            } else {
                Ok(false)
            }
        }
        Err(error) => Err(error.into()),
    }
}

/// [`check`], and write `format` into a directory that is new: under
/// another name, `0600`, synced, renamed, and the directory synced, so the
/// marker is whole or absent.
///
/// # Errors
///
/// What [`check`] refuses; what the port refuses.
pub fn mark<F: Fs>(fs: &F, dir: &F::Dir) -> Result<(), StoreError> {
    if !check(fs, dir)? {
        crate::deploy::commit::replace(fs, dir, FORMAT, format!("{VERSION}\n").as_bytes())?;
    }
    Ok(())
}

/// Atomically upgrade `$GRIPSACK_HOME/format` to `2` before writing any
/// generation that contains a `mode: "whole"` slot (D-0116, #736).
///
/// # Errors
///
/// What [`check`] refuses; what the port refuses.
pub fn upgrade_format_v2<F: Fs>(fs: &F, dir: &F::Dir) -> Result<(), StoreError> {
    let exists = check(fs, dir)?;
    if exists {
        let bytes = fs.read(dir, &Name::new(FORMAT).map_err(io::Error::from)?)?;
        let text = String::from_utf8_lossy(&bytes);
        if text.trim_end_matches('\n') == VERSION_WHOLE {
            return Ok(());
        }
    }
    crate::deploy::commit::replace(fs, dir, FORMAT, format!("{VERSION_WHOLE}\n").as_bytes())?;
    Ok(())
}

/// Where the state directory is: `$GRIPSACK_HOME`, else
/// `~/.local/share/gripsack`. A value that is not an absolute path is not
/// one; `None` when the environment names neither.
pub fn location(host: &Host) -> Option<PathBuf> {
    let absolute = |name: &str| {
        host.var(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    absolute("GRIPSACK_HOME")
        .or_else(|| absolute("HOME").map(|home| home.join(".local/share/gripsack")))
}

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
    let _lifecycle = locks.shared(&Name::new(deploy::LIFECYCLE).map_err(io::Error::from)?)?;
    let phase = deploy::phase(fs, &dir)?;
    let (current, left) = match phase {
        Phase::Settled { current } => (current, None),
        Phase::Converging { from, to } => (Some(to), Some(from)),
    };
    let mut generations = Vec::new();
    let mut manifest = None;
    let mut current_made = None;
    if let Some(dir) = optional(fs, &dir, "generations")? {
        let numbers = match view {
            View::Generations => deploy::commit::numbers(fs, &dir)?,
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
            let decoded = deploy::read_generation(fs, &dir, number);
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
                manifest = Some((number, generation));
            }
        }
    }
    let records = match optional(fs, &dir, "roots")? {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn host(variables: &[(&str, &str)]) -> Host {
        Host::new(
            variables
                .iter()
                .map(|(name, value)| (name.into(), value.into())),
            None,
            [],
        )
    }

    #[test]
    fn the_state_directory_is_named_or_under_the_home() {
        for (variables, want) in [
            (
                &[("HOME", "/home/u")][..],
                Some("/home/u/.local/share/gripsack"),
            ),
            (
                &[("HOME", "/home/u"), ("GRIPSACK_HOME", "/state")],
                Some("/state"),
            ),
            (
                &[("HOME", "/home/u"), ("GRIPSACK_HOME", "state")],
                Some("/home/u/.local/share/gripsack"),
            ),
            (&[("HOME", "relative")], None),
            (&[], None),
        ] {
            assert_eq!(location(&host(variables)), want.map(PathBuf::from));
        }
    }
}
