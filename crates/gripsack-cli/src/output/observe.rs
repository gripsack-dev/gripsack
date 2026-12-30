//! Spec: docs/spec/cli.md
//!
//! The progress of tool work, as lines of stderr while it happens.

use super::{Output, put};
use gripsack_engine::port::Clock;
use gripsack_engine::progress::{Event, Progress};
use gripsack_manifest::diag::Sources;
use std::cell::RefCell;

/// Bind the observational sink to this command, separately from the
/// sources the driver may register. A pipe sees each line immediately.
pub(crate) fn observing<T>(
    out: &mut Output<'_>,
    clock: &dyn Clock,
    run: impl FnOnce(Progress<'_>, &mut Sources) -> T,
) -> T {
    if !out.live_tools || out.json {
        return run(Progress::default(), &mut out.sources);
    }
    let palette = out.palette();
    let stderr = RefCell::new(&mut *out.stderr);
    let report = |event: Event<'_>| {
        let text = match event {
            Event::Resolved(line) => {
                let Some(text) = crate::commands::lock::line(line, palette, false) else {
                    return;
                };
                text
            }
            Event::Ready(name) => format!("{} {name}\n", palette.good("       Ready")),
            Event::Elapsed {
                subject,
                phase,
                time,
            } => format!(
                "      Timing {subject}: {phase} {:.3} ms\n",
                time.as_secs_f64() * 1000.0
            ),
            Event::Tally {
                subject,
                phase,
                count,
                time,
            } => {
                let millis = time.as_secs_f64() * 1000.0;
                if count == 0 {
                    format!("      Timing {subject}: {phase} {millis:.3} ms\n")
                } else {
                    format!("      Timing {subject}: {phase} {millis:.3} ms for {count}\n")
                }
            }
        };
        let mut stream = stderr.borrow_mut();
        put(*stream, &text);
        drop(stream.flush());
    };
    run(
        Progress::new(&report, out.verbose.then_some(clock)),
        &mut out.sources,
    )
}
