//! Spec: docs/spec/deploy.md
//!
//! The destinations' directories: reached once, made when a write needs
//! them, and remembered for `Sync`.

use super::super::observe::{Bits, Directories};
use super::Turn;
use crate::port::{Fs, Name, Permissions};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;

pub(super) struct Places<D> {
    pub(super) dirs: Directories<D>,
    /// Every directory converge wrote in, for `Sync`.
    pub(super) written: RefCell<BTreeMap<PathBuf, Rc<D>>>,
}

impl<D> Places<D> {
    pub(super) fn new() -> Self {
        Self {
            dirs: Directories::new(true),
            written: RefCell::new(BTreeMap::new()),
        }
    }

    /// The destination's directory, if it exists, and the bits a file there
    /// is observed with.
    pub(super) fn directory<F: Fs<Dir = D>>(
        &self,
        fs: &F,
        turn: &Turn<'_>,
    ) -> io::Result<Option<(Rc<D>, Bits)>> {
        let Some((dir, resolved)) = self.dirs.reach(fs, &turn.place.parent)? else {
            return Ok(None);
        };
        let bits = self.dirs.bits(
            fs,
            &dir,
            &resolved,
            &[&turn.place.name],
            turn.slot().map(|slot| (slot.exec, slot.private)),
        )?;
        Ok(Some((dir, bits)))
    }

    /// The destination's directory, made with its parents when missing.
    pub(super) fn ensure<F: Fs<Dir = D>>(
        &self,
        fs: &F,
        turn: &Turn<'_>,
    ) -> io::Result<(Rc<D>, Bits)> {
        if let Some(found) = self.directory(fs, turn)? {
            return Ok(found);
        }
        let mut missing = Vec::new();
        let mut path = turn.place.parent.clone();
        let (parent, _) = loop {
            if let Some(found) = self.dirs.reach(fs, &path)? {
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
            match fs.create_dir(&dir, &name, Permissions::new(0o755)) {
                Ok(()) => fs.sync_dir(&dir)?,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
            dir = Rc::new(fs.open_dir(&dir, &name)?);
        }
        self.directory(fs, turn)?
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
    }

    pub(super) fn wrote(&self, turn_parent: &Path, dir: &Rc<D>) {
        self.written
            .borrow_mut()
            .entry(turn_parent.to_path_buf())
            .or_insert_with(|| dir.clone());
    }
}
