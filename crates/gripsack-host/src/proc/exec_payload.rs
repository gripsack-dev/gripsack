//! Spec: docs/spec/env.md
//!
//! Exec exactly the admitted image. std::Command's Unix execvp fallback may
//! interpret ENOEXEC through an unadmitted shell; this path deliberately uses
//! execve after the shared supervisor has configured stdio/process groups.
use super::{OperatorEnvironment, exec_vector::exec_vector, image::SelectedProgram};
use std::{
    ffi::{CString, OsStr},
    io,
};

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
        Self::from_parts(execution, arguments, environment)
    }

    fn from_parts<'a>(
        execution: &OsStr,
        arguments: impl Iterator<Item = &'a OsStr> + Clone,
        environment: impl Iterator<Item = (&'a OsStr, &'a OsStr)> + Clone,
    ) -> io::Result<Self> {
        let owned = exec_vector(execution, arguments, environment)?;
        let mut arguments = Vec::with_capacity(owned.arguments.len() + 1);
        arguments.extend(owned.arguments.iter().map(|argument| argument.as_ptr()));
        arguments.push(std::ptr::null());
        let mut environment = Vec::with_capacity(owned.environment.len() + 1);
        environment.extend(owned.environment.iter().map(|value| value.as_ptr()));
        environment.push(std::ptr::null());
        Ok(Self {
            program: owned.program,
            _arguments: owned.arguments,
            _environment: owned.environment,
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

#[cfg(kani)]
mod kani_proofs {
    use super::super::exec_vector::{EXEC_VECTOR_BYTES, VectorBudget};
    use super::*;
    use std::os::unix::ffi::OsStrExt;

    #[kani::proof]
    #[kani::unwind(9)]
    fn kani_exec_payload_vector_budget() {
        let mut budget = VectorBudget {
            bytes: 2 * std::mem::size_of::<*const libc::c_char>(),
        };
        let a: usize = kani::any();
        let b: usize = kani::any();
        if budget.admit(a).is_ok() {
            assert!(budget.bytes <= EXEC_VECTOR_BYTES);
            if budget.admit(b).is_ok() {
                assert!(budget.bytes <= EXEC_VECTOR_BYTES);
            }
        }

        let prog: [u8; 4] = kani::any();
        let arg: [u8; 4] = kani::any();
        let key: [u8; 4] = kani::any();
        let val: [u8; 4] = kani::any();
        let prog_os = OsStr::from_bytes(&prog);
        let arg_os = OsStr::from_bytes(&arg);
        let key_os = OsStr::from_bytes(&key);
        let val_os = OsStr::from_bytes(&val);
        let has_nul = prog.contains(&0) || arg.contains(&0) || key.contains(&0) || val.contains(&0);
        let built = ExecPayload::from_parts(
            prog_os,
            std::iter::once(arg_os),
            std::iter::once((key_os, val_os)),
        );
        if has_nul {
            assert!(built.is_err());
        } else {
            let payload = built.expect("bounded NUL-free payload must succeed");
            assert_eq!(payload.arguments.last().copied(), Some(std::ptr::null()));
            assert_eq!(payload.environment.last().copied(), Some(std::ptr::null()));
        }
    }
}
