//! Spec: docs/spec/architecture.md
//!
//! The ports of ring 2: the only way the engine reaches the world. Each has
//! an in-memory fake here, a real adapter in `gripsack-host`, and a suite in
//! [`conformance`] that both must pass.
//!
//! The filesystem is two traits. [`FsRead`] observes and [`Fs`] changes, so a
//! signature that takes `FsRead` cannot write. Every operation names one
//! directory entry relative to a pinned directory handle: there are no
//! multi-component paths, so a walk is a sequence of [`FsRead::open_dir`]
//! calls, each refusing to follow a symlink.
//!
//! - S1 (A1): [`Fs::rename`] is atomic and replaces the target;
//!   [`Fs::rename_noreplace`] and [`Fs::create_dir`] fail with
//!   `AlreadyExists` if the name exists; [`Fs::exchange`] swaps two existing
//!   names atomically; [`Fs::remove_tree`] is *not* atomic, it is the
//!   sequence of unlinks it issues.
//! - S2 (A2): [`Fs::sync_file`] makes a file's bytes and mode durable;
//!   [`Fs::sync_dir`] makes the directory's names and mode durable.
//! - S3: crash kinds are a property of an implementation's environment, not
//!   of this interface; [`MemFs`] injects both.
//!
//! Filesystem errors are `io::Error`s carrying the platform errno, so callers
//! match on `kind()` (or `raw_os_error()`) the same way for both
//! implementations. `Fs` has no `hard_link` (D-0024).
#![forbid(unsafe_code)]

mod clock;
pub mod conformance;
mod errno;
mod host;
mod locks;
mod mem;
mod net;
mod spawn;
mod spool;
pub mod token;

pub use clock::{Clock, MemClock};
pub use errno::Errno;
pub use host::{GlibcProbe, Host};
pub use locks::{LockDirs, Locks, MemGuard, MemLocks};
pub use mem::{
    Crash, CrashKinds, CrashPoint, Exploration, ExploreError, ExternalWrite, Lost, MemDir, MemFile,
    MemFs, Mount, Operation, PendingBound, TraceEvent, Violation, explore,
};

pub use net::{Credentials, MemNet, Net, NetError, NetLimits, NetSettings, TokenHost};
pub use spawn::{Launch, MemSpawn, Spawn, Status};
pub use spool::{MemSpool, MemSpoolFile, Spool};

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use tauten::cap::EntryName;

/// The fault-boundary vocabulary: one name per kind of effect, in which
/// `MemFs` records its trace and the explorer names a cut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Boundary {
    /// Opt-in read failures; excluded from the durability-only trace by default.
    Read,
    Write,
    Mode,
    FileSync,
    DirSync,
    FilePublish,
    TreePublish,
    Exchange,
    Unlink,
    Mkdir,
    Symlink,
    /// A second name for an existing file.
    Link,
}

/// One directory entry name: a single, non-empty path component that is
/// neither `.` nor `..` and contains no `/` or NUL. Construction is the
/// only check; a `Name` can never address another directory.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Name(EntryName);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidName(pub OsString);

impl fmt::Display for InvalidName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?} is not a single directory entry name", self.0)
    }
}

impl std::error::Error for InvalidName {}

impl From<InvalidName> for io::Error {
    fn from(error: InvalidName) -> Self {
        io::Error::new(io::ErrorKind::InvalidInput, error)
    }
}

impl Name {
    pub fn new(name: impl Into<OsString>) -> Result<Self, InvalidName> {
        let name = name.into();
        EntryName::new(name.clone())
            .map(Self)
            .map_err(|_| InvalidName(name))
    }

    /// The name as `tauten::cap` takes it.
    pub fn as_entry(&self) -> &EntryName {
        &self.0
    }

    pub fn as_os_str(&self) -> &OsStr {
        self.0.as_os_str()
    }

    pub fn as_path(&self) -> &Path {
        Path::new(self.as_os_str())
    }
}

impl From<EntryName> for Name {
    fn from(entry: EntryName) -> Self {
        Self(entry)
    }
}

impl fmt::Debug for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_os_str(), f)
    }
}

/// Permission bits (`0o7777` at most); the file type lives in [`ObjectKind`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Permissions(u32);

impl Permissions {
    pub const fn new(bits: u32) -> Self {
        Self(bits & 0o7777)
    }

    pub const fn bits(self) -> u32 {
        self.0
    }
}

impl fmt::Display for Permissions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04o}", self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjectKind {
    File,
    Dir,
    Symlink,
    /// Sockets, devices, FIFOs: never produced by gripsack, only observed.
    Other,
}

/// Which object a name currently resolves to: filesystem plus inode. Equal
/// identities mean the same inode, not the same bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ObjectId {
    pub filesystem: u64,
    pub inode: u64,
}

/// `lstat` of one entry: never follows a final symlink.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Metadata {
    pub kind: ObjectKind,
    pub len: u64,
    pub permissions: Permissions,
    pub object: ObjectId,
    /// When its content last changed, in seconds since the epoch; `None`
    /// where the filesystem keeps no time (`MemFs`). Only what is shown is
    /// read from it, never a decision.
    pub modified: Option<i64>,
    /// Hard-link count (`st_nlink`) of the inode, when available. Used only
    /// for reporting (never a retention or deployment decision).
    pub links: Option<u64>,
    /// Filesystem allocation (`st_blocks * 512`) in bytes, when available.
    /// Used only for reporting (never a retention or deployment decision).
    pub allocated: Option<u64>,
}

/// The read half of the filesystem port, inode-based: handles pin inodes,
/// names are single entries relative to a pinned directory.
///
/// Implementations take `&self`: handles are the per-operation authority,
/// the value is shared.
pub trait FsRead {
    /// A pinned, syncable directory.
    type Dir: fmt::Debug + Send + Sync;
    /// An open regular file. Handles from [`Fs::create_file`] write;
    /// handles from [`FsRead::open_file`] only read and sync.
    type File: fmt::Debug;

    /// The ambient root this filesystem was opened on.
    fn root(&self) -> io::Result<Self::Dir>;

    /// Open a child directory without following a symlink (`O_NOFOLLOW`):
    /// a symlink or non-directory at `name` is an error.
    /// A directory that may be searched and not listed still opens: its
    /// entries are reached by name, and [`FsRead::read_dir`] is `EACCES`.
    fn open_dir(&self, parent: &Self::Dir, name: &Name) -> io::Result<Self::Dir>;

    /// Open an existing regular file without following a symlink, for
    /// reading and syncing. A directory or other kind is an error.
    fn open_file(&self, parent: &Self::Dir, name: &Name) -> io::Result<Self::File> {
        self.open_file_with_metadata(parent, name)
            .map(|(file, _)| file)
    }

    /// Like `open_file`, with metadata of the **opened inode**, not a
    /// separate lookup by name. A later replacing rename cannot retarget it.
    fn open_file_with_metadata(
        &self,
        parent: &Self::Dir,
        name: &Name,
    ) -> io::Result<(Self::File, Metadata)>;

    /// The file's whole content, from offset zero.
    fn read_file(&self, file: &Self::File) -> io::Result<Vec<u8>>;

    /// The file's content from offset zero, handed to `each` in order, a
    /// bounded chunk at a time: what [`FsRead::read_file`] returns, without
    /// holding all of it (#676). The default reads the file whole and hands
    /// it over at once; an adapter over real files bounds the chunk.
    fn read_chunks(&self, file: &Self::File, each: &mut dyn FnMut(&[u8])) -> io::Result<()> {
        each(&self.read_file(file)?);
        Ok(())
    }

    /// Positional read (`pread`) of up to `buf.len()` bytes starting at
    /// `offset` (#864). Returns `0` at or past EOF.
    fn read_at(&self, file: &Self::File, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let all = self.read_file(file)?;
        let Ok(start) = usize::try_from(offset) else {
            return Ok(0);
        };
        let Some(slice) = all.get(start..) else {
            return Ok(0);
        };
        let n = slice.len().min(buf.len());
        if let (Some(dst), Some(src)) = (buf.get_mut(..n), slice.get(..n)) {
            dst.copy_from_slice(src);
        }
        Ok(n)
    }

    /// Open, read whole, close.
    fn read(&self, parent: &Self::Dir, name: &Name) -> io::Result<Vec<u8>> {
        let file = self.open_file(parent, name)?;
        self.read_file(&file)
    }

    fn read_link(&self, parent: &Self::Dir, name: &Name) -> io::Result<PathBuf>;

    /// `lstat` of the entry.
    fn metadata(&self, parent: &Self::Dir, name: &Name) -> io::Result<Metadata>;

    /// The directory's entry names, sorted, without `.` and `..`.
    fn read_dir(&self, dir: &Self::Dir) -> io::Result<Vec<Name>>;
}

/// Buffered `Read + Seek` view over an open [`FsRead::File`] backed by
/// [`FsRead::read_at`] (`pread`) so bounded header parsers (such as ELF
/// classification) never read multi-hundred-MiB binaries into RAM (#864).
pub struct FsReader<'a, F: FsRead> {
    fs: &'a F,
    file: F::File,
    len: u64,
    pos: u64,
    buf_start: u64,
    buf_len: usize,
    buf: [u8; 4096],
}

impl<'a, F: FsRead> FsReader<'a, F> {
    /// Wrap an already-opened file and its known length.
    pub fn new(fs: &'a F, file: F::File, len: u64) -> Self {
        Self {
            fs,
            file,
            len,
            pos: 0,
            buf_start: 0,
            buf_len: 0,
            buf: [0u8; 4096],
        }
    }
}

impl<F: FsRead> io::Read for FsReader<'_, F> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() || self.pos >= self.len {
            return Ok(0);
        }
        let buf_end = self.buf_start.saturating_add(self.buf_len as u64);
        if self.pos < self.buf_start || self.pos >= buf_end {
            if out.len() >= self.buf.len() {
                let n = self.fs.read_at(&self.file, self.pos, out)?;
                self.pos = self.pos.saturating_add(n as u64);
                return Ok(n);
            }
            let filled = self.fs.read_at(&self.file, self.pos, &mut self.buf)?;
            self.buf_start = self.pos;
            self.buf_len = filled;
            if filled == 0 {
                return Ok(0);
            }
        }
        let offset = usize::try_from(self.pos.saturating_sub(self.buf_start)).unwrap_or(0);
        let available = self.buf_len.saturating_sub(offset);
        let n = available.min(out.len());
        if let (Some(dst), Some(src)) = (
            out.get_mut(..n),
            self.buf.get(offset..offset.saturating_add(n)),
        ) {
            dst.copy_from_slice(src);
        }
        self.pos = self.pos.saturating_add(n as u64);
        Ok(n)
    }
}

impl<F: FsRead> io::Seek for FsReader<'_, F> {
    fn seek(&mut self, from: io::SeekFrom) -> io::Result<u64> {
        let next = match from {
            io::SeekFrom::Start(offset) => Some(offset),
            io::SeekFrom::End(delta) => self.len.checked_add_signed(delta),
            io::SeekFrom::Current(delta) => self.pos.checked_add_signed(delta),
        };
        let Some(next) = next else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid seek to a negative or overflowing position",
            ));
        };
        self.pos = next;
        Ok(self.pos)
    }
}

/// The write half of the filesystem port.
pub trait Fs: FsRead + Sync {
    /// Whether a successful Package link between these held parents in this
    /// stage may borrow its producer's barrier. Denied by default (D-0099).
    fn prefix_link_admitted(
        &self,
        _stage: &Self::Dir,
        _source: &Self::Dir,
        _destination: &Self::Dir,
    ) -> bool {
        false
    }

    /// Nonce for a bounded scratch name. Never evidence of ownership.
    fn scratch_nonce(&self) -> io::Result<u64>;

    /// Exclusive mkdir (S1): `AlreadyExists` if anything is at `name`.
    fn create_dir(&self, parent: &Self::Dir, name: &Name, mode: Permissions) -> io::Result<()>;

    /// rmdir: the directory must be empty.
    fn remove_dir(&self, parent: &Self::Dir, name: &Name) -> io::Result<()>;

    /// Exclusive create (`O_CREAT|O_EXCL|O_NOFOLLOW`), opened for writing at
    /// offset zero. `mode` is subject to the process umask on a real
    /// filesystem; callers that need exact bits call [`Fs::set_mode`].
    fn create_file(
        &self,
        parent: &Self::Dir,
        name: &Name,
        mode: Permissions,
    ) -> io::Result<Self::File>;

    /// Append all of `bytes` at the handle's position.
    fn write(&self, file: &mut Self::File, bytes: &[u8]) -> io::Result<()>;

    /// `fchmod` on the open file.
    fn set_mode(&self, file: &Self::File, mode: Permissions) -> io::Result<()>;

    /// `fchmod` on the pinned directory: exact bits, whatever the umask.
    fn set_dir_mode(&self, dir: &Self::Dir, mode: Permissions) -> io::Result<()>;

    /// S2 file barrier: the file's bytes and mode are durable.
    fn sync_file(&self, file: &Self::File) -> io::Result<()>;

    /// S2 file barrier for several files: each one's bytes and mode are
    /// durable when this returns, as if [`Fs::sync_file`] had been called on
    /// each in turn, and none is ordered before another (#770). The default
    /// does exactly that; an adapter over a real disk may overlap them, so
    /// that one journal commit carries many.
    fn sync_files(&self, files: &[Self::File]) -> io::Result<()> {
        files.iter().try_for_each(|file| self.sync_file(file))
    }

    /// S2 namespace barrier: this directory's entries and mode are durable.
    fn sync_dir(&self, dir: &Self::Dir) -> io::Result<()>;

    /// S2 namespace barrier for several directories: each directory's entries
    /// and mode are durable when this returns, as if [`Fs::sync_dir`] had been
    /// called on each in turn, and none is ordered before another (`#860`).
    /// The default does that serially; an adapter over a real disk may overlap
    /// them so one journal commit carries many.
    fn sync_dirs(&self, dirs: &[&Self::Dir]) -> io::Result<()> {
        dirs.iter().try_for_each(|dir| self.sync_dir(dir))
    }

    /// Maximum independent staged objects or interior directories accumulated
    /// before flushing a batched barrier (`#860`). Real adapters batch up to
    /// 256 entries to amortize journal commits; `MemFs` uses a smaller batch
    /// (>= 2) so exhaustive `2^pending` power-loss exploration exercises every
    /// multi-entry batch plan without exploding combinatorially.
    fn sync_batch_limit(&self) -> usize {
        256
    }

    /// Atomic replacing rename (S1). Across two directories each side's
    /// entry needs its own directory barrier.
    fn rename(
        &self,
        from_dir: &Self::Dir,
        from: &Name,
        to_dir: &Self::Dir,
        to: &Name,
    ) -> io::Result<()>;

    /// `RENAME_NOREPLACE` (S1): `AlreadyExists` if `to` exists.
    fn rename_noreplace(
        &self,
        from_dir: &Self::Dir,
        from: &Name,
        to_dir: &Self::Dir,
        to: &Name,
    ) -> io::Result<()>;

    /// `RENAME_EXCHANGE` (S1): the two names swap the objects they hold, in
    /// one step. Both must exist: `NotFound` if either is missing. Neither
    /// object is removed, so the caller still holds what was displaced.
    /// Across two directories each side needs its own directory barrier.
    fn exchange(
        &self,
        first_dir: &Self::Dir,
        first: &Name,
        second_dir: &Self::Dir,
        second: &Name,
    ) -> io::Result<()>;

    /// Remove a non-directory entry (file or symlink, never followed).
    fn unlink(&self, parent: &Self::Dir, name: &Name) -> io::Result<()>;

    /// Create a symlink holding `target` verbatim; nothing is resolved.
    fn symlink(&self, parent: &Self::Dir, name: &Name, target: &Path) -> io::Result<()>;

    /// `linkat` without following: `to` in `to_dir` becomes a second name
    /// of the regular file `from` in `from_dir`, the same inode, mode and
    /// bytes. `AlreadyExists` if anything is at `to`; another filesystem, a
    /// filesystem without hard links or a file at its link limit is an
    /// error, after which the caller copies. Only a Conda prefix uses it: a
    /// file of a published Package object gains a name in a prefix that is
    /// being built (D-0007).
    fn hard_link(
        &self,
        from_dir: &Self::Dir,
        from: &Name,
        to_dir: &Self::Dir,
        to: &Name,
    ) -> io::Result<()>;

    /// Remove `name` and everything below it, children first. Not atomic
    /// (S1): a crash leaves any prefix of the unlinks, and no barrier is
    /// issued, so a power loss may keep any subset of them.
    fn remove_tree(&self, parent: &Self::Dir, name: &Name) -> io::Result<()> {
        if self.metadata(parent, name)?.kind != ObjectKind::Dir {
            return self.unlink(parent, name);
        }
        let dir = self.open_dir(parent, name)?;
        for child in self.read_dir(&dir)? {
            self.remove_tree(&dir, &child)?;
        }
        self.remove_dir(parent, name)
    }
}

#[cfg(kani)]
mod kani_proofs {
    use super::*;
    use std::os::unix::ffi::OsStringExt;

    #[kani::proof]
    #[kani::unwind(9)]
    fn kani_port_name_rejects_traversal() {
        let raw: [u8; 8] = kani::any();
        let len: usize = kani::any();
        kani::assume(len <= raw.len());
        let slice = &raw[..len];
        let expected_ok = !slice.is_empty()
            && slice != b"."
            && slice != b".."
            && !slice.iter().any(|&b| b == b'/' || b == 0);
        let result = Name::new(OsString::from_vec(slice.to_vec()));
        assert_eq!(result.is_ok(), expected_ok);
    }
}
