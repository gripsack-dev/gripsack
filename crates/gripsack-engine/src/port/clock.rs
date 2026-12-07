//! Spec: docs/spec/architecture.md
//!
//! `Clock`: monotonic time for deadlines and elapsed-time observations. A reading is a duration since
//! an origin the implementation fixes, so it can be compared and subtracted
//! and can never be written down as a date: nothing that writes a lock or a
//! generation manifest takes a `Clock`.

use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

pub trait Clock: Sync {
    /// Time since this clock's origin. It never goes back.
    fn now(&self) -> Duration;
}

/// A borrowed clock is the clock: a caller that holds `&dyn Clock` passes it
/// where a `Clock` is asked for.
impl<C: Clock + ?Sized> Clock for &C {
    fn now(&self) -> Duration {
        (**self).now()
    }
}

#[derive(Debug, Default)]
struct Hands {
    now: Duration,
    step: Duration,
}

/// A [`Clock`] that moves only when a test says so: by [`MemClock::advance`],
/// or by a fixed step on every reading so that a deadline is reached without
/// waiting.
#[derive(Debug, Default)]
pub struct MemClock {
    hands: Mutex<Hands>,
}

impl MemClock {
    /// A clock stopped at its origin.
    pub fn new() -> Self {
        Self::default()
    }

    /// A clock that advances by `step` after every reading.
    pub fn ticking(step: Duration) -> Self {
        Self {
            hands: Mutex::new(Hands {
                now: Duration::ZERO,
                step,
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Hands> {
        self.hands
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    pub fn advance(&self, by: Duration) {
        let mut hands = self.lock();
        hands.now = hands.now.saturating_add(by);
    }
}

impl Clock for MemClock {
    fn now(&self) -> Duration {
        let mut hands = self.lock();
        let now = hands.now;
        hands.now = now.saturating_add(hands.step);
        now
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stopped_clock_moves_only_when_advanced() {
        let clock = MemClock::new();
        assert_eq!(clock.now(), Duration::ZERO);
        assert_eq!(clock.now(), Duration::ZERO);
        clock.advance(Duration::from_secs(3));
        assert_eq!(clock.now(), Duration::from_secs(3));
    }

    #[test]
    fn a_ticking_clock_reaches_a_deadline_without_waiting() {
        let clock = MemClock::ticking(Duration::from_secs(1));
        let deadline = clock.now() + Duration::from_secs(5);
        let mut readings = 0;
        while clock.now() < deadline {
            readings += 1;
        }
        assert_eq!(readings, 4);
    }
}
