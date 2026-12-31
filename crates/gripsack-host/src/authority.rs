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

use rustix::fs::{AtFlags, Mode, OFlags};
use rustix::io::Errno;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStringExt as _;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use tauten::cap::{MonotonicClock, WallClock};

/// Everything `main` was given by the system. Deliberately not `Debug`: the
/// environment holds tokens.
#[derive(Clone)]
pub struct Authority {
    files: Files,
    clocks: Clocks,
    programs: Programs,
    environment: Environment,
    superuser: bool,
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
            programs: Programs(|program| Command::new(program)),
            environment: Environment(std::env::vars_os().collect()),
            superuser: rustix::process::geteuid().is_root(),
        })
    }

    /// What the engine's filesystem adapter takes.
    pub fn files(&self) -> &Files {
        &self.files
    }

    /// The root alone, for the files the adapters use themselves.
    pub fn tree(&self) -> &Root {
        &self.files.root
    }

    pub fn clocks(&self) -> Clocks {
        self.clocks
    }

    /// What starting and supervising a process takes.
    pub fn processes(&self) -> Processes {
        Processes {
            root: self.files.root.clone(),
            clock: self.clocks.monotonic,
            programs: self.programs,
        }
    }

    /// The environment as it was at startup.
    pub fn environment(&self) -> &Environment {
        &self.environment
    }

    /// Whether this process runs as root.
    pub fn superuser(&self) -> bool {
        self.superuser
    }
}

/// What the filesystem adapter holds: a directory everything it does is
/// below.
#[derive(Debug, Clone)]
pub struct Files {
    pub(crate) root: Root,
}

impl Files {
    /// The files of this machine and nothing else of it, for a program that
    /// needs no other authority.
    #[tauten::startup]
    pub fn acquire() -> io::Result<Self> {
        Ok(Self {
            root: Root(Arc::new(rustix::fs::open("/", HANDLE, Mode::empty())?)),
        })
    }

    /// The same, with the directory `path` as the root.
    pub fn at(&self, path: &Path) -> io::Result<Self> {
        let root = self.root.open(path, HANDLE, Mode::empty())?;
        Ok(Self {
            root: Root(Arc::new(root.into())),
        })
    }
}

/// The variables this process was started with. Deliberately not `Debug`:
/// some are tokens.
#[derive(Clone)]
pub struct Environment(Arc<[(OsString, OsString)]>);

impl Environment {
    pub fn variables(&self) -> impl Iterator<Item = &(OsString, OsString)> {
        self.0.iter()
    }

    pub fn var(&self, name: &str) -> Option<&OsStr> {
        self.0
            .iter()
            .find(|(key, _)| key.as_os_str() == name)
            .map(|(_, value)| value.as_os_str())
    }
}

/// The two clocks. Elapsed time is read from the monotonic one only; the
/// wall clock dates what a server says in dates.
#[derive(Debug, Clone, Copy)]
pub struct Clocks {
    pub monotonic: MonotonicClock,
    pub wall: WallClock,
}

/// The right to name a program to start. Holding none, an adapter can
/// supervise a command it is given and make none itself.
#[derive(Debug, Clone, Copy)]
pub struct Programs(fn(&OsStr) -> Command);

impl Programs {
    pub(crate) fn command(self, program: &OsStr) -> Command {
        (self.0)(program)
    }
}

/// What the process adapters hold.
#[derive(Debug, Clone)]
pub struct Processes {
    pub(crate) root: Root,
    pub(crate) clock: MonotonicClock,
    pub(crate) programs: Programs,
}

/// A handle that looks names up; it is never listed or read itself.
const HANDLE: OFlags = OFlags::PATH.union(OFlags::DIRECTORY).union(OFlags::CLOEXEC);

/// The root directory as a descriptor. Paths are absolute, and symbolic
/// links in them are followed unless `flags` say otherwise.
#[derive(Debug, Clone)]
pub struct Root(Arc<OwnedFd>);

impl Root {
    fn below(path: &Path) -> io::Result<&Path> {
        let below = path.strip_prefix("/").map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidInput, "an absolute path is needed")
        })?;
        Ok(if below.as_os_str().is_empty() {
            Path::new(".")
        } else {
            below
        })
    }

    pub(crate) fn open(&self, path: &Path, flags: OFlags, mode: Mode) -> io::Result<File> {
        let flags = flags | OFlags::CLOEXEC;
        Ok(rustix::fs::openat(&*self.0, Self::below(path)?, flags, mode)?.into())
    }

    /// The root itself, opened to be read.
    pub(crate) fn top(&self) -> io::Result<OwnedFd> {
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
        Ok(rustix::fs::openat(&*self.0, ".", flags, Mode::empty())?)
    }

    /// Open a file to read it.
    pub(crate) fn read(&self, path: &Path) -> io::Result<File> {
        self.open(path, OFlags::RDONLY, Mode::empty())
    }

    /// Open a directory, to be read or given a mode.
    pub(crate) fn directory(&self, path: &Path) -> io::Result<File> {
        self.open(path, OFlags::RDONLY | OFlags::DIRECTORY, Mode::empty())
    }

    pub(crate) fn is_directory(&self, path: &Path) -> bool {
        Self::below(path).is_ok_and(|below| {
            rustix::fs::statat(&*self.0, below, AtFlags::empty())
                .is_ok_and(|stat| rustix::fs::FileType::from_raw_mode(stat.st_mode).is_dir())
        })
    }

    pub(crate) fn is_file(&self, path: &Path) -> bool {
        Self::below(path).is_ok_and(|below| {
            rustix::fs::statat(&*self.0, below, AtFlags::empty())
                .is_ok_and(|stat| rustix::fs::FileType::from_raw_mode(stat.st_mode).is_file())
        })
    }

    /// The path of what `path` names, without symbolic links. It is the
    /// kernel's name for the object that was opened, so it is an error when
    /// that has been removed.
    pub(crate) fn resolve(&self, path: &Path) -> io::Result<PathBuf> {
        use std::os::fd::AsRawFd as _;
        let opened = self.open(path, OFlags::PATH, Mode::empty())?;
        let link = format!("proc/self/fd/{}", opened.as_raw_fd());
        let target = rustix::fs::readlinkat(&*self.0, link, Vec::new())?;
        let target = PathBuf::from(OsString::from_vec(target.into_bytes()));
        let named = rustix::fs::statat(&*self.0, Self::below(&target)?, AtFlags::SYMLINK_NOFOLLOW)?;
        let held = rustix::fs::fstat(&opened)?;
        if (named.st_dev, named.st_ino) != (held.st_dev, held.st_ino) {
            return Err(Errno::NOENT.into());
        }
        Ok(target)
    }

    /// Make the directory `path` and the missing ones above it. One that
    /// exists is left as it is.
    pub(crate) fn create_directories(&self, path: &Path, mode: Mode) -> io::Result<()> {
        let mut made = PathBuf::new();
        for component in Self::below(path)?.components() {
            made.push(component);
            if matches!(component, Component::CurDir) {
                continue;
            }
            match rustix::fs::mkdirat(&*self.0, &made, mode) {
                Ok(()) | Err(Errno::EXIST) => {}
                // An ancestor on a read-only mount, or one this user may
                // not write to, exists all the same.
                Err(error) => {
                    if !self.is_directory(&Path::new("/").join(&made)) {
                        return Err(error.into());
                    }
                }
            }
        }
        Ok(())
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
        assert_eq!(
            root.read(Path::new("etc")).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert!(root.is_directory(Path::new("/")));
        let deep = home.path().join("a/b/c");
        assert!(!root.is_directory(&deep));
        for _ in 0..2 {
            root.create_directories(&deep, Mode::from_raw_mode(0o700))
                .unwrap();
        }
        assert!(root.is_directory(&deep));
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
        let top = files.root.top().unwrap();
        rustix::fs::statat(&top, "file", AtFlags::empty()).unwrap();
        assert!(files.root.is_file(Path::new("/file")));
    }

    #[test]
    fn a_path_resolves_as_canonicalize_does() {
        let home = tempfile::tempdir().unwrap();
        let root = authority().tree().clone();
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
