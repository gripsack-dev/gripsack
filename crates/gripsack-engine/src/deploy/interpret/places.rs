//! Spec: docs/spec/deploy.md
//!
//! The destinations' directories: reached once, made when a write needs
//! them, and remembered for `Sync`.

use super::super::generation::Mode;
use super::super::observe::{Bits, Directories, Place};
use super::super::stage::above;
use super::Turn;
use crate::port::{Fs, Name, Permissions};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;

pub(super) struct Places<D> {
    pub(super) dirs: Directories<D>,
    /// Every directory converge wrote in, for `Sync`.
    pub(super) written: RefCell<BTreeMap<PathBuf, Rc<D>>>,
    /// The directories Gripsack made that the entered generation does not
    /// need.
    leaving: BTreeSet<String>,
}

impl<D> Places<D> {
    pub(super) fn new(leaving: BTreeSet<String>) -> Self {
        Self {
            dirs: Directories::new(true),
            written: RefCell::new(BTreeMap::new()),
            leaving,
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

    /// A path that is no longer managed, or where nothing should be, is
    /// empty: the directories made for it go with it.
    pub(super) fn left<F: Fs<Dir = D>>(&self, fs: &F, turn: &Turn<'_>) -> io::Result<()> {
        let entered = match &turn.under {
            Some(over) => self.entered(fs, over)?,
            None => false,
        };
        let deployed = turn.to.is_some_and(|slot| slot.mode != Mode::Absent);
        if deployed || entered {
            return Ok(());
        }
        self.prune(fs, &turn.place, turn.destination())
    }

    /// Remove the directories above `destination` that nothing needs, from
    /// the inside out, as far as they are empty (`DEP-63`).
    fn prune<F: Fs<Dir = D>>(&self, fs: &F, place: &Place, destination: &str) -> io::Result<()> {
        let mut path = place.parent.as_path();
        let mut at = above(destination);
        while let Some(directory) = at.filter(|directory| self.leaving.contains(*directory)) {
            if !self.remove(fs, path)? {
                break;
            }
            let Some(parent) = path.parent() else {
                break;
            };
            path = parent;
            at = above(directory);
        }
        Ok(())
    }

    /// Remove the directory Gripsack made where a destination comes, with
    /// those it made inside, as far as they are empty: what a killed switch
    /// or the user emptied since is gone too.
    pub(super) fn vacate<F: Fs<Dir = D>>(
        &self,
        fs: &F,
        place: &Place,
        destination: &str,
    ) -> io::Result<()> {
        if !self.leaving.contains(destination) {
            return Ok(());
        }
        let Some((_, parent)) = self.dirs.reach(fs, &place.parent)? else {
            return Ok(());
        };
        // In reverse order what is inside comes before what it is in.
        for directory in self.leaving.iter().rev() {
            if let Some(rest) = directory.strip_prefix(destination)
                && (rest.is_empty() || rest.starts_with('/'))
            {
                let below = place.name.as_path().join(rest.trim_start_matches('/'));
                // Through a link this is another directory, of the store's
                // when the destination was entered already.
                let real = below.parent().map(|inside| parent.join(inside));
                let path = place.parent.join(&below);
                let within = path.parent().map(|above| self.dirs.reach(fs, above));
                if let Some(Some((_, found))) = within.transpose()?
                    && real.is_some_and(|real| real == found)
                {
                    self.remove(fs, &path)?;
                }
            }
        }
        Ok(())
    }

    /// Whether nothing is at `path` now. A directory is only ever removed
    /// empty; what the user has there keeps it.
    fn remove<F: Fs<Dir = D>>(&self, fs: &F, path: &Path) -> io::Result<bool> {
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
            return Ok(false);
        };
        let Some((dir, _)) = self.dirs.reach(fs, parent)? else {
            return Ok(true);
        };
        match fs.remove_dir(&dir, &Name::new(name)?) {
            Ok(()) => {
                self.wrote(parent, &dir);
                Ok(true)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(true),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::DirectoryNotEmpty
                        | io::ErrorKind::NotADirectory
                        | io::ErrorKind::PermissionDenied
                        | io::ErrorKind::ResourceBusy
                ) =>
            {
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }

    /// Whether `place` is a stable link: what a path below it names is in the
    /// store, and no destination.
    pub(super) fn entered<F: Fs<Dir = D>>(&self, fs: &F, place: &Place) -> io::Result<bool> {
        let Some((dir, _)) = self.dirs.reach(fs, &place.parent)? else {
            return Ok(false);
        };
        match fs.read_link(&dir, &place.name) {
            Ok(target) => Ok(target == place.stable),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::InvalidInput
                ) =>
            {
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }

    pub(super) fn wrote(&self, turn_parent: &Path, dir: &Rc<D>) {
        self.written
            .borrow_mut()
            .entry(turn_parent.to_path_buf())
            .or_insert_with(|| dir.clone());
    }
}
