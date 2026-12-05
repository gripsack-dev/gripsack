//! Spec: docs/spec/deploy.md
//!
//! The interpreter of `converge::step`: one `match` over `Command`, each arm
//! the port calls its row of the command table names, and the event it
//! returns. It decides nothing: which destination, which action, whether an
//! object that came out is kept, and when `pending` goes are the machine's.
//!
//! Every temporary is in its destination's own directory under the name
//! `observe::temporary` gives (D-0031), created exclusively, given its
//! content, kind and bits, and synced before it is renamed or exchanged.
//! `Keep` publishes what came out under `private/`, syncs `private/`, writes
//! and syncs its record under `roots/displaced/`, and only then removes the
//! temporary (D-0043).
use super::generation::{Generation, Interned, Slot, sha};
use super::observe::{self, Bits, Directories, Place, block_digest};
use super::{ConvergeReport, DeployCaps, DeployError, Layout, Left, Warning};
use crate::port::{Fs, Name, ObjectId, ObjectKind, Permissions, Spawn};
use crate::store::tree::Node;
use crate::store::{Area, Home, Sha256, object};
use gripsack_kernel::DestId;
use gripsack_kernel::block::{self, Style};
use gripsack_kernel::converge::{self, Command, Cut, End, Event, Fill, Note};
use gripsack_kernel::deploy::{Kept, Live, Mode};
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
) -> Result<ConvergeReport, DeployError> {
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
        });
        index = index.saturating_add(1);
    }
    let from_manifest = interned.manifest(from)?;
    let to_manifest = interned.manifest(Some(to))?;
    let interpreter = Interpreter {
        fs: caps.fs,
        layout,
        home: caps.state.home(),
        turns,
        dirs: Directories::new(true),
        written: RefCell::new(BTreeMap::new()),
        entering,
        spliced: Cell::new(None),
        report: RefCell::new(ConvergeReport::default()),
    };
    let (mut machine, mut command) = converge::start(from_manifest, to_manifest);
    loop {
        if let Command::Halt(end) = command {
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
        let event = match interpreter.perform(&command) {
            Ok(event) => event,
            Err(error) => {
                // The machine halts with `pending` in place; the error is
                // what the caller is told.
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

    /// One command, one row of the command table.
    fn perform(&self, command: &Command) -> io::Result<Event> {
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
            &[&turn.place.name, &turn.place.temporary],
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
            return Ok(Event::Observed {
                live: Live::Absent,
                temporary: None,
            });
        };
        let place = &turn.place;
        // A kept directory a crash cut short while it was removed: its
        // record was written before it took this name.
        if exists(self.fs.metadata(&dir, &place.gone).map(|_| ()))? {
            self.remove_kept(&dir, &place.gone);
        }
        let live = observe::live(self.fs, &dir, place, turn.mode(), bits)?;
        let temporary = match observe::came_out(self.fs, &dir, place, bits)? {
            Live::Absent => None,
            found => Some(found),
        };
        Ok(Event::Observed { live, temporary })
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
    /// with its kind and bits.
    fn fill(&self, dir: &F::Dir, place: &Place, fill: Fill) -> io::Result<()> {
        match fill {
            Fill::Link => self.fs.symlink(dir, &place.temporary, &place.stable),
            Fill::Node { object, perm } => {
                let (source, kind) = self.source(&sha(&object), &place.name)?;
                match kind {
                    ObjectKind::Symlink => {
                        let target = self.fs.read_link(&source, &place.name)?;
                        self.fs.symlink(dir, &place.temporary, &target)
                    }
                    ObjectKind::File => {
                        let bytes = self.fs.read(&source, &place.name)?;
                        self.write_temporary(dir, place, &bytes, perm).map(|_| ())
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
        let parent = turn.place.parent.clone();
        let place = turn.place.clone();
        let (dir, _) = self.ensure(self.turn(dest)?)?;
        self.fill(&dir, &place, fill)?;
        self.wrote(&parent, &dir);
        match self
            .fs
            .rename_noreplace(&dir, &place.temporary, &dir, &place.name)
        {
            Ok(()) => Ok(Event::Created),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(Event::Exists),
            Err(error) => Err(error),
        }
    }

    /// What came out, now in the temporary.
    fn out(&self, dir: &F::Dir, place: &Place, bits: Bits) -> io::Result<Live> {
        observe::came_out(self.fs, dir, place, bits)
    }

    fn exchange(&self, dest: DestId, fill: Fill) -> io::Result<Event> {
        let turn = self.turn(dest)?;
        let place = turn.place.clone();
        let destination = turn.destination().to_owned();
        let Some((dir, bits)) = self.directory(turn)? else {
            return Ok(Event::Missing);
        };
        self.fill(&dir, &place, fill)?;
        self.wrote(&place.parent, &dir);
        match self.fs.exchange(&dir, &place.temporary, &dir, &place.name) {
            Ok(()) => Ok(Event::Exchanged(self.out(&dir, &place, bits)?)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Event::Missing),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported
                ) =>
            {
                self.report
                    .borrow_mut()
                    .warnings
                    .push(Warning::NoExchange { destination });
                self.check_then_rename(&dir, &place, bits)
            }
            Err(error) => Err(error),
        }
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
                    match self
                        .fs
                        .rename_noreplace(&dir, &place.temporary, &dir, &place.name)
                    {
                        Ok(()) => Ok(Event::Created),
                        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                            Ok(Event::Exists)
                        }
                        Err(error) => Err(error),
                    }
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

    /// Publish the temporary under `private/` as a tree of one entry named
    /// by the destination, sync `private/`, write the record and sync it,
    /// and only then remove the temporary.
    fn keep(&self, dest: DestId) -> io::Result<Event> {
        let turn = self.turn(dest)?;
        let place = turn.place.clone();
        let destination = turn.destination().to_owned();
        let Some((dir, _)) = self.directory(turn)? else {
            return Err(io::Error::from(io::ErrorKind::NotFound));
        };
        let meta = self.fs.metadata(&dir, &place.temporary)?;
        let staged = object::stage_beside(self.home, Area::Private, self.fs)?;
        let mut inside = Vec::new();
        let copied = copy(
            self.fs,
            (&dir, &place.temporary),
            (staged.root(), &place.name),
            "",
            &mut inside,
        );
        if let Err(error) = copied {
            object::abandon(staged, self.home, self.fs);
            return Err(error);
        }
        let sealed = object::seal(staged, None, self.home, self.fs).map_err(io_of)?;
        let object = object::publish(sealed, Area::Private, self.home, self.fs).map_err(io_of)?;
        self.fs.sync_dir(self.home.private())?;
        let record = Record {
            destination,
            object,
            perm: u16::try_from(meta.permissions.bits() & 0o7777).unwrap_or(0),
            generation: self.entering,
            kind: Kind::Displaced,
            inside,
        };
        write_record(self.fs, &self.layout.displaced, &record)?;
        if meta.kind == ObjectKind::Dir {
            // Out of the temporary's name in one rename, so a crash while it
            // is removed leaves no part of it to be taken for what came out.
            match self
                .fs
                .rename_noreplace(&dir, &place.temporary, &dir, &place.gone)
            {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    self.remove_kept(&dir, &place.gone);
                    self.fs
                        .rename_noreplace(&dir, &place.temporary, &dir, &place.gone)?;
                }
                Err(error) => return Err(error),
            }
            self.fs.sync_dir(&dir)?;
            self.remove_kept(&dir, &place.gone);
        } else {
            exists(self.fs.unlink(&dir, &place.temporary))?;
        }
        self.wrote(&place.parent, &dir);
        Ok(Event::Stored)
    }

    /// Remove a kept directory under its `gone` name: everything in it is
    /// under `private/` with a record. Best effort: what cannot be removed
    /// (a directory its owner cannot write, say) stays under that name,
    /// which no step reads, and the next observation tries again.
    fn remove_kept(&self, dir: &F::Dir, gone: &Name) {
        let removed = self
            .fs
            .open_dir(dir, gone)
            .and_then(|kept| {
                self.fs.set_dir_mode(&kept, Permissions::new(0o700))?;
                object::unseal(self.fs, &kept)
            })
            .and_then(|()| self.fs.remove_tree(dir, gone))
            .and_then(|()| self.fs.sync_dir(dir));
        drop(removed);
    }

    fn sync(&self) -> io::Result<Event> {
        for dir in self.written.borrow().values() {
            self.fs.sync_dir(dir)?;
        }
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

/// Copy what stands at `from` to `to`, a new name: a link as the link it
/// is, a file's bytes with its kind (the store gives it its mode), and a
/// directory whole. `inside` gets every entry below a directory with all
/// twelve of its bits, by its path from it (`at`). A socket, a device or a
/// FIFO is no part of any tree, and is refused.
fn copy<F: Fs>(
    fs: &F,
    (from_dir, from): (&F::Dir, &Name),
    (to_dir, to): (&F::Dir, &Name),
    at: &str,
    inside: &mut Vec<(String, u16)>,
) -> io::Result<()> {
    let meta = fs.metadata(from_dir, from)?;
    if !at.is_empty() && meta.kind != ObjectKind::Symlink {
        let perm = u16::try_from(meta.permissions.bits() & 0o7777).unwrap_or(0);
        inside.push((at.to_owned(), perm));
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
                let path = if at.is_empty() {
                    name.as_os_str().to_string_lossy().into_owned()
                } else {
                    format!("{at}/{}", name.as_os_str().to_string_lossy())
                };
                copy(fs, (&source, &name), (&target, &name), &path, inside)?;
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
