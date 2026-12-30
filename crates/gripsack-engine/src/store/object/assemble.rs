//! Spec: docs/spec/store.md
//!
//! The one staged tree of a tool made of parts.

use super::staged::parent;
use super::{Staged, abandon, stage};
use crate::port::{Fs, Name};
use crate::store::{Home, PRIVATE};
use std::io;

/// One part of a tool made of parts, unpacked and stripped in its own
/// staged tree: where it goes in the assembled tree, as components, and
/// whether it is one bare file (placed at the path itself) or a tree
/// (placed as the directory at the path).
pub struct PartTree<D> {
    pub staged: Staged<D>,
    pub path: Vec<Name>,
    pub bare: bool,
}

/// The one staged tree of a tool made of parts (docs/spec/store.md): each
/// part's tree, or its bare file, renamed into a fresh staged tree at its
/// path, within `staging/`. The caller has had `parts::assemble` refuse
/// paths that clash, so no rename replaces anything; one that would is
/// refused (`rename_noreplace`). Every part is consumed: moved in, or
/// abandoned with the assembled tree on the first error. Nothing is
/// published here.
///
/// # Errors
///
/// What the port refuses; a bare part whose tree is not one file.
pub fn assemble<F: Fs>(
    parts: Vec<PartTree<F::Dir>>,
    home: &Home<F::Dir>,
    fs: &F,
) -> io::Result<Staged<F::Dir>> {
    let out = match stage(home, fs) {
        Ok(out) => out,
        Err(error) => {
            parts
                .into_iter()
                .for_each(|part| abandon(part.staged, home, fs));
            return Err(error);
        }
    };
    let mut parts = parts.into_iter();
    while let Some(part) = parts.next() {
        if let Err(error) = place_part(part, &out, home, fs) {
            parts.for_each(|part| abandon(part.staged, home, fs));
            abandon(out, home, fs);
            return Err(error);
        }
    }
    Ok(out)
}

/// One part into `out` at its path; the part's staged tree is consumed.
fn place_part<F: Fs>(
    part: PartTree<F::Dir>,
    out: &Staged<F::Dir>,
    home: &Home<F::Dir>,
    fs: &F,
) -> io::Result<()> {
    let Some((last, above)) = part.path.split_last() else {
        abandon(part.staged, home, fs);
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a part has an empty path",
        ));
    };
    // The assembled root, reopened by name so the walk owns its handle.
    let mut dir = match fs.open_dir(parent(out, home), &out.name) {
        Ok(dir) => dir,
        Err(error) => {
            abandon(part.staged, home, fs);
            return Err(error);
        }
    };
    for component in above {
        let next = match fs.create_dir(&dir, component, PRIVATE) {
            Ok(()) => fs.open_dir(&dir, component),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                fs.open_dir(&dir, component)
            }
            Err(error) => Err(error),
        };
        dir = match next {
            Ok(dir) => dir,
            Err(error) => {
                abandon(part.staged, home, fs);
                return Err(error);
            }
        };
    }
    if part.bare {
        let names = match fs.read_dir(&part.staged.root) {
            Ok(names) => names,
            Err(error) => {
                abandon(part.staged, home, fs);
                return Err(error);
            }
        };
        let moved = match names.as_slice() {
            [file] => fs.rename_noreplace(&part.staged.root, file, &dir, last),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "a bare part did not unpack to one file",
            )),
        };
        abandon(part.staged, home, fs);
        moved
    } else {
        // A directory moves to another parent only while its owner may
        // write it; sealing sets the modes of everything below the root.
        let moved = fs.set_dir_mode(&part.staged.root, PRIVATE).and_then(|()| {
            fs.rename_noreplace(parent(&part.staged, home), &part.staged.name, &dir, last)
        });
        if moved.is_err() {
            abandon(part.staged, home, fs);
        }
        moved
    }
}
