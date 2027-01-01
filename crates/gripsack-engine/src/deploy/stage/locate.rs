//! Spec: docs/spec/deploy.md
//!
//! Finding a path without following a link at its leaf.

use crate::port::{FsRead, Name, ObjectKind};
use crate::workspace;
use std::io;
use std::path::{Path, PathBuf};

/// Whether something stands at `path`, links above it followed.
///
/// # Errors
///
/// What the port refuses.
pub fn there<F: FsRead>(fs: &F, path: &Path) -> io::Result<bool> {
    Ok(located(fs, path)?.is_some())
}

/// The directory holding `path`, its name and its kind, following links
/// above it; `None` when it is not there.
pub(crate) fn located<F: FsRead>(
    fs: &F,
    path: &Path,
) -> io::Result<Option<(F::Dir, Name, ObjectKind)>> {
    locate(fs, path, None)
}

/// A sibling may use the preceding source's pinned parent. Drop a miss
/// before opening the next chain; never retain an ancestor per source.
pub(super) fn locate<F: FsRead>(
    fs: &F,
    path: &Path,
    previous: Option<(PathBuf, F::Dir)>,
) -> io::Result<Option<(F::Dir, Name, ObjectKind)>> {
    lookup(fs, path, |parent| {
        match previous.filter(|(path, _)| path == parent) {
            Some((_, dir)) => Ok(Some(dir)),
            None => workspace::reach(fs, parent).map(|mut reached| reached.dirs.pop()),
        }
    })
}

/// Follow the parent, but never the leaf. A non-directory on the way
/// means the path is absent; an error looking up the leaf is not hidden.
pub(super) fn lookup<F: FsRead>(
    fs: &F,
    path: &Path,
    open: impl FnOnce(&Path) -> io::Result<Option<F::Dir>>,
) -> io::Result<Option<(F::Dir, Name, ObjectKind)>> {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Ok(None);
    };
    let dir = match open(parent) {
        Ok(Some(dir)) => dir,
        Ok(None) => return Ok(None),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    let name = Name::new(name)?;
    match fs.metadata(&dir, &name) {
        Ok(meta) => Ok(Some((dir, name, meta.kind))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Whether `path` is an executable file of this machine, following links.
pub(super) fn executable<F: FsRead>(fs: &F, path: &Path) -> io::Result<bool> {
    let mut path = path.to_path_buf();
    for _ in 0..40 {
        let Some((dir, name, kind)) = located(fs, &path)? else {
            return Ok(false);
        };
        match kind {
            ObjectKind::Symlink => {
                let target = fs.read_link(&dir, &name)?;
                path = path
                    .parent()
                    .map_or(target.clone(), |parent| parent.join(&target));
            }
            ObjectKind::File => {
                return Ok(fs.metadata(&dir, &name)?.permissions.bits() & 0o111 != 0);
            }
            ObjectKind::Dir | ObjectKind::Other => return Ok(false),
        }
    }
    Ok(false)
}
