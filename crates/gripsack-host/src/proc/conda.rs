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
use gripsack_engine::fetch::conda::pins::CONDA_SHA256;
use gripsack_engine::fetch::conda::{AssetTarget, protocol};
use gripsack_engine::port::{Launch, Spawn, Status};
use std::convert::Infallible;
use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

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
        let program = SelectedProgram::select(path, expected, deadline)?;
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

/// The `Spawn` `grip` gives the engine for the Conda helper. It starts the
/// program a launch names only when its bytes are the release's pin, so the
/// engine decides where the helper is (`fetch/conda/locate.rs`) and this
/// decides what may run. `unpinned` is a helper that runs whatever its
/// bytes: the one `GRIPSACK_CONDA_HELPER` names in a development build,
/// whose own helper was never measured. A release passes none.
///
/// The sealed `memfd` image is cached once per path via `OnceLock` (#864),
/// avoiding redundant ~20 MiB reads, hashes, and `memfd` copies across multi-
/// tool solves and downloads in one `grip` invocation.
#[derive(Clone)]
pub struct PinnedHelper {
    unpinned: Option<PathBuf>,
    limits: Limits,
    cached: Arc<OnceLock<(PathBuf, HelperSpawn)>>,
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
    pub fn new(unpinned: Option<PathBuf>, limits: Limits) -> Self {
        Self {
            unpinned,
            limits,
            cached: Arc::new(OnceLock::new()),
        }
    }
}

impl Spawn for PinnedHelper {
    fn run(&self, launch: &Launch) -> io::Result<Status> {
        let path = Path::new(&launch.program);
        if let Some((cached_path, helper)) = self.cached.get()
            && cached_path == path
        {
            return helper.run(launch);
        }
        let expected = if self.unpinned.as_deref() == Some(path) {
            None
        } else {
            Some(pinned()?)
        };
        let deadline = Instant::now() + self.limits.timeout;
        let selected = HelperSpawn::select(path, expected, self.limits, deadline)?;
        let _ = self.cached.set((path.to_owned(), selected));
        if let Some((cached_path, helper)) = self.cached.get()
            && cached_path == path
        {
            return helper.run(launch);
        }
        // Fallback if another path won the cache slot first.
        let deadline = Instant::now() + self.limits.timeout;
        HelperSpawn::select(path, expected, self.limits, deadline)?.run(launch)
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
