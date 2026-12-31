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

use super::generation::{Admissions, Displaced, Generation, digest};
use crate::port::{Fs, FsRead, Name};
use crate::store::Sha256;
use gripsack_kernel::crossing::needed;
use gripsack_kernel::deploy::{Held, Kept};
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
}

impl Default for Origins {
    fn default() -> Self {
        Self {
            format: OriginsFormat::lit::<1>(),
            paths: BTreeMap::new(),
            directories: BTreeSet::new(),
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
        for slot in generations.into_iter().flat_map(|found| &found.slots) {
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

    /// `generation` with the origins of now in place of those it was written
    /// with.
    pub fn joined(&self, mut generation: Generation) -> Generation {
        for slot in &mut generation.slots {
            slot.displaced = self.paths.get(&slot.destination).copied().flatten();
        }
        generation
    }

    /// Whether Gripsack made this directory.
    pub fn made(&self, directory: &str) -> bool {
        self.directories.contains(directory)
    }

    /// The directories Gripsack made that no destination of `to` needs.
    pub(super) fn leaving(&self, to: &Generation) -> BTreeSet<String> {
        let needing = destinations(to);
        self.directories
            .iter()
            .filter(|directory| !needed(directory.as_bytes(), &needing))
            .cloned()
            .collect()
    }

    /// The ledger of the switch from `from` to `to`: the origins held for
    /// `from` and those `to` found, the directories `from` has and those the
    /// switch makes.
    pub(super) fn switching(
        &self,
        from: Option<&Generation>,
        to: impl IntoIterator<Item = (String, Option<Displaced>)>,
        made: BTreeSet<String>,
    ) -> Self {
        let needing = from.map(destinations).unwrap_or_default();
        let mut directories = made;
        directories.extend(
            self.directories
                .iter()
                .filter(|directory| needed(directory.as_bytes(), &needing))
                .cloned(),
        );
        let mut paths: BTreeMap<_, _> = from
            .into_iter()
            .flat_map(|from| &from.slots)
            .filter_map(|slot| {
                self.paths
                    .get(&slot.destination)
                    .map(|origin| (slot.destination.clone(), *origin))
            })
            .collect();
        paths.extend(to);
        Self {
            paths,
            directories,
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

/// What a switch replaces the state directory's `origins` with, and what it
/// may replace at each destination.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Entering {
    /// `None`: the ledger is already this one.
    pub(super) origins: Option<Origins>,
    pub(super) admissions: Admissions,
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
