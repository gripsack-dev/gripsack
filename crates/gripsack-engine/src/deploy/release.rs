//! Spec: docs/spec/deploy.md
//!
//! `grip release`: a switch to the current generation without some of its
//! paths, which keep what they show (`DEP-73`). What the switch does at each
//! of them is in `pending`, as consent is: a convergence that is cut short
//! does the same when it is recovered, and no generation says anything of it.

use super::generation::{Displaced, Generation, Mode, Slot, digest, sha};
use super::interpret::{Kind, Record};
use super::keys::View;
use super::observe::{self, Directories, Place};
use super::origins::{Entering, Origins};
use super::stage::{self, Body, Publish, place, seen, store_keys};
use super::{Converging, DeployCaps, DeployError, Settled, Staged, commit, layout};
use crate::port::{Fs, FsRead, Name, ObjectKind};
use crate::store::{Area, Sha256};
use gripsack_kernel::deploy::{self as kernel, Live};
use gripsack_kernel::release::{self, Letting as KernelLetting, Release as Needs};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;

/// By destination.
pub(super) type Releases = BTreeMap<String, Release>;

/// What a switch does at a path it lets go.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Release {
    letting: Letting,
    /// What stood there before Gripsack, when it does not return: it gets a
    /// record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    forsaken: Option<Displaced>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Letting {
    /// The link becomes this file.
    Shown(Displaced),
    /// The block with these lines loses its markers.
    Stripped(Sha256),
    Untouched,
}

impl Letting {
    fn kernel(self) -> KernelLetting {
        match self {
            Letting::Shown(kept) => KernelLetting::Shown(kept.kernel()),
            Letting::Stripped(object) => KernelLetting::Stripped(digest(&object)),
            Letting::Untouched => KernelLetting::Untouched,
        }
    }
}

/// `from` as the switch leaves it: without the paths it does nothing at.
pub(super) fn letting_go(mut from: Generation, releases: &Releases) -> Generation {
    from.slots.retain_mut(|slot| {
        let Some(release) = releases.get(&slot.destination) else {
            return true;
        };
        let Some(entry) = release::leaving(slot.entry(), release.letting.kernel()) else {
            return false;
        };
        slot.object = sha(&entry.object);
        slot.displaced = entry.origin.as_ref().map(Displaced::of);
        true
    });
    from
}

/// The records of what does not return.
pub(super) fn records(releases: &Releases, entering: u64) -> impl Iterator<Item = Record> + '_ {
    releases.iter().filter_map(move |(destination, release)| {
        let kept = release.forsaken?;
        Some(Record {
            destination: destination.clone(),
            object: kept.object,
            perm: kept.perm,
            generation: entering,
            kind: Kind::Unrestored,
            inside: Vec::new(),
        })
    })
}

/// The switch to the current generation without its paths that `covers`
/// names; `None` when it has none of them.
///
/// # Errors
///
/// `E0709` for a command, and for a link to a directory; `E0504` for a block
/// whose markers cannot be placed; `E0508` when the file a link shows is not
/// in the store; what the port refuses. Nothing outside the state directory
/// has changed.
pub fn release<F: Fs, S>(
    settled: &Settled,
    covers: &dyn Fn(&str) -> bool,
    caps: &DeployCaps<'_, F, S>,
) -> Result<Option<(Converging, Vec<String>)>, DeployError> {
    let fs = caps.fs;
    let layout = layout(fs, caps.state)?;
    let Some(number) = settled.current else {
        return Ok(None);
    };
    let current = super::read_generation(fs, &layout.generations, number)?;
    let going: Vec<String> = current
        .slots
        .iter()
        .map(|slot| slot.destination.clone())
        .filter(|destination| covers(destination))
        .collect();
    if going.is_empty() {
        return Ok(None);
    }
    let ledger = Origins::read(fs, &layout.dir)?;
    let origins = Origins::of(fs, &layout.dir, Some(&current))?;
    let from = origins.left(current.clone());
    let letting = LettingGo {
        caps,
        number,
        dirs: Directories::new(true),
        state: layout.path.clone(),
    };
    let mut releases = Releases::new();
    for destination in &going {
        // A path that is Gripsack's only in name: a seed that found a file.
        let release = match from.slot(destination) {
            Some(slot) => letting.release(slot)?,
            None => Release {
                letting: Letting::Untouched,
                forsaken: None,
            },
        };
        releases.insert(destination.clone(), release);
    }
    fs.sync_dir(caps.state.home().private())?;
    let mut generation = origins.joined(current);
    generation
        .slots
        .retain(|slot| !releases.contains_key(&slot.destination));
    let switching = origins.switching(
        Some(&from),
        Vec::new(),
        BTreeMap::new(),
        std::collections::BTreeSet::new(),
    );
    let to = stage::lessened(caps, &layout, settled, &generation)?;
    let staged = Staged {
        from: Some(number),
        to,
        captures: Vec::new(),
        entering: Entering {
            origins: (ledger.as_ref() != Some(&switching)).then_some(switching),
            releases,
            ..Entering::default()
        },
    };
    Ok(Some((commit::commit(staged, fs, &layout)?, going)))
}

struct LettingGo<'a, F: Fs, S> {
    caps: &'a DeployCaps<'a, F, S>,
    number: u64,
    dirs: Directories<F::Dir>,
    state: PathBuf,
}

impl<F: Fs, S> LettingGo<'_, F, S> {
    fn release(&self, slot: &Slot) -> Result<Release, DeployError> {
        let fs = self.caps.fs;
        let refused = |why| DeployError::Unreleasable {
            destination: slot.destination.clone(),
            why,
        };
        if slot.command {
            return Err(refused(Unreleasable::Command));
        }
        let place = place(slot, self.caps.home, &self.state)?;
        let (live, _) = seen(fs, &self.dirs, &place, View::leaving(slot))?;
        let entry = slot.entry();
        let (letting, stands) = match release::decide(&entry, &live) {
            Needs::Materialize => {
                let shown = self
                    .shown(slot, &place)?
                    .ok_or_else(|| refused(Unreleasable::Directory))?;
                let kept = shown.kernel();
                (
                    Letting::Shown(shown),
                    Live::Node {
                        object: kept.object,
                        perm: kept.perm,
                    },
                )
            }
            Needs::Strip(lines) => (Letting::Stripped(sha(&lines)), live),
            Needs::LetGo => {
                if slot.mode == Mode::Block && self.unplaced(&place)? {
                    return Err(DeployError::MalformedBlock(slot.destination.clone()));
                }
                (Letting::Untouched, live)
            }
        };
        let forsaken = match &slot.keys {
            Some(keys) => {
                let had: Vec<_> = keys
                    .values
                    .iter()
                    .filter_map(|key| Some((key.path.clone(), key.displaced.clone()?)))
                    .collect();
                if had.is_empty() {
                    None
                } else {
                    let home = self.caps.state.home();
                    Some(store_keys(fs, home, &place, keys.format, &had)?)
                }
            }
            None => release::forsaken(&entry, &stands)
                .as_ref()
                .map(Displaced::of),
        };
        Ok(Release { letting, forsaken })
    }

    /// Whether the file has markers the grammar cannot place.
    fn unplaced(&self, place: &Place) -> io::Result<bool> {
        let fs = self.caps.fs;
        let Some((dir, _)) = self.dirs.reach(fs, &place.parent)? else {
            return Ok(false);
        };
        match fs.metadata(&dir, &place.name) {
            Ok(meta) if meta.kind == ObjectKind::File => {
                Ok(observe::span(&fs.read(&dir, &place.name)?).is_err())
            }
            Ok(_) => Ok(false),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// The file a link of Gripsack's shows, stored to stand in its place;
    /// `None` for a directory.
    fn shown(&self, slot: &Slot, place: &Place) -> Result<Option<Displaced>, DeployError> {
        let fs = self.caps.fs;
        let link = |target: PathBuf| -> Result<_, DeployError> {
            let (dir, _) = self
                .dirs
                .reach(fs, &place.parent)?
                .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
            // A link has the bits every link has here.
            let perm = observe::twelve(&fs.metadata(&dir, &place.name)?);
            Ok((Body::Link { target }, perm))
        };
        let (body, perm) = match &slot.external_target {
            Some(target) => link(PathBuf::from(target))?,
            None => {
                let source = slot
                    .source
                    .as_ref()
                    .map(|source| self.state.join(source))
                    .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData))?;
                let missing = || DeployError::MissingObject {
                    generation: self.number,
                    object: slot.object,
                };
                let (dir, name, kind) = stage::located(fs, &source)?.ok_or_else(missing)?;
                match kind {
                    ObjectKind::Symlink => {
                        let target = fs.read_link(&dir, &name)?;
                        let as_link = link(target)?;
                        if published(place, &as_link.0).digest() == slot.object {
                            // A link of the workspace, deployed as the link it is.
                            as_link
                        } else {
                            // A link in a tool's tree: the file it leads to.
                            let (dir, name, kind) = followed(fs, source)?.ok_or_else(missing)?;
                            match self.file(&dir, &name, kind)? {
                                Some(file) => file,
                                None => return Ok(None),
                            }
                        }
                    }
                    ObjectKind::File | ObjectKind::Dir | ObjectKind::Other => {
                        match self.file(&dir, &name, kind)? {
                            Some(file) => file,
                            None => return Ok(None),
                        }
                    }
                }
            }
        };
        let publish = published(place, &body);
        let object = stage::put(fs, self.caps.state.home(), &publish, publish.digest())?;
        Ok(Some(Displaced { object, perm }))
    }

    fn file(&self, dir: &F::Dir, name: &Name, kind: ObjectKind) -> io::Result<Option<(Body, u16)>> {
        if kind != ObjectKind::File {
            return Ok(None);
        }
        let fs = self.caps.fs;
        let executable = fs.metadata(dir, name)?.permissions.bits() & 0o111 != 0;
        let bytes = fs.read(dir, name)?;
        Ok(Some((
            Body::File { bytes, executable },
            kernel::bits(executable, false),
        )))
    }
}

/// More links than any real path has: a cycle.
const LINKS: usize = 40;

/// What stands at the end of the links at `path`.
fn followed<F: FsRead>(fs: &F, path: PathBuf) -> io::Result<Option<(F::Dir, Name, ObjectKind)>> {
    let mut path = path;
    for _ in 0..LINKS {
        let Some((dir, name, kind)) = stage::located(fs, &path)? else {
            return Ok(None);
        };
        if kind != ObjectKind::Symlink {
            return Ok(Some((dir, name, kind)));
        }
        let target = fs.read_link(&dir, &name)?;
        path.pop();
        path.push(target);
    }
    Ok(None)
}

/// `body` under the destination's name, as the machine puts it back.
fn published(place: &Place, body: &Body) -> Publish {
    Publish {
        area: Area::Private,
        name: place.name.clone(),
        body: body.clone(),
    }
}

/// Why a path cannot be let go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unreleasable {
    /// It is a command of a tool.
    Command,
    /// It is a link to a directory.
    Directory,
}
