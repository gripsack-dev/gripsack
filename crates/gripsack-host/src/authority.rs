//! Spec: docs/spec/architecture.md
//!
//! The ambient authority of this process, taken once.
//!
//! [`Authority::acquire`] is the only place of this crate that reaches for
//! the clock, the environment, the user, the filesystem's root or the right
//! to start programs. It is a `#[tauten::startup]` boundary: `cargo tauten
//! check` refuses a call to it outside another one (`TAU-S050`), so only
//! `main` holds an [`Authority`] and every adapter works with the narrow part
//! it was handed.

use rustix::fs::{Mode, OFlags};
use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use tauten::cap::{
    DirStat, Entropy, Environment, Identity, MonotonicClock, ReadDirFd, Subprocess, WallClock,
    WriteDirFd,
};

/// Everything `main` was given by the system. Deliberately not `Debug`: the
/// environment holds tokens.
#[derive(Clone)]
pub struct Authority {
    files: Files,
    clocks: Clocks,
    programs: Subprocess,
    environment: Environment,
    identity: Identity,
}

impl Authority {
    #[tauten::startup]
    pub fn acquire() -> io::Result<Self> {
        Ok(Self {
            files: Files::acquire()?,
            clocks: Clocks {
                monotonic: MonotonicClock::system(),
                wall: WallClock::system(),
            },
            // Any program: a workspace names what `grip run` starts.
            programs: Subprocess::any(),
            environment: Environment::snapshot(),
            identity: Identity::system(),
        })
    }

    /// What the engine's filesystem adapter takes.
    pub fn files(&self) -> &Files {
        &self.files
    }

    /// The root alone, for the locks.
    pub fn tree(&self) -> &Root {
        &self.files.root
    }

    /// The root to read, for the system's own files.
    pub fn system(&self) -> ReadRoot {
        self.files.root.reader()
    }

    pub fn clocks(&self) -> Clocks {
        self.clocks
    }

    /// What starting and supervising a process takes.
    pub fn processes(&self) -> Processes {
        Processes {
            root: self.system(),
            clock: self.clocks.monotonic,
            programs: self.programs.clone(),
        }
    }

    /// The environment as it was at startup.
    pub fn environment(&self) -> &Environment {
        &self.environment
    }

    /// Who this process runs as.
    pub fn identity(&self) -> Identity {
        self.identity
    }
}

/// What the filesystem adapter holds: a directory everything it does is
/// below, and random bytes for the names it makes up.
#[derive(Debug, Clone)]
pub struct Files {
    pub(crate) root: Root,
    pub(crate) entropy: Entropy,
}

impl Files {
    /// The files of this machine and nothing else of it, for a program that
    /// needs no other authority.
    #[tauten::startup]
    pub fn acquire() -> io::Result<Self> {
        Ok(Self {
            root: Root(WriteDirFd::open("/")?),
            entropy: Entropy::system(),
        })
    }

    /// The same, with the directory `path` as the root. No part of `path`
    /// may be a symbolic link.
    pub fn at(&self, path: &Path) -> io::Result<Self> {
        Ok(Self {
            root: Root(self.root.0.open_dir_rel(below(path)?)?),
            entropy: self.entropy,
        })
    }
}

/// The two clocks. Elapsed time is read from the monotonic one only; the
/// wall clock dates what a server says in dates.
#[derive(Debug, Clone, Copy)]
pub struct Clocks {
    pub monotonic: MonotonicClock,
    pub wall: WallClock,
}

/// What the process adapters hold.
#[derive(Debug, Clone)]
pub struct Processes {
    pub(crate) root: ReadRoot,
    pub(crate) clock: MonotonicClock,
    programs: Subprocess,
}

impl Processes {
    pub(crate) fn command(&self, program: &OsStr) -> io::Result<Command> {
        self.programs.command(program).map_err(io::Error::other)
    }
}

/// `path` as a capability takes it, relative to the root.
fn below(path: &Path) -> io::Result<&Path> {
    let below = path
        .strip_prefix("/")
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "an absolute path is needed"))?;
    Ok(if below.as_os_str().is_empty() {
        Path::new(".")
    } else {
        below
    })
}

/// The root directory as a descriptor, to read what is below it. Paths are
/// absolute, and symbolic links in them are followed: the system's own files
/// are often links.
#[derive(Debug, Clone)]
pub struct ReadRoot(ReadDirFd);

impl ReadRoot {
    /// Open a regular file.
    pub(crate) fn read(&self, path: &Path) -> io::Result<File> {
        Ok(self.0.open_file_following(below(path)?)?)
    }

    /// Open what `path` names, itself no symbolic link, whatever its kind:
    /// the caller looks at the descriptor.
    pub(crate) fn pin(&self, path: &Path) -> io::Result<File> {
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        Ok(rustix::fs::openat(&self.0, below(path)?, flags, Mode::empty())?.into())
    }

    /// Open a directory as a plain descriptor, for a process to start in.
    pub(crate) fn pin_directory(&self, path: &Path) -> io::Result<File> {
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
        Ok(rustix::fs::openat(&self.0, below(path)?, flags, Mode::empty())?.into())
    }

    fn stat(&self, path: &Path) -> io::Result<DirStat> {
        Ok(self.0.stat_following(below(path)?)?)
    }

    pub(crate) fn is_directory(&self, path: &Path) -> bool {
        self.stat(path).is_ok_and(|stat| stat.is_dir)
    }

    pub(crate) fn is_file(&self, path: &Path) -> bool {
        self.stat(path).is_ok_and(|stat| stat.is_file)
    }

    /// The path of what `path` names, without symbolic links: an error when
    /// that was removed or replaced meanwhile.
    pub(crate) fn resolve(&self, path: &Path) -> io::Result<PathBuf> {
        Ok(self.0.resolve(below(path)?)?)
    }
}

/// The root directory as a descriptor, to change what is below it: for the
/// filesystem adapter and the locks. Who only reads is given
/// [`Root::reader`].
#[derive(Debug, Clone)]
pub struct Root(pub(crate) WriteDirFd);

impl Root {
    pub fn reader(&self) -> ReadRoot {
        ReadRoot(self.0.as_read_dir())
    }

    pub(crate) fn directory(&self, path: &Path) -> io::Result<WriteDirFd> {
        Ok(self.0.open_dir_following(below(path)?)?)
    }

    /// Make the directory `path` and the missing ones above it. One that
    /// exists is left as it is; `..` in `path` is refused.
    pub(crate) fn create_directories(&self, path: &Path, mode: Mode) -> io::Result<()> {
        Ok(self.0.create_dir_all(below(path)?, mode.as_raw_mode())?)
    }
}

#[cfg(test)]
pub(crate) fn authority() -> Authority {
    Authority::acquire().unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;

    #[test]
    fn the_root_opens_absolute_paths_only_and_makes_missing_directories() {
        let home = tempfile::tempdir().unwrap();
        let root = authority().tree().clone();
        let reader = root.reader();
        assert_eq!(
            reader.read(Path::new("etc")).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert!(reader.is_directory(Path::new("/")));
        let deep = home.path().join("a/b/c");
        assert!(!reader.is_directory(&deep));
        for _ in 0..2 {
            root.create_directories(&deep, Mode::from_raw_mode(0o700))
                .unwrap();
        }
        assert!(reader.is_directory(&deep));
        for made in ["a", "a/b", "a/b/c"] {
            let mode = home.path().join(made).metadata().unwrap().permissions();
            assert_eq!(mode.mode() & 0o777, 0o700, "{made}");
        }
        std::fs::write(home.path().join("file"), b"x").unwrap();
        let through = home.path().join("file/below");
        assert_eq!(
            root.create_directories(&through, Mode::from_raw_mode(0o700))
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotADirectory
        );
    }

    #[test]
    fn a_held_root_stays_the_directory_it_was_opened_as() {
        let home = tempfile::tempdir().unwrap();
        let at = |name: &str| home.path().join(name);
        std::fs::create_dir(at("held")).unwrap();
        std::fs::write(at("held/file"), b"x").unwrap();
        let files = authority().files().at(&at("held")).unwrap();
        std::fs::rename(at("held"), at("moved")).unwrap();
        std::fs::create_dir(at("held")).unwrap();
        assert!(files.root.reader().is_file(Path::new("/file")));
    }

    #[test]
    fn a_path_resolves_as_canonicalize_does() {
        let home = tempfile::tempdir().unwrap();
        let root = authority().system();
        let at = |name: &str| home.path().join(name);
        std::fs::create_dir(at("real")).unwrap();
        std::fs::write(at("real/file"), b"x").unwrap();
        std::fs::write(at("real/odd (deleted)"), b"x").unwrap();
        std::os::unix::fs::symlink("real", at("dir")).unwrap();
        std::os::unix::fs::symlink("dir/file", at("link")).unwrap();
        std::os::unix::fs::symlink("nowhere", at("dangling")).unwrap();
        for name in [
            "real/file",
            "dir/file",
            "link",
            "dir/../link",
            "dir",
            "real/odd (deleted)",
        ] {
            assert_eq!(
                root.resolve(&at(name)).unwrap(),
                at(name).canonicalize().unwrap()
            );
        }
        assert_eq!(root.resolve(Path::new("/")).unwrap(), Path::new("/"));
        for name in ["dangling", "absent"] {
            let error = root.resolve(&at(name)).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::NotFound, "{name}");
        }
        assert!(root.is_file(&at("link")));
        for name in ["dir", "dangling", "absent"] {
            assert!(!root.is_file(&at(name)), "{name}");
        }
    }

    #[test]
    fn the_environment_is_the_one_of_startup() {
        let authority = authority();
        assert_eq!(
            authority.environment().var("PATH").map(ToOwned::to_owned),
            std::env::var_os("PATH")
        );
        assert_eq!(
            authority.environment().var("GRIPSACK_NO_SUCH_VARIABLE"),
            None
        );
    }
}
