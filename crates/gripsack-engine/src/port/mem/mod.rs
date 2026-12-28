//! Spec: docs/spec/architecture.md
//!
//! `MemFs`: an in-memory [`Fs`] that mirrors the storage model and
//! injects both crash kinds (plan/0056 §4, S1–S3).
//!
//! The model:
//!
//! - an inode table, held twice: the **volatile** image every operation
//!   sees (the page cache) and the **durable** image (the disk);
//! - every effect stages idempotent [`Update`]s: applied to the volatile
//!   image at once, kept *pending* for the durable one;
//! - S2 barriers move pending updates to the durable image: `sync_file`
//!   those touching the file's bytes and mode, `sync_dir` the directory's
//!   entries. Nothing else does (no implicit ordering, no `data=ordered`);
//! - S1: a rename within a directory is one update, so it is atomic and
//!   replaces; across directories it is two independent entry updates, one
//!   per directory barrier. Exclusive create/mkdir/`RENAME_NOREPLACE`
//!   check the volatile image;
//! - S3 **kill**: the process dies, the page cache survives —
//!   [`MemFs::kill`] keeps both images and the pending updates; later
//!   processes observe non-durable state, and may still lose it;
//! - S3 **power loss**: [`MemFs::power_loss`] keeps an *arbitrary subset*
//!   of the pending updates, applied in trace order over the durable image.
//!   No prefix closure: a later update may survive an earlier one's loss.
//!   Barriers already completed are respected because they emptied the
//!   pending set of what they covered.
//!
//! Permission bits are enforced as for a user who is not root, in the two
//! places a read-only store object meets them: a directory gains or loses an
//! entry only while its owner may write it, and moves to another parent only
//! while its owner may write the directory itself (its `..` changes). Both
//! are `EACCES`. So is listing a directory its owner may not read: such a
//! directory still opens, and its entries are reached by name, which is what
//! a directory that is `0711` is to everyone but its owner. Root is not
//! refused on a real filesystem.
//!
//! Inode creation itself (with its initial mode, or a symlink's target) is
//! durable at once: an inode is unreachable until an entry names it, and
//! that entry is what needs the barrier.
//!
//! Every effect is recorded as a [`TraceEvent`] in the shared fault-boundary
//! vocabulary; [`explore`] enumerates every crash cut and loss subset.
//!
//! A second filesystem is a directory given to [`MemFs::mount`]: what is
//! created below it is on it, a rename or an exchange between it and another
//! filesystem fails with `EXDEV` (A1 holds within one filesystem only), and
//! it may keep no permission bits (WSL `drvfs`: every file reads `0777` and
//! `chmod` changes nothing), have no atomic exchange (`EINVAL`) or no
//! `RENAME_NOREPLACE` (`EINVAL`, also drvfs: #589).
//!
//! S5 (external writers): every call, observation or effect, is numbered as
//! an [`Operation`]. [`MemFs::inject`] arms one [`ExternalWrite`] — another
//! process replacing a file — to land just before a chosen operation runs,
//! so a test can place it between a driver's re-check and its act, or
//! anywhere else, and state what the driver may and may not overwrite.
mod explore;
mod image;

pub use explore::{
    Crash, CrashKinds, CrashPoint, Exploration, ExploreError, PendingBound, Violation, explore,
};

/// One pending update a power loss dropped. An effect that stages two
/// updates (a rename or an exchange across directories) can lose either
/// side, so a witness names the update, not only the effect (#361).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lost {
    /// Trace index of the effect that staged the update.
    pub effect: usize,
    /// Its index among the pending updates: `power_loss(|i| i != pending)`
    /// loses exactly this one, so a witness can be replayed.
    pub pending: usize,
    /// What it would have made durable, such as `remove "f" in ino 1`.
    pub update: String,
}

impl fmt::Display for Lost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "effect {}: {}", self.effect, self.update)
    }
}

use super::errno::Errno;
use super::{Boundary, Fs, FsRead, Metadata, Name, ObjectId, ObjectKind, Permissions};
use image::{Barrier, Image, Ino, Node, ROOT, Update};
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

/// The filesystem id every `MemFs` object reports in its [`ObjectId`].
const MEM_FILESYSTEM: u64 = 0x6d656d6673;

/// One effect, in the shared fault-boundary vocabulary. `object` is the
/// directory for namespace effects and the file for data/mode/sync effects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceEvent {
    pub boundary: Boundary,
    pub object: ObjectId,
    pub name: Option<Name>,
}

impl fmt::Display for TraceEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?} ino {}", self.boundary, self.object.inode)?;
        if let Some(name) = &self.name {
            write!(f, " {name:?}")?;
        }
        Ok(())
    }
}

/// The error every operation returns once the process has crashed.
#[derive(Debug)]
struct Crashed;

impl fmt::Display for Crashed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("injected crash: the process is gone")
    }
}

impl std::error::Error for Crashed {}

#[derive(Debug, Clone)]
struct Pending {
    /// Trace index of the effect that staged it.
    effect: usize,
    update: Update,
}

/// One call into the storage, in order: an observation (`boundary: None`)
/// or an effect. `name` is the directory entry it resolved, if any.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Operation {
    pub boundary: Option<Boundary>,
    pub name: Option<Name>,
}

/// Another process (the user's editor) replacing `dir/name` with a new
/// regular file, or with a new directory that holds one (`inside`: the
/// file's name; the directory is `0755`). It lands durably at once: S5
/// writers are only *detected*, never crash-explored here.
#[derive(Debug, Clone)]
pub struct ExternalWrite {
    pub dir: MemDir,
    pub name: Name,
    pub bytes: Vec<u8>,
    pub permissions: Permissions,
    pub inside: Option<Name>,
}

#[derive(Debug, Clone, Default)]
struct Faults {
    /// Crash when this many effects have completed (absolute trace length).
    crash_at: Option<usize>,
    /// Fail the effect at this trace index once, without crashing.
    fail_at: Option<(usize, Errno)>,
    /// Limit the next successful data write, splitting the write-all call.
    short_write: Option<usize>,
    crashed: bool,
}

/// What a filesystem [`MemFs::mount`] adds can and cannot do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mount {
    /// It keeps permission bits.
    pub modes: bool,
    /// It has `RENAME_EXCHANGE`.
    pub exchange: bool,
    /// It has `RENAME_NOREPLACE`.
    pub noreplace: bool,
}

impl Default for Mount {
    fn default() -> Self {
        Self {
            modes: true,
            exchange: true,
            noreplace: true,
        }
    }
}

#[derive(Debug, Clone)]
struct State {
    volatile: Image,
    durable: Image,
    pending: Vec<Pending>,
    next_ino: Ino,
    trace: Vec<TraceEvent>,
    faults: Faults,
    operations: Vec<Operation>,
    /// The external write armed for operation `.0`.
    injection: Option<(usize, ExternalWrite)>,
    /// The filesystem of each inode that is not on the first one.
    devices: std::collections::BTreeMap<Ino, u64>,
    /// The filesystems [`MemFs::mount`] added, by number.
    mounts: std::collections::BTreeMap<u64, Mount>,
    prefix_admitted: bool,
    hide_allocation_metadata: bool,
}

impl State {
    /// Number and log one call; land an armed external write first.
    fn operation(&mut self, boundary: Option<Boundary>, name: Option<&Name>) {
        if let Some((at, _)) = &self.injection
            && *at == self.operations.len()
        {
            let (_, write) = self.injection.take().expect("armed");
            self.land(write);
        }
        self.operations.push(Operation {
            boundary,
            name: name.cloned(),
        });
    }

    fn land(&mut self, write: ExternalWrite) {
        let dir = write.dir.ino;
        let file = self.allocate(Node::File {
            data: write.bytes,
            permissions: write.permissions,
        });
        self.inherit(file, dir);
        let ino = match write.inside {
            None => file,
            Some(child) => {
                let made = self.allocate(Node::Dir {
                    entries: [(child, file)].into_iter().collect(),
                    permissions: Permissions::new(0o755),
                    removed: false,
                });
                self.inherit(made, dir);
                made
            }
        };
        self.pending
            .retain_mut(|p| p.update.retain_after_replacement(dir, &write.name));
        self.volatile
            .entries_mut(dir)
            .insert(write.name.clone(), ino);
        self.durable.entries_mut(dir).insert(write.name, ino);
    }

    fn object(ino: Ino) -> ObjectId {
        ObjectId {
            filesystem: MEM_FILESYSTEM,
            inode: ino,
        }
    }

    /// The filesystem `ino` is on: `0` for the first.
    fn device(&self, ino: Ino) -> u64 {
        self.devices.get(&ino).copied().unwrap_or(0)
    }

    fn mount_of(&self, ino: Ino) -> Mount {
        self.mounts
            .get(&self.device(ino))
            .copied()
            .unwrap_or_default()
    }

    /// A new inode is on the filesystem of the directory it is made in.
    fn inherit(&mut self, ino: Ino, parent: Ino) {
        let device = self.device(parent);
        if device != 0 {
            self.devices.insert(ino, device);
        }
    }

    /// `EXDEV` unless the two inodes are on one filesystem.
    fn same_device(&self, a: Ino, b: Ino) -> io::Result<()> {
        if self.device(a) == self.device(b) {
            Ok(())
        } else {
            Err(Errno::XDEV.into())
        }
    }

    fn stage(&mut self, update: Update) {
        update.apply(&mut self.volatile);
        self.pending.push(Pending {
            effect: self.trace.len(),
            update,
        });
    }

    fn barrier(&mut self, barrier: Barrier) {
        let (covered, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.pending)
            .into_iter()
            .partition(|pending| pending.update.covered_by(barrier));
        for pending in covered {
            pending.update.apply(&mut self.durable);
        }
        self.pending = rest;
    }

    /// A fresh inode exists in both images; only entries naming it are
    /// pending.
    fn allocate(&mut self, node: Node) -> Ino {
        let ino = self.next_ino;
        self.next_ino += 1;
        self.durable.nodes.insert(ino, node.clone());
        self.volatile.nodes.insert(ino, node);
        ino
    }

    fn lookup(&self, dir: Ino, name: &Name) -> io::Result<Ino> {
        self.volatile
            .lookup(dir, name)
            .ok_or_else(|| Errno::NOENT.into())
    }

    fn node(&self, ino: Ino) -> &Node {
        self.volatile
            .node(ino)
            .expect("handles and entries name allocated inodes")
    }

    fn metadata(&self, ino: Ino) -> Metadata {
        let modes = self.mount_of(ino).modes;
        let (kind, len, permissions) = match self.node(ino) {
            Node::File { data, .. } if !modes => {
                (ObjectKind::File, data.len() as u64, Permissions::new(0o777))
            }
            Node::File { data, permissions } => (ObjectKind::File, data.len() as u64, *permissions),
            Node::Dir { permissions, .. } => (ObjectKind::Dir, 0, *permissions),
            Node::Symlink { target } => (
                ObjectKind::Symlink,
                target.as_os_str().len() as u64,
                Permissions::new(0o777),
            ),
        };
        let (links, allocated) = if self.hide_allocation_metadata {
            (None, None)
        } else {
            let links = self.volatile.links(ino);
            let allocated = match kind {
                ObjectKind::File => len,
                ObjectKind::Dir | ObjectKind::Symlink | ObjectKind::Other => 0,
            };
            (Some(links), Some(allocated))
        };
        Metadata {
            kind,
            len,
            permissions,
            object: ObjectId {
                filesystem: MEM_FILESYSTEM + self.device(ino),
                inode: ino,
            },
            modified: None,
            links,
            allocated,
        }
    }

    /// A directory that can still gain entries.
    fn live_dir(&self, dir: Ino) -> io::Result<()> {
        match self.node(dir) {
            Node::Dir { removed: false, .. } => Ok(()),
            Node::Dir { removed: true, .. } => Err(Errno::NOENT.into()),
            _ => Err(Errno::NOTDIR.into()),
        }
    }

    /// A directory whose owner may add and remove entries.
    fn writable(&self, dir: Ino) -> io::Result<()> {
        match self.node(dir) {
            Node::Dir { permissions, .. } if permissions.bits() & 0o200 == 0 => {
                Err(Errno::ACCES.into())
            }
            _ => Ok(()),
        }
    }

    fn vacant(&self, dir: Ino, name: &Name) -> io::Result<()> {
        self.live_dir(dir)?;
        self.writable(dir)?;
        match self.volatile.lookup(dir, name) {
            Some(_) => Err(Errno::EXIST.into()),
            None => Ok(()),
        }
    }

    fn mark_removed(&mut self, ino: Ino) {
        if let Some(Node::Dir { removed, .. }) = self.volatile.nodes.get_mut(&ino) {
            *removed = true;
        }
    }

    /// Whether `ino` is `target` or contains it (rename into itself).
    fn contains(&self, ino: Ino, target: Ino) -> bool {
        if ino == target {
            return true;
        }
        self.volatile
            .entries(ino)
            .is_some_and(|entries| entries.values().any(|&child| self.contains(child, target)))
    }

    fn rename(
        &mut self,
        (from_dir, from): (Ino, &Name),
        (to_dir, to): (Ino, &Name),
        replace: bool,
    ) -> io::Result<()> {
        let source = self.lookup(from_dir, from)?;
        self.live_dir(to_dir)?;
        self.same_device(from_dir, to_dir)?;
        if !replace && !self.mount_of(to_dir).noreplace {
            return Err(Errno::INVAL.into());
        }
        let source_is_dir = matches!(self.node(source), Node::Dir { .. });
        let replaced = self.volatile.lookup(to_dir, to);
        if let Some(existing) = replaced {
            if !replace {
                return Err(Errno::EXIST.into());
            }
            if existing == source {
                return Ok(()); // POSIX: renaming a name onto its own inode does nothing
            }
            match (source_is_dir, self.node(existing)) {
                (true, Node::Dir { entries, .. }) if !entries.is_empty() => {
                    return Err(Errno::NOTEMPTY.into());
                }
                (true, Node::Dir { .. }) | (false, Node::File { .. } | Node::Symlink { .. }) => {}
                (true, _) => return Err(Errno::NOTDIR.into()),
                (false, _) => return Err(Errno::ISDIR.into()),
            }
        }
        if source_is_dir && self.contains(source, to_dir) {
            return Err(Errno::INVAL.into());
        }
        self.writable(from_dir)?;
        self.writable(to_dir)?;
        if from_dir != to_dir {
            self.writable(source)?;
        }
        if from_dir == to_dir {
            self.stage(Update::Rename {
                dir: from_dir,
                from: from.clone(),
                to: Some(to.clone()),
                ino: source,
            });
        } else {
            self.stage(Update::Entry {
                dir: to_dir,
                name: to.clone(),
                target: Some(source),
            });
            self.stage(Update::Entry {
                dir: from_dir,
                name: from.clone(),
                target: None,
            });
        }
        if let Some(existing) = replaced {
            self.mark_removed(existing);
        }
        Ok(())
    }

    /// `RENAME_EXCHANGE`: both names exist and swap their objects. Within one
    /// directory it is one update (A1); across two it is one per directory.
    fn exchange(
        &mut self,
        (first_dir, first): (Ino, &Name),
        (second_dir, second): (Ino, &Name),
    ) -> io::Result<()> {
        let a = self.lookup(first_dir, first)?;
        let b = self.lookup(second_dir, second)?;
        self.same_device(first_dir, second_dir)?;
        if !self.mount_of(second_dir).exchange {
            return Err(Errno::INVAL.into());
        }
        if a == b {
            return Ok(());
        }
        self.writable(first_dir)?;
        self.writable(second_dir)?;
        if first_dir != second_dir {
            self.writable(a)?;
            self.writable(b)?;
        }
        // A directory cannot become its own descendant.
        if self.contains(a, second_dir) || self.contains(b, first_dir) {
            return Err(Errno::INVAL.into());
        }
        if first_dir == second_dir {
            self.stage(Update::Swap {
                dir: first_dir,
                first: (first.clone(), b),
                second: (second.clone(), a),
            });
        } else {
            self.stage(Update::Entry {
                dir: second_dir,
                name: second.clone(),
                target: Some(a),
            });
            self.stage(Update::Entry {
                dir: first_dir,
                name: first.clone(),
                target: Some(b),
            });
        }
        Ok(())
    }
}

/// A crash-injecting in-memory filesystem. See the module docs for the
/// model. Each value is one independent filesystem; [`MemFs::snapshot`],
/// [`MemFs::kill`] and [`MemFs::power_loss`] derive new ones.
pub struct MemFs {
    state: Mutex<State>,
}

#[derive(Debug, Clone, Copy)]
pub struct MemDir {
    ino: Ino,
}

#[derive(Debug)]
pub struct MemFile {
    ino: Ino,
    offset: u64,
    writable: bool,
}

impl Default for MemFs {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for MemFs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = self.lock();
        f.debug_struct("MemFs")
            .field("effects", &state.trace.len())
            .field("pending", &state.pending.len())
            .field("crashed", &state.faults.crashed)
            .finish()
    }
}

impl MemFs {
    /// An empty, fully durable filesystem: one root directory.
    pub fn new() -> Self {
        Self::from_state(State {
            volatile: Image::empty(),
            durable: Image::empty(),
            pending: Vec::new(),
            next_ino: ROOT + 1,
            trace: Vec::new(),
            faults: Faults::default(),
            operations: Vec::new(),
            injection: None,
            devices: Default::default(),
            mounts: Default::default(),
            prefix_admitted: false,
            hide_allocation_metadata: false,
        })
    }

    fn from_state(state: State) -> Self {
        Self {
            state: Mutex::new(state),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    /// Make the empty directory `dir` the root of another filesystem with
    /// what `mount` says it can do. Not an effect: the machine was set up so.
    pub fn mount(&self, dir: &MemDir, mount: Mount) {
        let mut state = self.lock();
        let device = state.mounts.len() as u64 + 1;
        state.mounts.insert(device, mount);
        state.devices.insert(dir.ino, device);
    }

    /// Select the admitted world for prefix crash/conformance tests only.
    pub fn model_prefix_admission(&self, admitted: bool) {
        self.lock().prefix_admitted = admitted;
    }

    /// Omit link-count and allocation metadata from [`Metadata`] to model a
    /// filesystem where those fields are unavailable (#791).
    pub fn hide_allocation_metadata(&self, hide: bool) {
        self.lock().hide_allocation_metadata = hide;
    }

    /// Whether `error` is the injected crash.
    pub fn is_crash(error: &io::Error) -> bool {
        error.get_ref().is_some_and(|inner| inner.is::<Crashed>())
    }

    /// An independent copy of this filesystem, faults disarmed.
    pub fn snapshot(&self) -> MemFs {
        let mut state = self.lock().clone();
        state.faults = Faults::default();
        Self::from_state(state)
    }

    /// An independent copy with every pending update durable and an empty
    /// trace: the starting point a test builds once and explores from.
    pub fn settled(&self) -> MemFs {
        let mut state = self.lock().clone();
        for pending in std::mem::take(&mut state.pending) {
            pending.update.apply(&mut state.durable);
        }
        state.trace.clear();
        state.faults = Faults::default();
        Self::from_state(state)
    }

    /// S3 kill: the process dies, the page cache survives. The result is
    /// the filesystem the next process sees: volatile state visible, the
    /// same updates still pending (a later power loss can still drop them).
    /// The trace continues, so effect indices stay unique across processes.
    pub fn kill(&self) -> MemFs {
        self.snapshot()
    }

    /// Number of pending updates a power loss chooses among.
    pub fn pending_updates(&self) -> usize {
        self.lock().pending.len()
    }

    /// S3 power loss: pending update `i` survives iff `keep(i)`. Survivors
    /// apply in trace order over the durable image; nothing is pending
    /// afterwards. Returns the filesystem and every update that was lost.
    pub fn power_loss(&self, keep: impl Fn(usize) -> bool) -> (MemFs, Vec<Lost>) {
        let state = self.lock();
        let mut image = state.durable.clone();
        let mut lost = Vec::new();
        for (index, pending) in state.pending.iter().enumerate() {
            if keep(index) {
                pending.update.apply(&mut image);
            } else {
                lost.push(Lost {
                    effect: pending.effect,
                    pending: index,
                    update: pending.update.to_string(),
                });
            }
        }
        let next = State {
            volatile: image.clone(),
            durable: image,
            pending: Vec::new(),
            next_ino: state.next_ino,
            trace: state.trace.clone(),
            faults: Faults::default(),
            operations: state.operations.clone(),
            injection: None,
            devices: state.devices.clone(),
            mounts: state.mounts.clone(),
            prefix_admitted: state.prefix_admitted,
            hide_allocation_metadata: state.hide_allocation_metadata,
        };
        (Self::from_state(next), lost)
    }

    /// Effects completed so far (the trace length).
    pub fn effects(&self) -> usize {
        self.lock().trace.len()
    }

    pub fn trace(&self) -> Vec<TraceEvent> {
        self.lock().trace.clone()
    }

    /// Crash once `effects` effects have completed: that attempt and every
    /// later operation, reads included, return the crash error.
    pub fn crash_at(&self, effects: usize) {
        self.lock().faults.crash_at = Some(effects);
    }

    /// Fail the effect at trace index `effect` once with `errno`, without
    /// performing it and without crashing (a refused syscall).
    pub fn fail_at(&self, effect: usize, errno: Errno) {
        self.lock().faults.fail_at = Some((effect, errno));
    }

    /// Limit one data syscall of the next `write` to `max_bytes`. If bytes
    /// remain, the write-all loop attempts another syscall: `fail_at` or
    /// `crash_at` can stop it after the first syscall's prefix has landed.
    pub fn short_write_next(&self, max_bytes: usize) {
        assert!(max_bytes > 0, "a short write must make progress");
        self.lock().faults.short_write = Some(max_bytes);
    }

    pub fn crashed(&self) -> bool {
        self.lock().faults.crashed
    }

    /// S5: land `write` immediately before operation number `at` (counted
    /// over this filesystem's whole history, see [`MemFs::operations`]).
    pub fn inject(&self, at: usize, write: ExternalWrite) {
        self.lock().injection = Some((at, write));
    }

    /// Whether an armed external write has not landed yet.
    pub fn injection_pending(&self) -> bool {
        self.lock().injection.is_some()
    }

    /// Every call so far, observations included.
    pub fn operations(&self) -> Vec<Operation> {
        self.lock().operations.clone()
    }

    fn effect<T>(
        &self,
        boundary: Boundary,
        object: Ino,
        name: Option<&Name>,
        perform: impl FnOnce(&mut State) -> io::Result<T>,
    ) -> io::Result<T> {
        let mut state = self.lock();
        let index = state.trace.len();
        if state.faults.crashed || state.faults.crash_at == Some(index) {
            state.faults.crashed = true;
            return Err(io::Error::other(Crashed));
        }
        state.operation(Some(boundary), name);
        if let Some((at, errno)) = state.faults.fail_at
            && at == index
        {
            state.faults.fail_at = None;
            return Err(errno.into());
        }
        let value = perform(&mut state)?;
        state.trace.push(TraceEvent {
            boundary,
            object: State::object(object),
            name: name.cloned(),
        });
        Ok(value)
    }

    fn observe<T>(
        &self,
        name: Option<&Name>,
        observe: impl FnOnce(&State) -> io::Result<T>,
    ) -> io::Result<T> {
        let mut state = self.lock();
        if state.faults.crashed {
            return Err(io::Error::other(Crashed));
        }
        state.operation(None, name);
        observe(&state)
    }
}

impl FsRead for MemFs {
    type Dir = MemDir;
    type File = MemFile;

    fn root(&self) -> io::Result<MemDir> {
        self.observe(None, |_| Ok(MemDir { ino: ROOT }))
    }

    fn open_dir(&self, parent: &MemDir, name: &Name) -> io::Result<MemDir> {
        self.observe(Some(name), |state| {
            let ino = state.lookup(parent.ino, name)?;
            match state.node(ino) {
                Node::Dir { .. } => Ok(MemDir { ino }),
                Node::Symlink { .. } => Err(Errno::LOOP.into()),
                Node::File { .. } => Err(Errno::NOTDIR.into()),
            }
        })
    }

    fn open_file_with_metadata(
        &self,
        parent: &MemDir,
        name: &Name,
    ) -> io::Result<(MemFile, Metadata)> {
        self.observe(Some(name), |state| {
            let ino = state.lookup(parent.ino, name)?;
            let meta = state.metadata(ino);
            match meta.kind {
                ObjectKind::File => Ok((
                    MemFile {
                        ino,
                        offset: 0,
                        writable: false,
                    },
                    meta,
                )),
                ObjectKind::Dir => Err(Errno::ISDIR.into()),
                ObjectKind::Symlink => Err(Errno::LOOP.into()),
                ObjectKind::Other => Err(Errno::INVAL.into()),
            }
        })
    }

    fn read_file(&self, file: &MemFile) -> io::Result<Vec<u8>> {
        self.observe(None, |state| match state.node(file.ino) {
            Node::File { data, .. } => Ok(data.clone()),
            _ => Err(Errno::ISDIR.into()),
        })
    }

    fn read_at(&self, file: &MemFile, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        self.observe(None, |state| match state.node(file.ino) {
            Node::File { data, .. } => {
                let Ok(start) = usize::try_from(offset) else {
                    return Ok(0);
                };
                let Some(slice) = data.get(start..) else {
                    return Ok(0);
                };
                let n = slice.len().min(buf.len());
                if let (Some(dst), Some(src)) = (buf.get_mut(..n), slice.get(..n)) {
                    dst.copy_from_slice(src);
                }
                Ok(n)
            }
            _ => Err(Errno::ISDIR.into()),
        })
    }

    fn read_link(&self, parent: &MemDir, name: &Name) -> io::Result<PathBuf> {
        self.observe(Some(name), |state| {
            match state.node(state.lookup(parent.ino, name)?) {
                Node::Symlink { target } => Ok(target.clone()),
                _ => Err(Errno::INVAL.into()),
            }
        })
    }

    fn metadata(&self, parent: &MemDir, name: &Name) -> io::Result<Metadata> {
        self.observe(Some(name), |state| {
            let ino = state.lookup(parent.ino, name)?;
            Ok(state.metadata(ino))
        })
    }

    fn read_dir(&self, dir: &MemDir) -> io::Result<Vec<Name>> {
        self.observe(None, |state| {
            if let Node::Dir { permissions, .. } = state.node(dir.ino)
                && permissions.bits() & 0o400 == 0
            {
                return Err(Errno::ACCES.into());
            }
            match state.volatile.entries(dir.ino) {
                Some(entries) => Ok(entries.keys().cloned().collect()),
                None => Err(Errno::NOTDIR.into()),
            }
        })
    }
}

impl Fs for MemFs {
    fn sync_batch_limit(&self) -> usize {
        2
    }

    fn prefix_link_admitted(&self, stage: &MemDir, source: &MemDir, destination: &MemDir) -> bool {
        let state = self.lock();
        state.prefix_admitted
            && state.devices.get(&stage.ino) == state.devices.get(&source.ino)
            && state.devices.get(&stage.ino) == state.devices.get(&destination.ino)
    }

    fn scratch_nonce(&self) -> io::Result<u64> {
        self.observe(None, |state| {
            u64::try_from(state.operations.len()).map_err(io::Error::other)
        })
    }

    fn create_dir(&self, parent: &MemDir, name: &Name, permissions: Permissions) -> io::Result<()> {
        self.effect(Boundary::Mkdir, parent.ino, Some(name), |state| {
            state.vacant(parent.ino, name)?;
            let ino = state.allocate(Node::Dir {
                entries: Default::default(),
                permissions,
                removed: false,
            });
            state.inherit(ino, parent.ino);
            state.stage(Update::Entry {
                dir: parent.ino,
                name: name.clone(),
                target: Some(ino),
            });
            Ok(())
        })
    }

    fn remove_dir(&self, parent: &MemDir, name: &Name) -> io::Result<()> {
        self.effect(Boundary::Unlink, parent.ino, Some(name), |state| {
            let ino = state.lookup(parent.ino, name)?;
            state.writable(parent.ino)?;
            match state.node(ino) {
                Node::Dir { entries, .. } if !entries.is_empty() => {
                    return Err(Errno::NOTEMPTY.into());
                }
                Node::Dir { .. } => {}
                _ => return Err(Errno::NOTDIR.into()),
            }
            state.mark_removed(ino);
            state.stage(Update::Entry {
                dir: parent.ino,
                name: name.clone(),
                target: None,
            });
            Ok(())
        })
    }

    fn create_file(
        &self,
        parent: &MemDir,
        name: &Name,
        permissions: Permissions,
    ) -> io::Result<MemFile> {
        self.effect(Boundary::Write, parent.ino, Some(name), |state| {
            state.vacant(parent.ino, name)?;
            let ino = state.allocate(Node::File {
                data: Vec::new(),
                permissions,
            });
            state.inherit(ino, parent.ino);
            state.stage(Update::Entry {
                dir: parent.ino,
                name: name.clone(),
                target: Some(ino),
            });
            Ok(MemFile {
                ino,
                offset: 0,
                writable: true,
            })
        })
    }

    fn write(&self, file: &mut MemFile, mut bytes: &[u8]) -> io::Result<()> {
        loop {
            let written = self.effect(Boundary::Write, file.ino, None, |state| {
                if !file.writable {
                    return Err(Errno::BADF.into());
                }
                let n = state
                    .faults
                    .short_write
                    .take()
                    .map_or(bytes.len(), |max| max.min(bytes.len()));
                state.stage(Update::Data {
                    ino: file.ino,
                    offset: file.offset,
                    bytes: bytes[..n].to_vec(),
                });
                Ok(n)
            })?;
            file.offset += written as u64;
            bytes = &bytes[written..];
            if bytes.is_empty() {
                return Ok(());
            }
        }
    }

    fn set_mode(&self, file: &MemFile, permissions: Permissions) -> io::Result<()> {
        self.effect(Boundary::Mode, file.ino, None, |state| {
            if !state.mount_of(file.ino).modes {
                return Ok(());
            }
            state.stage(Update::Mode {
                ino: file.ino,
                permissions,
            });
            Ok(())
        })
    }

    fn set_dir_mode(&self, dir: &MemDir, permissions: Permissions) -> io::Result<()> {
        self.effect(Boundary::Mode, dir.ino, None, |state| {
            state.stage(Update::Mode {
                ino: dir.ino,
                permissions,
            });
            Ok(())
        })
    }

    fn sync_file(&self, file: &MemFile) -> io::Result<()> {
        self.effect(Boundary::FileSync, file.ino, None, |state| {
            state.barrier(Barrier::File(file.ino));
            Ok(())
        })
    }

    fn sync_dir(&self, dir: &MemDir) -> io::Result<()> {
        self.effect(Boundary::DirSync, dir.ino, None, |state| {
            state.barrier(Barrier::Dir(dir.ino));
            Ok(())
        })
    }

    fn rename(&self, from_dir: &MemDir, from: &Name, to_dir: &MemDir, to: &Name) -> io::Result<()> {
        self.effect(Boundary::FilePublish, to_dir.ino, Some(to), |state| {
            state.rename((from_dir.ino, from), (to_dir.ino, to), true)
        })
    }

    fn rename_noreplace(
        &self,
        from_dir: &MemDir,
        from: &Name,
        to_dir: &MemDir,
        to: &Name,
    ) -> io::Result<()> {
        self.effect(Boundary::TreePublish, to_dir.ino, Some(to), |state| {
            state.rename((from_dir.ino, from), (to_dir.ino, to), false)
        })
    }

    fn exchange(
        &self,
        first_dir: &MemDir,
        first: &Name,
        second_dir: &MemDir,
        second: &Name,
    ) -> io::Result<()> {
        self.effect(Boundary::Exchange, second_dir.ino, Some(second), |state| {
            state.exchange((first_dir.ino, first), (second_dir.ino, second))
        })
    }

    fn unlink(&self, parent: &MemDir, name: &Name) -> io::Result<()> {
        self.effect(Boundary::Unlink, parent.ino, Some(name), |state| {
            let ino = state.lookup(parent.ino, name)?;
            if matches!(state.node(ino), Node::Dir { .. }) {
                return Err(Errno::ISDIR.into());
            }
            state.writable(parent.ino)?;
            state.stage(Update::Entry {
                dir: parent.ino,
                name: name.clone(),
                target: None,
            });
            Ok(())
        })
    }

    fn symlink(&self, parent: &MemDir, name: &Name, target: &Path) -> io::Result<()> {
        self.effect(Boundary::Symlink, parent.ino, Some(name), |state| {
            state.vacant(parent.ino, name)?;
            let ino = state.allocate(Node::Symlink {
                target: target.to_owned(),
            });
            state.inherit(ino, parent.ino);
            state.stage(Update::Entry {
                dir: parent.ino,
                name: name.clone(),
                target: Some(ino),
            });
            Ok(())
        })
    }

    fn hard_link(
        &self,
        from_dir: &MemDir,
        from: &Name,
        to_dir: &MemDir,
        to: &Name,
    ) -> io::Result<()> {
        self.effect(Boundary::Link, to_dir.ino, Some(to), |state| {
            let ino = state.lookup(from_dir.ino, from)?;
            match state.node(ino) {
                Node::File { .. } => {}
                Node::Dir { .. } => return Err(Errno::PERM.into()),
                Node::Symlink { .. } => return Err(Errno::INVAL.into()),
            }
            state.vacant(to_dir.ino, to)?;
            state.stage(Update::Entry {
                dir: to_dir.ino,
                name: to.clone(),
                target: Some(ino),
            });
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests;
