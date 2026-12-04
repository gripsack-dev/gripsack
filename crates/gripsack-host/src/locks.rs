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
pub struct FlockGuard(
    #[expect(dead_code, reason = "held for its Drop: the close releases the lock")] File,
);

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
}
