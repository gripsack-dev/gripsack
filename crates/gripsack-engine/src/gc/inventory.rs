//! Spec: docs/spec/gc.md
//!
//! What `gc` reads before it plans (step 2 of the protocol), through
//! `FsRead` alone: the generations and the digests each manifest names, the
//! live roots of every kind expanded to digests, and the names of the
//! objects under `store/` and `private/`. The engine decides nothing here:
//! the [`Inventory`] is data, and `retention::plan` says what goes.
//!
//! Fail closed: a manifest that cannot be read is `E0602`, a root file that
//! cannot be read or parsed is `E0603`, and nothing is deleted. A digest
//! read from a path counts wherever `store/HEX` or `private/HEX` appears in
//! it, so a spelling of the state directory with a link in it keeps what it
//! names.
//!
//! Root files (docs/spec/gc.md, "Root files"): one item per line, `HEX` a
//! store object, `env HEX` a prepared environment under `envs/`, and in a
//! project root `workspace PATH`, the directory whose `gripsack.toml` keeps
//! it. A process root is read only while its lock is held; one whose lock
//! nobody holds belongs to a process that ended and is [`Found::ended`]. A
//! project root whose `gripsack.toml` is gone is [`Found::forgotten`].
//!
//! `envs/` is a second inventory for the same `retention::plan`
//! ([`Found::environments`], #568): its objects are the directories
//! `envs/` holds, its roots the `env HEX` lines of the live roots, and it
//! has no generation. So `T5` and `GC-2` say of it what they say of the
//! store: a directory a live root names is never in the plan, and only
//! what `envs/` holds is.
mod refs;
mod roots;

pub use refs::{live_proc_envs, named_envs_in_path, named_in, pins};
pub use roots::leased_by_processes;

use self::refs::closed;
use self::roots::roots;
use super::GcError;
use crate::deploy;
use crate::deploy::origins::Origins;
use crate::port::{FsRead, Locks, Name};
use crate::store::{Area, Sha256};
use gripsack_kernel::retention::{Inventory, Pins};
use gripsack_kernel::{Digest, GenerationId, GenerationList};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

/// The directories of the state directory `gc` reads, each `None` when it
/// does not exist.
#[derive(Debug)]
pub struct Dirs<D> {
    /// The state directory's path, for what a diagnostic names.
    pub path: PathBuf,
    pub generations: Option<D>,
    pub store: Option<D>,
    pub private: Option<D>,
    pub envs: Option<D>,
    pub roots: Option<D>,
    /// The ledger of origins, or why it cannot be read.
    pub origins: io::Result<Option<Origins>>,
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

impl<D> Dirs<D> {
    /// Open what `gc` reads below the state directory `dir` at `path`.
    ///
    /// # Errors
    ///
    /// What the port refuses, but a directory that is not there.
    pub fn open<F: FsRead<Dir = D>>(fs: &F, dir: &D, path: &Path) -> io::Result<Self> {
        Ok(Self {
            path: path.to_path_buf(),
            generations: optional(fs, dir, "generations")?,
            store: optional(fs, dir, "store")?,
            private: optional(fs, dir, "private")?,
            envs: optional(fs, dir, "envs")?,
            roots: optional(fs, dir, "roots")?,
            origins: Origins::read(fs, dir),
        })
    }

    /// The root of `area`.
    pub fn root(&self, area: Area) -> Option<&D> {
        match area {
            Area::Shared => self.store.as_ref(),
            Area::Private => self.private.as_ref(),
        }
    }
}

/// One live project root and the digests it retains (`#792`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetainedProject {
    pub workspace: PathBuf,
    pub environment: String,
    pub objects: Vec<Sha256>,
}

/// One live process root and the digests it retains (`#792`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetainedProcess {
    pub name: String,
    pub objects: Vec<Sha256>,
}

/// Root-by-root provenance captured alongside [`Found::inventory`] so
/// `gc --dry-run` can explain what keeps the rest without changing the plan
/// (`#792`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RootSources {
    pub projects: Vec<RetainedProject>,
    pub processes: Vec<RetainedProcess>,
    pub displaced_files: usize,
    pub displaced_objects: Vec<Sha256>,
    pub environment_roots: usize,
    pub environment_objects: Vec<Sha256>,
}

/// What `gc` found, and where.
#[derive(Debug)]
pub struct Found {
    pub inventory: Inventory,
    /// Which roots hold each object.
    pub areas: BTreeMap<Sha256, Vec<Area>>,
    /// The process roots whose lock nobody holds.
    pub ended: Vec<Name>,
    /// The project roots whose `gripsack.toml` is gone, and the writes of
    /// one that a crash cut short.
    pub forgotten: Vec<Name>,
    /// `envs/` as `retention::plan` reads it: the directories there as
    /// objects, the environments the live roots name as roots, and no
    /// generation.
    pub environments: Inventory,
    /// Per-root provenance for `gc --dry-run` summaries (`#792`).
    pub root_sources: RootSources,
}

pub fn digest(sha: &Sha256) -> Digest {
    Digest::from_bytes(*sha.as_bytes())
}

pub fn sha(digest: &Digest) -> Sha256 {
    Sha256::from_bytes(*digest.as_bytes())
}

/// Canonicalize raw generation numbers to strictly ascending, duplicate-free order.
#[tauten::pure]
pub(crate) fn canonical_numbers(mut numbers: Vec<u64>) -> Vec<u64> {
    numbers.sort_unstable();
    numbers.dedup();
    numbers
}

/// The generations under `generations/`, ascending, once each.
///
/// # Errors
///
/// What the port refuses.
pub fn numbers<F: FsRead>(fs: &F, generations: Option<&F::Dir>) -> io::Result<Vec<u64>> {
    let Some(generations) = generations else {
        return Ok(Vec::new());
    };
    Ok(canonical_numbers(deploy::commit::numbers(fs, generations)?))
}

/// The generations as the kernel admits them.
///
/// # Errors
///
/// `E0509` if they do not ascend, which [`numbers`] rules out.
#[tauten::pure]
pub fn generation_list(numbers: &[u64]) -> Result<GenerationList, GcError> {
    GenerationList::new(numbers.iter().copied().map(GenerationId::new).collect())
        .ok_or_else(|| GcError::Internal("the generations do not ascend".into()))
}

/// The directories `envs/` holds, by the digest that names each. A name
/// that is no digest is not a prepared environment and is left alone.
fn prepared<F: FsRead>(fs: &F, dirs: &Dirs<F::Dir>) -> io::Result<Vec<Digest>> {
    let Some(envs) = &dirs.envs else {
        return Ok(Vec::new());
    };
    let mut found: Vec<Sha256> = fs
        .read_dir(envs)?
        .iter()
        .filter_map(|entry| entry.as_os_str().to_str().and_then(Sha256::from_hex))
        .collect();
    found.sort();
    found.dedup();
    Ok(found.iter().map(digest).collect())
}

/// Read everything `retention::plan` needs, with `current` and `pending` as
/// the phase on disk gives them.
///
/// # Errors
///
/// `E0602` for a manifest that cannot be read, or a `current` or `pending`
/// with no generation; `E0603` for a root that cannot be read; `E0509` for
/// what the port refuses otherwise.
pub fn read<F: FsRead, L: Locks>(
    fs: &F,
    dirs: &Dirs<F::Dir>,
    current: Option<u64>,
    pending: Option<u64>,
    processes: &L,
) -> Result<Found, GcError> {
    let current = current.filter(|number| *number != 0);
    let pending = pending.filter(|number| *number != 0);
    let numbers = numbers(fs, dirs.generations.as_ref())?;
    for number in current.iter().chain(pending.iter()) {
        if !numbers.contains(number) {
            return Err(GcError::Manifest {
                generation: *number,
                why: "its directory is missing".into(),
            });
        }
    }
    let mut manifests = Vec::new();
    if let Some(generations) = &dirs.generations {
        for number in &numbers {
            let generation =
                deploy::read_generation(fs, generations, *number).map_err(|error| {
                    let missing = error
                        .io()
                        .is_some_and(|error| error.kind() == io::ErrorKind::NotFound);
                    GcError::Manifest {
                        generation: *number,
                        why: if missing {
                            "it is missing".into()
                        } else {
                            error.to_string()
                        },
                    }
                })?;
            let (entries, mut kept) = pins(&generation);
            kept.sort();
            kept.dedup();
            manifests.push(Pins {
                generation: GenerationId::new(*number),
                entries: closed(fs, dirs, entries)?,
                displaced: kept.iter().map(digest).collect(),
            });
        }
    }
    let mut ended = Vec::new();
    let mut forgotten = Vec::new();
    let (roots, envs, root_sources) = roots(fs, dirs, processes, &mut ended, &mut forgotten)?;
    let mut areas: BTreeMap<Sha256, Vec<Area>> = BTreeMap::new();
    for area in [Area::Shared, Area::Private] {
        let Some(root) = dirs.root(area) else {
            continue;
        };
        for entry in fs.read_dir(root)? {
            if let Some(object) = entry.as_os_str().to_str().and_then(Sha256::from_hex) {
                areas.entry(object).or_default().push(area);
            }
        }
    }
    let objects = areas.keys().map(digest).collect();
    Ok(Found {
        inventory: Inventory {
            generations: generation_list(&numbers)?,
            current: current.map(GenerationId::new),
            pending: pending.map(GenerationId::new),
            manifests,
            roots,
            objects,
        },
        areas,
        ended,
        forgotten,
        environments: Inventory {
            generations: generation_list(&[])?,
            current: None,
            pending: None,
            manifests: Vec::new(),
            roots: envs.iter().map(digest).collect(),
            objects: prepared(fs, dirs)?,
        },
        root_sources,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::roots::{RootFile, parse_root};

    #[test]
    fn a_path_names_the_objects_below_either_root() {
        let a = Sha256::of(b"a");
        let b = Sha256::of(b"b");
        assert_eq!(named_in(&format!("/state/store/{a}/bin/tool")), vec![a]);
        assert_eq!(named_in(&format!("private/{b}/.bashrc")), vec![b]);
        assert_eq!(
            named_in(&format!("/x/store/{a}/lib/private/{b}/y")),
            vec![a, b]
        );
        assert!(named_in("/home/u/ws/store/notahash").is_empty());
    }

    #[test]
    fn a_root_file_is_digests_environments_and_one_workspace_and_name() {
        let a = Sha256::of(b"a");
        let e = Sha256::of(b"e");
        assert_eq!(
            parse_root(&format!("workspace /ws\nenvironment cpp\nenv {e}\n{a}\n\n")),
            Some(RootFile {
                objects: vec![a],
                envs: vec![e],
                workspace: Some(PathBuf::from("/ws")),
                environment: Some("cpp".into()),
            })
        );
        assert_eq!(parse_root("environment a\nenvironment b\n"), None);
        assert_eq!(parse_root("what\n"), None);
        assert_eq!(parse_root("workspace relative\n"), None);
        assert_eq!(
            parse_root(&format!("{a}\nworkspace /a\nworkspace /b\n")),
            None
        );
    }
}

#[cfg(kani)]
mod kani_proofs {
    use super::*;

    #[kani::proof]
    #[kani::unwind(9)]
    fn kani_canonical_slots_strictly_ascending() {
        let raw: [u64; 6] = kani::any();
        let len: usize = kani::any();
        kani::assume(len <= raw.len());
        let canon = canonical_numbers(raw[..len].to_vec());
        let ids: Vec<GenerationId> = canon.iter().copied().map(GenerationId::new).collect();
        assert!(gripsack_kernel::generation::strictly_ascending(&ids));
        assert!(generation_list(&canon).is_ok());
    }
}
