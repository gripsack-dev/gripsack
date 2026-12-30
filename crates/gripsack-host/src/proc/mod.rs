//! Spec: docs/spec/env.md
//!
//! Bounded, single-threaded Linux/WSL x86_64 process spawn and supervision.
//!
//! Carried from 0.63 for the Conda helper, the one process the host
//! supervises with a sealed image (hooks run through `Spawn`). Evaluator confinement
//! (Landlock), repository overlays, retention leases, the interactive and task
//! supervisors and terminal handling are not carried: `run` and `shell` become
//! `exec` with an inherited `flock` (docs/spec/env.md).
//!
//! The effective budget ends at the earlier of `timeout` and the caller's
//! absolute `operation_deadline`. Its final min(remaining / 4, 2 seconds) is
//! reserved for termination, draining and reaping. The clock starts before spawn.
//! Spawn/exec, synchronous callbacks, allocation and kernel scheduling cannot
//! be preempted here. Callbacks must return promptly. Timely SIGKILL delivery
//! and scheduler progress are required to reap within the budget; otherwise
//! Cleanup is returned with status None. There is no background reaper.
//!
//! The caller must not reap this child (including via a SIGCHLD handler), set
//! SIGCHLD to SIG_IGN/SA_NOCLDWAIT, or change its group in a pre_exec hook.
//! waitid(WNOWAIT) preserves the leader's PID until all group signals are done.
//! Concurrent external reaping would invalidate that guarantee. Descendants
//! that deliberately leave the group cannot be killed by this mechanism;
//! their inherited pipes are closed at the deadline instead.

#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
compile_error!("the gripsack-host process supervisor supports only Linux/WSL x86_64");

pub mod budget;
pub mod conda;
mod deadline;
pub use deadline::{OperationDeadline, execution_deadline};
mod digest;
mod exchange;
pub use digest::Sha256Digest;
mod environment;
pub use environment::OperatorEnvironment;
mod descriptors;
mod exec_payload;
mod exec_vector;
mod image;
pub use image::SelectedProgram;
mod invocation;
pub use crate::proc::budget::{
    FrameByteLimit, InputByteLimit, RetainedStderrLimit, StderrByteLimit, StdoutByteLimit,
};
pub use invocation::Invocation;
mod lifecycle;
mod shebang;
mod spawn;
pub use spawn::RealSpawn;
mod sys;
#[cfg(test)]
mod tests;

use std::io;
use std::os::unix::process::CommandExt;
use std::process::{Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};
use tauten::cap::MonotonicClock;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    Continue,
    /// Suppress subsequent callbacks, not framing, limits, input or exit checks.
    Response,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub timeout: Duration,
    /// A shared operation budget may shorten, never extend, this exchange.
    pub operation_deadline: Option<Instant>,
    pub input_bytes: InputByteLimit,
    /// Content bytes, excluding LF. CR is ordinary content.
    pub line_bytes: FrameByteLimit,
    /// Includes delimiters and bytes received after Response.
    pub stdout_bytes: StdoutByteLimit,
    pub stderr_bytes: StderrByteLimit,
    pub retained_stderr_bytes: RetainedStderrLimit,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(600),
            operation_deadline: None,
            input_bytes: InputByteLimit::new(4 * 1024 * 1024),
            line_bytes: FrameByteLimit::new(1024 * 1024),
            stdout_bytes: StdoutByteLimit::new(16 * 1024 * 1024),
            stderr_bytes: StderrByteLimit::new(16 * 1024 * 1024),
            retained_stderr_bytes: RetainedStderrLimit::new(64 * 1024),
        }
    }
}

#[derive(Debug)]
pub enum StopReason {
    /// Leader exited and the pipes drained; not a protocol-success verdict.
    Exited,
    Deadline,
    InputLimit,
    LineLimit,
    StdoutLimit,
    StderrLimit,
    Io(io::Error),
    Cleanup {
        cause: Box<StopReason>,
        error: io::Error,
    },
}

impl StopReason {
    pub fn cause(&self) -> Option<&StopReason> {
        match self {
            Self::Cleanup { cause, .. } => Some(cause),
            _ => None,
        }
    }
}

#[derive(Debug)]
pub struct Outcome {
    /// Present exactly when this supervisor successfully reaped the leader.
    pub status: Option<ExitStatus>,
    pub reason: StopReason,
    /// Last retained_stderr_bytes bytes actually read, including a cap-crossing read.
    pub stderr: Vec<u8>,
    pub stderr_truncated: bool,
}

/// Force piped stdio and a new child process group, incrementally send input,
/// and deliver LF-stripped stdout lines (including a final nonempty fragment).
/// Empty LF-terminated lines are delivered; EOF alone is not an empty line.
/// Response only suppresses callbacks; input is still sent and closed normally.
/// EPIPE means the peer declined further input, not a supervisor I/O failure.
///
/// Oversized input and expired budgets do not spawn. Err is reserved for spawn
/// failure or a timeout unrepresentable by Instant. Post-spawn failures are
/// Outcomes. The command is mutated; callers supply any arguments/environment.
/// On leader exit, kill the remaining owned group immediately, even if its
/// descendants have closed their pipes. Reap only after the last group signal.
/// A panic in the callback unwinds through a bounded kill/reap guard.
pub fn run(
    command: &mut Command,
    input: &[u8],
    limits: Limits,
    clock: MonotonicClock,
    on_line: impl FnMut(&[u8]) -> Control,
) -> io::Result<Outcome> {
    supervise(command, input, limits, OutputMode::Lines, clock, on_line)
}

/// Supervise an arbitrary byte stream without line framing or a line buffer.
/// `line_bytes` is inapplicable; the total stdout/stderr caps, deadline,
/// callback suppression and process-group cleanup are identical to `run`.
pub fn run_raw(
    command: &mut Command,
    input: &[u8],
    limits: Limits,
    clock: MonotonicClock,
    on_bytes: impl FnMut(&[u8]) -> Control,
) -> io::Result<Outcome> {
    supervise(command, input, limits, OutputMode::Raw, clock, on_bytes)
}

#[derive(Clone, Copy)]
enum OutputMode {
    Lines,
    Raw,
}

fn supervise(
    command: &mut Command,
    input: &[u8],
    limits: Limits,
    output: OutputMode,
    clock: MonotonicClock,
    mut on_line: impl FnMut(&[u8]) -> Control,
) -> io::Result<Outcome> {
    let empty = |reason| Outcome {
        status: None,
        reason,
        stderr: Vec::new(),
        stderr_truncated: false,
    };
    let Some(input_transfer) =
        crate::proc::budget::InputTransfer::admit(input.len(), limits.input_bytes)
    else {
        return Ok(empty(StopReason::InputLimit));
    };
    let start = clock.now();
    let end = start.checked_add(limits.timeout).ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "timeout exceeds Instant range")
    })?;
    let end = limits
        .operation_deadline
        .map_or(end, |deadline| deadline.min(end));
    let mut active_deadline = OperationDeadline::at(execution_deadline(start, end), clock);
    if active_deadline.remaining().is_none() {
        return Ok(empty(StopReason::Deadline));
    }
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    let child = command.spawn()?;
    // Install before any post-spawn fallible operation. Child::drop does not wait.
    let (mut guard, pipes) = lifecycle::Guard::new(child, end, clock);
    let mut exchange = exchange::Exchange::new(pipes, input, input_transfer, limits, output);
    let reason = match exchange.configure() {
        Ok(()) => exchange.drive(&mut guard, active_deadline, &mut on_line),
        Err(error) => StopReason::Io(error),
    };
    exchange.close_input();
    let (status, cleanup_error) = guard.finish(|remaining| exchange.drain(remaining));
    let reason = match cleanup_error {
        // The deadline is said already, and nothing is left behind.
        Some(_) if matches!(reason, StopReason::Deadline) && guard.is_complete() => reason,
        Some(error) => StopReason::Cleanup {
            cause: Box::new(reason),
            error,
        },
        None => reason,
    };
    let (stderr, stderr_truncated) = exchange.into_tail();
    Ok(Outcome {
        status,
        reason,
        stderr,
        stderr_truncated,
    })
}
