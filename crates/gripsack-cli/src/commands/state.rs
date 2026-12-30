//! Spec: docs/spec/deploy.md
//!
//! `grip generations` and `grip status [PATH]`, always on the home
//! workspace (docs/spec/cli.md). Both read the state directory through
//! `overview::read` or `overview::status` using `FsRead`: neither can
//! change what it reports. What they show is a result, on stdout.
//!
//! - `generations`: each generation with its number, when it was made, its
//!   environment, whether `current` names it or a convergence is leaving
//!   it, and whether a rollback can reach it (every object it names is in
//!   the store; otherwise `rollback` refuses with `E0508`).
//! - `status`: the current generation, a convergence that is not finished,
//!   whether the lock answers the file (`lock --check`'s question), whether
//!   `apply` would change anything (one call of `PreviewPlan::preview`, the same
//!   as `plan --check`; the destinations themselves are `plan`'s, and drift
//!   per destination comes with 1.3.0, #325), and every record of
//!   `roots/displaced/` with the path to copy the file from (`DEP-22`).
//! - `status PATH`: whether the path is a destination of the current
//!   generation, its mode, the layer of the workspace that supplies it, what
//!   it displaced, and the records kept from it.

mod generations;
mod home;
mod kept;
mod lock;
mod owner;
mod status;
mod status_json;
mod status_text;

use super::deploy::no_state;
use gripsack_engine::port::{Host, Locks};
use gripsack_engine::state;
use gripsack_manifest::diag::Report;
use gripsack_manifest::resolve;
use std::path::PathBuf;

pub(super) use generations::generations;
pub(super) use status::status;

/// The state directory and its locks, for either view.
fn location<'a, L: Locks>(host: &Host, locks: Option<&'a L>) -> Result<(PathBuf, &'a L), Report> {
    state::location(host).zip(locks).ok_or_else(no_state)
}

/// `YYYY-MM-DD HH:MM UTC` for a time in seconds since the epoch.
fn when(seconds: i64) -> Option<String> {
    let days = seconds.checked_div_euclid(86_400)?;
    let rest = seconds.checked_rem_euclid(86_400)?;
    let (hour, minute) = (
        rest.checked_div(3600)?,
        rest.checked_rem(3600)?.checked_div(60)?,
    );
    // Days to a civil date (H. Hinnant, "chrono-Compatible Low-Level Date
    // Algorithms").
    let z = days.checked_add(719_468)?;
    let era = z.checked_div_euclid(146_097)?;
    let doe = z.checked_sub(era.checked_mul(146_097)?)?;
    let yoe = doe
        .checked_sub(doe.checked_div(1460)?)?
        .checked_add(doe.checked_div(36_524)?)?
        .checked_sub(doe.checked_div(146_096)?)?
        .checked_div(365)?;
    let doy = doe.checked_sub(
        yoe.checked_mul(365)?
            .checked_add(yoe.checked_div(4)?)?
            .checked_sub(yoe.checked_div(100)?)?,
    )?;
    let mp = doy.checked_mul(5)?.checked_add(2)?.checked_div(153)?;
    let day = doy
        .checked_sub(mp.checked_mul(153)?.checked_add(2)?.checked_div(5)?)?
        .checked_add(1)?;
    let month = if mp < 10 {
        mp.checked_add(3)?
    } else {
        mp.checked_sub(9)?
    };
    let year = yoe
        .checked_add(era.checked_mul(400)?)?
        .checked_add(i64::from(month <= 2))?;
    Some(format!(
        "{year:04}-{month:02}-{day:02} {hour:02}:{minute:02} UTC"
    ))
}

/// An environment's name as the user writes it.
fn env_name(env: Option<&str>) -> &str {
    env.unwrap_or(resolve::DEFAULT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_reads_as_a_date_in_utc() {
        assert_eq!(when(0).as_deref(), Some("1970-01-01 00:00 UTC"));
        assert_eq!(when(951_782_400).as_deref(), Some("2000-02-29 00:00 UTC"));
        assert_eq!(when(1_796_469_720).as_deref(), Some("2026-12-05 11:22 UTC"));
        assert_eq!(when(-1).as_deref(), Some("1969-12-31 23:59 UTC"));
    }
}
