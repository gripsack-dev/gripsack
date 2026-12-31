//! Spec: docs/spec/architecture.md
//!
//! The `Locks` adapter: `flock` on the files of one directory
//! (`$GRIPSACK_HOME/locks/`). A lock is the open file description, not the
//! file's bytes, and the kernel releases it at the last close, so a lock
//! never outlives the processes that hold it.
//!
//! The directory is `0700` and a lock `0600` under any umask
//! (docs/spec/store.md, "Shared and private"): a lock another user can open
//! can be held against `apply` and `gc` for ever.

use crate::authority::Root;
use gripsack_engine::port::{LockDirs, Locks, Name};
use rustix::fs::{FlockOperation, Mode, OFlags};
use std::fs::File;
use std::io;
use std::os::fd::IntoRawFd as _;
use std::path::{Path, PathBuf};

/// `flock` locks on the files `DIR/NAME`. The directory and a lock's file
/// are created when the lock is first taken, for their owner alone; the
/// mode of what exists is left as it is.
#[derive(Debug, Clone)]
pub struct FlockLocks {
    root: Root,
    dir: PathBuf,
}

const DIRECTORY: Mode = Mode::RWXU;
const LOCK: Mode = Mode::RUSR.union(Mode::WUSR);

/// The [`FlockLocks`] of any directory.
#[derive(Debug, Clone)]
pub struct FlockDirs(Root);

impl FlockDirs {
    pub fn new(root: &Root) -> Self {
        Self(root.clone())
    }
}

impl LockDirs for FlockDirs {
    type Locks = FlockLocks;

    fn at(&self, dir: &Path) -> FlockLocks {
        FlockLocks::new(&self.0, dir)
    }
}

/// A held `flock`. Closing the file releases it; there is no explicit
/// unlock, which would also release a duplicate of this description.
#[derive(Debug)]
pub struct FlockGuard(File);

impl FlockLocks {
    pub fn new(root: &Root, dir: impl Into<PathBuf>) -> Self {
        Self {
            root: root.clone(),
            dir: dir.into(),
        }
    }

    fn acquire(&self, name: &Name, operation: FlockOperation) -> io::Result<FlockGuard> {
        self.directory()?;
        let file = self.file(name)?;
        // assume: A6
        rustix::fs::flock(&file, operation)?;
        Ok(FlockGuard(file))
    }
}

impl FlockLocks {
    /// Make the directory, and the missing ones above it, `0700`. The engine
    /// has made and checked them when the state directory was opened; this
    /// is for a directory that was removed since.
    fn directory(&self) -> io::Result<()> {
        if self.root.reader().is_directory(&self.dir) {
            return Ok(());
        }
        self.root.create_directories(&self.dir, DIRECTORY)?;
        // The umask has no say.
        Ok(self
            .root
            .directory(&self.dir)?
            .set_mode(DIRECTORY.as_raw_mode())?)
    }

    /// Open the lock's file, creating it `0600`.
    fn file(&self, name: &Name) -> io::Result<File> {
        let dir = self.root.directory(&self.dir)?;
        match dir.create_file_new(name.as_entry(), LOCK.as_raw_mode()) {
            Ok(file) => {
                // The umask has no say.
                rustix::fs::fchmod(&file, LOCK)?;
                Ok(file)
            }
            // Someone made it first: theirs is the lock. Open to write, which
            // an exclusive lock on NFS needs and the capability does not offer.
            Err(error) if error.io_kind() == Some(io::ErrorKind::AlreadyExists) => {
                let flags = OFlags::WRONLY | OFlags::CLOEXEC;
                let file = rustix::fs::openat(&dir, name.as_os_str(), flags, Mode::empty())?;
                Ok(file.into())
            }
            Err(error) => Err(error.into()),
        }
    }
}

impl Locks for FlockLocks {
    type Guard = FlockGuard;

    fn shared(&self, name: &Name) -> io::Result<FlockGuard> {
        self.acquire(name, FlockOperation::LockShared)
    }

    fn exclusive(&self, name: &Name) -> io::Result<FlockGuard> {
        self.acquire(name, FlockOperation::LockExclusive)
    }

    fn held(&self, name: &Name) -> io::Result<bool> {
        let file = match self.root.reader().read(&self.dir.join(name.as_path())) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error),
        };
        // assume: A6. The probe takes the lock for an instant when it is
        // free and gives it back at the close below.
        match rustix::fs::flock(&file, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => Ok(false),
            Err(rustix::io::Errno::WOULDBLOCK) => Ok(true),
            Err(error) => Err(error.into()),
        }
    }

    fn pass_on(&self, guard: FlockGuard) -> io::Result<()> {
        // Without close-on-exec the description survives `exec`, and with it
        // the lock (A6). The descriptor is then never closed by this process.
        rustix::io::fcntl_setfd(&guard.0, rustix::io::FdFlags::empty())?;
        let _open_until_exit = guard.0.into_raw_fd();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    fn name(text: &str) -> Name {
        Name::new(text).unwrap()
    }

    /// What the in-memory fake reports as `WouldBlock`: an exclusive request
    /// waits for a holder and is granted when the holder lets go.
    #[test]
    fn an_exclusive_request_waits_for_the_holder() {
        let home = tempfile::tempdir().unwrap();
        let locks = FlockLocks::new(
            crate::authority::authority().tree(),
            home.path().join("locks"),
        );
        let reader = locks.shared(&name("store")).unwrap();
        let (granted, wait) = mpsc::channel();
        let waiter = {
            let locks = locks.clone();
            std::thread::spawn(move || {
                let guard = locks.exclusive(&name("store")).unwrap();
                granted.send(()).unwrap();
                drop(guard);
            })
        };
        assert!(
            wait.recv_timeout(Duration::from_millis(200)).is_err(),
            "granted while a shared holder exists"
        );
        drop(reader);
        wait.recv_timeout(Duration::from_secs(30)).unwrap();
        waiter.join().unwrap();
    }

    /// `self-update` locks beside the binary it replaces.
    #[test]
    fn a_directory_has_locks_of_its_own() {
        let home = tempfile::tempdir().unwrap();
        let locks = FlockDirs::new(crate::authority::authority().tree());
        let beside = locks.at(home.path());
        let held = beside.exclusive(&name("grip.lock")).unwrap();
        assert!(home.path().join("grip.lock").is_file());
        assert!(locks.at(home.path()).held(&name("grip.lock")).unwrap());
        let other = locks.at(&home.path().join("other"));
        assert!(!other.held(&name("grip.lock")).unwrap());
        drop(held);
        assert!(!beside.held(&name("grip.lock")).unwrap());
    }

    /// D-0010: a lock that was passed on stays held without its guard, on a
    /// descriptor that `exec` does not close. That an heir keeps it and the
    /// last exit releases it is `e2e/test_roots.py`.
    #[test]
    fn a_lock_that_was_passed_on_survives_exec() {
        let home = tempfile::tempdir().unwrap();
        let locks = FlockLocks::new(
            crate::authority::authority().tree(),
            home.path().join("roots"),
        );
        let root = locks.exclusive(&name("1")).unwrap();
        locks.pass_on(root).unwrap();
        assert!(locks.held(&name("1")).unwrap());
        let file = home.path().join("roots/1");
        let descriptor = std::fs::read_dir("/proc/self/fd")
            .unwrap()
            .filter_map(Result::ok)
            .find(|entry| std::fs::read_link(entry.path()).is_ok_and(|to| to == file))
            .expect("the descriptor is still open");
        let info = std::fs::read_to_string(format!(
            "/proc/self/fdinfo/{}",
            descriptor.file_name().to_str().unwrap()
        ))
        .unwrap();
        let flags = info
            .lines()
            .find_map(|line| line.strip_prefix("flags:"))
            .map(|flags| u32::from_str_radix(flags.trim(), 8).unwrap())
            .unwrap();
        assert_eq!(flags & 0o2_000_000, 0, "close-on-exec is off: {info}");
    }
}
