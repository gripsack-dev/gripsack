//! Spec: docs/spec/deploy.md
//!
//! The one-shot directory takeover: the consented directory at a
//! destination is renamed aside before converge creates there.

use super::super::observe::{self, Bits};
use super::super::retained::{self, Receipt};
use super::{Interpreter, Turn, write_record};
use crate::fs_exec::{self, Slots};
use crate::port::{Fs, Name};
use gripsack_kernel::capture;
use gripsack_kernel::deploy::Live;
use gripsack_kernel::fs_plan;
use std::io;
use std::path::Path;

/// Interpret the one-shot kernel machine; IntentSynced exists only on
/// this stack, never as the result of reading a journal after a crash.
pub(super) fn capture<F: Fs>(
    it: &Interpreter<'_, '_, F>,
    turn: &Turn<'_>,
    dir: &F::Dir,
    bits: Bits,
    mut live: Live,
) -> io::Result<Live> {
    use capture::{Command as C, Phase as P};
    let place = &turn.place;
    let plan = match &turn.capture {
        Some(request) => {
            // The same cached, pinned parent from which `live` was read.
            let (_, parent) = it
                .places
                .dirs
                .reach(it.fs, &place.parent)?
                .ok_or(io::ErrorKind::NotFound)?;
            let source = parent.join(place.name.as_path());
            if source != request.source {
                return Err(io::Error::other(format!(
                    "directory takeover was consented at {}, not {}",
                    request.source.display(),
                    source.display()
                )));
            }
            Some((
                request,
                retained::key(it.switch.entering, turn.destination()),
            ))
        }
        None => None,
    };
    let receipt = match &plan {
        Some((_, key)) => retained::read(it.fs, &it.layout.captures, &Name::new(key)?)?,
        None => None,
    };
    let met_or_absent = |live: &Live| {
        matches!(live, Live::Absent)
            || turn
                .to
                .is_some_and(|slot| gripsack_kernel::deploy::met(&slot.entry(), live))
    };
    let (mut phase, mut aside) = match receipt {
        None => (P::Candidate, None),
        Some(Receipt::Planned { aside, .. }) => (
            if matches!(live, Live::Absent) {
                // A kill may preserve the rename without its parent
                // barrier. Make that namespace durable before Create.
                it.fs.sync_dir(dir)?;
                P::RecoveredVacant
            } else {
                P::RecoveredIntent
            },
            Some(aside),
        ),
        Some(Receipt::Retained { aside, .. }) => (
            P::Retained {
                settled_or_absent: met_or_absent(&live),
            },
            Some(aside),
        ),
        Some(Receipt::Work { .. }) => return Err(io::Error::other("invalid capture receipt")),
    };
    loop {
        match capture::step(plan.is_some(), phase) {
            C::ArchiveAndPlan => {
                let (request, key) = plan.as_ref().ok_or(io::ErrorKind::InvalidData)?;
                write_record(it.fs, &it.layout.displaced, &request.archive)?;
                let path = request.source.with_file_name(
                    retained::fresh(it.fs, dir, it.switch.entering, &place.name)?.as_os_str(),
                );
                retained::save(
                    it.fs,
                    &it.layout.captures,
                    key,
                    &Receipt::Planned {
                        source: request.source.clone(),
                        aside: path.clone(),
                        archive: request.archive.copy(&it.layout.path),
                    },
                )?;
                aside = Some(path);
                phase = P::IntentSynced;
            }
            C::RenameNoReplace => {
                let leaf = aside
                    .as_deref()
                    .and_then(Path::file_name)
                    .ok_or(io::ErrorKind::InvalidData)?;
                let mut slots = Slots::new();
                let home_slot = slots.push_dir(dir)?;
                let live_slot = slots.push_name(place.name.clone())?;
                let aside_slot = slots.push_name(Name::new(leaf)?)?;
                let ops = [
                    fs_plan::Op::RenameNoReplace {
                        src_dir: home_slot,
                        src_name: live_slot,
                        dst_dir: home_slot,
                        dst_name: aside_slot,
                    },
                    fs_plan::Op::SyncDir { dir: home_slot },
                ];
                match fs_exec::run(it.fs, &ops, &[home_slot], &mut slots) {
                    Ok(()) => {
                        phase = P::MovedAndSynced;
                    }
                    Err(error)
                        if matches!(
                            error.kind(),
                            io::ErrorKind::AlreadyExists | io::ErrorKind::NotFound
                        ) =>
                    {
                        phase = P::Collision
                    }
                    Err(error) => return Err(error),
                }
            }
            C::RecordRetained => {
                let (request, key) = plan.as_ref().ok_or(io::ErrorKind::InvalidData)?;
                retained::save(
                    it.fs,
                    &it.layout.captures,
                    key,
                    &Receipt::Retained {
                        source: request.source.clone(),
                        aside: aside.clone().ok_or(io::ErrorKind::InvalidData)?,
                        archive: request.archive.copy(&it.layout.path),
                    },
                )?;
                live = observe::live(it.fs, dir, place, turn.mode(), bits)?;
                phase = P::Retained {
                    settled_or_absent: met_or_absent(&live),
                };
            }
            C::StopAndReport => {
                return Err(io::Error::other(retained::Inspect {
                    source_path: turn
                        .capture
                        .as_ref()
                        .ok_or(io::ErrorKind::InvalidData)?
                        .source
                        .clone(),
                    aside: aside.ok_or(io::ErrorKind::InvalidData)?,
                }));
            }
            C::Done => return Ok(live),
        }
    }
}
