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

use super::Name;
use super::errno::Errno;
use std::collections::BTreeMap;
use std::io;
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
        })
    }
}

impl Drop for MemGuard {
    fn drop(&mut self) {
        let mut state = lock(&self.state);
        if let Some(holders) = state.holders.get_mut(&self.name) {
            if self.exclusive {
                holders.exclusive = false;
            } else {
                holders.shared = holders.shared.saturating_sub(1);
            }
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
    fn an_injected_failure_is_reported_once_and_takes_nothing() {
        let locks = MemLocks::new();
        locks.fail_next(Errno::IO);
        let error = locks.exclusive(&name("lifecycle")).unwrap_err();
        assert_eq!(error.raw_os_error(), Some(Errno::IO.raw_os_error()));
        assert!(!locks.held(&name("lifecycle")).unwrap());
        locks.exclusive(&name("lifecycle")).unwrap();
    }
}
