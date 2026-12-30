//! Spec: docs/spec/architecture.md
//!
//! The `Clock` adapter: the monotonic clock, read as time since this value
//! was made.

use gripsack_engine::port::Clock;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy)]
pub struct MonotonicClock {
    cap: tauten::cap::MonotonicClock,
    origin: Instant,
}

impl MonotonicClock {
    /// Build from a startup-minted [`tauten::cap::MonotonicClock`] capability (`#856`).
    pub fn from_cap(cap: tauten::cap::MonotonicClock) -> Self {
        Self {
            cap,
            origin: cap.now(),
        }
    }
}

impl Clock for MonotonicClock {
    fn now(&self) -> Duration {
        self.cap.elapsed_since(self.origin)
    }
}
