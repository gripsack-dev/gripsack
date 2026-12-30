//! Spec: docs/spec/deploy.md
//!
//! The port calls that fill a temporary and give it the destination's name.

use super::super::RestoredKind;
use super::super::generation::sha;
use super::super::observe::{self, Bits, Place};
use super::PRIVATE_FILE;
use crate::port::{Fs, Name, ObjectId, ObjectKind, Permissions};
use crate::store::{Area, Home, Sha256};
use gripsack_kernel::converge::{Event, Fill};
use std::cell::Cell;
use std::io;

/// The object a `Fill::Node` names: `private/DIGEST/NAME`, else the
/// same under `store/`.
fn source<F: Fs>(
    fs: &F,
    home: &Home<F::Dir>,
    object: &Sha256,
    name: &Name,
) -> io::Result<(F::Dir, ObjectKind)> {
    let digest = object.name()?;
    for area in [Area::Private, Area::Shared] {
        match fs.open_dir(home.root(area), &digest) {
            Ok(dir) => {
                let kind = fs.metadata(&dir, name)?.kind;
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
pub(super) fn write_temporary<F: Fs>(
    fs: &F,
    dir: &F::Dir,
    place: &Place,
    bytes: &[u8],
    perm: u16,
) -> io::Result<ObjectId> {
    let mut file = fs.create_file(dir, &place.temporary, PRIVATE_FILE)?;
    fs.write(&mut file, bytes)?;
    fs.set_mode(&file, Permissions::new(u32::from(perm)))?;
    fs.sync_file(&file)?;
    observe::identity(fs, dir, &place.temporary)
}

/// Give the temporary what `fill` says: the stable link, or an object
/// with its kind and bits. Returns the object's kind for `Fill::Node`,
/// reading a link's target from the kept object without resolving it.
pub(super) fn fill<F: Fs>(
    fs: &F,
    home: &Home<F::Dir>,
    dir: &F::Dir,
    place: &Place,
    fill: Fill,
) -> io::Result<Option<RestoredKind>> {
    match fill {
        Fill::Link => {
            fs.symlink(dir, &place.temporary, &place.stable)?;
            Ok(None)
        }
        Fill::Node { object, perm } => {
            let (source, kind) = source(fs, home, &sha(&object), &place.name)?;
            match kind {
                ObjectKind::Symlink => {
                    let target = fs.read_link(&source, &place.name)?;
                    fs.symlink(dir, &place.temporary, &target)?;
                    Ok(Some(RestoredKind::Link(target)))
                }
                ObjectKind::File => {
                    let bytes = fs.read(&source, &place.name)?;
                    write_temporary(fs, dir, place, &bytes, perm)?;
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
pub(super) fn publish_new<F: Fs>(fs: &F, dir: &F::Dir, place: &Place) -> io::Result<Event> {
    match fs.rename_noreplace(dir, &place.temporary, dir, &place.name) {
        Ok(()) => Ok(Event::Created),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(Event::Exists),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported
            ) =>
        {
            link_new(fs, dir, place, error)
        }
        Err(error) => Err(error),
    }
}

/// `publish_new` without `RENAME_NOREPLACE`. `refused` is the rename's
/// error, returned for a temporary that is neither a file nor a link.
fn link_new<F: Fs>(fs: &F, dir: &F::Dir, place: &Place, refused: io::Error) -> io::Result<Event> {
    let meta = fs.metadata(dir, &place.temporary)?;
    let target = match meta.kind {
        ObjectKind::File => match fs.hard_link(dir, &place.temporary, dir, &place.name) {
            Ok(()) => None,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                return Ok(Event::Exists);
            }
            Err(error) => return Err(error),
        },
        ObjectKind::Symlink => {
            let target = fs.read_link(dir, &place.temporary)?;
            match fs.symlink(dir, &place.name, &target) {
                Ok(()) => Some(target),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    return Ok(Event::Exists);
                }
                Err(error) => return Err(error),
            }
        }
        ObjectKind::Dir | ObjectKind::Other => return Err(refused),
    };
    let still = match fs.metadata(dir, &place.temporary) {
        Ok(now) => match &target {
            None => now.kind == ObjectKind::File && now.object == meta.object,
            Some(target) => {
                now.kind == ObjectKind::Symlink && fs.read_link(dir, &place.temporary)? == *target
            }
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(error),
    };
    if still {
        fs.unlink(dir, &place.temporary)?;
    }
    Ok(Event::Created)
}

/// `Exchange` where the filesystem has none (A1 does not hold): what
/// stands is read, the temporary renamed over it, and what was read
/// written back under the temporary's name. Best effort: a write between
/// the read and the rename is lost.
pub(super) fn check_then_rename<F: Fs>(
    fs: &F,
    dir: &F::Dir,
    place: &Place,
    bits: Bits,
    directory_return: &Cell<bool>,
) -> io::Result<Event> {
    let out = observe::node(fs, dir, &place.name, &place.name, bits)?;
    let meta = match fs.metadata(dir, &place.name) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Event::Missing),
        Err(error) => return Err(error),
    };
    let saved = match meta.kind {
        ObjectKind::Symlink => Err(fs.read_link(dir, &place.name)?),
        ObjectKind::File => Ok(fs.read(dir, &place.name)?),
        ObjectKind::Dir | ObjectKind::Other => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "a directory stands at the destination",
            ));
        }
    };
    fs.rename(dir, &place.temporary, dir, &place.name)?;
    match saved {
        Ok(bytes) => {
            let perm = u16::try_from(meta.permissions.bits() & 0o7777).unwrap_or(0o600);
            write_temporary(fs, dir, place, &bytes, perm)?;
        }
        Err(target) => fs.symlink(dir, &place.temporary, &target)?,
    }
    directory_return.set(false); // The emulated exchange returned a file or link.
    Ok(Event::Exchanged(out))
}
