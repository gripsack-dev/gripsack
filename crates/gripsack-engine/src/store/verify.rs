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
//! [`repair`] is `doctor --repair`, the one form that writes: under both
//! locks held exclusively it checks again and removes each corrupt object
//! the way `gc` does, by a rename into `staging/` and the sweep. An object a
//! record or a generation's `displaced` names is kept: it is the only copy
//! of a file of the user's, damaged or not.
use super::{Area, Sha256, object, tree};
use crate::deploy::generation::Generation;
use crate::deploy::interpret::Record;
use crate::deploy::{self, DeployError, Phase, stage};
use crate::env::{STORE_LOCK, State};
use crate::fetch::conda::prefix::{RECORD, TREE_RECORD};
use crate::gc::{inventory, sweep};
use crate::port::{Fs, FsRead, Locks, Name, ObjectKind, Permissions};
use crate::workspace;
use gripsack_kernel::ids::Digest;
use gripsack_kernel::repair::{ExchangeRefusal, RepairDisposition, RepairFacts, classify};
use std::collections::{BTreeMap, BTreeSet};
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
    /// A `path:` slot points outside the store to a live workspace source.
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

/// What a metadata lookup of `path` finds, every link followed: `None` when
/// something is there. Nothing is opened for reading, listed or run: only
/// the directories on the way are entered and the links read.
pub fn lookup<F: FsRead>(fs: &F, path: &Path) -> Option<Dangles> {
    let mut path = path.to_path_buf();
    for _ in 0..=40 {
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
            // `/` itself.
            return None;
        };
        let found = workspace::reach(fs, parent).and_then(|mut reached| {
            let spelled = reached.path();
            let dir = reached
                .dirs
                .pop()
                .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
            let name = Name::new(name)?;
            let meta = fs.metadata(&dir, &name)?;
            match meta.kind {
                ObjectKind::Symlink => Ok(Some(spelled.join(fs.read_link(&dir, &name)?))),
                ObjectKind::Dir | ObjectKind::File | ObjectKind::Other => Ok(None),
            }
        });
        match found {
            Ok(None) => return None,
            Ok(Some(next)) => path = next,
            Err(error) => {
                return Some(match error.kind() {
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => Dangles::Absent,
                    io::ErrorKind::InvalidInput if error.to_string().contains("too many links") => {
                        Dangles::Loop
                    }
                    _ => Dangles::Unverifiable(error.to_string()),
                });
            }
        }
    }
    Some(Dangles::Loop)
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

/// Group and others may write a shared directory; they get nothing of a
/// private one (docs/spec/store.md, "Shared and private").
fn mode(mode: Permissions, shared: bool) -> bool {
    let forbidden = if shared { 0o022 } else { 0o077 };
    mode.bits() & forbidden != 0
}

/// A write that a crash cut short: `NAME.new` or `NAME.newN`.
fn unfinished(text: &str) -> bool {
    text.rsplit_once(".new")
        .is_some_and(|(_, rest)| rest.bytes().all(|byte| byte.is_ascii_digit()))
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

/// The modes of the directories of the state directory (D-0074).
fn modes<F: FsRead>(fs: &F, opened: &Opened<F::Dir>, out: &mut Vec<Finding>) -> io::Result<()> {
    let mut check = |parent: &F::Dir, text: &str, below: PathBuf, shared: bool| -> io::Result<()> {
        match fs.metadata(parent, &name(text)?) {
            Ok(meta) if meta.kind == ObjectKind::Dir && mode(meta.permissions, shared) => {
                out.push(Finding::Mode {
                    dir: below,
                    mode: meta.permissions,
                    shared,
                });
                Ok(())
            }
            Ok(_) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    };
    // The state directory itself, from its parent.
    if let (Some(parent), Some(leaf)) = (opened.path.parent(), opened.path.file_name())
        && let Some(above) = workspace::reach(fs, parent)?.dirs.pop()
    {
        check(&above, &leaf.to_string_lossy(), PathBuf::new(), true)?;
    }
    let dir = &opened.dir;
    for shared in ["store", "generations"] {
        check(dir, shared, PathBuf::from(shared), true)?;
    }
    for private in [
        "private", "staging", "envs", "roots", "locks", "hooks", "captures",
    ] {
        check(dir, private, PathBuf::from(private), false)?;
    }
    if let Some(roots) = optional(fs, dir, "roots")? {
        for kind in listed(fs, &roots)? {
            check(&roots, &kind, Path::new("roots").join(&kind), false)?;
        }
    }
    let Some(generations) = optional(fs, dir, "generations")? else {
        return Ok(());
    };
    for number in deploy::commit::numbers(fs, &generations)? {
        let text = number.to_string();
        let below = Path::new("generations").join(&text);
        check(&generations, &text, below.clone(), true)?;
        let Some(generation) = optional(fs, &generations, &text)? else {
            continue;
        };
        check(&generation, "session", below.join("session"), false)?;
        // `commands/` only in a generation with a command directory (#610).
        for tree in ["home", "root", "bin", "commands"] {
            check(&generation, tree, below.join(tree), true)?;
            if let Some(served) = optional(fs, &generation, tree)? {
                served_modes(fs, &served, &below.join(tree), &mut check)?;
            }
        }
    }
    Ok(())
}

/// The directories below a generation's `home/`, `root/`, `bin/` or
/// `commands/`: shared.
fn served_modes<F: FsRead>(
    fs: &F,
    dir: &F::Dir,
    below: &Path,
    check: &mut impl FnMut(&F::Dir, &str, PathBuf, bool) -> io::Result<()>,
) -> io::Result<()> {
    for text in listed(fs, dir)? {
        if fs.metadata(dir, &name(&text)?)?.kind != ObjectKind::Dir {
            continue;
        }
        check(dir, &text, below.join(&text), true)?;
        served_modes(
            fs,
            &fs.open_dir(dir, &name(&text)?)?,
            &below.join(&text),
            check,
        )?;
    }
    Ok(())
}

/// The generations, the objects they name, and the temporaries beside the
/// destinations of the one `current` names and the one being left.
fn generations<F: FsRead>(
    fs: &F,
    opened: &Opened<F::Dir>,
    home: &Path,
    checkup: &mut Checkup,
) -> Result<Vec<(u64, Generation)>, DeployError> {
    let mut read = Vec::new();
    let Some(dir) = optional(fs, &opened.dir, "generations")? else {
        return Ok(read);
    };
    let visited = match deploy::phase(fs, &opened.dir)? {
        Phase::Settled { current } => {
            checkup.current_generation = current;
            vec![current]
        }
        Phase::Converging { from, to } => {
            checkup.current_generation = Some(to);
            vec![Some(to), Some(from)]
        }
    };
    for number in deploy::commit::numbers(fs, &dir)? {
        checkup.generations = checkup.generations.saturating_add(1);
        checkup.generation_numbers.push(number);
        let generation = match deploy::read_generation(fs, &dir, number) {
            Ok(generation) => generation,
            Err(error) => {
                let missing = error
                    .io()
                    .is_some_and(|error| error.kind() == io::ErrorKind::NotFound);
                checkup.findings.push(Finding::Manifest {
                    generation: number,
                    why: if missing {
                        "it is missing".into()
                    } else {
                        error.to_string()
                    },
                });
                continue;
            }
        };
        if let Some(finding) = missing(fs, &opened.path, number, &generation)? {
            checkup.findings.push(finding);
        }
        if visited.contains(&Some(number)) {
            beside(fs, &opened.path, home, &generation, &mut checkup.left)?;
        }
        if visited.first() == Some(&Some(number)) {
            for slot in &generation.slots {
                let Some(target) = &slot.external_target else {
                    continue;
                };
                if let Some(why) = lookup(fs, Path::new(target)) {
                    checkup.dangling.push(Dangling {
                        destination: slot.destination.clone(),
                        target: target.clone(),
                        why,
                    });
                }
            }
        }
        read.push((number, generation));
    }
    Ok(read)
}

fn missing<F: FsRead>(
    fs: &F,
    state: &Path,
    number: u64,
    generation: &Generation,
) -> io::Result<Option<Finding>> {
    let Some(object) = stage::missing(fs, state, generation)? else {
        return Ok(None);
    };
    for slot in generation.slots.iter().filter(|slot| slot.object == object) {
        if let Some(path) = slot.source.as_deref().map(Path::new)
            && path.is_absolute()
            && !path.starts_with(state)
            && !stage::there(fs, path)?
        {
            return Ok(Some(Finding::MissingSource {
                generation: number,
                path: path.to_owned(),
            }));
        }
    }
    Ok(Some(Finding::Missing {
        generation: number,
        object,
    }))
}

/// A temporary that stands beside a destination of `generation`.
fn beside<F: FsRead>(
    fs: &F,
    state: &Path,
    home: &Path,
    generation: &Generation,
    left: &mut Vec<Left>,
) -> io::Result<()> {
    let mut seen = BTreeMap::new();
    deploy::retained::beside(fs, home, state, generation, &mut seen)?;
    for (path, destination) in seen {
        if !left
            .iter()
            .any(|entry| matches!(entry, Left::Beside {path: p, ..} if *p == path))
        {
            left.push(Left::Beside { destination, path });
        }
    }
    Ok(())
}

/// The records of `roots/displaced/` and the other root files: what they
/// name that the store lacks, and what cannot be read.
fn roots<F: FsRead>(
    fs: &F,
    opened: &Opened<F::Dir>,
    held: &BTreeSet<Sha256>,
    checkup: &mut Checkup,
) -> io::Result<Vec<Record>> {
    let Some(roots) = optional(fs, &opened.dir, "roots")? else {
        return Ok(Vec::new());
    };
    let mut records = Vec::new();
    for kind in listed(fs, &roots)? {
        let below = Path::new("roots").join(&kind);
        let Some(dir) = optional(fs, &roots, &kind)? else {
            continue;
        };
        for file in listed(fs, &dir)? {
            let path = opened.path.join(&below).join(&file);
            if unfinished(&file) {
                checkup.left.push(Left::Unfinished(below.join(&file)));
                continue;
            }
            let bytes = match fs.read(&dir, &name(&file)?) {
                Ok(bytes) => bytes,
                Err(error) => {
                    checkup.findings.push(Finding::Root {
                        path,
                        why: error.to_string(),
                    });
                    continue;
                }
            };
            if kind == "displaced" {
                match serde_json::from_slice::<Record>(&bytes) {
                    Ok(record) => {
                        if !held.contains(&record.object) {
                            checkup.findings.push(Finding::Lost {
                                destination: record.destination.clone(),
                                object: record.object,
                            });
                        }
                        records.push(record);
                    }
                    Err(error) => checkup.findings.push(Finding::Root {
                        path,
                        why: error.to_string(),
                    }),
                }
                continue;
            }
            let parsed = std::str::from_utf8(&bytes)
                .ok()
                .and_then(inventory::parse_root);
            match parsed {
                Some(root) => {
                    let objects: Vec<Sha256> = root
                        .objects
                        .into_iter()
                        .filter(|object| !held.contains(object))
                        .collect();
                    if !objects.is_empty() {
                        checkup.unheld.push(Unheld {
                            root: below.join(&file),
                            objects,
                        });
                    }
                }
                None => checkup.findings.push(Finding::Root {
                    path,
                    why: "a line is none of `HEX`, `env HEX`, `workspace PATH` and `environment NAME`"
                        .into(),
                }),
            }
        }
    }
    checkup.records = records.len();
    Ok(records)
}

/// The objects under `store/` and `private/`, and the `.staged-N` names
/// beside them.
fn objects<F: FsRead>(
    fs: &F,
    opened: &Opened<F::Dir>,
    left: &mut Vec<Left>,
) -> io::Result<Vec<(Sha256, Area)>> {
    let mut found = Vec::new();
    for (area, root) in [(Area::Shared, "store"), (Area::Private, "private")] {
        let Some(dir) = optional(fs, &opened.dir, root)? else {
            continue;
        };
        for text in listed(fs, &dir)? {
            match Sha256::from_hex(&text) {
                Some(object) => found.push((object, area)),
                None if text.starts_with(".staged-") => {
                    left.push(Left::Staging(Path::new(root).join(&text)));
                }
                None => {}
            }
        }
    }
    Ok(found)
}

/// What a killed process left in the state directory itself, under
/// `generations/` and under `staging/`.
fn leftovers<F: FsRead>(fs: &F, opened: &Opened<F::Dir>, left: &mut Vec<Left>) -> io::Result<()> {
    for text in listed(fs, &opened.dir)? {
        if unfinished(&text) {
            left.push(Left::Unfinished(PathBuf::from(text)));
        }
    }
    if let Some(generations) = optional(fs, &opened.dir, "generations")? {
        for text in listed(fs, &generations)? {
            if unfinished(&text) {
                left.push(Left::Unfinished(Path::new("generations").join(text)));
            }
        }
    }
    if let Some(staging) = optional(fs, &opened.dir, "staging")? {
        for text in listed(fs, &staging)? {
            left.push(Left::Staging(Path::new("staging").join(text)));
        }
    }
    Ok(())
}

/// State of `conda-meta/gripsack-tree` inside a Conda prefix (`#709`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PrefixRecord {
    /// Legacy pre-1.7 prefix: no `conda-meta/gripsack-tree` file.
    Absent,
    /// Recorded prefix holding a valid hex tree digest.
    Recorded(Sha256),
    /// `conda-meta/gripsack-tree` exists but is unreadable or not valid hex.
    Malformed,
}

/// Each Package object and the tree the prefix that uses it records, and
/// each Conda prefix with its optional tree record (`#709`).
fn packages<F: FsRead>(
    fs: &F,
    opened: &Opened<F::Dir>,
    objects: &[(Sha256, Area)],
) -> io::Result<(BTreeMap<Sha256, Sha256>, BTreeMap<Sha256, PrefixRecord>)> {
    let mut trees = BTreeMap::new();
    let mut prefixes = BTreeMap::new();
    let Some(store) = optional(fs, &opened.dir, "store")? else {
        return Ok((trees, prefixes));
    };
    let (parents, leaf) = RECORD.rsplit_once('/').unwrap_or(("", RECORD));
    let (_, tree_leaf) = TREE_RECORD.rsplit_once('/').unwrap_or(("", TREE_RECORD));
    for (object, area) in objects {
        if *area != Area::Shared {
            continue;
        }
        let Some(mut dir) = optional(fs, &store, &object.to_string())? else {
            continue;
        };
        let mut reached = true;
        for part in parents.split('/').filter(|part| !part.is_empty()) {
            match optional(fs, &dir, part)? {
                Some(next) => dir = next,
                None => {
                    reached = false;
                    break;
                }
            }
        }
        if !reached {
            continue;
        }
        let bytes = match fs.read(&dir, &name(leaf)?) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        let record = match fs.read(&dir, &name(tree_leaf)?) {
            Ok(tree_bytes) => std::str::from_utf8(&tree_bytes)
                .ok()
                .and_then(|text| Sha256::from_hex(text.trim()))
                .map_or(PrefixRecord::Malformed, PrefixRecord::Recorded),
            Err(error) if error.kind() == io::ErrorKind::NotFound => PrefixRecord::Absent,
            Err(_) => PrefixRecord::Malformed,
        };
        prefixes.insert(*object, record);
        for line in String::from_utf8_lossy(&bytes).lines() {
            let mut digests = line.split_whitespace().map(Sha256::from_hex);
            if let (Some(Some(archive)), Some(Some(tree)), None) =
                (digests.next(), digests.next(), digests.next())
            {
                trees.insert(archive, tree);
            }
        }
    }
    Ok((trees, prefixes))
}

/// Hash every object again (`--store`): `E0601` for each that is not what
/// it is named by, and for each recorded Conda prefix whose tree differs from
/// `conda-meta/gripsack-tree` (`#709`).
fn hash<F: FsRead>(
    fs: &F,
    opened: &Opened<F::Dir>,
    objects: &[(Sha256, Area)],
    checkup: &mut Checkup,
) -> io::Result<()> {
    let (trees, prefixes) = packages(fs, opened, objects)?;
    for (object, area) in objects {
        if *area == Area::Shared
            && let Some(&record) = prefixes.get(object)
        {
            match record {
                PrefixRecord::Absent => {
                    checkup.prefixes = checkup.prefixes.saturating_add(1);
                }
                PrefixRecord::Recorded(expected) => {
                    let Some(base) = optional(fs, &opened.dir, "store")? else {
                        continue;
                    };
                    let dir = fs.open_dir(&base, &object.name()?)?;
                    let actual = tree::digest_excluding(fs, &dir, TREE_RECORD.as_bytes())?;
                    checkup.hashed = checkup.hashed.saturating_add(1);
                    if actual == expected {
                        checkup.prefixes_verified = checkup.prefixes_verified.saturating_add(1);
                    } else {
                        checkup.findings.push(Finding::CorruptPrefix {
                            object: *object,
                            expected: Some(expected),
                            actual,
                        });
                    }
                }
                PrefixRecord::Malformed => {
                    let Some(base) = optional(fs, &opened.dir, "store")? else {
                        continue;
                    };
                    let dir = fs.open_dir(&base, &object.name()?)?;
                    let actual = tree::digest_excluding(fs, &dir, TREE_RECORD.as_bytes())?;
                    checkup.hashed = checkup.hashed.saturating_add(1);
                    checkup.findings.push(Finding::CorruptPrefix {
                        object: *object,
                        expected: None,
                        actual,
                    });
                }
            }
            continue;
        }
        let root = match area {
            Area::Shared => "store",
            Area::Private => "private",
        };
        let Some(base) = optional(fs, &opened.dir, root)? else {
            continue;
        };
        let dir = fs.open_dir(&base, &object.name()?)?;
        let actual = tree::digest(fs, &dir)?;
        let expected = trees.get(object).copied().unwrap_or(*object);
        checkup.hashed = checkup.hashed.saturating_add(1);
        if actual != expected {
            checkup.findings.push(Finding::Corrupt {
                object: *object,
                area: *area,
                actual,
            });
        }
    }
    Ok(())
}

/// What [`examine`] found, the generations it read, and the records.
type Examined = (Checkup, Vec<(u64, Generation)>, Vec<Record>);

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
    if store {
        hash(fs, opened, &objects, &mut checkup)?;
    }
    Ok((checkup, generations, records))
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

/// `grip doctor --repair`: under the lifecycle and store locks held
/// exclusively, check everything with `--store`, then remove each corrupt
/// object as `gc` removes one: renamed into `staging/`, then swept with
/// what stopped processes left. A deployed tree is exchanged only when
/// `candidate` supplies verified bytes, otherwise kept and reported
/// ([`Kept`]). Displaced originals stay put.
///
/// # Errors
///
/// What [`verify`] refuses; `E0509` when an effect failed, and what was
/// moved into `staging/` is swept by the next recovery.
pub fn repair<F: Fs, L: Locks>(
    fs: &F,
    state: &State<F::Dir>,
    home: &Path,
    locks: &L,
    processes: &L,
    mut candidate: impl FnMut(&Generation, Sha256, Area) -> Option<object::Sealed<F::Dir>>,
) -> Result<Repaired, DeployError> {
    let _lifecycle = deploy::lifecycle(locks)?;
    let store = object::repair_guard(locks)?;
    let Some(opened) = open(fs, state.path())? else {
        return Ok(Repaired::default());
    };
    let (mut checkup, generations, records) = examine(fs, &opened, home, true)?;
    let mut theirs: BTreeSet<Sha256> = records.iter().map(|record| record.object).collect();
    for (_, generation) in &generations {
        theirs.extend(
            generation
                .slots
                .iter()
                .filter_map(|slot| slot.displaced.map(|kept| kept.object)),
        );
    }
    let visited: Vec<u64> = match deploy::phase(fs, &opened.dir)? {
        Phase::Settled { current } => current.into_iter().collect(),
        Phase::Converging { from, to } => vec![to, from],
    };
    // Without the active manifests we cannot classify any tree as unused.
    for number in visited.iter().copied().filter(|n| *n != 0) {
        if !generations.iter().any(|(known, _)| *known == number) {
            if !checkup
                .findings
                .iter()
                .any(|f| matches!(f, Finding::Manifest { generation, .. } if *generation == number))
            {
                checkup.findings.push(Finding::Manifest {
                    generation: number,
                    why: "it is missing".into(),
                });
            }
            return Ok(Repaired {
                checkup,
                ..Repaired::default()
            });
        }
    }
    let dirs = inventory::Dirs::open(fs, &opened.dir, &opened.path)?;
    let leased = inventory::leased_by_processes(fs, &dirs, processes)
        .ok()
        .flatten();
    let mut deployed = BTreeMap::new();
    for (number, generation) in generations
        .iter()
        .filter(|(number, _)| visited.contains(number))
    {
        for object in inventory::pins(generation).0 {
            deployed.entry(object).or_insert((*number, generation));
        }
    }
    let mut repaired = Repaired {
        checkup,
        ..Repaired::default()
    };
    let to_digest = |sha: Sha256| Digest::from_bytes(*sha.as_bytes());
    // Retire non-deployed corrupt objects (including any corrupt shared Conda
    // Package objects) before building replacement candidates for deployed
    // trees and Conda prefixes (#709).
    let mut corrupt_targets = repaired.checkup.corrupt_targets();
    corrupt_targets.sort_by_key(|(object, _, _)| deployed.contains_key(object));
    for (object, area, expected_tree) in corrupt_targets {
        let is_private = area == Area::Private;
        let is_theirs = theirs.contains(&object);
        let is_leased = match &leased {
            Some(set) => set.contains(&object),
            None => true,
        };
        let deployed_entry = deployed.get(&object).copied();
        let is_deployed = deployed_entry.is_some();
        let sealed = if !(is_private && is_theirs) && !is_leased && expected_tree.is_some() {
            deployed_entry.and_then(|(_, generation)| candidate(generation, object, area))
        } else {
            None
        };
        let expected = expected_tree.unwrap_or(object);
        let facts = RepairFacts {
            is_private,
            is_theirs,
            is_leased,
            is_deployed,
            expected: to_digest(expected),
            candidate: sealed.as_ref().map(|tree| to_digest(tree.digest())),
        };
        match classify(&facts) {
            RepairDisposition::KeepTheirs => {
                if let Some(sealed) = sealed {
                    object::abandon(sealed.into_staged(), state.home(), fs);
                }
                repaired.kept.push((object, area, Kept::Theirs));
            }
            RepairDisposition::DeferHeldRoot => {
                if let Some(sealed) = sealed {
                    object::abandon(sealed.into_staged(), state.home(), fs);
                }
                repaired.kept.push((object, area, Kept::DeferredHeldRoot));
            }
            RepairDisposition::ExchangeVerified => {
                if store.replace_named(object, expected, sealed, area, state.home(), fs)? {
                    repaired.replaced.push((object, area));
                }
            }
            RepairDisposition::CannotExchange(reason) => {
                if let Some(sealed) = sealed {
                    object::abandon(sealed.into_staged(), state.home(), fs);
                }
                let number = deployed_entry.map_or(0, |(n, _)| n);
                repaired.kept.push((
                    object,
                    area,
                    Kept::CannotExchange {
                        generation: number,
                        reason,
                    },
                ));
            }
            RepairDisposition::Retire => {
                if let Some(sealed) = sealed {
                    object::abandon(sealed.into_staged(), state.home(), fs);
                }
                sweep::retire(fs, state.home(), state.home().root(area), &object.name()?)?;
                repaired.removed.push((object, area));
            }
        }
    }
    if !repaired.removed.is_empty() || !repaired.replaced.is_empty() {
        let layout = deploy::layout(fs, state)?;
        object::sweep(state.home(), fs, &[&layout.generations, state.envs()])?;
        repaired.checkup.left.retain(|left| match left {
            Left::Staging(path) => {
                repaired.swept.push(path.clone());
                false
            }
            Left::Unfinished(_) | Left::Beside { .. } | Left::Retained { .. } => true,
        });
    }
    // A missing deployed leaf may have been restored by exchanging its
    // parent tree. Only revisit generations that were already incomplete.
    if !repaired.replaced.is_empty() {
        let mut findings = Vec::new();
        for finding in repaired.checkup.findings {
            if let Finding::Missing {
                generation: number, ..
            } = &finding
                && let Some((_, generation)) = generations.iter().find(|(n, _)| n == number)
            {
                findings.extend(missing(fs, state.path(), *number, generation)?);
            } else {
                findings.push(finding);
            }
        }
        repaired.checkup.findings = findings;
    }
    Ok(repaired)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cut_short_write_is_its_name_and_new() {
        assert!(unfinished("format.new"));
        assert!(unfinished("roots.new12"));
        assert!(!unfinished("format"));
        assert!(!unfinished("a.newer"));
    }

    #[test]
    fn shared_directories_may_be_entered_and_private_ones_not() {
        assert!(!mode(Permissions::new(0o711), true));
        assert!(!mode(Permissions::new(0o755), true));
        assert!(mode(Permissions::new(0o775), true));
        assert!(!mode(Permissions::new(0o700), false));
        assert!(mode(Permissions::new(0o711), false));
    }
}
