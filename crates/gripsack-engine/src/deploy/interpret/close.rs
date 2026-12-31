//! Spec: docs/spec/deploy.md
//!
//! The commands that end a switch: `Sync`, `ForgetHooks`, `Announce` and
//! `ClearPending`.

use super::super::observe;
use super::super::retained::{self, Receipt};
use super::super::{Layout, Left, Warning};
use super::{Interpreter, Kind, Switch, exists, records};
use crate::port::{Fs, Name};
use gripsack_kernel::converge::Event;
use gripsack_kernel::deploy::Mode;
use std::io;
use std::rc::Rc;

/// Make every write durable, release the working slots nothing occupies,
/// record the planned names still occupied, and record the directories that
/// keep no permission bits.
pub(super) fn sync<F: Fs>(it: &Interpreter<'_, '_, F>) -> io::Result<Event> {
    {
        let written = it.places.written.borrow();
        let dirs: Vec<&F::Dir> = written.values().map(Rc::as_ref).collect();
        it.fs.sync_dirs(&dirs)?;
    }
    let mut changed = release_vacant(it)?;
    changed |= record_planned(it)?;
    if changed {
        it.fs.sync_dir(&it.layout.captures)?;
    }
    probe_written(it)?;
    observe::record_modeless(it.fs, &it.layout.dir, &it.places.dirs.probed())?;
    Ok(Event::Synced)
}

/// Unoccupied work slots from this invocation need no further report. The
/// public parent barrier above precedes dropping its private receipt.
fn release_vacant<F: Fs>(it: &Interpreter<'_, '_, F>) -> io::Result<bool> {
    let mut changed = false;
    for (key, name, dir) in &it.work {
        if !retained::present(it.fs, dir, name)? {
            it.fs.unlink(&it.layout.captures, &Name::new(key)?)?;
            changed = true;
        }
    }
    Ok(changed)
}

/// A planned name that is still there is recorded before `pending` goes
/// (D-0107). Under recovery, every destination of the work list is checked
/// because a crashed run's temporary may sit under a destination recovery
/// does not revisit. On a fresh non-recovered switch (`#860`), only parents
/// actually written in this run could hold a temporary under the fresh nonce.
fn record_planned<F: Fs>(it: &Interpreter<'_, '_, F>) -> io::Result<bool> {
    let Switch {
        entering,
        recovered,
        ref nonce,
    } = it.switch;
    let Some(nonce) = nonce else {
        return Ok(false);
    };
    let mut changed = false;
    let written = it.places.written.borrow();
    for turn in &it.turns {
        if !recovered && !written.contains_key(&turn.place.parent) {
            continue;
        }
        let leaf = retained::planned(nonce, entering, turn.destination())?;
        // A directory that cannot be read now may still hold the
        // temporary: it is recorded unseen, since a report checks
        // that the path exists before it names it.
        let parent = match it.places.dirs.reach(it.fs, &turn.place.parent) {
            Ok(Some((dir, parent))) => {
                if !retained::present(it.fs, &dir, &leaf)? {
                    continue;
                }
                parent
            }
            Ok(None) => continue,
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                turn.place.parent.clone()
            }
            Err(error) => return Err(error),
        };
        let aside = parent.join(leaf.as_path());
        let key = retained::work_key(&aside);
        if retained::read(it.fs, &it.layout.captures, &Name::new(&key)?)?.is_some() {
            continue;
        }
        super::super::commit::put(
            it.fs,
            &it.layout.captures,
            &key,
            &serde_json::to_vec(&Receipt::Work {
                destination: turn.destination().to_owned(),
                aside,
            })
            .map_err(io::Error::other)?,
        )?;
        changed = true;
    }
    Ok(changed)
}

/// Record any newly written directory whose filesystem keeps no permission
/// bits before `ClearPending`, so `plan --check` settles on the very first
/// apply (`#578`).
fn probe_written<F: Fs>(it: &Interpreter<'_, '_, F>) -> io::Result<()> {
    let written = it.places.written.borrow();
    for turn in &it.turns {
        let Some(slot) = turn.to else {
            continue;
        };
        if !matches!(
            slot.mode.kernel(),
            Mode::Copy | Mode::Block | Mode::Patch | Mode::Seed
        ) {
            continue;
        }
        if !it.switch.recovered && !written.contains_key(&turn.place.parent) {
            continue;
        }
        if let Some((dir, resolved)) = it.places.dirs.reach(it.fs, &turn.place.parent)?
            && !it.places.dirs.probed().contains_key(&resolved)
            && observe::suspect(it.fs, &dir, &[&turn.place.name])?
        {
            let _ = it.places.dirs.modeless(it.fs, &resolved, &dir)?;
        }
    }
    Ok(())
}

pub(super) fn forget_hooks<F: Fs>(fs: &F, layout: &Layout<F::Dir>) -> io::Result<Event> {
    for name in fs.read_dir(&layout.hooks)? {
        exists(fs.unlink(&layout.hooks, &name))?;
    }
    fs.sync_dir(&layout.hooks)?;
    Ok(Event::Done)
}

pub(super) fn announce<F: Fs>(it: &Interpreter<'_, '_, F>) -> io::Result<Event> {
    let mut found = records(it.fs, &it.layout.displaced)?;
    found.retain(|record| record.generation == it.switch.entering);
    found.sort_by(|a, b| a.destination.cmp(&b.destination));
    for record in found {
        let copy = record.copy(&it.layout.path);
        let destination = record.destination;
        it.report.borrow_mut().warnings.push(match record.kind {
            Kind::Displaced => Warning::Displaced { destination, copy },
            Kind::Unrestored => Warning::Unrestored { destination, copy },
            Kind::TakenOver => Warning::TakenOver { destination, copy },
        });
    }
    for turn in &it.turns {
        if turn.capture.is_some() {
            let key = Name::new(retained::key(it.switch.entering, turn.destination()))?;
            if let Some(Receipt::Retained { aside, archive, .. }) =
                retained::read(it.fs, &it.layout.captures, &key)?
            {
                it.report.borrow_mut().warnings.push(Warning::Visible {
                    path: aside,
                    archive,
                });
            }
        }
    }
    Ok(Event::Done)
}

/// The switch is over: first the ledger has the keys that are now in each
/// file it wrote. A switch cut in between is converged again, from what it
/// wrote.
pub(super) fn clear_pending<F: Fs>(it: &Interpreter<'_, '_, F>) -> io::Result<Event> {
    let (fs, layout) = (it.fs, it.layout);
    let settled = {
        let report = it.report.borrow();
        let left = |destination: &str| {
            report.left.iter().any(|left| match left {
                Left::Drift(at) | Left::Raced(at) => at == destination,
            })
        };
        it.origins
            .settled(it.turns.iter().filter_map(|turn| turn.to), left)
    };
    if let Some(settled) = settled {
        settled.write(fs, &layout.dir)?;
    }
    exists(fs.unlink(&layout.dir, &Name::new(super::super::commit::PENDING)?))?;
    fs.sync_dir(&layout.dir)?;
    Ok(Event::Done)
}
