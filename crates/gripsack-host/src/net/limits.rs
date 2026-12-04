//! Spec: docs/spec/store.md
//!
//! Bounded acquisition independent of executor worker count.

use std::num::NonZeroUsize;
use std::sync::{Condvar, Mutex};

pub use gripsack_engine::fetch::limits::FetchLimits;

pub struct AcquisitionGate {
    active: Mutex<usize>,
    changed: Condvar,
    limit: usize,
}

impl AcquisitionGate {
    pub fn new(limit: NonZeroUsize) -> Self {
        Self {
            active: Mutex::new(0),
            changed: Condvar::new(),
            limit: limit.get(),
        }
    }

    pub fn acquire(&self) -> Permit<'_> {
        let mut active = self
            .active
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        while *active == self.limit {
            active = self
                .changed
                .wait(active)
                .unwrap_or_else(|error| error.into_inner());
        }
        *active += 1;
        Permit(self)
    }

    pub fn acquire_until(&self, deadline: std::time::Instant) -> std::io::Result<Permit<'_>> {
        let mut active = self
            .active
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        loop {
            let remaining = deadline
                .checked_duration_since(std::time::Instant::now())
                .filter(|remaining| !remaining.is_zero())
                .ok_or_else(|| {
                    std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "tool acquisition deadline expired",
                    )
                })?;
            if *active < self.limit {
                *active += 1;
                return Ok(Permit(self));
            }
            (active, _) = self
                .changed
                .wait_timeout(active, remaining)
                .unwrap_or_else(|error| error.into_inner());
        }
    }
}

pub struct Permit<'a>(&'a AcquisitionGate);
impl Drop for Permit<'_> {
    fn drop(&mut self) {
        let mut active = self
            .0
            .active
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        *active -= 1;
        self.0.changed.notify_one();
    }
}
