//! Spec: docs/spec/architecture.md
//!
//! The `Clock` adapter: the monotonic clock, read as time since this value
//! was made.

use gripsack_engine::port::Clock;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy)]
pub struct MonotonicClock {
    origin: Instant,
}

impl MonotonicClock {
    pub fn start() -> Self {
        Self {
            origin: Instant::now(),
        }
    }
}

impl Clock for MonotonicClock {
    fn now(&self) -> Duration {
        self.origin.elapsed()
    }
}
