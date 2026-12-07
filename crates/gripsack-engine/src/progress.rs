//! Spec: docs/spec/cli.md
//!
//! Observations of work, never inputs to it. Neither clock readings nor
//! elapsed times are returned to the operation that produces a pin or tree.

use crate::lock::driver::Line;
use crate::port::Clock;
use std::collections::BTreeSet;
use std::fmt;
use std::time::Duration;

pub enum Event<'a> {
    Resolved(&'a Line),
    Ready(&'a str),
    Elapsed {
        subject: &'a str,
        phase: &'static str,
        time: Duration,
    },
    /// Many small pieces of work under one phase: their summed time and
    /// how many distinct units (destinations, objects) they touched.
    Tally {
        subject: &'a str,
        phase: &'static str,
        count: usize,
        time: Duration,
    },
}

#[derive(Clone, Copy, Default)]
pub struct Progress<'a> {
    report: Option<&'a dyn Fn(Event<'_>)>,
    clock: Option<&'a dyn Clock>,
}

impl fmt::Debug for Progress<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Progress").finish_non_exhaustive()
    }
}

impl<'a> Progress<'a> {
    pub fn new(report: &'a dyn Fn(Event<'_>), clock: Option<&'a dyn Clock>) -> Self {
        Self {
            report: Some(report),
            clock,
        }
    }

    pub(crate) fn clock(self) -> Option<&'a dyn Clock> {
        self.clock
    }

    pub fn report(self, event: Event<'_>) {
        if let Some(report) = self.report {
            report(event);
        }
    }

    pub fn task(self, subject: &'a str) -> Task<'a> {
        Task {
            progress: self,
            subject,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Task<'a> {
    progress: Progress<'a>,
    subject: &'a str,
}

impl<'a> Task<'a> {
    /// Time only work actually attempted; a satisfied cache never invents
    /// a download. A failed attempt reports its duration too.
    pub fn during<T>(self, phase: &'static str, work: impl FnOnce() -> T) -> T {
        let Some(clock) = self.progress.clock else {
            return work();
        };
        let start = clock.now();
        let answer = work();
        self.progress.report(Event::Elapsed {
            subject: self.subject,
            phase,
            time: clock.now().saturating_sub(start),
        });
        answer
    }

    /// A tally of many small timed pieces, reported once by [`Tally::finish`].
    pub fn tally(self) -> Tally<'a> {
        Tally {
            task: self,
            rows: Vec::new(),
        }
    }
}

/// Elapsed time summed per phase and units counted per phase, in the order
/// the phases first occur. Without a clock it only runs the work.
#[derive(Debug)]
pub struct Tally<'a> {
    task: Task<'a>,
    rows: Vec<(&'static str, BTreeSet<u32>, Duration)>,
}

impl Tally<'_> {
    /// Run `work` and add its time to `phase`; `unit` is the distinct
    /// thing it worked on, if any.
    pub fn during<T>(
        &mut self,
        phase: &'static str,
        unit: Option<u32>,
        work: impl FnOnce() -> T,
    ) -> T {
        let Some(clock) = self.task.progress.clock else {
            return work();
        };
        let start = clock.now();
        let answer = work();
        let time = clock.now().saturating_sub(start);
        let index = match self.rows.iter().position(|(name, _, _)| *name == phase) {
            Some(index) => index,
            None => {
                self.rows.push((phase, BTreeSet::new(), Duration::ZERO));
                self.rows.len() - 1
            }
        };
        if let Some((_, units, total)) = self.rows.get_mut(index) {
            if let Some(unit) = unit {
                units.insert(unit);
            }
            *total = total.saturating_add(time);
        }
        answer
    }

    /// Report each phase once, in first-occurrence order.
    pub fn finish(self) {
        for (phase, units, time) in self.rows {
            self.task.progress.report(Event::Tally {
                subject: self.task.subject,
                phase,
                count: units.len(),
                time,
            });
        }
    }
}
