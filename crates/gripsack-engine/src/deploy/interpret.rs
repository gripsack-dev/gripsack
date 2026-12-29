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
use super::generation::{self, Generation, Interned, Slot, sha};
use super::observe::{self, Bits, Directories, Place, block_digest};
use super::retained::{self, Receipt, Request};
use super::{
    ConvergeReport, DeployCaps, DeployError, Layout, Left, Restored, RestoredKind, Warning,
};
use crate::fs_exec::{self, Slots};
use crate::port::{Fs, Name, ObjectId, ObjectKind, Permissions, Spawn};
use crate::progress::Task;
use crate::store::tree::Node;
use crate::store::{Area, Home, Sha256, object};
use gripsack_kernel::DestId;
use gripsack_kernel::block::{self, Style};
use gripsack_kernel::capture;
use gripsack_kernel::converge::{self, Command, Cut, End, Event, Fill, Note};
use gripsack_kernel::deploy::{Kept, Live, Mode};
use gripsack_kernel::fs_plan;
use serde::{Deserialize, Serialize};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;

const PRIVATE_FILE: Permissions = Permissions::new(0o600);

/// Why a record was written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// An object converge did not expect came out of the destination (`W0510`).
    Displaced,
    /// What a generation displaced could not be put back, or is no longer
    /// carried (`W0512`).
    Unrestored,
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

/// The comment that starts a marker line in a file of this name.
fn style(name: &Name) -> Style {
    let text = name.as_os_str().to_string_lossy();
    let extension = text.rsplit_once('.').map(|(_, ext)| ext).unwrap_or("");
    let prefix: &[u8] = match extension {
        "vim" => b"\"",
        "lua" | "sql" | "hs" => b"--",
        "c" | "h" | "cc" | "cpp" | "js" | "ts" | "rs" | "go" | "java" | "kt" | "swift"
        | "jsonc" => b"//",
        "el" | "ini" => b";",
        _ if text.ends_with("vimrc") => b"\"",
        _ => b"#",
    };
    Style {
        prefix: prefix.to_vec(),
        html: false,
    }
}

/// What converge needs of one destination.
struct Turn<'g> {
    place: Place,
    from: Option<&'g Slot>,
    to: Option<&'g Slot>,
    capture: Option<Request>,
}

impl Turn<'_> {
    /// The entry that decides how the destination is observed: `to`'s, or
    /// `from`'s when the path leaves (#481, note 3).
    fn slot(&self) -> Option<&Slot> {
        self.to.or(self.from)
    }

    fn mode(&self) -> Mode {
        self.slot().map_or(Mode::Copy, |slot| slot.mode.kernel())
    }

    fn destination(&self) -> &str {
        self.slot().map_or("", |slot| slot.destination.as_str())
    }
}

struct Interpreter<'a, 'g, F: Fs> {
    fs: &'a F,
    layout: &'a Layout<F::Dir>,
    home: &'a Home<F::Dir>,
    turns: Vec<Turn<'g>>,
    dirs: Directories<F::Dir>,
    /// Every directory converge wrote in, for `Sync`.
    written: RefCell<BTreeMap<PathBuf, Rc<F::Dir>>>,
    /// The generation being entered.
    entering: u64,
    /// The inode the last splice wrote.
    spliced: Cell<Option<ObjectId>>,
    /// A directory return must never be moved or removed by Keep.
    directory_return: Cell<bool>,
    work: Vec<(String, Name, Rc<F::Dir>)>,
    /// The switch's nonce: the name of every destination's working slot.
    nonce: Option<String>,
    /// True when converging a recovered `pending` operation from a prior run.
    recovered: bool,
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
    let (mut requests, admissions, nonce): (BTreeMap<_, _>, _, _) =
        match super::commit::operation(caps.fs, &layout.dir)? {
            Some(super::commit::Pending::Capture {
                to,
                captures,
                admissions,
                work,
                ..
            }) if to == entering => (
                captures
                    .into_iter()
                    .map(|r| (r.archive.destination.clone(), r))
                    .collect(),
                admissions,
                work,
            ),
            _ => (BTreeMap::new(), generation::Admissions::new(), None),
        };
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
            capture: requests.remove(destination),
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
        dirs: Directories::new(true),
        written: RefCell::new(BTreeMap::new()),
        entering,
        spliced: Cell::new(None),
        directory_return: Cell::new(false),
        work: Vec::new(),
        nonce,
        recovered,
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
                    for directory in interpreter.dirs.without_bits() {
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
            Command::Observe(dest) => self.observe(dest),
            Command::Record(dest, kept) => self.record(dest, kept),
            Command::Report(dest, note) => self.note(dest, note),
            Command::Create(dest, fill) => self.create(dest, fill),
            Command::Exchange(dest, fill) => self.exchange(dest, fill),
            Command::Withdraw(dest) => self.withdraw(dest),
            Command::Splice(dest, cut) => self.splice(dest, cut),
            Command::Revert(dest) => self.revert(dest),
            Command::Discard(dest) => self.discard(dest),
            Command::Keep(dest) => self.keep(dest),
            Command::Sync => self.sync(),
            Command::ForgetHooks => self.forget_hooks(),
            Command::Announce => self.announce(),
            Command::ClearPending => self.clear_pending(),
            // `run` stops before performing a halt.
            Command::Halt(_) => Ok(Event::Done),
        }
    }

    fn working(&mut self, dest: DestId, make_parent: bool) -> io::Result<()> {
        let turn = self.turn(dest)?;
        if make_parent {
            self.ensure(turn)?;
        }
        let Some((dir, parent)) = self.dirs.reach(self.fs, &turn.place.parent)? else {
            return Ok(());
        };
        let planned = match &self.nonce {
            Some(nonce) => Some(retained::planned(nonce, self.entering, turn.destination())?)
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
                let name = retained::fresh(self.fs, &dir, self.entering, &turn.place.name)?;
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

    /// The destination's directory, if it exists, and the bits a file there
    /// is observed with.
    fn directory(&self, turn: &Turn<'_>) -> io::Result<Option<(Rc<F::Dir>, Bits)>> {
        let Some((dir, resolved)) = self.dirs.reach(self.fs, &turn.place.parent)? else {
            return Ok(None);
        };
        let bits = self.dirs.bits(
            self.fs,
            &dir,
            &resolved,
            &[&turn.place.name],
            turn.slot().map(|slot| (slot.exec, slot.private)),
        )?;
        Ok(Some((dir, bits)))
    }

    /// The destination's directory, made with its parents when missing.
    fn ensure(&self, turn: &Turn<'_>) -> io::Result<(Rc<F::Dir>, Bits)> {
        if let Some(found) = self.directory(turn)? {
            return Ok(found);
        }
        let mut missing = Vec::new();
        let mut path = turn.place.parent.clone();
        let (parent, _) = loop {
            if let Some(found) = self.dirs.reach(self.fs, &path)? {
                break found;
            }
            let name = path
                .file_name()
                .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?
                .to_owned();
            missing.push(Name::new(name)?);
            path = path
                .parent()
                .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?
                .to_path_buf();
        };
        let mut dir = parent;
        while let Some(name) = missing.pop() {
            match self.fs.create_dir(&dir, &name, Permissions::new(0o755)) {
                Ok(()) => self.fs.sync_dir(&dir)?,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
            dir = Rc::new(self.fs.open_dir(&dir, &name)?);
        }
        self.directory(turn)?
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
    }

    fn wrote(&self, turn_parent: &Path, dir: &Rc<F::Dir>) {
        self.written
            .borrow_mut()
            .entry(turn_parent.to_path_buf())
            .or_insert_with(|| dir.clone());
    }

    fn observe(&self, dest: DestId) -> io::Result<Event> {
        let turn = self.turn(dest)?;
        let Some((dir, bits)) = self.directory(turn)? else {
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
        let live = observe::live(self.fs, &dir, place, turn.mode(), bits)?;
        let live = self.capture(turn, &dir, bits, live)?;
        Ok(Event::Observed {
            live,
            temporary: None,
        })
    }

    /// Interpret the one-shot kernel machine; IntentSynced exists only on
    /// this stack, never as the result of reading a journal after a crash.
    fn capture(
        &self,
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
                let (_, parent) = self
                    .dirs
                    .reach(self.fs, &place.parent)?
                    .ok_or(io::ErrorKind::NotFound)?;
                let source = parent.join(place.name.as_path());
                if source != request.source {
                    return Err(io::Error::other(format!(
                        "directory takeover was consented at {}, not {}",
                        request.source.display(),
                        source.display()
                    )));
                }
                Some((request, retained::key(self.entering, turn.destination())))
            }
            None => None,
        };
        let receipt = match &plan {
            Some((_, key)) => retained::read(self.fs, &self.layout.captures, &Name::new(key)?)?,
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
                    self.fs.sync_dir(dir)?;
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
                    write_record(self.fs, &self.layout.displaced, &request.archive)?;
                    let path = request.source.with_file_name(
                        retained::fresh(self.fs, dir, self.entering, &place.name)?.as_os_str(),
                    );
                    retained::save(
                        self.fs,
                        &self.layout.captures,
                        key,
                        &Receipt::Planned {
                            source: request.source.clone(),
                            aside: path.clone(),
                            archive: request.archive.copy(&self.layout.path),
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
                    match fs_exec::run(self.fs, &ops, &[home_slot], &mut slots) {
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
                        self.fs,
                        &self.layout.captures,
                        key,
                        &Receipt::Retained {
                            source: request.source.clone(),
                            aside: aside.clone().ok_or(io::ErrorKind::InvalidData)?,
                            archive: request.archive.copy(&self.layout.path),
                        },
                    )?;
                    live = observe::live(self.fs, dir, place, turn.mode(), bits)?;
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

    fn record(&self, dest: DestId, kept: Kept) -> io::Result<Event> {
        let turn = self.turn(dest)?;
        let record = Record {
            destination: turn.destination().to_owned(),
            object: sha(&kept.object),
            perm: kept.perm,
            generation: self.entering,
            kind: Kind::Unrestored,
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

    /// The object a `Fill::Node` names: `private/DIGEST/NAME`, else the
    /// same under `store/`.
    fn source(&self, object: &Sha256, name: &Name) -> io::Result<(F::Dir, ObjectKind)> {
        let digest = object.name()?;
        for area in [Area::Private, Area::Shared] {
            match self.fs.open_dir(self.home.root(area), &digest) {
                Ok(dir) => {
                    let kind = self.fs.metadata(&dir, name)?.kind;
                    return Ok((dir, kind));
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("the store does not hold {object}"),
        ))
    }

    /// Write `bytes` into the temporary with exactly `perm`, and sync it.
    fn write_temporary(
        &self,
        dir: &F::Dir,
        place: &Place,
        bytes: &[u8],
        perm: u16,
    ) -> io::Result<ObjectId> {
        let mut file = self.fs.create_file(dir, &place.temporary, PRIVATE_FILE)?;
        self.fs.write(&mut file, bytes)?;
        self.fs.set_mode(&file, Permissions::new(u32::from(perm)))?;
        self.fs.sync_file(&file)?;
        observe::identity(self.fs, dir, &place.temporary)
    }

    /// Give the temporary what `fill` says: the stable link, or an object
    /// with its kind and bits. Returns the object's kind for `Fill::Node`,
    /// reading a link's target from the kept object without resolving it.
    fn fill(&self, dir: &F::Dir, place: &Place, fill: Fill) -> io::Result<Option<RestoredKind>> {
        match fill {
            Fill::Link => {
                self.fs.symlink(dir, &place.temporary, &place.stable)?;
                Ok(None)
            }
            Fill::Node { object, perm } => {
                let (source, kind) = self.source(&sha(&object), &place.name)?;
                match kind {
                    ObjectKind::Symlink => {
                        let target = self.fs.read_link(&source, &place.name)?;
                        self.fs.symlink(dir, &place.temporary, &target)?;
                        Ok(Some(RestoredKind::Link(target)))
                    }
                    ObjectKind::File => {
                        let bytes = self.fs.read(&source, &place.name)?;
                        self.write_temporary(dir, place, &bytes, perm)?;
                        Ok(Some(RestoredKind::File))
                    }
                    ObjectKind::Dir | ObjectKind::Other => Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "an object of one entry holds a directory",
                    )),
                }
            }
        }
    }

    fn create(&self, dest: DestId, fill: Fill) -> io::Result<Event> {
        let turn = self.turn(dest)?;
        let restoring = turn.to.is_none();
        let destination = turn.destination().to_owned();
        let parent = turn.place.parent.clone();
        let place = turn.place.clone();
        let (dir, _) = self.ensure(self.turn(dest)?)?;
        let kind = self.fill(&dir, &place, fill)?;
        self.wrote(&parent, &dir);
        let event = self.publish_new(&dir, &place)?;
        if restoring
            && matches!(event, Event::Created)
            && let Some(kind) = kind
        {
            self.report
                .borrow_mut()
                .restored
                .push(Restored { destination, kind });
        }
        Ok(event)
    }

    /// The temporary becomes the absent destination, never replacing what
    /// stands there: `rename_noreplace`. A filesystem without it (WSL
    /// drvfs: `EINVAL`, #589) gets the same refusal of an existing name from
    /// an exclusive `linkat` of a file or `symlinkat` of a link at the
    /// destination, after which the temporary's name is removed only while
    /// it is still that object. Nothing is renamed over anything, so an
    /// object that appears at the destination meanwhile is `Exists`, as with
    /// the rename; a crash between the two steps leaves the temporary as a
    /// second name of the destination's object, which recovery observes as
    /// any temporary.
    fn publish_new(&self, dir: &F::Dir, place: &Place) -> io::Result<Event> {
        match self
            .fs
            .rename_noreplace(dir, &place.temporary, dir, &place.name)
        {
            Ok(()) => Ok(Event::Created),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(Event::Exists),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported
                ) =>
            {
                self.link_new(dir, place, error)
            }
            Err(error) => Err(error),
        }
    }

    /// `publish_new` without `RENAME_NOREPLACE`. `refused` is the rename's
    /// error, returned for a temporary that is neither a file nor a link.
    fn link_new(&self, dir: &F::Dir, place: &Place, refused: io::Error) -> io::Result<Event> {
        let meta = self.fs.metadata(dir, &place.temporary)?;
        let target = match meta.kind {
            ObjectKind::File => match self.fs.hard_link(dir, &place.temporary, dir, &place.name) {
                Ok(()) => None,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    return Ok(Event::Exists);
                }
                Err(error) => return Err(error),
            },
            ObjectKind::Symlink => {
                let target = self.fs.read_link(dir, &place.temporary)?;
                match self.fs.symlink(dir, &place.name, &target) {
                    Ok(()) => Some(target),
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                        return Ok(Event::Exists);
                    }
                    Err(error) => return Err(error),
                }
            }
            ObjectKind::Dir | ObjectKind::Other => return Err(refused),
        };
        let still = match self.fs.metadata(dir, &place.temporary) {
            Ok(now) => match &target {
                None => now.kind == ObjectKind::File && now.object == meta.object,
                Some(target) => {
                    now.kind == ObjectKind::Symlink
                        && self.fs.read_link(dir, &place.temporary)? == *target
                }
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            Err(error) => return Err(error),
        };
        if still {
            self.fs.unlink(dir, &place.temporary)?;
        }
        Ok(Event::Created)
    }

    /// What came out, now in the temporary.
    fn out(&self, dir: &F::Dir, place: &Place, bits: Bits) -> io::Result<Live> {
        let live = observe::came_out(self.fs, dir, place, bits)?;
        self.directory_return.set(matches!(live, Live::Other));
        Ok(live)
    }

    fn exchange(&self, dest: DestId, fill: Fill) -> io::Result<Event> {
        let turn = self.turn(dest)?;
        let restoring = turn.to.is_none();
        let place = turn.place.clone();
        let destination = turn.destination().to_owned();
        let Some((dir, bits)) = self.directory(turn)? else {
            return Ok(Event::Missing);
        };
        let kind = self.fill(&dir, &place, fill)?;
        self.wrote(&place.parent, &dir);
        let event = match self.fs.exchange(&dir, &place.temporary, &dir, &place.name) {
            Ok(()) => Event::Exchanged(self.out(&dir, &place, bits)?),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Event::Missing,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported
                ) =>
            {
                self.report.borrow_mut().warnings.push(Warning::NoExchange {
                    destination: destination.clone(),
                });
                self.check_then_rename(&dir, &place, bits)?
            }
            Err(error) => return Err(error),
        };
        if restoring
            && matches!(event, Event::Exchanged(_))
            && let Some(kind) = kind
        {
            self.report
                .borrow_mut()
                .restored
                .push(Restored { destination, kind });
        }
        Ok(event)
    }

    /// `Exchange` where the filesystem has none (A1 does not hold): what
    /// stands is read, the temporary renamed over it, and what was read
    /// written back under the temporary's name. Best effort: a write between
    /// the read and the rename is lost.
    fn check_then_rename(&self, dir: &F::Dir, place: &Place, bits: Bits) -> io::Result<Event> {
        let out = observe::node(self.fs, dir, &place.name, &place.name, bits)?;
        let meta = match self.fs.metadata(dir, &place.name) {
            Ok(meta) => meta,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Event::Missing),
            Err(error) => return Err(error),
        };
        let saved = match meta.kind {
            ObjectKind::Symlink => Err(self.fs.read_link(dir, &place.name)?),
            ObjectKind::File => Ok(self.fs.read(dir, &place.name)?),
            ObjectKind::Dir | ObjectKind::Other => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "a directory stands at the destination",
                ));
            }
        };
        self.fs.rename(dir, &place.temporary, dir, &place.name)?;
        match saved {
            Ok(bytes) => {
                let perm = u16::try_from(meta.permissions.bits() & 0o7777).unwrap_or(0o600);
                self.write_temporary(dir, place, &bytes, perm)?;
            }
            Err(target) => self.fs.symlink(dir, &place.temporary, &target)?,
        }
        self.directory_return.set(false); // The emulated exchange returned a file or link.
        Ok(Event::Exchanged(out))
    }

    fn withdraw(&self, dest: DestId) -> io::Result<Event> {
        let turn = self.turn(dest)?;
        let place = turn.place.clone();
        let Some((dir, bits)) = self.directory(turn)? else {
            return Ok(Event::Missing);
        };
        self.wrote(&place.parent, &dir);
        match self
            .fs
            .rename_noreplace(&dir, &place.name, &dir, &place.temporary)
        {
            Ok(()) => Ok(Event::Withdrawn(self.out(&dir, &place, bits)?)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Event::Missing),
            Err(error) => Err(error),
        }
    }

    /// The content of `to`'s block.
    fn payload(&self, slot: &Slot) -> io::Result<Vec<u8>> {
        let source = slot
            .source
            .as_deref()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "a block without content"))?;
        let path = self.layout.path.join(source);
        let mut reached = crate::workspace::reach(
            self.fs,
            path.parent()
                .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?,
        )?;
        let dir = reached
            .dirs
            .pop()
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        let name = Name::new(
            path.file_name()
                .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?,
        )?;
        self.fs.read(&dir, &name)
    }

    fn splice(&self, dest: DestId, cut: Cut) -> io::Result<Event> {
        let turn = self.turn(dest)?;
        let place = turn.place.clone();
        let to = turn.to;
        let (dir, bits) = match cut {
            Cut::Upsert => self.ensure(self.turn(dest)?)?,
            Cut::Remove => match self.directory(turn)? {
                Some(found) => found,
                None => return Ok(Event::Missing),
            },
        };
        let style = style(&place.name);
        let payload = match (cut, to) {
            (Cut::Upsert, Some(slot)) => Some(self.payload(slot)?),
            (Cut::Upsert, None) => {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "no entry"));
            }
            (Cut::Remove, _) => None,
        };
        let upsert = |text: &[u8], perm: u16| -> io::Result<Vec<u8>> {
            let payload = payload.as_deref().unwrap_or_default();
            block::upsert(
                text,
                observe::OWNER,
                &style,
                &super::generation::digest(&block_digest(payload)),
                u32::from(perm),
                payload,
            )
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "the block cannot be placed"))
        };
        let read = match self.fs.open_file_with_metadata(&dir, &place.name) {
            Ok((file, meta)) => Some((self.fs.read_file(&file)?, meta)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        self.wrote(&place.parent, &dir);
        let Some((text, meta)) = read else {
            return match cut {
                Cut::Remove => Ok(Event::Missing),
                Cut::Upsert => {
                    let bytes = upsert(b"", 0o644)?;
                    self.write_temporary(&dir, &place, &bytes, 0o644)?;
                    self.publish_new(&dir, &place)
                }
            };
        };
        let (executable, perm) = match bits {
            Bits::Kept => (
                meta.permissions.bits() & 0o111 != 0,
                u16::try_from(meta.permissions.bits() & 0o7777).unwrap_or(0o644),
            ),
            Bits::Entry { exec, private } => (exec, gripsack_kernel::deploy::bits(exec, private)),
        };
        let written = match cut {
            Cut::Upsert => upsert(&text, perm)?,
            Cut::Remove => block::remove(&text, observe::OWNER)
                .map_err(|_| {
                    io::Error::new(io::ErrorKind::InvalidData, "the block cannot be placed")
                })?
                .unwrap_or_else(|| text.clone()),
        };
        let kept = |bytes: &[u8]| Kept {
            object: super::generation::digest(&observe::one(
                &place.name,
                Node::File {
                    executable,
                    content: Sha256::of(bytes),
                },
            )),
            perm,
        };
        let (read, wrote) = (kept(&text), kept(&written));
        self.spliced
            .set(Some(self.write_temporary(&dir, &place, &written, perm)?));
        match self.fs.exchange(&dir, &place.temporary, &dir, &place.name) {
            Ok(()) => Ok(Event::Spliced {
                read,
                wrote,
                out: self.out(&dir, &place, bits)?,
            }),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Event::Missing),
            Err(error) => Err(error),
        }
    }

    fn revert(&self, dest: DestId) -> io::Result<Event> {
        let turn = self.turn(dest)?;
        let place = turn.place.clone();
        let Some((dir, bits)) = self.directory(turn)? else {
            return Ok(Event::Missing);
        };
        match self.fs.exchange(&dir, &place.temporary, &dir, &place.name) {
            Ok(()) => {
                let ours = observe::identity(self.fs, &dir, &place.temporary)
                    .ok()
                    .is_some_and(|found| Some(found) == self.spliced.get());
                Ok(Event::Reverted {
                    out: self.out(&dir, &place, bits)?,
                    ours,
                })
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Event::Missing),
            Err(error) => Err(error),
        }
    }

    fn discard(&self, dest: DestId) -> io::Result<Event> {
        let turn = self.turn(dest)?;
        let place = turn.place.clone();
        if let Some((dir, _)) = self.directory(turn)? {
            exists(self.fs.unlink(&dir, &place.temporary))?;
            self.wrote(&place.parent, &dir);
        }
        Ok(Event::Done)
    }

    /// Publish and record the returned object before releasing a file slot.
    /// A directory's visible slot is permanent and never recursively cleared.
    fn keep(&self, dest: DestId) -> io::Result<Event> {
        let turn = self.turn(dest)?;
        let place = turn.place.clone();
        let destination = turn.destination().to_owned();
        let Some((dir, _)) = self.directory(turn)? else {
            return Err(io::Error::from(io::ErrorKind::NotFound));
        };
        let record = archive(
            self.fs,
            self.home,
            &dir,
            &place.temporary,
            &place.name,
            &destination,
            self.entering,
        )?;
        write_record(self.fs, &self.layout.displaced, &record)?;
        if self.directory_return.replace(false)
            || self.fs.metadata(&dir, &place.temporary)?.kind == ObjectKind::Dir
        {
            self.fs.sync_dir(&dir)?;
            let (_, parent) = self
                .dirs
                .reach(self.fs, &place.parent)?
                .ok_or(io::ErrorKind::NotFound)?;
            let aside = parent.join(place.temporary.as_path());
            let key = retained::work_key(&aside);
            let archived = record.copy(&self.layout.path);
            retained::save(
                self.fs,
                &self.layout.captures,
                &key,
                &Receipt::Retained {
                    source: parent.join(place.name.as_path()),
                    aside: aside.clone(),
                    archive: archived.clone(),
                },
            )?;
            self.report.borrow_mut().warnings.push(Warning::Visible {
                path: aside,
                archive: archived,
            });
        } else {
            exists(self.fs.unlink(&dir, &place.temporary))?;
        }
        self.wrote(&place.parent, &dir);
        Ok(Event::Stored)
    }

    fn sync(&self) -> io::Result<Event> {
        {
            let written = self.written.borrow();
            let dirs: Vec<&F::Dir> = written.values().map(Rc::as_ref).collect();
            self.fs.sync_dirs(&dirs)?;
        }
        // Unoccupied work slots from this invocation need no further report.
        // The public parent barrier above precedes dropping its private receipt.
        let mut changed = false;
        for (key, name, dir) in &self.work {
            if !retained::present(self.fs, dir, name)? {
                self.fs.unlink(&self.layout.captures, &Name::new(key)?)?;
                changed = true;
            }
        }
        // A planned name that is still there is recorded before `pending` goes
        // (D-0107). Under recovery, every destination of the work list is
        // checked because a crashed run's temporary may sit under a destination
        // recovery does not revisit. On a fresh non-recovered switch (`#860`),
        // only parents actually written in this run could hold a temporary
        // under the fresh nonce.
        if let Some(nonce) = &self.nonce {
            let written = self.written.borrow();
            for turn in &self.turns {
                if !self.recovered && !written.contains_key(&turn.place.parent) {
                    continue;
                }
                let leaf = retained::planned(nonce, self.entering, turn.destination())?;
                // A directory that cannot be read now may still hold the
                // temporary: it is recorded unseen, since a report checks
                // that the path exists before it names it.
                let parent = match self.dirs.reach(self.fs, &turn.place.parent) {
                    Ok(Some((dir, parent))) => {
                        if !retained::present(self.fs, &dir, &leaf)? {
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
                if retained::read(self.fs, &self.layout.captures, &Name::new(&key)?)?.is_some() {
                    continue;
                }
                super::commit::put(
                    self.fs,
                    &self.layout.captures,
                    &key,
                    &serde_json::to_vec(&Receipt::Work {
                        destination: turn.destination().to_owned(),
                        aside,
                    })
                    .map_err(io::Error::other)?,
                )?;
                changed = true;
            }
        }
        if changed {
            self.fs.sync_dir(&self.layout.captures)?;
        }
        // Record any newly written directory whose filesystem keeps no
        // permission bits before `ClearPending`, so `plan --check` settles on
        // the very first apply (`#578`).
        {
            let written = self.written.borrow();
            for turn in &self.turns {
                let Some(slot) = turn.to else {
                    continue;
                };
                if !matches!(slot.mode.kernel(), Mode::Copy | Mode::Block) {
                    continue;
                }
                if !self.recovered && !written.contains_key(&turn.place.parent) {
                    continue;
                }
                if let Some((dir, resolved)) = self.dirs.reach(self.fs, &turn.place.parent)?
                    && !self.dirs.probed().contains_key(&resolved)
                    && observe::suspect(self.fs, &dir, &[&turn.place.name])?
                {
                    let _ = self.dirs.modeless(self.fs, &resolved, &dir)?;
                }
            }
        }
        observe::record_modeless(self.fs, &self.layout.dir, &self.dirs.probed())?;
        Ok(Event::Synced)
    }

    fn forget_hooks(&self) -> io::Result<Event> {
        for name in self.fs.read_dir(&self.layout.hooks)? {
            exists(self.fs.unlink(&self.layout.hooks, &name))?;
        }
        self.fs.sync_dir(&self.layout.hooks)?;
        Ok(Event::Done)
    }

    fn announce(&self) -> io::Result<Event> {
        let mut found = records(self.fs, &self.layout.displaced)?;
        found.retain(|record| record.generation == self.entering);
        found.sort_by(|a, b| a.destination.cmp(&b.destination));
        for record in found {
            let copy = record.copy(&self.layout.path);
            let destination = record.destination;
            self.report.borrow_mut().warnings.push(match record.kind {
                Kind::Displaced => Warning::Displaced { destination, copy },
                Kind::Unrestored => Warning::Unrestored { destination, copy },
            });
        }
        for turn in &self.turns {
            if turn.capture.is_some() {
                let key = Name::new(retained::key(self.entering, turn.destination()))?;
                if let Some(Receipt::Retained { aside, archive, .. }) =
                    retained::read(self.fs, &self.layout.captures, &key)?
                {
                    self.report.borrow_mut().warnings.push(Warning::Visible {
                        path: aside,
                        archive,
                    });
                }
            }
        }
        Ok(Event::Done)
    }

    fn clear_pending(&self) -> io::Result<Event> {
        exists(
            self.fs
                .unlink(&self.layout.dir, &Name::new(super::commit::PENDING)?),
        )?;
        self.fs.sync_dir(&self.layout.dir)?;
        Ok(Event::Done)
    }
}

/// Publish the private copy without modifying the public source. The record
/// carries the original modes because sealing assigns the store's modes.
pub(super) fn archive<F: Fs>(
    fs: &F,
    home: &Home<F::Dir>,
    dir: &F::Dir,
    source: &Name,
    named: &Name,
    destination: &str,
    generation: u64,
) -> io::Result<Record> {
    let meta = fs.metadata(dir, source)?;
    let staged = object::stage_beside(home, Area::Private, fs)?;
    let mut inside = Vec::new();
    if let Err(error) = copy(
        fs,
        (dir, source),
        (staged.root(), named),
        Path::new(""),
        &mut inside,
    ) {
        object::abandon(staged, home, fs);
        return Err(error);
    }
    let sealed = object::seal(staged, None, home, fs).map_err(io_of)?;
    let object = object::publish(sealed, Area::Private, home, fs).map_err(io_of)?;
    fs.sync_dir(home.private())?;
    Ok(Record {
        destination: destination.to_owned(),
        object,
        perm: u16::try_from(meta.permissions.bits() & 0o7777).unwrap_or(0),
        generation,
        kind: Kind::Displaced,
        inside,
    })
}

/// Copy what stands at `from` to `to`, a new name: a link as the link it
/// is, a file's bytes with its kind (the store gives it its mode), and a
/// directory whole. `inside` gets every entry below a directory with all
/// twelve of its bits, by its path from it (`at`). A socket, a device or a
/// FIFO is no part of any tree, and is refused.
fn copy<F: Fs>(
    fs: &F,
    (from_dir, from): (&F::Dir, &Name),
    (to_dir, to): (&F::Dir, &Name),
    at: &Path,
    inside: &mut Vec<(String, u16)>,
) -> io::Result<()> {
    let meta = fs.metadata(from_dir, from)?;
    if !at.as_os_str().is_empty() && meta.kind != ObjectKind::Symlink {
        let perm = u16::try_from(meta.permissions.bits() & 0o7777).unwrap_or(0);
        let path = at.to_str().map_or_else(
            || format!("//bytes/{}", hex::encode(at.as_os_str().as_encoded_bytes())),
            str::to_owned,
        );
        inside.push((path, perm));
    }
    match meta.kind {
        ObjectKind::Symlink => {
            let target = fs.read_link(from_dir, from)?;
            fs.symlink(to_dir, to, &target)
        }
        ObjectKind::File => {
            let bytes = fs.read(from_dir, from)?;
            let executable = meta.permissions.bits() & 0o111 != 0;
            let mut file = fs.create_file(to_dir, to, PRIVATE_FILE)?;
            fs.write(&mut file, &bytes)?;
            fs.set_mode(
                &file,
                Permissions::new(if executable { 0o700 } else { 0o600 }),
            )
        }
        ObjectKind::Dir => {
            fs.create_dir(to_dir, to, Permissions::new(0o700))?;
            let source = fs.open_dir(from_dir, from)?;
            let target = fs.open_dir(to_dir, to)?;
            for name in fs.read_dir(&source)? {
                copy(
                    fs,
                    (&source, &name),
                    (&target, &name),
                    &at.join(name.as_path()),
                    inside,
                )?;
            }
            Ok(())
        }
        ObjectKind::Other => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "a socket, a device or a FIFO came out of a destination: it cannot be kept",
        )),
    }
}

fn io_of(error: crate::store::StoreError) -> io::Error {
    match error {
        crate::store::StoreError::Io(error) => error,
        other => io::Error::other(other.to_string()),
    }
}
