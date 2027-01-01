//! Spec: docs/spec/deploy.md
//!
//! The interpreter of `converge::step`: one `match` over `Command`, each arm
//! the port calls its row of the command table names, and the event it
//! returns. It decides nothing: which destination, which action, whether an
//! object that came out is kept, and when `pending` goes are the machine's.
//!
//! Working slots are created exclusively beside the destination. A returned
//! directory stays in that visible slot; a restarted observation never acts
//! on an old slot. Directory takeover drives the kernel's capture protocol.
mod capture;
mod close;
mod files;
mod keep;
mod moves;
mod patch;
mod places;
mod splice;

use super::generation::{self, Admission, Displaced, Generation, Interned, Slot};
use super::keys::View;
use super::observe::{self, Place};
use super::origins::Origins;
use super::release::{self, Releases};
use super::retained::{self, Receipt, Request};
use super::{ConvergeReport, DeployCaps, DeployError, Layout, Left, Warning};
use crate::port::{Fs, Name, ObjectId, Permissions, Spawn};
use crate::progress::Task;
use crate::store::{Home, Sha256};
use gripsack_kernel::DestId;
use gripsack_kernel::converge::{self, Command, Cut, End, Event, Note};
use gripsack_kernel::deploy::{Kept, Live};
use places::Places;
use serde::{Deserialize, Serialize};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;

pub(super) use keep::archive;

const PRIVATE_FILE: Permissions = Permissions::new(0o600);

/// Why a record was written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// An object converge did not expect came out of the destination (`W0510`).
    Displaced,
    /// What stood there before Gripsack could not be put back (`W0512`).
    Unrestored,
    /// `--take-over` replaced it at a path that was managed already.
    #[serde(rename = "taken-over")]
    TakenOver,
}

/// `roots/displaced/NAME`: a gc root and a report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub destination: String,
    pub object: Sha256,
    pub perm: u16,
    /// The generation that was being entered.
    pub generation: u64,
    pub kind: Kind,
    /// For a directory, every entry below it that has bits of its own, by
    /// its path from the directory, with all twelve of them: the object
    /// keeps the names, kinds and bytes, and the store's modes are its own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inside: Vec<(String, u16)>,
}

impl Record {
    /// SHA-256 of the destination, the object and the bits: writing a record
    /// again changes nothing.
    pub fn name(&self) -> io::Result<Name> {
        let mut bytes = self.destination.as_bytes().to_vec();
        bytes.push(0);
        bytes.extend_from_slice(self.object.to_string().as_bytes());
        bytes.push(0);
        bytes.extend_from_slice(format!("{:o}", self.perm).as_bytes());
        for (path, perm) in &self.inside {
            bytes.push(0);
            bytes.extend_from_slice(path.as_bytes());
            bytes.push(0);
            bytes.extend_from_slice(format!("{perm:o}").as_bytes());
        }
        Ok(Name::new(Sha256::of(&bytes).to_string())?)
    }

    /// Where the user copies the object from, below the state directory.
    pub fn copy(&self, state: &Path) -> PathBuf {
        let name = self
            .destination
            .rsplit('/')
            .next()
            .unwrap_or(self.destination.as_str());
        state
            .join("private")
            .join(self.object.to_string())
            .join(name)
    }
}

/// Write `record` and sync it and its directory, unless it is there.
///
/// # Errors
///
/// What the port refuses.
pub fn write_record<F: Fs>(fs: &F, displaced: &F::Dir, record: &Record) -> io::Result<()> {
    let name = record.name()?;
    match fs.metadata(displaced, &name) {
        Ok(_) => return fs.sync_dir(displaced),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let bytes = serde_json::to_vec(record).map_err(io::Error::other)?;
    super::commit::replace(fs, displaced, &name.as_os_str().to_string_lossy(), &bytes)
}

/// Every record under `roots/displaced/`, by name.
///
/// # Errors
///
/// What the port refuses; a record that is not one is skipped.
pub fn records<F: crate::port::FsRead>(fs: &F, displaced: &F::Dir) -> io::Result<Vec<Record>> {
    let mut out = Vec::new();
    for name in fs.read_dir(displaced)? {
        if name.as_os_str().to_string_lossy().ends_with(".new") {
            continue;
        }
        if let Ok(record) = serde_json::from_slice::<Record>(&fs.read(displaced, &name)?) {
            out.push(record);
        }
    }
    Ok(out)
}

/// What converge needs of one destination.
struct Turn<'g> {
    place: Place,
    from: Option<&'g Slot>,
    to: Option<&'g Slot>,
    /// For a path that leaves: the one of the entered generation above it.
    under: Option<Place>,
    capture: Option<Request>,
    /// What the switch may replace there.
    admitted: Option<Admission>,
    /// `grip release`: what the path shows stays.
    let_go: bool,
}

impl Turn<'_> {
    fn view(&self) -> View<'_> {
        View {
            from: self.from,
            to: self.to,
        }
    }

    fn slot(&self) -> Option<&Slot> {
        self.view().slot()
    }

    fn destination(&self) -> &str {
        self.slot().map_or("", |slot| slot.destination.as_str())
    }
}

/// Which switch is being converged.
struct Switch {
    /// The generation being entered.
    entering: u64,
    /// The switch's nonce: the name of every destination's working slot.
    nonce: Option<String>,
    /// True when converging a recovered `pending` operation from a prior run.
    recovered: bool,
}

struct Interpreter<'a, 'g, F: Fs> {
    fs: &'a F,
    layout: &'a Layout<F::Dir>,
    home: &'a Home<F::Dir>,
    turns: Vec<Turn<'g>>,
    places: Places<F::Dir>,
    switch: Switch,
    origins: &'a Origins,
    /// The inode the last splice wrote.
    spliced: Cell<Option<ObjectId>>,
    /// A directory return must never be moved or removed by Keep.
    directory_return: Cell<bool>,
    work: Vec<(String, Name, Rc<F::Dir>)>,
    report: RefCell<ConvergeReport>,
}

/// Converge `$HOME` from `from` (`None`: no generation) to `to`, number
/// `entering`: start the machine and perform what it commands until it
/// halts.
///
/// # Errors
///
/// The effect that failed, or `Halted` when the machine refused an event.
pub fn run<F: Fs, S: Spawn>(
    caps: &DeployCaps<'_, F, S>,
    layout: &Layout<F::Dir>,
    from: Option<&Generation>,
    to: &Generation,
    entering: u64,
    recovered: bool,
    task: Task<'_>,
) -> Result<ConvergeReport, DeployError> {
    let (mut requests, admissions, releases, nonce): (BTreeMap<_, _>, _, _, _) =
        match super::commit::operation(caps.fs, &layout.dir)? {
            Some(super::commit::Pending::Capture {
                to,
                captures,
                admissions,
                releases,
                work,
                ..
            }) if to == entering => (
                captures
                    .into_iter()
                    .map(|r| (r.archive.destination.clone(), r))
                    .collect(),
                admissions,
                releases,
                work,
            ),
            _ => (
                BTreeMap::new(),
                generation::Admissions::new(),
                Releases::new(),
                None,
            ),
        };
    let origins = Origins::of(caps.fs, &layout.dir, from.into_iter().chain(Some(to)))?;
    let released = from
        .cloned()
        .map(|from| release::letting_go(origins.left(from), &releases))
        .map(|from| super::stage::released(from, to));
    for record in release::records(&releases, entering) {
        write_record(caps.fs, &layout.displaced, &record)?;
    }
    for (destination, kept) in released.iter().flat_map(|(_, released)| released) {
        let record = Record {
            destination: destination.clone(),
            object: kept.object,
            perm: kept.perm,
            generation: entering,
            kind: Kind::Unrestored,
            inside: Vec::new(),
        };
        write_record(caps.fs, &layout.displaced, &record)?;
    }
    let from_joined = match released {
        Some((from, _)) => Some(from),
        None => origins.patched(to),
    };
    let to_joined = origins.joined(to.clone());
    let (from, to) = (from_joined.as_ref(), &to_joined);
    let interned = Interned::new(from.into_iter().chain(Some(to)));
    let mut turns = Vec::new();
    let mut index = 0u32;
    while let Some(destination) = interned.path(DestId::new(index)) {
        let from_slot = from.and_then(|generation| generation.slot(destination));
        let to_slot = to.slot(destination);
        let command = to_slot.or(from_slot).is_some_and(|slot| slot.command);
        let served = super::generation::served(destination, command)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, destination.to_owned()))?;
        turns.push(Turn {
            place: Place::new(caps.home, &layout.path, destination, &served)?,
            from: from_slot,
            to: to_slot,
            under: match to_slot {
                Some(_) => None,
                None => super::stage::over(to, destination)
                    .map(|slot| super::stage::place(slot, caps.home, &layout.path))
                    .transpose()?,
            },
            capture: requests.remove(destination),
            admitted: admissions.get(destination).copied(),
            let_go: releases.contains_key(destination),
        });
        index = index.saturating_add(1);
    }
    let from_manifest = interned.manifest(from)?;
    let to_manifest = interned.admitted_manifest(Some(to), &admissions)?;
    let mut interpreter = Interpreter {
        fs: caps.fs,
        layout,
        home: caps.state.home(),
        turns,
        places: Places::new(origins.leaving(to)),
        switch: Switch {
            entering,
            nonce,
            recovered,
        },
        origins: &origins,
        spliced: Cell::new(None),
        directory_return: Cell::new(false),
        work: Vec::new(),
        report: RefCell::new(ConvergeReport::default()),
    };
    let (mut machine, mut command) = converge::start(from_manifest, to_manifest);
    let mut tally = task.tally();
    loop {
        if let Command::Halt(end) = command {
            tally.finish();
            return match end {
                End::Settled => {
                    let mut report = interpreter.report.take();
                    for directory in interpreter.places.dirs.without_bits() {
                        report.warnings.push(Warning::NoBits { directory });
                    }
                    Ok(report)
                }
                End::Failed => Err(DeployError::Halted("an effect failed")),
                End::Refused => Err(DeployError::Halted("the machine refused an event")),
            };
        }
        let (phase, unit) = interpreter.timed(&command);
        let event = match tally.during(phase, unit, || interpreter.perform(&command)) {
            Ok(event) => event,
            Err(error) => {
                // The machine halts with `pending` in place; the error is
                // what the caller is told.
                tally.finish();
                let (_, halted) = converge::step(machine, Event::Failed);
                debug_assert!(matches!(halted, Command::Halt(End::Failed)));
                return Err(DeployError::Io(error));
            }
        };
        (machine, command) = converge::step(machine, event);
    }
}

fn exists(result: io::Result<()>) -> io::Result<bool> {
    match result {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

impl<'g, F: Fs> Interpreter<'_, 'g, F> {
    fn turn(&self, dest: DestId) -> io::Result<&Turn<'g>> {
        usize::try_from(dest.value())
            .ok()
            .and_then(|index| self.turns.get(index))
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "no such destination"))
    }

    /// The `--verbose` phase a command's time counts under: its
    /// destination's kind, or the work that names no destination.
    fn timed(&self, command: &Command) -> (&'static str, Option<u32>) {
        let dest = match *command {
            Command::Observe(d)
            | Command::Record(d, _)
            | Command::Report(d, _)
            | Command::Create(d, _)
            | Command::Exchange(d, _)
            | Command::Withdraw(d)
            | Command::Splice(d, _)
            | Command::Revert(d)
            | Command::Discard(d)
            | Command::Keep(d) => d,
            Command::Sync => return ("deploy sync", None),
            Command::ForgetHooks | Command::Announce | Command::ClearPending | Command::Halt(_) => {
                return ("deploy state", None);
            }
        };
        let slot = self.turn(dest).ok().and_then(|turn| turn.to.or(turn.from));
        let phase = match slot {
            Some(slot) if slot.command => "deploy command",
            Some(slot) => match slot.mode {
                generation::Mode::Link | generation::Mode::Whole => "deploy link",
                generation::Mode::Copy => "deploy copy",
                generation::Mode::Block => "deploy block",
                generation::Mode::Patch => "deploy patch",
                generation::Mode::Seed => "deploy seed",
                generation::Mode::Absent => "deploy absent",
            },
            None => "deploy state",
        };
        (phase, Some(dest.value()))
    }

    /// One command, one row of the command table.
    fn perform(&mut self, command: &Command) -> io::Result<Event> {
        match *command {
            Command::Create(d, _) | Command::Splice(d, Cut::Upsert) => self.working(d, true)?,
            Command::Exchange(d, _) | Command::Withdraw(d) | Command::Splice(d, Cut::Remove) => {
                self.working(d, false)?;
            }
            _ => (),
        }
        match *command {
            Command::Observe(dest) => {
                let event = self.observe(dest)?;
                if let Event::Observed {
                    live: Live::Absent, ..
                } = event
                {
                    self.places.left(self.fs, self.turn(dest)?)?;
                }
                Ok(event)
            }
            Command::Record(dest, kept) => self.record(dest, kept),
            Command::Report(dest, note) => self.note(dest, note),
            Command::Create(dest, fill) => self.create(dest, fill),
            Command::Exchange(dest, fill) => self.exchange(dest, fill),
            Command::Withdraw(dest) => self.withdraw(dest),
            Command::Splice(dest, cut) => self.splice(dest, cut),
            Command::Revert(dest) => self.revert(dest),
            Command::Discard(dest) => {
                let event = self.discard(dest)?;
                self.places.left(self.fs, self.turn(dest)?)?;
                Ok(event)
            }
            Command::Keep(dest) => self.keep(dest),
            Command::Sync => close::sync(self),
            Command::ForgetHooks => close::forget_hooks(self.fs, self.layout),
            Command::Announce => close::announce(self),
            Command::ClearPending => close::clear_pending(self),
            // `run` stops before performing a halt.
            Command::Halt(_) => Ok(Event::Done),
        }
    }

    fn working(&mut self, dest: DestId, make_parent: bool) -> io::Result<()> {
        let turn = self.turn(dest)?;
        if make_parent {
            self.places.ensure(self.fs, turn)?;
        }
        let Some((dir, parent)) = self.places.dirs.reach(self.fs, &turn.place.parent)? else {
            return Ok(());
        };
        let planned = match &self.switch.nonce {
            Some(nonce) => Some(retained::planned(
                nonce,
                self.switch.entering,
                turn.destination(),
            )?)
            .filter(|name| *name != turn.place.name),
            None => None,
        };
        let vacant = match &planned {
            Some(name) => !retained::present(self.fs, &dir, name)?,
            None => false,
        };
        let name = match (converge::slot(planned.is_some(), vacant), planned) {
            // Recorded in `pending` before `current` moved: no receipt.
            (converge::Slot::Planned, Some(name)) => name,
            (converge::Slot::Planned | converge::Slot::Fresh, _) => {
                let name = retained::fresh(self.fs, &dir, self.switch.entering, &turn.place.name)?;
                let aside = parent.join(name.as_path());
                let key = retained::work_key(&aside);
                retained::save(
                    self.fs,
                    &self.layout.captures,
                    &key,
                    &Receipt::Work {
                        destination: turn.destination().to_owned(),
                        aside,
                    },
                )?;
                self.work.push((key, name.clone(), Rc::clone(&dir)));
                name
            }
        };
        self.turns
            .get_mut(usize::try_from(dest.value()).map_err(io::Error::other)?)
            .ok_or(io::ErrorKind::InvalidData)?
            .place
            .temporary = name;
        Ok(())
    }

    fn observe(&self, dest: DestId) -> io::Result<Event> {
        let turn = self.turn(dest)?;
        if let Some(over) = &turn.under
            && self.places.entered(self.fs, over)?
        {
            // Recovery, after the path above was entered.
            return Ok(Event::Observed {
                live: Live::Absent,
                temporary: None,
            });
        }
        if turn.to.is_some() {
            let place = &turn.place;
            self.places.vacate(self.fs, place, turn.destination())?;
        }
        let Some((dir, bits)) = self.places.directory(self.fs, turn)? else {
            if let Some(request) = &turn.capture {
                return Err(io::Error::other(format!(
                    "cannot reach the parent of the consented capture path {}",
                    request.source.display()
                )));
            }
            return Ok(Event::Observed {
                live: Live::Absent,
                temporary: None,
            });
        };
        let place = &turn.place;
        let live = observe::live(self.fs, &dir, place, turn.view(), bits)?;
        turn.forsake(self, &dir)?;
        let live = capture::capture(self, turn, &dir, bits, live)?;
        Ok(Event::Observed {
            live,
            temporary: None,
        })
    }

    fn record(&self, dest: DestId, kept: Kept) -> io::Result<Event> {
        let turn = self.turn(dest)?;
        // As the store holds it, when the destination shows it otherwise.
        let stored = turn.admitted.and_then(|admitted| admitted.kept);
        let (kept, kind) = match turn.to {
            // The values in the way are the origins of their keys.
            Some(slot) if slot.mode == generation::Mode::Patch && stored.is_none() => {
                return Ok(Event::Stored);
            }
            Some(_) => (
                stored.unwrap_or_else(|| Displaced::of(&kept)),
                Kind::TakenOver,
            ),
            None => (Displaced::of(&kept), Kind::Unrestored),
        };
        let record = Record {
            destination: turn.destination().to_owned(),
            object: kept.object,
            perm: kept.perm,
            generation: self.switch.entering,
            kind,
            inside: Vec::new(),
        };
        write_record(self.fs, &self.layout.displaced, &record)?;
        Ok(Event::Stored)
    }

    fn note(&self, dest: DestId, note: Note) -> io::Result<Event> {
        let destination = self.turn(dest)?.destination().to_owned();
        match note {
            Note::Drift => self.report.borrow_mut().left.push(Left::Drift(destination)),
            Note::Raced => self.report.borrow_mut().left.push(Left::Raced(destination)),
            // The records say these, in `Announce`.
            Note::Unrestored | Note::Displaced => {}
        }
        Ok(Event::Done)
    }
}
