//! Spec: docs/spec/architecture.md
//!
//! The `Locks` adapter: `flock` on the files of one directory
//! (`$GRIPSACK_HOME/locks/`). A lock is the open file description, not the
//! file's bytes, and the kernel releases it at the last close, so a lock
//! never outlives the processes that hold it.

use gripsack_engine::port::{Locks, Name};
use rustix::fs::FlockOperation;
use std::fs::File;
use std::io;
use std::os::fd::IntoRawFd as _;
use std::path::PathBuf;

/// `flock` locks on the files `DIR/NAME`. The directory and a lock's file
/// are created when the lock is first taken.
#[derive(Debug, Clone)]
pub struct FlockLocks {
    dir: PathBuf,
}

/// A held `flock`. Closing the file releases it; there is no explicit
/// unlock, which would also release a duplicate of this description.
#[derive(Debug)]
pub struct FlockGuard(File);

impl FlockLocks {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    fn acquire(&self, name: &Name, operation: FlockOperation) -> io::Result<FlockGuard> {
        std::fs::create_dir_all(&self.dir)?;
        let file = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.dir.join(name.as_path()))?;
        // assume: A6
        rustix::fs::flock(&file, operation)?;
        Ok(FlockGuard(file))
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
        let file = match File::open(self.dir.join(name.as_path())) {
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
        let locks = FlockLocks::new(home.path().join("locks"));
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

    /// D-0010: a lock that was passed on stays held without its guard, on a
    /// descriptor that `exec` does not close. That an heir keeps it and the
    /// last exit releases it is `e2e/test_roots.py`.
    #[test]
    fn a_lock_that_was_passed_on_survives_exec() {
        let home = tempfile::tempdir().unwrap();
        let locks = FlockLocks::new(home.path().join("roots"));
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
