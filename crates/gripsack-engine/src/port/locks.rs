//! Spec: docs/spec/architecture.md
//!
//! `Locks`: advisory locks by name, shared or exclusive, released when the
//! guard is dropped. The host's are `flock` on files of one directory
//! (`$GRIPSACK_HOME/locks/` for the three of "Locks and concurrency"), so a
//! lock dies with the last process that holds it (A6).
//!
//! `shared` and `exclusive` wait until the lock is granted. [`MemLocks`]
//! models every process at once and cannot wait for another one: a request
//! that would wait fails with `WouldBlock`, which in a driver test is the
//! finding "this would have blocked here".
//!
//! [`Locks::pass_on`] is how a process root outlives `grip` (D-0010): the
//! lock goes to the program this process becomes through `Spawn::exec`, and
//! to that program's heirs, so the root is live exactly while one of them is.

use super::Name;
use super::errno::Errno;
use std::collections::BTreeMap;
use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

pub trait Locks {
    /// A held lock; dropping it releases the lock.
    type Guard;

    /// Hold `name` together with any number of other shared holders.
    fn shared(&self, name: &Name) -> io::Result<Self::Guard>;

    /// Hold `name` alone.
    fn exclusive(&self, name: &Name) -> io::Result<Self::Guard>;

    /// Whether anyone holds `name`, shared or exclusive: an exclusive request
    /// would have to wait. Never waits itself; a name nobody ever locked is
    /// not held.
    fn held(&self, name: &Name) -> io::Result<bool>;

    /// Give the lock to whatever this process becomes: it stays held when
    /// the guard's owner calls `Spawn::exec`, by the new program and by every
    /// process that inherits the descriptor from it, and is released when
    /// the last of them exits (A6). It is no longer released by a drop.
    ///
    /// # Errors
    ///
    /// The lock cannot be made to survive `exec`; it is then released.
    fn pass_on(&self, guard: Self::Guard) -> io::Result<()>;
}

/// Where [`Locks`] come from when the directory is known only later:
/// `self-update` locks beside the binary it replaces.
pub trait LockDirs {
    type Locks: Locks;

    /// The locks whose files are in `dir`, an absolute path. Takes no lock
    /// and makes nothing.
    fn at(&self, dir: &Path) -> Self::Locks;
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Holders {
    shared: usize,
    exclusive: bool,
}

#[derive(Debug, Default)]
struct State {
    holders: BTreeMap<Name, Holders>,
    /// Fail the next request once.
    fail_next: Option<Errno>,
    /// The locks that were passed on: held until [`MemLocks::exit`].
    passed_on: Vec<(Name, bool)>,
}

/// In-memory [`Locks`]. One value stands for every process of a test: a
/// guard taken from it and kept is "another process holds the lock".
#[derive(Debug, Default, Clone)]
pub struct MemLocks {
    state: Arc<Mutex<State>>,
}

#[derive(Debug)]
pub struct MemGuard {
    state: Arc<Mutex<State>>,
    name: Name,
    exclusive: bool,
    /// The lock is no longer this guard's to release.
    passed_on: bool,
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(|poison| poison.into_inner())
}

impl MemLocks {
    pub fn new() -> Self {
        Self::default()
    }

    /// Fail the next `shared`, `exclusive` or `held` once with `errno`.
    pub fn fail_next(&self, errno: Errno) {
        lock(&self.state).fail_next = Some(errno);
    }

    /// The process that the locks were passed on to, and its heirs, exit:
    /// every lock given to [`Locks::pass_on`] so far is released.
    pub fn exit(&self) {
        let mut state = lock(&self.state);
        for (name, exclusive) in std::mem::take(&mut state.passed_on) {
            release(&mut state, &name, exclusive);
        }
    }

    fn acquire(&self, name: &Name, exclusive: bool) -> io::Result<MemGuard> {
        let mut state = lock(&self.state);
        if let Some(errno) = state.fail_next.take() {
            return Err(errno.into());
        }
        let holders = state.holders.entry(name.clone()).or_default();
        if holders.exclusive || (exclusive && holders.shared > 0) {
            return Err(Errno::AGAIN.into());
        }
        if exclusive {
            holders.exclusive = true;
        } else {
            holders.shared = holders.shared.saturating_add(1);
        }
        Ok(MemGuard {
            state: Arc::clone(&self.state),
            name: name.clone(),
            exclusive,
            passed_on: false,
        })
    }
}

/// One set of names for every directory: stricter than the host's, whose
/// directories share no lock.
impl LockDirs for MemLocks {
    type Locks = Self;

    fn at(&self, _dir: &Path) -> Self {
        self.clone()
    }
}

fn release(state: &mut State, name: &Name, exclusive: bool) {
    if let Some(holders) = state.holders.get_mut(name) {
        if exclusive {
            holders.exclusive = false;
        } else {
            holders.shared = holders.shared.saturating_sub(1);
        }
    }
}

impl Drop for MemGuard {
    fn drop(&mut self) {
        if !self.passed_on {
            release(&mut lock(&self.state), &self.name, self.exclusive);
        }
    }
}

impl Locks for MemLocks {
    type Guard = MemGuard;

    fn shared(&self, name: &Name) -> io::Result<MemGuard> {
        self.acquire(name, false)
    }

    fn exclusive(&self, name: &Name) -> io::Result<MemGuard> {
        self.acquire(name, true)
    }

    fn held(&self, name: &Name) -> io::Result<bool> {
        let mut state = lock(&self.state);
        if let Some(errno) = state.fail_next.take() {
            return Err(errno.into());
        }
        Ok(state
            .holders
            .get(name)
            .is_some_and(|holders| *holders != Holders::default()))
    }

    fn pass_on(&self, mut guard: MemGuard) -> io::Result<()> {
        let mut state = lock(&self.state);
        if let Some(errno) = state.fail_next.take() {
            // The guard is dropped here, as a process that cannot go on
            // lets go of what it holds.
            drop(state);
            return Err(errno.into());
        }
        guard.passed_on = true;
        state.passed_on.push((guard.name.clone(), guard.exclusive));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::ErrorKind;

    fn name(text: &str) -> Name {
        Name::new(text).unwrap()
    }

    #[test]
    fn a_request_that_would_wait_is_would_block() {
        let locks = MemLocks::new();
        let reader = locks.shared(&name("store")).unwrap();
        assert_eq!(
            locks.exclusive(&name("store")).unwrap_err().kind(),
            ErrorKind::WouldBlock
        );
        drop(reader);
        let writer = locks.exclusive(&name("store")).unwrap();
        for request in [MemLocks::shared, MemLocks::exclusive] {
            assert_eq!(
                request(&locks, &name("store")).unwrap_err().kind(),
                ErrorKind::WouldBlock
            );
        }
        drop(writer);
        locks.shared(&name("store")).unwrap();
    }

    #[test]
    fn a_lock_that_was_passed_on_is_held_until_the_heirs_exit() {
        let locks = MemLocks::new();
        let root = locks.exclusive(&name("7")).unwrap();
        locks.pass_on(root).unwrap();
        assert!(locks.held(&name("7")).unwrap());
        locks.exit();
        assert!(!locks.held(&name("7")).unwrap());

        // One that could not be passed on is released, like any drop.
        let root = locks.exclusive(&name("8")).unwrap();
        locks.fail_next(Errno::IO);
        locks.pass_on(root).unwrap_err();
        assert!(!locks.held(&name("8")).unwrap());
    }

    #[test]
    fn an_injected_failure_is_reported_once_and_takes_nothing() {
        let locks = MemLocks::new();
        locks.fail_next(Errno::IO);
        let error = locks.exclusive(&name("lifecycle")).unwrap_err();
        assert_eq!(error.raw_os_error(), Some(Errno::IO.raw_os_error()));
        assert!(!locks.held(&name("lifecycle")).unwrap());
        locks.exclusive(&name("lifecycle")).unwrap();
    }
}
