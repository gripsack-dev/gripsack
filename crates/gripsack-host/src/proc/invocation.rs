//! Spec: docs/spec/env.md
//!
//! One admission/execution path for supervised native effects. Executable
//! selection and environment capture never consult a repository overlay.
use super::{
    Control, Enforcement, Limits, OperatorEnvironment, Outcome, ProcessDisposition, ProcessReceipt,
    ProcessRole, Sha256Digest, StopReason, descriptors::DescriptorPolicy, image::SelectedProgram,
};
use std::{
    ffi::OsStr,
    fs::File,
    io,
    os::{
        fd::AsRawFd,
        unix::{
            fs::OpenOptionsExt,
            process::{CommandExt, ExitStatusExt},
        },
    },
    path::Path,
    process::Command,
    time::Instant,
};

pub enum NativeInput<'a> {
    Bytes(&'a [u8]),
    /// The body is supplied to an already selected interpreter on stdin.
    Script(&'a str),
}

pub struct NativeOutcome {
    pub receipt: ProcessReceipt,
    pub success: bool,
    pub stderr: Vec<u8>,
    pub stderr_truncated: bool,
}

pub struct Invocation<'a> {
    pub(crate) program: &'a SelectedProgram,
    pub(crate) environment: &'a OperatorEnvironment,
    pub(crate) role: ProcessRole,
    pub(crate) directory: File,
    pub(crate) limits: Limits,
    pub(crate) deadline: Instant,
    pub(crate) deadline_millis: u64,
}

impl<'a> Invocation<'a> {
    pub fn admit(
        environment: &'a OperatorEnvironment,
        role: ProcessRole,
        program: &'a SelectedProgram,
        directory: &Path,
        limits: Limits,
    ) -> io::Result<Self> {
        let now = Instant::now();
        let deadline = now.checked_add(limits.timeout).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "native deadline exceeds the clock range",
            )
        })?;
        let deadline = limits
            .operation_deadline
            .map_or(deadline, |outer| outer.min(deadline));
        if deadline <= now {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "native admission deadline expired",
            ));
        }
        if !directory.is_absolute() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "native working directory must be absolute",
            ));
        }
        let directory = std::fs::canonicalize(directory)?;
        let directory = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW)
            .open(directory)?;
        let directory = super::descriptors::retain_above_stdio(directory)?;
        let deadline_millis =
            u64::try_from(deadline.duration_since(now).as_millis()).map_err(|_| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "native deadline receipt overflow",
                )
            })?;
        Ok(Self {
            program,
            environment,
            role,
            directory,
            limits,
            deadline,
            deadline_millis,
        })
    }

    /// Preserve the shell action's `-c` semantics, with closed bounded stdin.
    /// Script identity is computed before launch; no script/argv bytes enter
    /// the receipt or diagnostic output.
    pub fn run_shell_body(
        &self,
        script: &str,
        on_bytes: impl FnMut(&[u8]) -> Control,
    ) -> io::Result<NativeOutcome> {
        if script.len() > self.limits.input_bytes.bytes() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "hook script exceeds the input budget",
            ));
        }
        let digest = Sha256Digest::of(script.as_bytes());
        let mut outcome = self.run(
            &[OsStr::new("-c"), OsStr::new(script)],
            NativeInput::Bytes(b""),
            on_bytes,
        )?;
        outcome.receipt.script_sha256 = Some(digest);
        Ok(outcome)
    }

    pub fn run(
        &self,
        arguments: &[&OsStr],
        input: NativeInput<'_>,
        on_bytes: impl FnMut(&[u8]) -> Control,
    ) -> io::Result<NativeOutcome> {
        self.run_input(arguments, input, on_bytes)
    }

    fn run_input(
        &self,
        arguments: &[&OsStr],
        input: NativeInput<'_>,
        on_bytes: impl FnMut(&[u8]) -> Control,
    ) -> io::Result<NativeOutcome> {
        let (input, input_script) = match input {
            NativeInput::Bytes(bytes) => (bytes, None),
            NativeInput::Script(script) => {
                (script.as_bytes(), Some(Sha256Digest::of(script.as_bytes())))
            }
        };
        let (payload, environment_keys) = super::exec_payload::ExecPayload::new(
            self.program,
            arguments,
            self.environment,
            self.role,
        )?;
        let mut command = Command::new(&self.program.executable.path);
        command.env_clear();
        let descriptors = DescriptorPolicy::admit()?;
        let directory = self.directory.as_raw_fd();
        let images = self.program.inherited_images();
        let hook = move || {
            // SAFETY: the directory owner outlives spawn, so the descriptor is live.
            if unsafe { libc::fchdir(directory) } < 0 {
                return Err(io::Error::last_os_error());
            }
            descriptors.apply(images)?;
            Err(payload.execute())
        };
        // SAFETY: retained image/directory owners outlive spawn and supervision.
        // The closure performs only fchdir, fcntl/close_range, execve and errno reads.
        unsafe {
            command.pre_exec(hook);
        }
        let limits = Limits {
            operation_deadline: Some(self.deadline),
            ..self.limits
        };
        let mut receipt = ProcessReceipt {
            executable_sha256: self.program.executable.digest,
            script_sha256: input_script
                .or_else(|| self.program.script.as_ref().map(|script| script.digest)),
            loader_sha256: self.program.loader_sha256(),
            byte_binding: self.program.executable.binding.clone(),
            enforcement: Enforcement::ProcessGroup,
            environment_keys,
            deadline_millis: self.deadline_millis,
            stdout_limit: limits.stdout_bytes.bytes(),
            stderr_limit: limits.stderr_bytes.bytes(),
            exit_code: None,
            signal: None,
            disposition: ProcessDisposition::SpawnFailure,
            error: None,
            cleanup_cause: None,
        };
        let result = super::supervise(
            &mut command,
            input,
            limits,
            super::OutputMode::Raw,
            on_bytes,
        );
        let (success, stderr, stderr_truncated) = match result {
            Ok(Outcome {
                status,
                reason,
                stderr,
                stderr_truncated,
            }) => {
                let success = matches!(reason, StopReason::Exited)
                    && status.is_some_and(|status| status.success());
                receipt.disposition = disposition(&reason);
                receipt.exit_code = status.and_then(|status| status.code());
                receipt.signal = status.and_then(|status| status.signal());
                receipt.error = match &reason {
                    StopReason::Io(error) | StopReason::Cleanup { error, .. } => {
                        Some(super::NativeIoError::capture(error))
                    }
                    _ => None,
                };
                if let StopReason::Cleanup { cause, .. } = &reason {
                    receipt.cleanup_cause = Some(disposition(cause));
                }
                (success, stderr, stderr_truncated)
            }
            Err(error) => {
                receipt.error = Some(super::NativeIoError::capture(&error));
                (false, Vec::new(), false)
            }
        };
        Ok(NativeOutcome {
            success,
            stderr,
            stderr_truncated,
            receipt,
        })
    }
}

fn disposition(reason: &StopReason) -> ProcessDisposition {
    match reason {
        StopReason::Exited => ProcessDisposition::Exited,
        StopReason::Deadline => ProcessDisposition::Deadline,
        StopReason::InputLimit => ProcessDisposition::InputLimit,
        StopReason::LineLimit => ProcessDisposition::LineLimit,
        StopReason::StdoutLimit => ProcessDisposition::StdoutLimit,
        StopReason::StderrLimit => ProcessDisposition::StderrLimit,
        StopReason::Io(_) => ProcessDisposition::Io,
        StopReason::Cleanup { .. } => ProcessDisposition::CleanupFailure,
    }
}
