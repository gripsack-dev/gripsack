//! Spec: docs/spec/env.md
//!
//! Exec exactly the admitted image. std::Command's Unix execvp fallback may
//! interpret ENOEXEC through an unadmitted shell; this path deliberately uses
//! execve after the shared supervisor has configured stdio/process groups.
use super::{OperatorEnvironment, image::SelectedProgram};
use std::{
    ffi::{CString, OsStr},
    io,
    os::unix::ffi::OsStrExt,
};

const EXEC_VECTOR_BYTES: usize = 4 * 1024 * 1024;

struct VectorBudget {
    bytes: usize,
}
impl VectorBudget {
    fn admit(&mut self, length: usize) -> io::Result<()> {
        self.bytes = self
            .bytes
            .checked_add(length)
            .and_then(|bytes| bytes.checked_add(1 + std::mem::size_of::<*const libc::c_char>()))
            .filter(|bytes| *bytes <= EXEC_VECTOR_BYTES)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "native argument/environment vector exceeds its budget",
                )
            })?;
        Ok(())
    }
}

pub(crate) struct ExecPayload {
    program: CString,
    _arguments: Vec<CString>,
    _environment: Vec<CString>,
    arguments: Vec<*const libc::c_char>,
    environment: Vec<*const libc::c_char>,
}
// SAFETY: all pointers refer to immutable CString allocations owned by this
// same object. Moving the vectors/object does not relocate those allocations.
// No pointer is exposed or mutated; the payload outlives its pre_exec call.
unsafe impl Send for ExecPayload {}
// SAFETY: as for Send: the pointed-to CStrings are never mutated, so shared
// references from several threads read the same immutable bytes.
unsafe impl Sync for ExecPayload {}

impl ExecPayload {
    pub(crate) fn new(
        program: &SelectedProgram,
        arguments: &[&OsStr],
        operator: &OperatorEnvironment,
    ) -> io::Result<Self> {
        let execution = program.executable.path.as_os_str();
        let arguments = program.leading_arguments().chain(arguments.iter().copied());
        let environment = operator.entries();
        let mut budget = VectorBudget {
            bytes: 2 * std::mem::size_of::<*const libc::c_char>(),
        };
        budget.admit(execution.as_bytes().len())?;
        let mut argument_count = 0;
        for argument in arguments.clone() {
            budget.admit(argument.as_bytes().len())?;
            argument_count += 1;
        }
        let mut environment_count = 0;
        for (key, value) in environment.clone() {
            let length = key
                .as_bytes()
                .len()
                .checked_add(value.as_bytes().len())
                .and_then(|length| length.checked_add(1))
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "native environment size overflow",
                    )
                })?;
            budget.admit(length)?;
            environment_count += 1;
        }
        let mut owned_arguments = Vec::with_capacity(argument_count);
        for argument in arguments {
            owned_arguments.push(c_string(argument.as_bytes())?);
        }
        let mut owned_environment = Vec::with_capacity(environment_count);
        for (key, value) in environment {
            let mut bytes = Vec::with_capacity(key.as_bytes().len() + value.as_bytes().len() + 2);
            bytes.extend_from_slice(key.as_bytes());
            bytes.push(b'=');
            bytes.extend_from_slice(value.as_bytes());
            owned_environment.push(CString::new(bytes).map_err(|_| invalid_nul())?);
        }
        let mut arguments = Vec::with_capacity(owned_arguments.len() + 1);
        arguments.extend(owned_arguments.iter().map(|argument| argument.as_ptr()));
        arguments.push(std::ptr::null());
        let mut environment = Vec::with_capacity(owned_environment.len() + 1);
        environment.extend(owned_environment.iter().map(|value| value.as_ptr()));
        environment.push(std::ptr::null());
        Ok(Self {
            program: c_string(execution.as_bytes())?,
            _arguments: owned_arguments,
            _environment: owned_environment,
            arguments,
            environment,
        })
    }

    /// Called only in the forked child after descriptor/working-directory
    /// admission. Success replaces that child and never returns.
    pub(crate) fn execute(&self) -> io::Error {
        // SAFETY: all three pointers are terminated arrays/strings backed by
        // this live immutable owner; execve consumes them synchronously.
        unsafe {
            libc::execve(
                self.program.as_ptr(),
                self.arguments.as_ptr(),
                self.environment.as_ptr(),
            );
        }
        io::Error::last_os_error()
    }
}

fn c_string(bytes: &[u8]) -> io::Result<CString> {
    CString::new(bytes).map_err(|_| invalid_nul())
}
fn invalid_nul() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "native argument or environment contains NUL",
    )
}
