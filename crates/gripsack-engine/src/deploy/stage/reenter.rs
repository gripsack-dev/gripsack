//! Spec: docs/spec/deploy.md
//!
//! A rollback enters a generation that is written already. What it manages
//! and the current one does not is Gripsack's from now on, so its origin is
//! what stands there now, and not what stood there the last time.

use super::super::generation::{Admission, Admissions, Displaced, Generation, Mode, Slot};
use super::super::keys::View;
use super::super::observe::{Bits, Directories, read_modeless};
use super::super::origins::{Entering, Found, Origins};
use super::super::{DeployCaps, DeployError, Layout};
use super::clear::Crossing;
use super::decide::{Consent, ledger as held_by, place, seen};
use super::observe_slot::keep;
use super::patch::{again, document};
use crate::port::Fs;
use gripsack_kernel::deploy::{self as kernel, Action, Entry, Live};
use std::collections::BTreeMap;

/// The ledger and the consents of the switch from `from` back to `to`.
///
/// Exactly what the generation displaced when it was made may be replaced
/// again without asking (`DEP-20`). Anything else a user has there now is
/// drift: converge leaves it, and Gripsack does not have the path yet.
///
/// # Errors
///
/// `E0518`; `E0519` for a path that comes to or from `patch`; what the port
/// refuses.
pub(in crate::deploy) fn reentering<F: Fs, S>(
    caps: &DeployCaps<'_, F, S>,
    layout: &Layout<F::Dir>,
    from: Option<&Generation>,
    to: &Generation,
) -> Result<Entering, DeployError> {
    let ledger = Origins::read(caps.fs, &layout.dir)?;
    let origins = Origins::of(caps.fs, &layout.dir, from)?;
    let from = from.map(|from| origins.left(from.clone()));
    let from = from.as_ref();
    let dirs = Directories::new(true);
    let cleared = Crossing {
        fs: caps.fs,
        dirs: &dirs,
        home: caps.home,
        state: &layout.path,
        origins: &origins,
        consent: &Consent::default(),
        modeless: &read_modeless(caps.fs, &layout.dir)?,
    }
    .clear(from, to)?;
    let mut admissions = Admissions::new();
    let mut found = Vec::new();
    let mut coming = BTreeMap::new();
    for slot in &to.slots {
        let had = from.and_then(|from| from.slot(&slot.destination));
        if slot.mode == Mode::Patch {
            let place = place(slot, caps.home, &layout.path)?;
            let empty = cleared.is_empty(&slot.destination);
            let read = document(caps.fs, &dirs, &place, empty)?;
            if let Some((reading, admitted)) = again(&read, had, slot) {
                if let Some(admitted) = admitted {
                    admissions.insert(slot.destination.clone(), admitted);
                }
                coming.insert(slot.destination.clone(), reading.coming);
                found.push(Found::keys(slot));
            }
            continue;
        }
        if had.is_some() && slot.mode != Mode::Seed {
            continue;
        }
        let had = had.map(Slot::entry);
        let held = held_by(&origins, had.is_some(), &slot.destination);
        let place = place(slot, caps.home, &layout.path)?;
        let (live, bits) = if cleared.is_empty(&slot.destination) {
            (Live::Absent, Bits::Kept)
        } else {
            seen(caps.fs, &dirs, &place, View::entering(None, slot))?
        };
        let entry = Entry {
            origin: None,
            takeover: slot.displaced.map(Displaced::kernel),
            ..slot.entry()
        };
        let action = kernel::decide(had.as_ref(), Some(&entry), &live);
        if !kernel::enters(&entry, &held, &action) {
            continue;
        }
        let mut origin = origins.origin(&slot.destination).filter(|_| had.is_some());
        if matches!(action, Action::Drift) {
            continue;
        } else if matches!(action, Action::Displace) {
            origin = slot.displaced;
            if let Some(consented) = origin {
                let admitted = Admission::new(consented, consented);
                admissions.insert(slot.destination.clone(), admitted);
            }
        } else if kernel::keeps(&held, had.as_ref(), &live, &action) {
            let kept = keep(caps.fs, caps.state.home(), &dirs, &place, bits, &live)?;
            origin = Some(Displaced::of(&kept));
        }
        let slot = Slot {
            displaced: origin,
            ..slot.clone()
        };
        found.extend(Found::of(&slot, had.as_ref(), &held, &action));
    }
    let switching = origins.switching(from, found, coming, cleared.made);
    Ok(Entering {
        origins: (ledger.as_ref() != Some(&switching)).then_some(switching),
        admissions,
        ..Entering::default()
    })
}
