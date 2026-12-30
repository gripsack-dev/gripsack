//! Spec: docs/spec/env.md
//!
//! The strings of an `execve`, counted against their budget and checked for
//! NUL before any is copied. Pure (component `host_pure`, D-0122):
//! `exec_payload.rs` takes the pointers and makes the call.

use std::{
    ffi::{CString, OsStr},
    io,
    os::unix::ffi::OsStrExt,
};

pub(super) const EXEC_VECTOR_BYTES: usize = 4 * 1024 * 1024;

pub(super) struct VectorBudget {
    pub(super) bytes: usize,
}
impl VectorBudget {
    pub(super) fn admit(&mut self, length: usize) -> io::Result<()> {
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

/// The terminated strings of one `execve`.
pub(super) struct ExecVector {
    pub(super) program: CString,
    pub(super) arguments: Vec<CString>,
    /// Each one `KEY=VALUE`.
    pub(super) environment: Vec<CString>,
}

pub(super) fn exec_vector<'a>(
    execution: &OsStr,
    arguments: impl Iterator<Item = &'a OsStr> + Clone,
    environment: impl Iterator<Item = (&'a OsStr, &'a OsStr)> + Clone,
) -> io::Result<ExecVector> {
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
    Ok(ExecVector {
        program: c_string(execution.as_bytes())?,
        arguments: owned_arguments,
        environment: owned_environment,
    })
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
