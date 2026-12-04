//! Spec: docs/spec/deploy.md
//!
//! The state directory: where it is and how a command opens it. Its layout
//! below `store/` and `staging/` lands with #480.

use crate::port::{Fs, Host, Name, Permissions};
use crate::store::{self, Home, StoreError};
use crate::workspace;
use std::io;
use std::path::{Path, PathBuf};

/// The state directory under the user's home directory, when
/// `GRIPSACK_HOME` does not name another.
const UNDER_HOME: &str = ".local/share/gripsack";

/// The directory that holds the advisory locks of "Locks and concurrency"
/// (docs/spec/architecture.md).
pub const LOCKS: &str = "locks";

/// Where the state directory is: `$GRIPSACK_HOME`, else
/// `~/.local/share/gripsack`. A value that is not an absolute path is not
/// one; `None` when the environment names neither.
pub fn location(host: &Host) -> Option<PathBuf> {
    let absolute = |name: &str| {
        host.var(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    absolute("GRIPSACK_HOME").or_else(|| absolute("HOME").map(|home| home.join(UNDER_HOME)))
}

/// The state directory, opened.
#[derive(Debug)]
pub struct State<D> {
    /// Its `store/` and `staging/`.
    pub home: Home<D>,
    /// Its absolute path, for a program that is given a path, as `git` is.
    pub path: PathBuf,
}

/// The directory `path`, with every directory on the way made when it is
/// missing. The directories above the state directory are the user's:
/// they get the mode a `mkdir -p` gives them.
fn made<F: Fs>(fs: &F, path: &Path) -> io::Result<F::Dir> {
    match workspace::directory(fs, path) {
        Ok((dir, _)) => Ok(dir),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
                return Err(error);
            };
            let above = made(fs, parent)?;
            let name = Name::new(name)?;
            match fs.create_dir(&above, &name, Permissions::new(0o755)) {
                Ok(()) => fs.sync_dir(&above)?,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
            fs.open_dir(&above, &name)
        }
        Err(error) => Err(error),
    }
}

/// Open the state directory at `location`, making it when it is missing
/// (`store::open_home`). `fs` is held from the root of the filesystem.
pub fn open<F: Fs>(fs: &F, location: &Path) -> Result<State<F::Dir>, StoreError> {
    // A state directory that exists is known by the path without a link.
    let path = match workspace::directory(fs, location) {
        Ok((_, spelled)) => spelled,
        Err(error) if error.kind() == io::ErrorKind::NotFound => location.to_owned(),
        Err(error) => return Err(error.into()),
    };
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "the state directory is `/`");
    let parent = made(fs, path.parent().ok_or_else(invalid)?)?;
    let name = Name::new(path.file_name().ok_or_else(invalid)?).map_err(io::Error::from)?;
    let home = store::open_home(fs, &parent, &name)?;
    Ok(State { home, path })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::port::{FsRead, MemFs};

    fn host(pairs: &[(&str, &str)]) -> Host {
        Host::new(
            pairs
                .iter()
                .map(|(name, value)| ((*name).into(), (*value).into())),
            None,
            [],
        )
    }

    #[test]
    fn the_state_directory_is_gripsack_home_or_under_the_home_directory() {
        assert_eq!(
            location(&host(&[("GRIPSACK_HOME", "/state"), ("HOME", "/home/u")])),
            Some(PathBuf::from("/state"))
        );
        assert_eq!(
            location(&host(&[("GRIPSACK_HOME", "state"), ("HOME", "/home/u")])),
            Some(PathBuf::from("/home/u/.local/share/gripsack"))
        );
        assert_eq!(location(&host(&[("HOME", "relative")])), None);
        assert_eq!(location(&host(&[])), None);
    }

    #[test]
    fn opening_makes_the_directories_on_the_way_and_opens_what_exists() {
        let fs = MemFs::new();
        let location = Path::new("/home/u/.local/share/gripsack");
        let state = open(&fs, location).unwrap();
        assert_eq!(state.path, location);
        assert!(fs.read_dir(state.home.store()).unwrap().is_empty());
        let again = open(&fs, location).unwrap();
        assert_eq!(again.path, location);
        let (dir, _) = workspace::directory(&fs, location).unwrap();
        let names: Vec<String> = fs
            .read_dir(&dir)
            .unwrap()
            .iter()
            .map(|name| name.as_path().display().to_string())
            .collect();
        assert_eq!(names, ["staging", "store"]);
    }
}
