//! Spec: docs/spec/env.md
//!
//! Clock observations for the verified operation-budget state machine.
//! The original end is immutable; observations may only reduce admission time.
use crate::budget::{OperationBudget, RemainingTime};
use std::time::{Duration, Instant};
use tauten::cap::MonotonicClock;

const NANOS_PER_SECOND: u128 = 1_000_000_000;
const MAX_CLEANUP_RESERVE: Duration = Duration::from_secs(2);
/// The least time a killed group has to be reaped and its pipes drained.
const MIN_CLEANUP: Duration = Duration::from_secs(1);

/// An execution subdeadline inside an existing operation. The remaining
/// quarter (capped at two seconds) belongs to cancellation/draining, never a
/// fresh operation budget. A coordinating client may nest this split for its
/// own RPC cancellation before the native supervisor's group cleanup.
pub fn execution_deadline(start: Instant, end: Instant) -> Instant {
    let remaining = end.saturating_duration_since(start);
    end - (remaining / 4).min(MAX_CLEANUP_RESERVE)
}

#[derive(Debug)]
pub struct OperationDeadline {
    clock: MonotonicClock,
    started: Instant,
    end: Instant,
    budget: OperationBudget,
}

impl OperationDeadline {
    /// Admit the remaining portion of an already selected absolute deadline.
    /// This never starts a fresh timeout for a later phase of an operation.
    pub fn at(end: Instant, clock: MonotonicClock) -> Self {
        let started = clock.now();
        Self {
            clock,
            started,
            end,
            budget: OperationBudget::new(end.saturating_duration_since(started).as_nanos()),
        }
    }

    /// The deadline of a cleanup that starts now: this one, or a second from
    /// now when less is left. A supervisor that was stalled past the end has
    /// a leader to kill all the same, and one that was only just killed is
    /// not dead yet. No work is admitted in that time.
    pub fn for_cleanup(&self) -> Self {
        Self::at(self.end.max(self.clock.now() + MIN_CLEANUP), self.clock)
    }

    /// The immutable deadline passed to timed OS/library waits.
    pub fn instant(&self) -> Instant {
        self.end
    }

    pub fn remaining(&mut self) -> Option<Duration> {
        self.remaining_at(self.clock.now())
    }

    fn remaining_at(&mut self, now: Instant) -> Option<Duration> {
        self.budget
            .observe(now.saturating_duration_since(self.started).as_nanos())
            .map(duration)
    }

    /// A wait ending exactly at the deadline cannot authorize more work.
    /// Refusal is terminal even if a later clock observation goes backwards.
    pub fn admit_wait(&mut self, wait: Duration) -> bool {
        self.budget.admit_wait(
            self.clock
                .now()
                .saturating_duration_since(self.started)
                .as_nanos(),
            wait.as_nanos(),
        )
    }

    pub fn stop(&mut self) {
        self.budget.stop();
    }
}

fn duration(remaining: RemainingTime) -> Duration {
    let nanos = remaining.nanoseconds();
    // The allowance originated in Duration::as_nanos and the budget never
    // enlarges it; saturate instead of panicking (`#906`).
    let seconds = u64::try_from(nanos / NANOS_PER_SECOND).unwrap_or(u64::MAX);
    Duration::new(seconds, (nanos % NANOS_PER_SECOND) as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_observations_cannot_extend_or_revive_admission() {
        let start = Instant::now();
        let mut deadline = OperationDeadline {
            clock: crate::authority::authority().clocks().monotonic,
            started: start,
            end: start + Duration::from_secs(10),
            budget: OperationBudget::new(Duration::from_secs(10).as_nanos()),
        };
        assert_eq!(
            deadline.remaining_at(start + Duration::from_secs(4)),
            Some(Duration::from_secs(6))
        );
        assert_eq!(
            deadline.remaining_at(start + Duration::from_secs(2)),
            Some(Duration::from_secs(6))
        );
        assert_eq!(deadline.remaining_at(start + Duration::from_secs(10)), None);
        assert_eq!(deadline.remaining_at(start), None);
    }

    #[test]
    fn an_unfillable_wait_stops_later_admission() {
        let mut deadline = OperationDeadline::at(
            Instant::now() + Duration::from_secs(1),
            crate::authority::authority().clocks().monotonic,
        );
        assert!(!deadline.admit_wait(Duration::from_secs(1)));
        assert_eq!(deadline.remaining(), None);
    }
}
