//! Spec: docs/spec/env.md
//!
//! The supervised launch of a selected program: a closed environment, an
//! absolute working directory and exactly the sealed bytes.
use super::{
    Control, Limits, OperatorEnvironment, Outcome, descriptors::DescriptorPolicy,
    image::SelectedProgram,
};
use rustix::fs::{Mode, OFlags};
use std::{
    ffi::OsStr,
    fs::File,
    io,
    os::{fd::AsRawFd, unix::process::CommandExt},
    path::Path,
    time::Instant,
};

pub struct Invocation<'a> {
    program: &'a SelectedProgram,
    environment: &'a OperatorEnvironment,
    directory: File,
    limits: Limits,
    deadline: Instant,
}

impl<'a> Invocation<'a> {
    pub fn admit(
        environment: &'a OperatorEnvironment,
        program: &'a SelectedProgram,
        directory: &Path,
        limits: Limits,
    ) -> io::Result<Self> {
        let now = program.processes.clock.now();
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
        let directory = program.processes.root.open(
            directory,
            OFlags::RDONLY | OFlags::DIRECTORY,
            Mode::empty(),
        )?;
        let directory = super::descriptors::retain_above_stdio(directory)?;
        Ok(Self {
            program,
            environment,
            directory,
            limits,
            deadline,
        })
    }

    /// Run the program with `arguments` after its own, `input` on its
    /// standard input and its standard output to `on_bytes`. `Err` is a
    /// launch that failed: the error is the kernel's.
    pub fn run(
        &self,
        arguments: &[&OsStr],
        input: &[u8],
        on_bytes: impl FnMut(&[u8]) -> Control,
    ) -> io::Result<Outcome> {
        let payload =
            super::exec_payload::ExecPayload::new(self.program, arguments, self.environment)?;
        let mut command = self
            .program
            .processes
            .command(self.program.executable.path.as_os_str())?;
        command.env_clear();
        let descriptors = DescriptorPolicy::admit()?;
        let directory = self.directory.as_raw_fd();
        let inherited = self.program.inherited();
        let hook = move || {
            // SAFETY: the directory owner outlives spawn, so the descriptor is live.
            if unsafe { libc::fchdir(directory) } < 0 {
                return Err(io::Error::last_os_error());
            }
            descriptors.apply(inherited)?;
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
        super::supervise(
            &mut command,
            input,
            limits,
            super::OutputMode::Raw,
            self.program.processes.clock,
            on_bytes,
        )
    }

    /// Spawn the selected program with piped stdin/stdout and null stderr for a
    /// long-lived request/response session (`#863`), enforcing the exact same
    /// sealed `memfd` executable, closed environment, working directory, and
    /// descriptor hygiene as [`Self::run`].
    pub fn spawn_session(&self, arguments: &[&OsStr]) -> io::Result<std::process::Child> {
        let payload =
            super::exec_payload::ExecPayload::new(self.program, arguments, self.environment)?;
        let mut command = self
            .program
            .processes
            .command(self.program.executable.path.as_os_str())?;
        command
            .env_clear()
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null());
        let descriptors = DescriptorPolicy::admit()?;
        let directory = self.directory.as_raw_fd();
        let inherited = self.program.inherited();
        let hook = move || {
            // SAFETY: the directory owner outlives spawn, so the descriptor is live.
            if unsafe { libc::fchdir(directory) } < 0 {
                return Err(io::Error::last_os_error());
            }
            descriptors.apply(inherited)?;
            Err(payload.execute())
        };
        // SAFETY: retained image/directory owners outlive spawn; the hook performs
        // only async-signal-safe fchdir, fcntl/close_range, execve and errno reads.
        unsafe {
            command.pre_exec(hook);
        }
        command.spawn()
    }
}
