//! Spec: docs/spec/store.md
//!
//! The Conda helper process: the `Spawn` the engine's helper driver
//! (`gripsack_engine::fetch::conda::helper`) is given. It starts one program
//! only, the helper whose bytes were selected when it was built: they are
//! copied into a sealed image and hashed, and must be the release's pin
//! (`fetch/conda/pins.rs`), so what runs is what was measured even when the
//! file changes afterwards.
//!
//! The environment is closed. Of a launch's variables the helper gets those
//! the common process boundary admits (`proc/environment.rs`): the proxy and
//! the certificate locations of this run, and never a token. Nothing is
//! inherited from `grip`.

#[cfg(test)]
mod tests;

use super::{
    Control, InputByteLimit, Invocation, Limits, OperatorEnvironment, SelectedProgram,
    Sha256Digest, StdoutByteLimit, StopReason,
};
use crate::authority::Processes;
use gripsack_engine::fetch::conda::pins::CONDA_SHA256;
use gripsack_engine::fetch::conda::{AssetTarget, protocol};
use gripsack_engine::port::{Launch, Spawn, Status};
use std::convert::Infallible;
use std::ffi::{OsStr, OsString};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauten::cap::MonotonicClock;

/// The SHA-256 the helper of this release must have.
pub fn pinned() -> io::Result<Sha256Digest> {
    let (_, digest) = CONDA_SHA256
        .iter()
        .find(|(target, _)| *target == AssetTarget::LinuxX86_64Musl)
        .ok_or_else(|| io::Error::other("this release pins no Conda helper"))?;
    Sha256Digest::parse(digest)
}

/// Starts the selected Conda helper, and nothing else.
pub struct HelperSpawn {
    path: PathBuf,
    program: SelectedProgram,
    limits: Limits,
}

impl HelperSpawn {
    /// Select the helper at `path`, an absolute path. Its bytes must hash to
    /// `expected` ([`pinned`] in a release; `None` only where a test or a
    /// development build runs a helper of its own). `limits` gives the time
    /// one request may take; the byte limits are those of the protocol.
    pub fn select(
        processes: &Processes,
        path: &Path,
        expected: Option<Sha256Digest>,
        limits: Limits,
        deadline: Instant,
    ) -> io::Result<Self> {
        if !path.is_absolute() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the Conda helper is named by an absolute path",
            ));
        }
        let program = SelectedProgram::select(processes, path, expected, deadline)?;
        let frame = protocol::FRAME_HEADER_BYTES as u64;
        Ok(Self {
            path: path.to_owned(),
            program,
            limits: Limits {
                input_bytes: InputByteLimit::new(
                    usize::try_from(protocol::MAX_REQUEST_BYTES.saturating_add(frame))
                        .unwrap_or(usize::MAX),
                ),
                stdout_bytes: StdoutByteLimit::new(
                    protocol::MAX_RESPONSE_BYTES.saturating_add(frame),
                ),
                ..limits
            },
        })
    }

    /// The path the helper was selected at: the `program` of its launches.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// One persistent `gripsack-conda --session` child process (`#863`).
struct LiveSession {
    clock: MonotonicClock,
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: ChildStdout,
    env: Vec<(OsString, OsString)>,
}

impl Drop for LiveSession {
    fn drop(&mut self) {
        // Closing stdin signals clean EOF to `gripsack-conda --session`.
        drop(self.stdin.take());
        let deadline = self.clock.now() + Duration::from_millis(200);
        while self.clock.now() < deadline {
            match self.child.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) => std::thread::sleep(Duration::from_millis(5)),
                Err(_) => break,
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn wait_readable(fd: i32, deadline: Instant, clock: MonotonicClock) -> io::Result<()> {
    loop {
        let now = clock.now();
        if now >= deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let remaining_ms = deadline.saturating_duration_since(now).as_millis();
        let timeout = i32::try_from(remaining_ms.min(1000)).unwrap_or(1000);
        let mut pfd = libc::pollfd {
            fd,
            events: libc::POLLIN | libc::POLLHUP | libc::POLLERR,
            revents: 0,
        };
        // SAFETY: `pfd` is a valid pointer to one `pollfd` struct.
        let rc = unsafe { libc::poll(&mut pfd, 1, timeout) };
        if rc > 0 {
            return Ok(());
        }
        if rc < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err);
        }
    }
}

fn read_exact_deadline(
    stdout: &mut ChildStdout,
    buf: &mut [u8],
    deadline: Instant,
    clock: MonotonicClock,
) -> io::Result<()> {
    let fd = stdout.as_raw_fd();
    let mut offset = 0usize;
    while offset < buf.len() {
        wait_readable(fd, deadline, clock)?;
        let Some(slice) = buf.get_mut(offset..) else {
            break;
        };
        match stdout.read(slice) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => offset = offset.saturating_add(n),
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

impl LiveSession {
    fn start(helper: &HelperSpawn, dir: &Path, env: &[(OsString, OsString)]) -> io::Result<Self> {
        let environment = OperatorEnvironment::closed(env.iter().cloned());
        let invocation = Invocation::admit(&environment, &helper.program, dir, helper.limits)?;
        let mut child = invocation.spawn_session(&[OsStr::new("--session")])?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("session stdin pipe missing"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("session stdout pipe missing"))?;
        Ok(Self {
            clock: helper.program.processes.clock,
            child,
            stdin: Some(stdin),
            stdout,
            env: env.to_vec(),
        })
    }

    fn exchange(&mut self, input: &[u8], limits: Limits) -> io::Result<Status> {
        if input.len() > limits.input_bytes.bytes() {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        let now = self.clock.now();
        let deadline = now.checked_add(limits.timeout).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "session timeout overflow")
        })?;
        let deadline = limits
            .operation_deadline
            .map_or(deadline, |outer| outer.min(deadline));
        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "session stdin closed"))?;
        stdin.write_all(input)?;
        stdin.flush()?;

        let mut header = [0u8; protocol::FRAME_HEADER_BYTES];
        read_exact_deadline(&mut self.stdout, &mut header, deadline, self.clock)?;
        let payload_len = u64::from_le_bytes(header);
        if payload_len > protocol::MAX_RESPONSE_BYTES {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        let payload_usize = usize::try_from(payload_len)
            .map_err(|_| io::Error::from(io::ErrorKind::FileTooLarge))?;
        let total = protocol::FRAME_HEADER_BYTES
            .checked_add(payload_usize)
            .ok_or_else(|| io::Error::from(io::ErrorKind::FileTooLarge))?;
        let mut frame = vec![0u8; total];
        if let Some(head) = frame.get_mut(..protocol::FRAME_HEADER_BYTES) {
            head.copy_from_slice(&header);
        }
        if let Some(body) = frame.get_mut(protocol::FRAME_HEADER_BYTES..) {
            read_exact_deadline(&mut self.stdout, body, deadline, self.clock)?;
        }
        Ok(Status {
            code: Some(0),
            stdout: frame,
            stderr: Vec::new(),
        })
    }
}

struct SessionSlot {
    supported: bool,
    live: Option<LiveSession>,
}

/// The `Spawn` `grip` gives the engine for the Conda helper. It starts the
/// program a launch names only when its bytes are the release's pin, so the
/// engine decides where the helper is (`fetch/conda/locate.rs`) and this
/// decides what may run. `unpinned` is a helper that runs whatever its
/// bytes: the one `GRIPSACK_CONDA_HELPER` names in a development build,
/// whose own helper was never measured. A release passes none.
///
/// The sealed `memfd` image is cached once per path via `OnceLock` (#864),
/// and sequential requests reuse a persistent `--session` child process
/// (`#863`) so `tokio`, TLS pools, and Rattler's in-memory repodata `Gateway`
/// stay warm across multiple solves and downloads.
#[derive(Clone)]
pub struct PinnedHelper {
    processes: Processes,
    unpinned: Option<PathBuf>,
    limits: Limits,
    cached: Arc<OnceLock<(PathBuf, HelperSpawn)>>,
    session: Arc<Mutex<SessionSlot>>,
}

impl std::fmt::Debug for PinnedHelper {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PinnedHelper")
            .field("unpinned", &self.unpinned)
            .field("limits", &self.limits)
            .finish_non_exhaustive()
    }
}

impl PinnedHelper {
    pub fn new(processes: Processes, unpinned: Option<PathBuf>, limits: Limits) -> Self {
        Self {
            processes,
            unpinned,
            limits,
            cached: Arc::new(OnceLock::new()),
            session: Arc::new(Mutex::new(SessionSlot {
                supported: true,
                live: None,
            })),
        }
    }

    fn run_cached(&self, helper: &HelperSpawn, launch: &Launch) -> io::Result<Status> {
        // Persistent sessions are used for standard protocol-5 frames with no
        // extra CLI arguments; concurrent callers fall back to one-shot spawn
        // rather than blocking behind an in-flight request.
        if launch.args.is_empty()
            && launch.input.len() >= protocol::FRAME_HEADER_BYTES
            && let Ok(mut slot) = self.session.try_lock()
            && slot.supported
        {
            let matches_env = slot
                .live
                .as_ref()
                .is_some_and(|session| session.env == launch.env);
            if !matches_env {
                slot.live = None;
            }
            let reused = slot.live.is_some();
            if slot.live.is_none() {
                match LiveSession::start(helper, &launch.dir, &launch.env) {
                    Ok(session) => slot.live = Some(session),
                    Err(_) => {
                        slot.supported = false;
                        drop(slot);
                        return helper.run(launch);
                    }
                }
            }
            if let Some(session) = slot.live.as_mut() {
                match session.exchange(&launch.input, helper.limits) {
                    Ok(status) => return Ok(status),
                    Err(err)
                        if matches!(
                            err.kind(),
                            io::ErrorKind::BrokenPipe | io::ErrorKind::UnexpectedEof
                        ) =>
                    {
                        slot.live = None;
                        if !reused {
                            // First attempt on a fresh session exited cleanly/early
                            // (e.g. an older binary without `--session`): fall back
                            // permanently to single-shot invocation.
                            slot.supported = false;
                        }
                        drop(slot);
                        return helper.run(launch);
                    }
                    Err(err) => {
                        slot.live = None;
                        return Err(err);
                    }
                }
            }
        }
        helper.run(launch)
    }
}

impl Spawn for PinnedHelper {
    fn run(&self, launch: &Launch) -> io::Result<Status> {
        let path = Path::new(&launch.program);
        if let Some((cached_path, helper)) = self.cached.get()
            && cached_path == path
        {
            return self.run_cached(helper, launch);
        }
        let expected = if self.unpinned.as_deref() == Some(path) {
            None
        } else {
            Some(pinned()?)
        };
        let deadline = self.processes.clock.now() + self.limits.timeout;
        let selected = HelperSpawn::select(&self.processes, path, expected, self.limits, deadline)?;
        let _ = self.cached.set((path.to_owned(), selected));
        if let Some((cached_path, helper)) = self.cached.get()
            && cached_path == path
        {
            return self.run_cached(helper, launch);
        }
        // Fallback if another path won the cache slot first.
        let deadline = self.processes.clock.now() + self.limits.timeout;
        HelperSpawn::select(&self.processes, path, expected, self.limits, deadline)?.run(launch)
    }

    /// `grip` never becomes the helper.
    fn exec(&self, _launch: &Launch) -> io::Result<Infallible> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

impl Spawn for HelperSpawn {
    fn run(&self, launch: &Launch) -> io::Result<Status> {
        if launch.program != self.path.as_os_str() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "only the selected Conda helper is started here",
            ));
        }
        let environment = OperatorEnvironment::closed(launch.env.iter().cloned());
        let invocation = Invocation::admit(&environment, &self.program, &launch.dir, self.limits)?;
        let arguments: Vec<&OsStr> = launch.args.iter().map(|arg| arg.as_os_str()).collect();
        let mut stdout = Vec::new();
        let outcome = invocation.run(&arguments, &launch.input, |bytes| {
            stdout.extend_from_slice(bytes);
            Control::Continue
        })?;
        match outcome.reason {
            StopReason::Exited => Ok(Status {
                code: outcome.status.and_then(|status| status.code()),
                stdout,
                stderr: outcome.stderr,
            }),
            StopReason::Deadline => Err(io::ErrorKind::TimedOut.into()),
            StopReason::InputLimit
            | StopReason::LineLimit
            | StopReason::StdoutLimit
            | StopReason::StderrLimit => Err(io::ErrorKind::FileTooLarge.into()),
            StopReason::Io(error) | StopReason::Cleanup { error, .. } => Err(error),
        }
    }

    /// `grip` never becomes the helper.
    fn exec(&self, _launch: &Launch) -> io::Result<Infallible> {
        Err(io::ErrorKind::Unsupported.into())
    }
}
