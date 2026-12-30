//! Spec: docs/spec/env.md
//!
//! The state directory, opened: [`open`] makes and checks what the store and
//! the environments keep in it, and [`State`] holds it pinned.

use crate::port::{Fs, Name, ObjectKind, Permissions};
use crate::store::{self, Home, StoreError};
use crate::workspace::reach;
use std::io;
use std::path::{Path, PathBuf};

/// Why the state directory was not opened.
#[derive(Debug, thiserror::Error)]
pub enum OpenError {
    /// It cannot be used as it is (`E0509`).
    #[error(transparent)]
    State(StoreError),
    /// It cannot be reached or made.
    #[error("io: {0}")]
    Io(#[from] io::Error),
}

impl From<crate::port::InvalidName> for OpenError {
    fn from(error: crate::port::InvalidName) -> Self {
        Self::Io(error.into())
    }
}

/// The state directory, opened for environments: the store, `envs/` and
/// `roots/processes/`, pinned, and the path the links of an environment
/// resolve through. `locks/` is made and checked with them, so the adapter
/// that locks its files finds a directory only its owner opens.
#[derive(Debug)]
pub struct State<D> {
    path: PathBuf,
    home: Home<D>,
    envs: D,
    roots: D,
    projects: D,
}

impl<D> State<D> {
    /// The directory's path from the root, without a link in it.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Its `store/`, `private/` and `staging/`.
    pub fn home(&self) -> &Home<D> {
        &self.home
    }

    /// `envs/`: one directory per prepared environment.
    pub fn envs(&self) -> &D {
        &self.envs
    }

    /// `roots/processes/`: one file per launched process.
    pub fn roots(&self) -> &D {
        &self.roots
    }

    /// `roots/projects/`: one file per workspace that prepared an
    /// environment.
    pub fn projects(&self) -> &D {
        &self.projects
    }
}

/// The directory `path`, made with its parents when it is missing, and its
/// path without a link in it.
fn ensure_dir<F: Fs>(fs: &F, path: &Path) -> io::Result<(F::Dir, PathBuf)> {
    match reach(fs, path) {
        Ok(mut reached) => {
            let resolved = reached.path();
            let dir = reached.dirs.pop().ok_or(io::ErrorKind::NotFound)?;
            Ok((dir, resolved))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
                return Err(error);
            };
            let (parent, resolved) = ensure_dir(fs, parent)?;
            let name = Name::new(name)?;
            match fs.create_dir(&parent, &name, Permissions::new(0o755)) {
                Ok(()) => fs.sync_dir(&parent)?,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
            Ok((fs.open_dir(&parent, &name)?, resolved.join(name.as_path())))
        }
        Err(error) => Err(error),
    }
}

/// More links than any real path has: a cycle.
const LINKS: usize = 40;

/// The directory that will hold the state directory, made when missing, its
/// path without a link in it, and the state directory's name in it. A
/// location that is a link, also to a directory that does not exist yet, is
/// the directory the link names.
fn state_place<F: Fs>(fs: &F, location: &Path) -> io::Result<(F::Dir, PathBuf, Name)> {
    let mut location = location.to_path_buf();
    for _ in 0..LINKS {
        let (Some(parent), Some(name)) = (location.parent(), location.file_name()) else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the state directory cannot be the root of the filesystem",
            ));
        };
        let (dir, resolved) = ensure_dir(fs, parent)?;
        let name = Name::new(name)?;
        match fs.metadata(&dir, &name) {
            Ok(found) if found.kind == ObjectKind::Symlink => {
                location = resolved.join(fs.read_link(&dir, &name)?);
            }
            Ok(_) => return Ok((dir, resolved, name)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok((dir, resolved, name));
            }
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        "too many links to follow",
    ))
}

/// Open the state directory at `location` ([`super::location`]), making it and
/// what environments keep in it when they are missing.
///
/// # Errors
///
/// [`OpenError::State`] when group or others can write the directory, its
/// `store/` or its `generations/`, or have any bit on one of its private
/// directories (`E0509`); [`OpenError::Io`] when it cannot be reached or made.
pub fn open<F: Fs>(fs: &F, location: &Path) -> Result<State<F::Dir>, OpenError> {
    let (parent, resolved, name) = state_place(fs, location)?;
    let path = resolved.join(name.as_path());
    // `E0509` names the directory by its path, so its help is the `chmod`.
    let home = store::open_home(fs, &parent, &name)
        .map_err(|error| OpenError::State(error.under(&path)))?;
    let dir = fs.open_dir(&parent, &name)?;
    let private = |parent: &F::Dir, holder: &Path, name: &str| {
        store::private_dir(fs, parent, &Name::new(name)?)
            .map_err(|error| OpenError::State(error.under(holder)))
    };
    // A lock another user can open can be held against `apply` and `gc`
    // for ever.
    private(&dir, &path, "locks")?;
    let envs = private(&dir, &path, "envs")?;
    let roots = private(&dir, &path, "roots")?;
    let projects = private(&roots, &path.join("roots"), "projects")?;
    let roots = private(&roots, &path.join("roots"), "processes")?;
    Ok(State {
        path,
        home,
        envs,
        roots,
        projects,
    })
}
