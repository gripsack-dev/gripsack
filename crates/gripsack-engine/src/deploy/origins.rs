//! Spec: docs/spec/deploy.md
//!
//! `origins`: what stood at each managed destination before Gripsack had it
//! (`DEP-4`, D-0132). It is no part of a generation: generations are entered
//! and left, and the origin of a path stays the same for as long as the path
//! is managed.
//!
//! The file is written before `pending`, so a convergence, also a recovered
//! one, finds an origin for every destination of both its generations. A
//! path only the ledger has is of a switch that never began or is over: it
//! says nothing. That is why it is only ever read beside a generation.

mod patches;

use self::patches::Patches;
use super::generation::{Admissions, Displaced, Generation, Key, Mode, Slot, digest};
use super::release::Releases;
use crate::port::{Fs, FsRead, Name};
use crate::store::Sha256;
use gripsack_kernel::crossing::needed;
use gripsack_kernel::deploy::{self as kernel, Action, Entry, Held, Kept};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io;

/// The ledger's name in the state directory.
pub const ORIGINS: &str = "origins";

/// The format of the ledger: `1`.
#[tauten::refined(value == 1, serde)]
pub struct OriginsFormat(u32);

/// The ledger.
#[tauten::persisted]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Origins {
    format: OriginsFormat,
    /// By destination as the manifest writes it: what stood there, or `null`
    /// for nothing. A destination that is not here was never Gripsack's.
    paths: BTreeMap<String, Option<Displaced>>,
    /// The directories Gripsack made for its destinations, spelled as they
    /// are (`DEP-63`). One that nothing needs goes when it is empty.
    directories: BTreeSet<String>,
    /// The seeds Gripsack wrote, as it wrote them (`DEP-66`): the workspace's
    /// file may be another one since. A seed that is not here found a file,
    /// and that file is the user's.
    seeds: BTreeMap<String, Seeded>,
    /// The keys Gripsack has in the files it patches (`DEP-71`).
    #[serde(default, skip_serializing_if = "Patches::is_empty")]
    patches: Patches,
}

/// A seed as Gripsack wrote it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seeded {
    object: Sha256,
    private: bool,
}

/// What a switch finds at a destination it has afterwards.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Found {
    destination: String,
    origin: Option<Displaced>,
    seed: Option<Seeded>,
}

impl Found {
    /// What the ledger is told of `slot`, observed as `action` says: `None`
    /// for a seed that found a file. `from` is the entry of the generation
    /// being left.
    pub(super) fn of(
        slot: &Slot,
        from: Option<&Entry>,
        held: &Held,
        action: &Action,
    ) -> Option<Self> {
        if !kernel::enters(&slot.entry(), held, action) {
            return None;
        }
        let written = Seeded {
            object: slot.object,
            private: slot.private,
        };
        let seed = match (action, from) {
            (Action::Nothing, Some(from)) => Seeded {
                object: super::generation::sha(&from.object),
                private: from.private,
            },
            _ => written,
        };
        Some(Self {
            destination: slot.destination.clone(),
            origin: slot.displaced,
            seed: (slot.mode == Mode::Seed).then_some(seed),
        })
    }
}

impl Found {
    /// The path of a patch: the file is the user's, and only its keys have an
    /// origin.
    pub(super) fn keys(slot: &Slot) -> Self {
        Self {
            destination: slot.destination.clone(),
            origin: None,
            seed: None,
        }
    }
}

impl Default for Origins {
    fn default() -> Self {
        Self {
            format: OriginsFormat::lit::<1>(),
            paths: BTreeMap::new(),
            directories: BTreeSet::new(),
            seeds: BTreeMap::new(),
            patches: Patches::default(),
        }
    }
}

impl Origins {
    /// The ledger in the state directory `dir`; `None` when there is none.
    ///
    /// # Errors
    ///
    /// `InvalidData` when it is not one of this format; what the port refuses.
    pub fn read<F: FsRead>(fs: &F, dir: &F::Dir) -> io::Result<Option<Self>> {
        match fs.read(dir, &Name::new(ORIGINS)?) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// The ledger, or what the generations of a state directory of 1.x say
    /// in its place: there each entry carried what its path displaced, and
    /// the generation being left is the one that knows.
    ///
    /// # Errors
    ///
    /// What [`Origins::read`] refuses.
    pub fn of<'g, F: FsRead>(
        fs: &F,
        dir: &F::Dir,
        generations: impl IntoIterator<Item = &'g Generation>,
    ) -> io::Result<Self> {
        if let Some(origins) = Self::read(fs, dir)? {
            return Ok(origins);
        }
        let mut origins = Self::default();
        let slots = generations.into_iter().flat_map(|found| &found.slots);
        for slot in slots.filter(|slot| slot.mode != Mode::Seed) {
            origins
                .paths
                .entry(slot.destination.clone())
                .or_insert(slot.displaced);
        }
        Ok(origins)
    }

    /// Replace the ledger of `dir`, whole and synced.
    ///
    /// # Errors
    ///
    /// What the port refuses.
    pub(super) fn write<F: Fs>(&self, fs: &F, dir: &F::Dir) -> io::Result<()> {
        let bytes = serde_json::to_vec(self).map_err(io::Error::other)?;
        super::commit::replace(fs, dir, ORIGINS, &bytes)
    }

    /// What the ledger says of a destination that is managed.
    pub fn held(&self, destination: &str) -> Held {
        match self.paths.get(destination) {
            None => Held::Never,
            Some(None) => Held::Absent,
            Some(Some(kept)) => Held::Node(Kept {
                object: digest(&kept.object),
                perm: kept.perm,
            }),
        }
    }

    /// What stood at a destination, if it is managed and anything did.
    pub fn origin(&self, destination: &str) -> Option<Displaced> {
        self.paths.get(destination).copied().flatten()
    }

    /// `generation` with the origins of now in place of those it was written
    /// with.
    pub fn joined(&self, mut generation: Generation) -> Generation {
        for slot in &mut generation.slots {
            slot.displaced = self.origin(&slot.destination);
            self.patches.join(slot);
        }
        generation
    }

    /// What Gripsack has in the files `to` patches, as the generation a repair
    /// comes from; `None` when that is nothing.
    pub(super) fn patched(&self, to: &Generation) -> Option<Generation> {
        let mut from = to.clone();
        from.slots
            .retain_mut(|slot| slot.keys.is_some() && self.patches.has(slot));
        (!from.slots.is_empty()).then_some(from)
    }

    /// The ledger once the switch is over: each file that was not `left` has
    /// the keys of its entry in `to`. `None` when that is this one.
    pub(super) fn settled<'t>(
        &self,
        to: impl Iterator<Item = &'t Slot>,
        left: impl Fn(&str) -> bool,
    ) -> Option<Self> {
        let settled = Self {
            patches: self.patches.settled(to, left),
            ..self.clone()
        };
        (settled != *self).then_some(settled)
    }

    /// `generation` as the one being left: with the origins of now, its seeds
    /// as they were written, and without those that found a file, which
    /// Gripsack never had. Of a file it patches it has the keys it wrote.
    pub fn left(&self, generation: Generation) -> Generation {
        let mut generation = self.joined(generation);
        generation.slots.retain_mut(|slot| {
            if slot.mode != Mode::Seed {
                return self.patches.has(slot);
            }
            let Some(seeded) = self.seeds.get(&slot.destination) else {
                return false;
            };
            slot.object = seeded.object;
            slot.private = seeded.private;
            true
        });
        generation
    }

    /// Whether Gripsack made this directory.
    pub fn made(&self, directory: &str) -> bool {
        self.directories.contains(directory)
    }

    /// The directories Gripsack made that no destination of `to` needs.
    pub(super) fn leaving(&self, to: &Generation) -> BTreeSet<String> {
        let needing = needing(to);
        self.directories
            .iter()
            .filter(|directory| !needed(directory.as_bytes(), &needing))
            .cloned()
            .collect()
    }

    /// The ledger of the switch from `from`, as [`Origins::left`] gives it,
    /// to what `to` found: the origins, seeds and keys held for `from` and
    /// those of `to`, the directories `from` has and those the switch makes.
    pub(super) fn switching(
        &self,
        from: Option<&Generation>,
        to: impl IntoIterator<Item = Found>,
        coming: BTreeMap<String, Vec<Key>>,
        made: BTreeSet<String>,
    ) -> Self {
        let mut paths: BTreeMap<_, _> = from
            .into_iter()
            .flat_map(|from| &from.slots)
            .filter_map(|slot| {
                self.paths
                    .get(&slot.destination)
                    .map(|origin| (slot.destination.clone(), *origin))
            })
            .collect();
        let mut seeds: BTreeMap<_, _> = from
            .into_iter()
            .flat_map(|from| &from.slots)
            .filter(|slot| slot.mode == Mode::Seed)
            .map(|slot| {
                let seeded = Seeded {
                    object: slot.object,
                    private: slot.private,
                };
                (slot.destination.clone(), seeded)
            })
            .collect();
        for found in to {
            if let Some(seed) = found.seed {
                seeds.insert(found.destination.clone(), seed);
            }
            paths.insert(found.destination, found.origin);
        }
        let needing = from.map(needing).unwrap_or_default();
        // One that is still where a destination comes makes way for it.
        let comes = |directory: &str| {
            std::iter::successors(Some(directory), |path| super::stage::above(path))
                .any(|path| paths.contains_key(path))
        };
        let mut directories = made;
        directories.extend(
            self.directories
                .iter()
                .filter(|directory| needed(directory.as_bytes(), &needing) || comes(directory))
                .cloned(),
        );
        Self {
            paths,
            directories,
            seeds,
            patches: self.patches.switching(from, coming),
            ..Self::default()
        }
    }

    /// Every object it names.
    pub fn objects(&self) -> impl Iterator<Item = Sha256> + '_ {
        self.paths.values().flatten().map(|kept| kept.object)
    }

    /// Every destination with something to put back, and its object.
    pub fn kept(&self) -> impl Iterator<Item = (&str, Sha256)> + '_ {
        self.paths
            .iter()
            .filter_map(|(path, kept)| kept.map(|kept| (path.as_str(), kept.object)))
    }
}

/// The destinations as the kernel compares them.
pub(super) fn destinations(generation: &Generation) -> Vec<Vec<u8>> {
    generation
        .slots
        .iter()
        .map(|slot| slot.destination.as_bytes().to_vec())
        .collect()
}

/// The destinations that need the directories above them: where nothing is
/// deployed, none.
fn needing(generation: &Generation) -> Vec<Vec<u8>> {
    generation
        .slots
        .iter()
        .filter(|slot| slot.mode != Mode::Absent)
        .map(|slot| slot.destination.as_bytes().to_vec())
        .collect()
}

/// What a switch replaces the state directory's `origins` with, and what it
/// may replace at each destination, or does where it lets one go.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Entering {
    /// `None`: the ledger is already this one.
    pub(super) origins: Option<Origins>,
    pub(super) admissions: Admissions,
    pub(super) releases: Releases,
}

impl Entering {
    /// Make the ledger the switch needs durable: before `pending`.
    pub(super) fn save<F: Fs>(&self, fs: &F, dir: &F::Dir) -> io::Result<()> {
        match &self.origins {
            Some(origins) => origins.write(fs, dir),
            None => Ok(()),
        }
    }
}
