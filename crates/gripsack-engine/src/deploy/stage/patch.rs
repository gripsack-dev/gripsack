//! Spec: docs/spec/patch.md
//!
//! Stage of a destination of `patch`: its keys, the document that stands
//! there, and what consent stores.

use super::super::generation::{self, Admission, Displaced, Keys, Mode, Slot};
use super::super::keys::{self, Held, Reading, View};
use super::super::observe::{Directories, Place};
use super::super::origins::Found;
use super::super::{DeployError, Unpatched};
use super::Drifted;
use super::admit::put;
use super::locate::located;
use super::observe_slot::{Observed, Observing};
use super::publish::{Body, Publish};
use crate::port::{Fs, FsRead, ObjectKind};
use crate::store::{Area, Home};
use gripsack_kernel::deploy::{self as kernel, Action, Entry, Live};
use gripsack_manifest::document::{Format, keys as keys_of, shown};
use gripsack_manifest::model::PatchKeys;
use std::io;
use std::path::Path;

/// The keys of an entry: written in it, or the values of its file.
pub(super) fn patch_keys<F: FsRead>(
    fs: &F,
    workspace: &Path,
    format: Format,
    keys: &PatchKeys,
) -> Result<Keys, DeployError> {
    let path = match keys {
        PatchKeys::Inline(keys) => return Ok(Keys::new(format, keys.clone())),
        PatchKeys::File(path) => path,
    };
    let refused = |why: String| DeployError::PatchSource {
        path: path.to_string(),
        why,
    };
    let Some((dir, name, ObjectKind::File)) = located(fs, &workspace.join(path.as_str()))? else {
        return Err(refused("it is no regular file".to_owned()));
    };
    let bytes = fs.read(&dir, &name)?;
    let text = std::str::from_utf8(&bytes).map_err(|_| refused("it is not UTF-8 text".into()))?;
    let keys = keys_of(format, text).map_err(refused)?;
    Ok(Keys::new(format, keys))
}

/// Refuse a path that comes from another way of deploying a file, or goes to
/// one: whose the rest of the file would be has no answer (`DEP-72`).
pub(super) fn turns(from: Option<&Slot>, to: &Slot) -> Result<(), DeployError> {
    let Some(from) = from else {
        return Ok(());
    };
    let word = |slot: &Slot| match &slot.keys {
        Some(keys) => format!("patch of {}", keys.format.document().word()),
        None => slot.mode.word().to_owned(),
    };
    let formats = |slot: &Slot| slot.keys.as_ref().map(|keys| keys.format);
    if formats(from) == formats(to) {
        return Ok(());
    }
    Err(DeployError::Unpatched {
        destination: to.destination.clone(),
        why: Unpatched::Mode {
            from: word(from),
            to: word(to),
        },
    })
}

/// What stands where a document is wanted.
pub(super) enum Standing {
    Nothing,
    File(Vec<u8>),
    Other,
}

impl Standing {
    fn reading(&self, view: View<'_>) -> Result<Reading, Unpatched> {
        let bytes = match self {
            Standing::Nothing => None,
            Standing::File(bytes) => Some(bytes.as_slice()),
            Standing::Other => return Err(Unpatched::NotAFile),
        };
        keys::reading(bytes, view).map_err(|fault| Unpatched::Document(fault.to_string()))
    }
}

/// The document at `place`; nothing where nothing will stand (`empty`).
pub(super) fn document<F: FsRead>(
    fs: &F,
    dirs: &Directories<F::Dir>,
    place: &Place,
    empty: bool,
) -> io::Result<Standing> {
    let Some((dir, _)) = dirs.reach(fs, &place.parent)?.filter(|_| !empty) else {
        return Ok(Standing::Nothing);
    };
    match fs.metadata(&dir, &place.name) {
        Ok(meta) if meta.kind == ObjectKind::File => {
            Ok(Standing::File(fs.read(&dir, &place.name)?))
        }
        Ok(_) => Ok(Standing::Other),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Standing::Nothing),
        Err(error) => Err(error),
    }
}

fn with(slot: &Slot, reading: &Reading) -> Slot {
    let keys = slot.keys.as_ref().map(|keys| Keys {
        format: keys.format,
        values: reading.keys.clone(),
    });
    Slot {
        keys,
        ..slot.clone()
    }
}

/// The slot `plan` compares: with what each key had before.
pub(super) fn entered<F: FsRead>(
    fs: &F,
    dirs: &Directories<F::Dir>,
    place: &Place,
    empty: bool,
    (from, slot): (Option<&Slot>, &Slot),
) -> io::Result<Slot> {
    let found = document(fs, dirs, place, empty)?.reading(View::entering(from, slot));
    Ok(found.map_or_else(|_| slot.clone(), |reading| with(slot, &reading)))
}

/// A rollback into `slot`: the keys it enters and what it may replace, which
/// is exactly what the generation replaced when it was made (`DEP-20`).
/// `None` when something else is there: converge leaves it.
pub(super) fn again(
    found: &Standing,
    from: Option<&Slot>,
    slot: &Slot,
) -> Option<(Reading, Option<Admission>)> {
    let reading = found.reading(View::entering(from, slot)).ok()?;
    if reading.theirs.is_empty() {
        return Some((reading, None));
    }
    let once = |((path, value), held): &(Held, bool)| {
        let key = slot.keys.as_ref().and_then(|keys| keys.key(path));
        !held && key.is_some_and(|key| key.displaced.as_ref() == Some(value))
    };
    if !reading.theirs.iter().all(once) {
        return None;
    }
    let admitted = consented(&reading.live, None)?;
    Some((reading, Some(admitted)))
}

/// The right to replace exactly the values that stand in the way.
fn consented(live: &Live, kept: Option<Displaced>) -> Option<Admission> {
    let object = keys::standing_in_the_way(live)?;
    Some(Admission {
        object,
        perm: 0,
        kept,
    })
}

/// Store `keys` as a document of their own, under the destination's name.
pub(in crate::deploy) fn store<F: Fs>(
    fs: &F,
    home: &Home<F::Dir>,
    place: &Place,
    format: generation::KeyFormat,
    held: &[Held],
) -> Result<Displaced, DeployError> {
    let text = keys::kept(format, held).map_err(|fault| io::Error::other(fault.to_string()))?;
    let publish = Publish {
        area: Area::Private,
        name: place.name.clone(),
        body: Body::File {
            bytes: text.into_bytes(),
            executable: false,
        },
    };
    let object = put(fs, home, &publish, publish.digest())?;
    fs.sync_dir(home.private())?;
    Ok(Displaced {
        object,
        perm: 0o600,
    })
}

impl<F: Fs, S> Observing<'_, F, S> {
    /// A destination of `patch`: what its document has at the entry's keys.
    pub(super) fn observe_keys(
        &self,
        dirs: &Directories<F::Dir>,
        (from, slot): (Option<&Slot>, &Slot),
        place: &Place,
        found: &mut Observed,
    ) -> Result<(), DeployError> {
        let fs = self.caps.fs;
        let refused = |why| DeployError::Unpatched {
            destination: slot.destination.clone(),
            why,
        };
        let empty = self.cleared.is_empty(&slot.destination);
        let reading = document(fs, dirs, place, empty)?
            .reading(View::entering(from, slot))
            .map_err(refused)?;
        let slot = with(slot, &reading);
        let from_entry = from.map(Slot::entry);
        let decided =
            |entry: &Entry| kernel::decide(from_entry.as_ref(), Some(entry), &reading.live);
        let mut entry = slot.entry();
        let mut action = decided(&entry);
        if matches!(action, Action::Drift) {
            if !self.consent.covers(place, &slot.destination) {
                let keys = reading.theirs.iter();
                found.drifted.push(Drifted {
                    destination: slot.destination.clone(),
                    path: place.path.clone(),
                    bits_only: false,
                    keys: keys.map(|((path, _), _)| shown(path)).collect(),
                });
            } else {
                // What a key had before Gripsack is in the ledger; what
                // someone put there since gets a record.
                let evicted: Vec<Held> = reading
                    .theirs
                    .iter()
                    .filter(|(_, held)| *held)
                    .map(|(key, _)| key.clone())
                    .collect();
                let kept = match &slot.keys {
                    Some(keys) if !evicted.is_empty() => {
                        let home = self.caps.state.home();
                        Some(store(fs, home, place, keys.format, &evicted)?)
                    }
                    Some(_) | None => None,
                };
                if let Some(admitted) = consented(&reading.live, kept) {
                    entry.takeover = Some(admitted.observed().kernel());
                    found.admissions.insert(slot.destination.clone(), admitted);
                }
                action = decided(&entry);
            }
        }
        debug_assert_eq!(slot.mode, Mode::Patch);
        found.entered.push(Found::keys(&slot));
        found
            .coming
            .insert(slot.destination.clone(), reading.coming);
        found.actions.push(action);
        found.slots.push(slot);
        Ok(())
    }
}
