//! Spec: docs/spec/store.md
//!
//! Unified Ring 2 interpreter for `gripsack_kernel::fs_plan::Op` (`#843`).
//! Every staged publication, Conda prefix close/publish, repair exchange,
//! directory capture turn, and two-phase GC retirement lowers to a Ring 0
//! `fs_plan` program verified by `fs_plan::check_barriers` and executed here
//! 1-for-1 over `port::Fs`.

use crate::port::{Fs, Name, Permissions};
use gripsack_kernel::fs_plan::{ContentId, DirSlot, NameSlot, Op, WellFormedError, check_barriers};
use std::io;
use std::path::Path;

/// A directory handle held in a [`Slots`] table: either borrowed from a caller
/// capability (such as `store/`, `private/`, `staging/`) or newly opened by
/// `Op::CreateDir`.
pub enum DirHandle<'a, D> {
    Borrowed(&'a D),
    Owned(D),
}

impl<D> DirHandle<'_, D> {
    fn as_dir(&self) -> &D {
        match self {
            Self::Borrowed(dir) => dir,
            Self::Owned(dir) => dir,
        }
    }
}

/// Payload referenced by `ContentId` in `Op::WriteTemp` or `Op::Symlink`.
pub enum Content<'a> {
    Bytes(&'a [u8]),
    SymlinkTarget(&'a Path),
}

/// Concrete capability bindings for a Ring 0 `fs_plan` program.
pub struct Slots<'a, D> {
    dirs: Vec<Option<DirHandle<'a, D>>>,
    names: Vec<Name>,
    contents: Vec<Content<'a>>,
}

impl<'a, D> Default for Slots<'a, D> {
    fn default() -> Self {
        Self::new()
    }
}

impl<'a, D> Slots<'a, D> {
    pub fn new() -> Self {
        Self {
            dirs: Vec::new(),
            names: Vec::new(),
            contents: Vec::new(),
        }
    }

    /// Bind a borrowed directory handle and return its `DirSlot`.
    pub fn push_dir(&mut self, dir: &'a D) -> io::Result<DirSlot> {
        let slot = u16::try_from(self.dirs.len())
            .map_err(|_| io::Error::other("fs_exec dir slot overflow"))?;
        self.dirs.push(Some(DirHandle::Borrowed(dir)));
        Ok(slot)
    }

    /// Bind an owned directory handle and return its `DirSlot`.
    pub fn push_owned_dir(&mut self, dir: D) -> io::Result<DirSlot> {
        let slot = u16::try_from(self.dirs.len())
            .map_err(|_| io::Error::other("fs_exec dir slot overflow"))?;
        self.dirs.push(Some(DirHandle::Owned(dir)));
        Ok(slot)
    }

    /// Reserve an empty slot to be populated by `Op::CreateDir`.
    pub fn reserve_dir(&mut self) -> io::Result<DirSlot> {
        let slot = u16::try_from(self.dirs.len())
            .map_err(|_| io::Error::other("fs_exec dir slot overflow"))?;
        self.dirs.push(None);
        Ok(slot)
    }

    /// Bind a single path component and return its `NameSlot`.
    pub fn push_name(&mut self, name: Name) -> io::Result<NameSlot> {
        let slot = u16::try_from(self.names.len())
            .map_err(|_| io::Error::other("fs_exec name slot overflow"))?;
        self.names.push(name);
        Ok(slot)
    }

    /// Bind file bytes and return their `ContentId`.
    pub fn push_bytes(&mut self, bytes: &'a [u8]) -> io::Result<ContentId> {
        let id = u32::try_from(self.contents.len())
            .map_err(|_| io::Error::other("fs_exec content slot overflow"))?;
        self.contents.push(Content::Bytes(bytes));
        Ok(id)
    }

    /// Bind a symlink target path and return its `ContentId`.
    pub fn push_symlink_target(&mut self, target: &'a Path) -> io::Result<ContentId> {
        let id = u32::try_from(self.contents.len())
            .map_err(|_| io::Error::other("fs_exec content slot overflow"))?;
        self.contents.push(Content::SymlinkTarget(target));
        Ok(id)
    }

    fn dir(&self, slot: DirSlot) -> io::Result<&D> {
        self.dirs
            .get(usize::from(slot))
            .and_then(|entry| entry.as_ref())
            .map(DirHandle::as_dir)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("fs_exec: unbound dir slot {slot}"),
                )
            })
    }

    fn name(&self, slot: NameSlot) -> io::Result<&Name> {
        self.names.get(usize::from(slot)).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("fs_exec: unbound name slot {slot}"),
            )
        })
    }

    fn bytes(&self, id: ContentId) -> io::Result<&'a [u8]> {
        match self.contents.get(usize::try_from(id).unwrap_or(usize::MAX)) {
            Some(Content::Bytes(bytes)) => Ok(bytes),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("fs_exec: content slot {id} is not bytes"),
            )),
        }
    }

    fn symlink_target(&self, id: ContentId) -> io::Result<&'a Path> {
        match self.contents.get(usize::try_from(id).unwrap_or(usize::MAX)) {
            Some(Content::SymlinkTarget(target)) => Ok(target),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("fs_exec: content slot {id} is not a symlink target"),
            )),
        }
    }
}

fn barrier_error(err: WellFormedError) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        format!("fs_exec: ill-formed fs_plan: {err:?}"),
    )
}

/// Verify `ops` with `fs_plan::check_barriers` and execute each `Op` 1-for-1
/// against `fs` using `slots`.
///
/// # Errors
///
/// Returns `InvalidInput` if `check_barriers` rejects `ops` or a slot is
/// unbound; otherwise propagates the underlying `Fs` port error.
pub fn run<F: Fs>(
    fs: &F,
    ops: &[Op],
    published_roots: &[DirSlot],
    slots: &mut Slots<'_, F::Dir>,
) -> io::Result<()> {
    check_barriers(ops, published_roots).map_err(barrier_error)?;
    let mut index = 0usize;
    while let Some(op) = ops.get(index) {
        if let Op::SyncDir { dir } = *op {
            // Coalesce any maximal contiguous run of `Op::SyncDir` into one
            // `Fs::sync_dirs` call (#860): no entry mutates between them, so
            // overlapping their fsyncs preserves every barrier invariant.
            let mut end = index.saturating_add(1);
            while let Some(Op::SyncDir { .. }) = ops.get(end) {
                end = end.saturating_add(1);
            }
            if end.saturating_sub(index) == 1 {
                fs.sync_dir(slots.dir(dir)?)?;
            } else {
                let mut batch = Vec::with_capacity(end.saturating_sub(index));
                for sync_op in ops.get(index..end).unwrap_or_default() {
                    if let Op::SyncDir { dir } = *sync_op {
                        batch.push(slots.dir(dir)?);
                    }
                }
                fs.sync_dirs(&batch)?;
            }
            index = end;
            continue;
        }
        index = index.saturating_add(1);
        match *op {
            Op::CreateDir {
                parent,
                name,
                dst_slot,
                mode,
            } => {
                let perms = Permissions::new(u32::from(mode));
                let dir = {
                    let parent_dir = slots.dir(parent)?;
                    let entry_name = slots.name(name)?;
                    fs.create_dir(parent_dir, entry_name, perms)?;
                    let opened = fs.open_dir(parent_dir, entry_name)?;
                    fs.set_dir_mode(&opened, perms)?;
                    opened
                };
                let idx = usize::from(dst_slot);
                if idx >= slots.dirs.len() {
                    slots.dirs.resize_with(idx.saturating_add(1), || None);
                }
                if let Some(slot) = slots.dirs.get_mut(idx) {
                    *slot = Some(DirHandle::Owned(dir));
                }
            }
            Op::WriteTemp {
                dir,
                name,
                content,
                mode,
            } => {
                let perms = Permissions::new(u32::from(mode));
                let mut file = fs.create_file(slots.dir(dir)?, slots.name(name)?, perms)?;
                fs.write(&mut file, slots.bytes(content)?)?;
                fs.set_mode(&file, perms)?;
            }
            Op::HardLink {
                src_dir,
                src_name,
                dst_dir,
                dst_name,
            } => {
                fs.hard_link(
                    slots.dir(src_dir)?,
                    slots.name(src_name)?,
                    slots.dir(dst_dir)?,
                    slots.name(dst_name)?,
                )?;
            }
            Op::Symlink { dir, name, target } => {
                fs.symlink(
                    slots.dir(dir)?,
                    slots.name(name)?,
                    slots.symlink_target(target)?,
                )?;
            }
            Op::SetFileMode { dir, name, mode } => {
                let file = fs.open_file(slots.dir(dir)?, slots.name(name)?)?;
                fs.set_mode(&file, Permissions::new(u32::from(mode)))?;
            }
            Op::SetDirMode { dir, mode } => {
                fs.set_dir_mode(slots.dir(dir)?, Permissions::new(u32::from(mode)))?;
            }
            Op::SyncFile { dir, name } => {
                let file = fs.open_file(slots.dir(dir)?, slots.name(name)?)?;
                fs.sync_file(&file)?;
            }
            Op::SyncFiles {
                dir,
                names_start,
                names_len,
            } => {
                let parent = slots.dir(dir)?;
                let mut batch = Vec::with_capacity(usize::from(names_len));
                for offset in 0..names_len {
                    let slot = names_start.saturating_add(offset);
                    batch.push(fs.open_file(parent, slots.name(slot)?)?);
                }
                fs.sync_files(&batch)?;
            }
            Op::SyncDir { dir } => {
                fs.sync_dir(slots.dir(dir)?)?;
            }
            Op::RenameNoReplace {
                src_dir,
                src_name,
                dst_dir,
                dst_name,
            } => {
                fs.rename_noreplace(
                    slots.dir(src_dir)?,
                    slots.name(src_name)?,
                    slots.dir(dst_dir)?,
                    slots.name(dst_name)?,
                )?;
            }
            Op::RenameReplace {
                src_dir,
                src_name,
                dst_dir,
                dst_name,
            } => {
                fs.rename(
                    slots.dir(src_dir)?,
                    slots.name(src_name)?,
                    slots.dir(dst_dir)?,
                    slots.name(dst_name)?,
                )?;
            }
            Op::Exchange { dir, first, second } => {
                let parent = slots.dir(dir)?;
                fs.exchange(parent, slots.name(first)?, parent, slots.name(second)?)?;
            }
            Op::Unlink { dir, name } => {
                fs.unlink(slots.dir(dir)?, slots.name(name)?)?;
            }
            Op::RemoveTree { dir, name } => {
                fs.remove_tree(slots.dir(dir)?, slots.name(name)?)?;
            }
        }
    }
    Ok(())
}
