//! Spec: docs/spec/store.md
//!
//! `grip doctor`: the state directory checked as it is, through `FsRead`
//! alone, under the lifecycle and store locks held shared ([`verify`]).
//!
//! - The `format` marker (`E0502`) and the modes of its directories
//!   (D-0074, `E0509`): the shared ones written by nobody but their owner,
//!   the private ones closed to everyone else.
//! - Every generation's manifest (`E0602`) and every object it names
//!   (`E0508`); every record of `roots/displaced/` and its object, which is
//!   the only copy of a file of the user's (`E0508`); the other root files
//!   (`E0603`) and the objects they name that the store lacks, which the next
//!   `sync` fetches again.
//! - What a killed process left: entries of `staging/`, `.staged-N` names
//!   beside the objects, cut-short `*.new` writes, and a destination's
//!   temporary beside it. The next recovery, `gc` or converge removes or
//!   examines each; doctor only says where they are.
//! - With `--store`, every object hashed again (`E0601`): an object is named
//!   by its tree digest, a Package object by its archive and compared with
//!   the tree the prefix that uses it records (D-0007), and a recorded Conda
//!   prefix (excluding `conda-meta/gripsack-tree`) against
//!   `conda-meta/gripsack-tree` (`#709`). Unrecorded pre-1.7 prefixes are
//!   counted and not hashed.
//!
//! [`repair()`] is `doctor --repair`, the one form that writes: under both
//! locks held exclusively it checks again and removes each corrupt object
//! the way `gc` does, by a rename into `staging/` and the sweep. An object a
//! record or a generation's `displaced` names is kept: it is the only copy
//! of a file of the user's, damaged or not.
mod generations;
mod hash;
mod repair;
mod scan;

pub use generations::lookup;
pub use repair::repair;

use self::generations::generations;
use self::hash::hash;
use self::scan::{leftovers, modes, objects, origins, roots};
use crate::deploy::generation::Generation;
use crate::deploy::interpret::Record;
use crate::deploy::origins::Origins;
use crate::deploy::{self, DeployError};
use crate::port::{FsRead, Locks, Name, Permissions};
use crate::store::{Area, STORE_LOCK, Sha256};
use crate::workspace;
use gripsack_kernel::repair::ExchangeRefusal;
use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};

/// What `grip doctor` found wrong. Each is a diagnostic of its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Finding {
    /// `E0509`: a directory that others may write (`shared`) or enter.
    Mode {
        /// Below the state directory; empty for the directory itself.
        dir: PathBuf,
        mode: Permissions,
        shared: bool,
    },
    /// `E0602`: a generation's manifest cannot be read.
    Manifest { generation: u64, why: String },
    /// `E0508`: a generation names an object the store does not hold.
    Missing { generation: u64, object: Sha256 },
    /// An `editable:` slot points outside the store to a live workspace source.
    MissingSource { generation: u64, path: PathBuf },
    /// `E0508`: a record of `roots/displaced/` names an object the store does
    /// not hold: the file it kept is lost.
    Lost { destination: String, object: Sha256 },
    /// `E0603`: a root file cannot be read.
    Root { path: PathBuf, why: String },
    /// `E0601`: an object does not hash to what it is named by.
    Corrupt {
        object: Sha256,
        area: Area,
        actual: Sha256,
    },
    /// `E0601`: a recorded Conda prefix differs from `conda-meta/gripsack-tree`,
    /// or its tree record file is unreadable/malformed (`#709`).
    CorruptPrefix {
        object: Sha256,
        expected: Option<Sha256>,
        actual: Sha256,
    },
}

/// What a killed process left, and who removes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Left {
    /// Under `staging/`, or a `.staged-N` name beside the objects: the next
    /// recovery or `gc` removes it.
    Staging(PathBuf),
    /// A write cut short (`NAME.new`, `NAME.newN`): the next write of the
    /// same file replaces it, or `gc` removes it.
    Unfinished(PathBuf),
    /// An unverified public sibling, never cleaned by repair.
    Beside { destination: String, path: PathBuf },
    /// A journaled working, planned or retained path.
    Retained { path: PathBuf, detail: String },
}

/// Why the target of a current external link was not found (#613).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dangles {
    /// A component of the path is missing or is not a directory.
    Absent,
    /// More links than any real path has.
    Loop,
    /// It could not be looked up, so it may or may not be there.
    Unverifiable(String),
}

/// `W0517`: an external link of the current generation whose target is
/// not found. An advisory: it is no finding, fails nothing and `--repair`
/// does nothing about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dangling {
    pub destination: String,
    pub target: String,
    pub why: Dangles,
}

/// A root file that names objects the store does not hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unheld {
    pub root: PathBuf,
    pub objects: Vec<Sha256>,
}

/// Everything `grip doctor` found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Checkup {
    /// The state directory.
    pub path: PathBuf,
    pub findings: Vec<Finding>,
    pub left: Vec<Left>,
    /// Roots of projects, environments and processes that name objects the
    /// store lacks: the next `sync` of the workspace fetches them again.
    pub unheld: Vec<Unheld>,
    pub generations: usize,
    /// Generation numbers present under `generations/`, ascending (`#489`).
    pub generation_numbers: Vec<u64>,
    /// The current generation number, if settled or converging (`#489`).
    pub current_generation: Option<u64>,
    pub records: usize,
    /// Objects hashed again (`--store`).
    pub hashed: usize,
    /// Recorded Conda prefixes hashed and verified (`--store`, `#709`).
    pub prefixes_verified: usize,
    /// Unrecorded pre-1.7 Conda prefixes without `conda-meta/gripsack-tree`,
    /// which are not hashed.
    pub prefixes: usize,
    /// External links of the current generation whose target is not found
    /// (`W0517`, #613).
    pub dangling: Vec<Dangling>,
}

impl Checkup {
    /// The objects `E0601` names.
    #[tauten::pure]
    pub fn corrupt(&self) -> Vec<(Sha256, Area)> {
        self.findings
            .iter()
            .filter_map(|finding| match finding {
                Finding::Corrupt { object, area, .. } => Some((*object, *area)),
                Finding::CorruptPrefix { object, .. } => Some((*object, Area::Shared)),
                Finding::Mode { .. }
                | Finding::Manifest { .. }
                | Finding::Missing { .. }
                | Finding::MissingSource { .. }
                | Finding::Lost { .. }
                | Finding::Root { .. } => None,
            })
            .collect()
    }

    /// Corrupt objects together with the expected tree digest `repair::classify`
    /// requires for a verified exchange (`None` when a prefix's own tree record
    /// file was malformed).
    #[tauten::pure]
    fn corrupt_targets(&self) -> Vec<(Sha256, Area, Option<Sha256>)> {
        self.findings
            .iter()
            .filter_map(|finding| match finding {
                Finding::Corrupt { object, area, .. } => Some((*object, *area, Some(*object))),
                Finding::CorruptPrefix {
                    object, expected, ..
                } => Some((*object, Area::Shared, *expected)),
                Finding::Mode { .. }
                | Finding::Manifest { .. }
                | Finding::Missing { .. }
                | Finding::MissingSource { .. }
                | Finding::Lost { .. }
                | Finding::Root { .. } => None,
            })
            .collect()
    }
}

/// Why `doctor --repair` kept a corrupt object (`STORE-15`, `STORE-22`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kept {
    /// A record or a generation's `displaced` names it: it is the only copy
    /// of a file of the user's (`RepairDisposition::KeepTheirs`).
    Theirs,
    /// A live process root holds a lock naming this object (`#790`,
    /// `RepairDisposition::DeferHeldRoot`).
    DeferredHeldRoot,
    /// A destination of the active generation `generation` names it, and no
    /// verified replacement could be exchanged (`RepairDisposition::CannotExchange`).
    CannotExchange {
        generation: u64,
        reason: ExchangeRefusal,
    },
}

/// What `doctor --repair` did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Repaired {
    /// What it found, before it removed anything.
    pub checkup: Checkup,
    /// The corrupt objects removed.
    pub removed: Vec<(Sha256, Area)>,
    /// Deployed tree names replaced by a verified candidate, without a gap.
    pub replaced: Vec<(Sha256, Area)>,
    /// The corrupt objects kept, and why.
    pub kept: Vec<(Sha256, Area, Kept)>,
    /// What stopped processes had left under `staging/` and beside the
    /// objects, removed by the sweep that followed.
    pub swept: Vec<PathBuf>,
}

fn name(text: &str) -> io::Result<Name> {
    Ok(Name::new(text)?)
}

/// The directory `text` of `parent`, `None` when there is none.
fn optional<F: FsRead>(fs: &F, parent: &F::Dir, text: &str) -> io::Result<Option<F::Dir>> {
    match fs.open_dir(parent, &name(text)?) {
        Ok(dir) => Ok(Some(dir)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// The names of `dir` as text, sorted.
fn listed<F: FsRead>(fs: &F, dir: &F::Dir) -> io::Result<Vec<String>> {
    let mut names: Vec<String> = fs
        .read_dir(dir)?
        .iter()
        .map(|name| name.as_os_str().to_string_lossy().into_owned())
        .collect();
    names.sort();
    Ok(names)
}

/// The state directory at `path`, reached and checked, and what it holds.
struct Opened<D> {
    dir: D,
    /// Without a link.
    path: PathBuf,
}

/// The state directory at `location`, or `None` when there is none or it
/// holds nothing yet.
///
/// # Errors
///
/// `E0502` for state another release wrote; what the port refuses.
fn open<F: FsRead>(fs: &F, location: &Path) -> Result<Option<Opened<F::Dir>>, DeployError> {
    let (dir, path) = match workspace::reach(fs, location) {
        Ok(mut reached) => match reached.dirs.pop() {
            Some(dir) => (dir, reached.path()),
            None => return Ok(None),
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if !crate::state::check(fs, &dir)? {
        return Ok(None);
    }
    Ok(Some(Opened { dir, path }))
}

/// What [`examine`] found, the generations it read, the records and the
/// ledger of origins.
type Examined = (Checkup, Vec<(u64, Generation)>, Vec<Record>, Origins);

/// Everything doctor checks, with no lock taken: the caller holds them.
fn examine<F: FsRead>(
    fs: &F,
    opened: &Opened<F::Dir>,
    home: &Path,
    store: bool,
) -> Result<Examined, DeployError> {
    let mut checkup = Checkup {
        path: opened.path.clone(),
        ..Checkup::default()
    };
    modes(fs, opened, &mut checkup.findings)?;
    leftovers(fs, opened, &mut checkup.left)?;
    let objects = objects(fs, opened, &mut checkup.left)?;
    let held: BTreeSet<Sha256> = objects.iter().map(|(object, _)| *object).collect();
    let generations = generations(fs, opened, home, &mut checkup)?;
    let receipts = deploy::retained::paths(fs, home, &opened.path, &[])?;
    checkup
        .left
        .retain(|entry| !matches!(entry, Left::Beside {path, ..} if receipts.contains_key(path)));
    checkup.left.extend(
        receipts
            .into_iter()
            .map(|(path, detail)| Left::Retained { path, detail }),
    );
    let records = roots(fs, opened, &held, &mut checkup)?;
    let origins = origins(fs, opened, &held, &generations, &mut checkup.findings);
    if store {
        hash(fs, opened, &objects, &mut checkup)?;
    }
    Ok((checkup, generations, records, origins))
}

/// `grip doctor [--store]`: check the state directory at `location`
/// through `FsRead` alone, under the lifecycle and store locks held shared,
/// so no apply, rollback or gc changes it meanwhile. `home` is `$HOME`, for
/// the temporaries beside the destinations. `None` when there is no state
/// directory, or one with nothing in it yet.
///
/// # Errors
///
/// `E0502` for state another release wrote; `E0509` when the directory
/// cannot be read.
pub fn verify<F: FsRead, L: Locks>(
    fs: &F,
    location: &Path,
    home: &Path,
    store: bool,
    locks: &L,
) -> Result<Option<Checkup>, DeployError> {
    let Some(opened) = open(fs, location)? else {
        return Ok(None);
    };
    let _lifecycle = locks.shared(&name(deploy::LIFECYCLE)?)?;
    let _store = locks.shared(&name(STORE_LOCK)?)?;
    Ok(Some(examine(fs, &opened, home, store)?.0))
}
