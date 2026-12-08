//! Spec: docs/spec/cli.md
//!
//! The exit status, decided in one place: 0 success, 1 a `--check` found a
//! difference, 2 a refusal or failure, 3 the generation stands but hooks failed. `run` and `shell` are the
//! exception the spec names: once started, the command is the process and
//! its status is its own.

use gripsack_manifest::diag::Report;
use std::process::ExitCode;

/// The command did what it was asked.
pub const SUCCESS: u8 = 0;
/// A `--check` found a difference.
pub const DIFFERENCE: u8 = 1;
/// Every `Err(Report)`, and a command line clap refuses.
pub const FAILURE: u8 = 2;

/// The generation stands, but one or more hooks failed.
pub const HOOKS_FAILED: u8 = 3;

/// How a command that was not refused ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// It did what it was asked, or found nothing to do.
    Done,
    /// A `--check` found that the command would change something.
    Difference,
    /// Post-convergence hooks failed; the settled generation remains current.
    HooksFailed,
}

/// The exit status of a command's result: 1 only for a `--check`
/// difference, 2 for every `Report` (`CLI-4`).
pub fn status(result: &Result<Outcome, Report>) -> u8 {
    match result {
        Ok(Outcome::Done) => SUCCESS,
        Ok(Outcome::Difference) => DIFFERENCE,
        Ok(Outcome::HooksFailed) => HOOKS_FAILED,
        Err(_) => FAILURE,
    }
}

/// `status` as the value `main` returns.
pub fn code(status: u8) -> ExitCode {
    ExitCode::from(status)
}
