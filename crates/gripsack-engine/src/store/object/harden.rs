//! Spec: docs/spec/store.md
//!
//! The exact modes of a tree about to be named, and the barriers behind them.

use super::{DIRECTORY, EXECUTABLE, FILE};
use crate::port::{Fs, Name, ObjectKind};
use std::io;

/// Files whose barriers [`harden`] takes together: a bound on the
/// descriptors it holds open.
const SYNC_BATCH: usize = 256;

/// Exact modes, then the barrier, children first: a mode is on disk before
/// the object has its name. Both files (`Fs::sync_files`, #770) and interior
/// directories (`Fs::sync_dirs`, #860) are synced in depth-ordered batches
/// before `harden` returns, so before the caller's barrier of the root and
/// before the rename.
pub(super) fn harden<F: Fs>(fs: &F, dir: &F::Dir) -> io::Result<()> {
    let file_limit = fs.sync_batch_limit().clamp(1, SYNC_BATCH);
    let dir_limit = if fs.sync_batch_limit() <= 2 {
        1
    } else {
        fs.sync_batch_limit().min(SYNC_BATCH)
    };
    let mut batch = Barriers {
        fs,
        file_limit,
        dir_limit,
        files: Vec::new(),
        dirs_by_depth: Vec::new(),
        dirs_count: 0,
    };
    batch.walk(dir, 0)?;
    batch.sync_files()?;
    batch.sync_dirs()
}

/// The barriers [`harden`] has not taken yet: open files, and closed
/// directories by their depth.
struct Barriers<'a, F: Fs> {
    fs: &'a F,
    file_limit: usize,
    dir_limit: usize,
    files: Vec<F::File>,
    dirs_by_depth: Vec<Vec<F::Dir>>,
    dirs_count: usize,
}

impl<F: Fs> Barriers<'_, F> {
    /// Fix the modes of everything below `dir`, which is at `depth`.
    fn walk(&mut self, dir: &F::Dir, depth: usize) -> io::Result<()> {
        for name in self.fs.read_dir(dir)? {
            match self.fs.metadata(dir, &name)?.kind {
                ObjectKind::File => self.file(dir, &name)?,
                ObjectKind::Dir => {
                    let child = self.fs.open_dir(dir, &name)?;
                    self.walk(&child, depth.saturating_add(1))?;
                    self.fs.set_dir_mode(&child, DIRECTORY)?;
                    self.closed(child, depth)?;
                }
                // A link has no mode of its own; `tree::digest` refused the rest.
                ObjectKind::Symlink | ObjectKind::Other => {}
            }
        }
        Ok(())
    }

    fn file(&mut self, dir: &F::Dir, name: &Name) -> io::Result<()> {
        let (file, meta) = self.fs.open_file_with_metadata(dir, name)?;
        let executable = meta.permissions.bits() & 0o111 != 0;
        self.fs
            .set_mode(&file, if executable { EXECUTABLE } else { FILE })?;
        self.files.push(file);
        if self.files.len() >= self.file_limit {
            self.sync_files()?;
        }
        Ok(())
    }

    /// A directory whose mode is set: synced now, or with its batch.
    fn closed(&mut self, child: F::Dir, depth: usize) -> io::Result<()> {
        if self.dir_limit <= 1 {
            return self.fs.sync_dir(&child);
        }
        if self.dirs_by_depth.len() <= depth {
            self.dirs_by_depth
                .resize_with(depth.saturating_add(1), Vec::new);
        }
        if let Some(bucket) = self.dirs_by_depth.get_mut(depth) {
            bucket.push(child);
            self.dirs_count = self.dirs_count.saturating_add(1);
        }
        if self.dirs_count >= self.dir_limit {
            self.sync_files()?;
            self.sync_dirs()?;
        }
        Ok(())
    }

    fn sync_files(&mut self) -> io::Result<()> {
        if !self.files.is_empty() {
            self.fs.sync_files(&self.files)?;
            self.files.clear();
        }
        Ok(())
    }

    /// Deepest first.
    fn sync_dirs(&mut self) -> io::Result<()> {
        for bucket in self.dirs_by_depth.iter_mut().rev() {
            if bucket.is_empty() {
                continue;
            }
            let refs: Vec<&F::Dir> = bucket.iter().collect();
            self.fs.sync_dirs(&refs)?;
            bucket.clear();
        }
        self.dirs_count = 0;
        Ok(())
    }
}
