//! Spec: docs/spec/deploy.md
//!
//! Stage's observation of each destination of the plan: its action, what a
//! take-over stores, and what stays drifted.

use super::super::generation::{self, Displaced, Generation, Key, Mode, Slot};
use super::super::keys::View;
use super::super::observe::{self, Bits, Directories, Place};
use super::super::origins::{Found, Origins};
use super::super::retained;
use super::super::{DeployCaps, DeployError, Layout};
use super::Consent;
use super::Drifted;
use super::admit::take;
use super::clear::Cleared;
use super::decide::{admission, admitted, inside, ledger, place, private_bit, seen};
use super::plan::CopyAliases;
use crate::port::{Fs, ObjectKind};
use crate::progress::Task;
use crate::store::Home;
use gripsack_kernel::deploy::{self as kernel, Action, Entry, Held, Kept, Live};
use std::collections::BTreeMap;
use std::io;
use std::path::Path;

/// What every destination is observed against.
pub(super) struct Observing<'a, F: Fs, S> {
    pub(super) caps: &'a DeployCaps<'a, F, S>,
    pub(super) state: &'a Path,
    /// The generation being left ([`Origins::left`]).
    pub(super) current: Option<&'a Generation>,
    pub(super) origins: &'a Origins,
    pub(super) consent: &'a Consent,
    pub(super) cleared: &'a Cleared,
    pub(super) aliases: CopyAliases,
}

/// What observing the plan's destinations found, in the plan's order.
#[derive(Default)]
pub(super) struct Observed {
    pub(super) slots: Vec<Slot>,
    pub(super) drifted: Vec<Drifted>,
    pub(super) actions: Vec<Action>,
    pub(super) captures: Vec<retained::Request>,
    pub(super) admissions: generation::Admissions,
    /// What the ledger is told of the destinations the switch has.
    pub(super) entered: Vec<Found>,
    /// The keys the switch adds to each file it patches.
    pub(super) coming: BTreeMap<String, Vec<Key>>,
}

/// Store what stands at `place`: an origin, or what a take-over evicts.
pub(super) fn keep<F: Fs>(
    fs: &F,
    home: &Home<F::Dir>,
    dirs: &Directories<F::Dir>,
    place: &Place,
    bits: Bits,
    live: &Live,
) -> Result<Kept, DeployError> {
    let Some((dir, _)) = dirs.reach(fs, &place.parent)? else {
        return Err(DeployError::Io(io::ErrorKind::NotFound.into()));
    };
    take(fs, home, &dir, place, bits, live)
}

impl<F: Fs, S> Observing<'_, F, S> {
    /// Observe every destination of `planned`, then record which of the
    /// probed directories keep no permission bits.
    pub(super) fn observe_all(
        &self,
        layout: &Layout<F::Dir>,
        dirs: &Directories<F::Dir>,
        planned: &Generation,
        task: &Task<'_>,
    ) -> Result<Observed, DeployError> {
        let fs = self.caps.fs;
        let mut found = Observed::default();
        let mut observed = task.tally();
        for (unit, slot) in (0u32..).zip(&planned.slots) {
            observed.during("deploy observe", Some(unit), || {
                self.observe(dirs, slot, &mut found)
            })?;
        }
        observed.finish();
        observe::record_modeless(fs, &layout.dir, &dirs.probed())?;
        Ok(found)
    }

    fn observe(
        &self,
        dirs: &Directories<F::Dir>,
        slot: &Slot,
        found: &mut Observed,
    ) -> Result<(), DeployError> {
        let fs = self.caps.fs;
        let place = place(slot, self.caps.home, self.state)?;
        let entered = match self.cleared.root(&slot.destination) {
            Some(root) => Place::new(self.caps.home, self.state, root, "")?,
            None => place.clone(),
        };
        if inside(fs, dirs, &entered, self.caps.workspace, self.state)? {
            return Err(DeployError::Inside(slot.destination.clone()));
        }
        let from = self
            .current
            .and_then(|generation| generation.slot(&slot.destination));
        if slot.mode == Mode::Patch {
            return self.observe_keys(dirs, (from, slot), &place, found);
        }
        let from_entry = from.map(Slot::entry);
        let (live, bits) = if self.cleared.is_empty(&slot.destination) {
            (Live::Absent, Bits::Kept)
        } else {
            seen(fs, dirs, &place, View::entering(from, slot))?
        };
        let consented = self.consent.covers(&place, &slot.destination);
        let mut slot = slot.clone();
        slot.private = private_bit(&slot, from_entry.as_ref(), &live, consented);
        let held = ledger(self.origins, from.is_some(), &slot.destination);
        let first = matches!(held, Held::Never);
        let carried = ledger(self.origins, from.is_some(), &slot.destination);
        let mut entry = kernel::carry(carried, slot.entry());
        let mut action = kernel::decide(from_entry.as_ref(), Some(&entry), &live);
        let adopted = admission(&slot, from.is_none(), &live, false, &self.aliases);
        if let Some((private, _)) = adopted {
            slot.private = private;
            action = Action::Install;
        }
        if matches!(action, Action::Drift) {
            match live {
                Live::Other => {
                    let request = self.capture_request(dirs, &place, &slot, consented)?;
                    found.captures.push(request);
                }
                Live::Node { .. } if consented => {
                    let kept = keep(fs, self.caps.state.home(), dirs, &place, bits, &live)?;
                    if let Some((private, _)) = admission(&slot, false, &live, true, &self.aliases)
                    {
                        slot.private = private;
                    }
                    if let Some(admitted) = admitted(&live, &kept) {
                        entry.takeover = Some(admitted.observed().kernel());
                        found.admissions.insert(slot.destination.clone(), admitted);
                    }
                    if first {
                        entry.origin = Some(kept);
                    }
                    action = kernel::decide(from_entry.as_ref(), Some(&entry), &live);
                }
                Live::Node { .. } => {
                    let bits_only = self.bits_only(dirs, &place, &slot, &entry)?;
                    found.drifted.push(Drifted {
                        destination: slot.destination.clone(),
                        path: place.path.clone(),
                        bits_only,
                        keys: Vec::new(),
                    });
                }
                Live::Absent | Live::Stable | Live::Span { .. } => {
                    found.drifted.push(Drifted {
                        destination: slot.destination.clone(),
                        path: place.path.clone(),
                        bits_only: false,
                        keys: Vec::new(),
                    });
                }
            }
        } else if kernel::enters(&entry, &held, &action)
            && kernel::keeps(&held, from_entry.as_ref(), &live, &action)
        {
            let kept = keep(fs, self.caps.state.home(), dirs, &place, bits, &live)?;
            if adopted.is_some()
                && let Some(admitted) = admitted(&live, &kept)
            {
                found.admissions.insert(slot.destination.clone(), admitted);
            }
            entry.origin = Some(kept);
        }
        slot.displaced = entry.origin.as_ref().map(Displaced::of);
        let entered = Found::of(&slot, from_entry.as_ref(), &held, &action);
        found.entered.extend(entered);
        found.actions.push(action);
        found.slots.push(slot);
        Ok(())
    }

    /// The consented takeover of a directory: its private archive, made now.
    /// Its generation is set when the number is allocated.
    fn capture_request(
        &self,
        dirs: &Directories<F::Dir>,
        place: &Place,
        slot: &Slot,
        consented: bool,
    ) -> Result<retained::Request, DeployError> {
        let fs = self.caps.fs;
        let (dir, parent) = dirs
            .reach(fs, &place.parent)?
            .ok_or(io::ErrorKind::NotFound)
            .map_err(io::Error::from)?;
        let meta = fs.metadata(&dir, &place.name)?;
        if slot.mode == Mode::Block && meta.kind == ObjectKind::File {
            return Err(DeployError::MalformedBlock(slot.destination.clone()));
        }
        if !consented || meta.kind != ObjectKind::Dir || slot.mode == Mode::Block {
            return Err(DeployError::NotAFile(slot.destination.clone()));
        }
        let source = parent.join(place.name.as_path());
        if self.state.starts_with(&source) || self.caps.workspace.starts_with(&source) {
            return Err(io::Error::other(format!(
                "cannot take over {}: it contains the state directory or the workspace",
                source.display()
            ))
            .into());
        }
        let archive = super::super::interpret::archive(
            fs,
            self.caps.state.home(),
            &dir,
            &place.name,
            &place.name,
            &slot.destination,
            0,
        )?;
        Ok(retained::Request { source, archive })
    }

    /// Observed again as if its bits were the entry's: the same object then
    /// is the same bytes with other bits.
    fn bits_only(
        &self,
        dirs: &Directories<F::Dir>,
        place: &Place,
        slot: &Slot,
        entry: &Entry,
    ) -> Result<bool, DeployError> {
        let fs = self.caps.fs;
        Ok(match dirs.reach(fs, &place.parent)? {
            Some((dir, _)) => {
                let bits = Bits::Entry {
                    exec: slot.exec,
                    private: slot.private,
                };
                matches!(
                    observe::live(fs, &dir, place, View::entering(None, slot), bits)?,
                    Live::Node { object, .. } if object == entry.object
                )
            }
            None => false,
        })
    }
}
