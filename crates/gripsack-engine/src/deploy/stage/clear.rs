//! Spec: docs/spec/deploy.md
//!
//! What stands in the way of a destination above or below it: a path that
//! this switch leaves, or a file of the user's where a directory has to be
//! (`DEP-52`), and the directories the switch makes (`DEP-63`).

use super::super::generation::{Displaced, Generation, Mode, Slot};
use super::super::keys::View;
use super::super::observe::{self, Directories, Place};
use super::super::origins::{Origins, destinations};
use super::super::{DeployError, InTheWay};
use super::decide::{Consent, place, seen_read};
use super::patch::turns;
use crate::port::{FsRead, Name, ObjectKind};
use gripsack_kernel::crossing::{self, Clearance};
use gripsack_kernel::deploy::Live;
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};

/// What the switch finds once the paths it leaves are gone.
#[derive(Debug, Default)]
pub(super) struct Cleared {
    /// The destinations where nothing will stand: below a path that goes,
    /// with that path, or a directory of Gripsack's that holds only what goes.
    empty: BTreeMap<String, Option<String>>,
    /// The directories the switch makes.
    pub(super) made: BTreeSet<String>,
}

impl Cleared {
    /// Whether nothing will stand at the destination when it is entered.
    pub(super) fn is_empty(&self, destination: &str) -> bool {
        self.empty.contains_key(destination)
    }

    /// The path that goes and that the destination is below.
    pub(super) fn root(&self, destination: &str) -> Option<&str> {
        self.empty.get(destination)?.as_deref()
    }
}

/// The switch whose paths may cross.
pub(super) struct Crossing<'a, F: FsRead> {
    pub(super) fs: &'a F,
    pub(super) dirs: &'a Directories<F::Dir>,
    pub(super) home: &'a Path,
    pub(super) state: &'a Path,
    pub(super) origins: &'a Origins,
    pub(super) consent: &'a Consent,
    /// The directories recorded as keeping no permission bits.
    pub(super) modeless: &'a BTreeSet<PathBuf>,
}

/// The directory a destination or a directory of one is in, as the manifest
/// spells it; `None` for one directly in `~` or `/`.
pub(in crate::deploy) fn above(path: &str) -> Option<&str> {
    let (parent, _) = path.rsplit_once('/')?;
    (!parent.is_empty() && parent != "~").then_some(parent)
}

/// Whether `path` is inside `root`, spelled the same.
fn inside(root: &str, path: &str) -> bool {
    path.strip_prefix(root)
        .is_some_and(|rest| rest.starts_with('/'))
}

impl<F: FsRead> Crossing<'_, F> {
    /// Look at every path only `from` has that crosses one of `to`, and
    /// refuse when it, or a file of the user's, stays in the way.
    ///
    /// # Errors
    ///
    /// `E0518`; `E0519` for a path that comes to or from `patch`; what the
    /// port refuses.
    pub(super) fn clear(
        &self,
        from: Option<&Generation>,
        to: &Generation,
    ) -> Result<Cleared, DeployError> {
        let mut cleared = Cleared::default();
        let coming = destinations(to);
        let mut roots = BTreeSet::new();
        let mut gone = BTreeSet::new();
        for slot in from.into_iter().flat_map(|from| &from.slots) {
            if to.slot(&slot.destination).is_some() {
                continue;
            }
            let crossed = crossing::crosses(slot.destination.as_bytes(), &coming)
                .and_then(|index| to.slots.get(index));
            let Some(crossed) = crossed else {
                gone.insert(slot.destination.as_str());
                continue;
            };
            let place = place(slot, self.home, self.state)?;
            if inside(&slot.destination, &crossed.destination) && self.is_dir(&place)? {
                // The user made a directory of it: nothing is in the way.
                continue;
            }
            match self.clearance(slot, crossed, &place)? {
                Clearance::Clear | Clearance::Release => {}
                Clearance::Aside => continue,
                Clearance::Blocked => return Err(self.blocked(slot, crossed, &place)?),
            }
            gone.insert(slot.destination.as_str());
            roots.insert(slot.destination.as_str());
        }
        for slot in &to.slots {
            turns(from.and_then(|from| from.slot(&slot.destination)), slot)?;
            let below = roots
                .iter()
                .find(|root| inside(root, &slot.destination))
                .copied();
            if below.is_some() || self.vacated(slot, &gone)? {
                let root = below.map(str::to_owned);
                cleared.empty.insert(slot.destination.clone(), root);
            }
            self.make(slot, below, &mut cleared.made)?;
        }
        Ok(cleared)
    }

    fn clearance(
        &self,
        slot: &Slot,
        crossed: &Slot,
        place: &Place,
    ) -> Result<Clearance, DeployError> {
        let below = inside(&crossed.destination, &slot.destination);
        let spelled = below || inside(&slot.destination, &crossed.destination);
        let over = self::place(crossed, self.home, self.state)?;
        let consented = self.consent.covers(place, &slot.destination)
            || self.consent.covers(&over, &crossed.destination);
        let live = self.live(slot, place)?;
        let entry = slot.entry();
        Ok(crossing::clears(&entry, &live, spelled, consented, below))
    }

    /// Why a path does not make way: consent alone would let an origin go.
    fn blocked(&self, slot: &Slot, crossed: &Slot, place: &Place) -> io::Result<DeployError> {
        let (path, destination) = (&slot.destination, &crossed.destination);
        let live = self.live(slot, place)?;
        let why = if !inside(path, destination) && !inside(destination, path) {
            InTheWay::Spelling
        } else if crossing::clears(&slot.entry(), &live, true, true, false) == Clearance::Release {
            InTheWay::Origin
        } else {
            InTheWay::Theirs
        };
        Ok(DeployError::Blocked {
            path: path.clone(),
            destination: destination.clone(),
            why,
        })
    }

    /// A path of the current generation as apply observes it.
    fn live(&self, slot: &Slot, place: &Place) -> io::Result<Live> {
        let seen = seen_read(self.fs, self.dirs, place, View::leaving(slot))?;
        Ok(match seen.modeless {
            Some((live, directory)) if self.modeless.contains(&directory) => live,
            _ => seen.live,
        })
    }

    fn is_dir(&self, place: &Place) -> io::Result<bool> {
        Ok(self.kind(&place.parent, &place.name)? == Some(ObjectKind::Dir))
    }

    /// What is at `parent/name`, a link not followed.
    fn kind(&self, parent: &Path, name: &Name) -> io::Result<Option<ObjectKind>> {
        let Some((dir, _)) = self.dirs.reach(self.fs, parent)? else {
            return Ok(None);
        };
        match self.fs.metadata(&dir, name) {
            Ok(meta) => Ok(Some(meta.kind)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Whether the destination is a directory that Gripsack made and that
    /// holds nothing but its like and paths that go.
    fn vacated(&self, slot: &Slot, gone: &BTreeSet<&str>) -> io::Result<bool> {
        if !self.origins.made(&slot.destination) {
            return Ok(false);
        }
        let place = place(slot, self.home, self.state)?;
        if !self.is_dir(&place)? {
            return Ok(false);
        }
        let Some((dir, _)) = self.dirs.reach(self.fs, &place.path)? else {
            return Ok(false);
        };
        self.holds_only(&dir, &slot.destination, gone)
    }

    fn holds_only(&self, dir: &F::Dir, path: &str, gone: &BTreeSet<&str>) -> io::Result<bool> {
        for name in self.fs.read_dir(dir)? {
            let Some(text) = name.as_os_str().to_str() else {
                return Ok(false);
            };
            let child = format!("{path}/{text}");
            if gone.contains(child.as_str()) {
                continue;
            }
            let nested = self.origins.made(&child)
                && self.fs.metadata(dir, &name)?.kind == ObjectKind::Dir
                && self.holds_only(&self.fs.open_dir(dir, &name)?, &child, gone)?;
            if !nested {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The directories above a destination that are not there, or are where
    /// a path goes (`below`).
    fn make(
        &self,
        slot: &Slot,
        below: Option<&str>,
        made: &mut BTreeSet<String>,
    ) -> Result<(), DeployError> {
        // Where nothing is deployed no directory is needed.
        let mut at = match slot.mode {
            Mode::Absent => None,
            Mode::Link | Mode::Whole | Mode::Copy | Mode::Block | Mode::Patch | Mode::Seed => {
                above(&slot.destination)
            }
        };
        while let Some(directory) = at {
            at = above(directory);
            if made.contains(directory) {
                continue;
            }
            let goes = below.is_some_and(|root| root == directory || inside(root, directory));
            if !goes {
                let path = observe::absolute(self.home, directory);
                if self.dirs.reach(self.fs, &path)?.is_some() {
                    break;
                }
                let name = path
                    .file_name()
                    .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
                let parent = path.parent().unwrap_or(Path::new("/"));
                let name = Name::new(name).map_err(io::Error::from)?;
                if self.kind(parent, &name)?.is_some() {
                    return Err(DeployError::Blocked {
                        path: directory.to_owned(),
                        destination: slot.destination.clone(),
                        why: InTheWay::Theirs,
                    });
                }
            }
            made.insert(directory.to_owned());
        }
        Ok(())
    }
}

/// The destination of `to` that `path` is inside, spelled the same.
pub(in crate::deploy) fn over<'g>(to: &'g Generation, path: &str) -> Option<&'g Slot> {
    to.slots.iter().find(|slot| inside(&slot.destination, path))
}

/// `from` as converge leaves it: a path that crosses one of `to` has no
/// origin to go back to, and the origins so released.
pub(in crate::deploy) fn released(
    mut from: Generation,
    to: &Generation,
) -> (Generation, Vec<(String, Displaced)>) {
    let coming = destinations(to);
    let mut released = Vec::new();
    for slot in &mut from.slots {
        if to.slot(&slot.destination).is_none()
            && crossing::crosses(slot.destination.as_bytes(), &coming).is_some()
            && let Some(origin) = slot.displaced.take()
        {
            released.push((slot.destination.clone(), origin));
        }
    }
    (from, released)
}
