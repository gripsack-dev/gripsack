//! Spec: docs/spec/cli.md
//!
//! The exit status, decided in one place: 0 success, 1 a `--check` found a
//! difference, 2 anything else (docs/spec/cli.md).

use std::process::ExitCode;

pub const SUCCESS: u8 = 0;
pub const DIFFERENCE: u8 = 1;
pub const FAILURE: u8 = 2;

pub fn code(status: u8) -> ExitCode {
    ExitCode::from(status)
}
