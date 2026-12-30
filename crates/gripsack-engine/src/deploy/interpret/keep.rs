//! Spec: docs/spec/deploy.md
//!
//! `Keep`: what came out of a destination, archived under `private/` and
//! recorded before its slot is released.

use super::super::Warning;
use super::super::retained::{self, Receipt};
use super::{Interpreter, Kind, PRIVATE_FILE, Record, exists, write_record};
use crate::port::{Fs, Name, ObjectKind, Permissions};
use crate::store::{Area, Home, object};
use gripsack_kernel::DestId;
use gripsack_kernel::converge::Event;
use std::io;
use std::path::Path;

impl<F: Fs> Interpreter<'_, '_, F> {
    /// Publish and record the returned object before releasing a file slot.
    /// A directory's visible slot is permanent and never recursively cleared.
    pub(super) fn keep(&self, dest: DestId) -> io::Result<Event> {
        let turn = self.turn(dest)?;
        let place = turn.place.clone();
        let destination = turn.destination().to_owned();
        let Some((dir, _)) = self.places.directory(self.fs, turn)? else {
            return Err(io::Error::from(io::ErrorKind::NotFound));
        };
        let record = archive(
            self.fs,
            self.home,
            &dir,
            &place.temporary,
            &place.name,
            &destination,
            self.switch.entering,
        )?;
        write_record(self.fs, &self.layout.displaced, &record)?;
        if self.directory_return.replace(false)
            || self.fs.metadata(&dir, &place.temporary)?.kind == ObjectKind::Dir
        {
            self.fs.sync_dir(&dir)?;
            let (_, parent) = self
                .places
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
        self.places.wrote(&place.parent, &dir);
        Ok(Event::Stored)
    }
}

/// Publish the private copy without modifying the public source. The record
/// carries the original modes because sealing assigns the store's modes.
pub(in crate::deploy) fn archive<F: Fs>(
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
