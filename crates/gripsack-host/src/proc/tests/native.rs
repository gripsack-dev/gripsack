//! Spec: docs/spec/env.md

use super::*;
use std::{
    ffi::{OsStr, OsString},
    fs,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::PermissionsExt,
    },
    path::Path,
};

fn operator(values: &[(&str, &str)]) -> OperatorEnvironment {
    OperatorEnvironment::admit(
        values
            .iter()
            .map(|(key, value)| (OsString::from(key), OsString::from(value))),
    )
    .unwrap()
}

#[test]
fn selected_script_survives_source_replacement_and_stale_approval_refuses() {
    let temporary = tempfile::tempdir().unwrap();
    let path = temporary.path().join("hook");
    let original = b"#!/bin/sh\nprintf original > effect\n";
    fs::write(&path, original).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    let environment = operator(&[("PATH", "/usr/bin:/bin")]);
    let digest = Sha256Digest::of(original);
    let deadline = std::time::Instant::now() + limits().timeout;
    let selected = SelectedProgram::select(&environment, &path, Some(digest), deadline).unwrap();
    fs::write(&path, b"#!/bin/sh\nprintf replaced > effect\n").unwrap();
    let invocation = Invocation::admit(
        &environment,
        ProcessRole::Hook,
        &selected,
        temporary.path(),
        Limits {
            operation_deadline: Some(deadline),
            ..limits()
        },
    )
    .unwrap();
    let outcome = invocation
        .run(&[], NativeInput::Bytes(b""), |_| Control::Continue)
        .unwrap();
    assert!(outcome.success, "{:?}", outcome.receipt);
    assert_eq!(
        fs::read(temporary.path().join("effect")).unwrap(),
        b"original"
    );
    fs::remove_file(temporary.path().join("effect")).unwrap();
    assert!(SelectedProgram::select(&environment, &path, Some(digest), deadline).is_err());
    assert!(!temporary.path().join("effect").exists());
}

#[test]
fn native_child_cannot_read_ungranted_environment_or_inherited_descriptor() {
    let temporary = tempfile::tempdir().unwrap();
    let canary_path = temporary.path().join("descriptor-canary");
    fs::write(&canary_path, b"private descriptor bytes").unwrap();
    let original = fs::File::open(&canary_path).unwrap();
    // SAFETY: dup returns a new owned non-CLOEXEC descriptor. It is kept open
    // throughout invocation and transferred to exactly one File owner.
    let descriptor = unsafe { libc::dup(original.as_raw_fd()) };
    assert!(descriptor >= 0);
    // SAFETY: dup returned a live descriptor that only this File owns.
    let canary = unsafe { fs::File::from_raw_fd(descriptor) };
    let environment = operator(&[
        ("PATH", "/usr/bin:/bin"),
        ("DUMMY_SECRET", "must-not-inherit"),
        ("LD_PRELOAD", "/nonexistent/gripsack-canary"),
        ("LD_AUDIT", "/nonexistent/gripsack-audit-canary"),
        ("LD_LIBRARY_PATH", "/nonexistent/gripsack-library-canary"),
        ("LD_HWCAP_MASK", "0xffffffffffffffff"),
        ("GLIBC_TUNABLES", "glibc.cpu.hwcaps=hostile"),
        ("BASH_ENV", "/nonexistent/gripsack-canary"),
    ]);
    let deadline = std::time::Instant::now() + limits().timeout;
    let selected =
        SelectedProgram::select(&environment, Path::new("/bin/sh"), None, deadline).unwrap();
    let invocation = Invocation::admit(
        &environment,
        ProcessRole::Hook,
        &selected,
        temporary.path(),
        Limits {
            operation_deadline: Some(deadline),
            ..limits()
        },
    )
    .unwrap();
    let script = format!(
        "set -eu\n[ -z \"${{DUMMY_SECRET+x}}\" ]\n[ -z \"${{LD_PRELOAD+x}}\" ]\n[ -z \"${{LD_AUDIT+x}}\" ]\n[ -z \"${{LD_LIBRARY_PATH+x}}\" ]\n[ -z \"${{LD_HWCAP_MASK+x}}\" ]\n[ -z \"${{GLIBC_TUNABLES+x}}\" ]\n[ -z \"${{BASH_ENV+x}}\" ]\nif cat /dev/fd/{descriptor} > stolen 2>/dev/null; then exit 91; fi\nprintf safe > effect\n"
    );
    let outcome = invocation
        .run(&[OsStr::new("-s")], NativeInput::Script(&script), |_| {
            Control::Continue
        })
        .unwrap();
    assert!(outcome.success, "{:?}", outcome.receipt);
    assert_eq!(fs::read(temporary.path().join("effect")).unwrap(), b"safe");
    assert_ne!(
        fs::read(temporary.path().join("stolen")).unwrap(),
        b"private descriptor bytes"
    );
    assert_eq!(fs::read(&canary_path).unwrap(), b"private descriptor bytes");
    drop(canary);
}

#[test]
fn raw_bytes_have_no_line_limit_but_keep_the_total_output_limit() {
    let mut raw = Vec::new();
    let outcome = run_raw(
        &mut command("printf 'a\\000b\\377\\nlast'"),
        b"",
        Limits {
            line_bytes: crate::proc::FrameByteLimit::new(1),
            stdout_bytes: crate::proc::StdoutByteLimit::new(10),
            ..limits()
        },
        |bytes| {
            raw.extend_from_slice(bytes);
            Control::Continue
        },
    )
    .unwrap();
    assert!(matches!(outcome.reason, StopReason::Exited));
    assert!(outcome.status.unwrap().success());
    assert_eq!(raw, b"a\0b\xff\nlast");
    let outcome = run_raw(
        &mut command("printf 0123456789; exec sleep 60"),
        b"",
        Limits {
            line_bytes: crate::proc::FrameByteLimit::new(1),
            stdout_bytes: crate::proc::StdoutByteLimit::new(9),
            ..limits()
        },
        |_| Control::Continue,
    )
    .unwrap();
    assert!(matches!(outcome.reason, StopReason::StdoutLimit));
    assert!(outcome.status.is_some());
}

#[test]
fn spawn_failure_keeps_the_kernel_error_and_does_not_report_success() {
    let temporary = tempfile::tempdir().unwrap();
    let executable = temporary.path().join("invalid-image");
    fs::write(&executable, b"not an executable image\n").unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
    let environment = operator(&[("PATH", "/usr/bin:/bin")]);
    let deadline = std::time::Instant::now() + limits().timeout;
    let selected = SelectedProgram::select(&environment, &executable, None, deadline).unwrap();
    let invocation = Invocation::admit(
        &environment,
        ProcessRole::Hook,
        &selected,
        temporary.path(),
        Limits {
            operation_deadline: Some(deadline),
            ..limits()
        },
    )
    .unwrap();
    let outcome = invocation
        .run(&[], NativeInput::Bytes(b""), |_| Control::Continue)
        .unwrap();
    assert!(!outcome.success);
    assert_eq!(
        outcome.receipt.disposition,
        ProcessDisposition::SpawnFailure
    );
    assert_eq!(outcome.receipt.error.unwrap().os_code, Some(libc::ENOEXEC));
    assert_eq!(outcome.receipt.exit_code, None);
}

#[test]
fn retained_authority_survives_closed_standard_descriptors() {
    isolated_native_probe(
        "proc::tests::native::retained_authority_survives_closed_standard_descriptors",
        NativeProbe::ClosedStdio,
    );
}

#[cfg(target_os = "linux")]
#[test]
fn legacy_memfd_flag_support_keeps_sealed_execution() {
    isolated_native_probe(
        "proc::tests::native::legacy_memfd_flag_support_keeps_sealed_execution",
        NativeProbe::LegacyMemfd,
    );
}

#[cfg(target_os = "linux")]
#[test]
fn legacy_descriptor_sweep_hides_inherited_canary() {
    isolated_native_probe(
        "proc::tests::native::legacy_descriptor_sweep_hides_inherited_canary",
        NativeProbe::LegacyDescriptors,
    );
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NativeProbe {
    ClosedStdio,
    #[cfg(target_os = "linux")]
    LegacyMemfd,
    #[cfg(target_os = "linux")]
    LegacyDescriptors,
}

fn isolated_native_probe(test: &str, probe: NativeProbe) {
    const CHILD: &str = "GRIPSACK_NATIVE_TEST_CHILD_DIRECTORY";
    if let Some(directory) = std::env::var_os(CHILD) {
        let result = (|| -> io::Result<()> {
            let canary: Option<fs::File> = match probe {
                NativeProbe::ClosedStdio => {
                    // Only this re-executed test process loses its stdio.
                    // SAFETY: closing a descriptor number releases nothing Rust owns
                    // that is used again in this process.
                    unsafe { libc::close(0) };
                    // SAFETY: as above.
                    unsafe { libc::close(1) };
                    // SAFETY: as above.
                    unsafe { libc::close(2) };
                    None
                }
                #[cfg(target_os = "linux")]
                NativeProbe::LegacyMemfd => {
                    inject_unknown_exec_flag()?;
                    None
                }
                #[cfg(target_os = "linux")]
                NativeProbe::LegacyDescriptors => {
                    inject_missing_close_range()?;
                    let path = Path::new(&directory).join("descriptor-canary");
                    fs::write(&path, b"private inherited bytes")?;
                    let file = fs::File::open(path)?;
                    // SAFETY: file is open; dup returns a new descriptor or -1.
                    let descriptor = unsafe { libc::dup(file.as_raw_fd()) };
                    if descriptor < 0 {
                        return Err(io::Error::last_os_error());
                    }
                    // SAFETY: dup returned a live descriptor that only this File owns.
                    Some(unsafe { fs::File::from_raw_fd(descriptor) })
                }
            };
            let script = match &canary {
                Some(file) => std::borrow::Cow::Owned(format!(
                    "if cat /dev/fd/{} > stolen 2>/dev/null; then exit 91; fi; printf bound > effect",
                    file.as_raw_fd()
                )),
                None => std::borrow::Cow::Borrowed("printf bound > effect"),
            };
            let environment = operator(&[("PATH", "/usr/bin:/bin")]);
            let deadline = std::time::Instant::now() + limits().timeout;
            let selected =
                SelectedProgram::select(&environment, Path::new("/bin/sh"), None, deadline)?;
            let invocation = Invocation::admit(
                &environment,
                ProcessRole::Hook,
                &selected,
                Path::new(&directory),
                Limits {
                    operation_deadline: Some(deadline),
                    ..limits()
                },
            )?;
            let result = invocation.run(
                &[OsStr::new("-c"), OsStr::new(script.as_ref())],
                NativeInput::Bytes(b""),
                |_| Control::Continue,
            )?;
            if !result.success
                || (probe != NativeProbe::ClosedStdio
                    && result.receipt.byte_binding != ByteBinding::ExecutableHandle)
            {
                return Err(io::Error::other(format!(
                    "native authority probe failed: {:?}",
                    result.receipt
                )));
            }
            Ok(())
        })();
        std::process::exit(if result.is_ok() { 0 } else { 1 });
    }
    let temporary = tempfile::tempdir().unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap());
    child
        .args(["--exact", test, "--test-threads=1", "--nocapture"])
        .env(CHILD, temporary.path());
    let outcome = run(
        &mut child,
        b"",
        Limits {
            timeout: Duration::from_secs(20),
            ..limits()
        },
        |_| Control::Continue,
    )
    .unwrap();
    assert!(outcome.status.unwrap().success(), "{outcome:?}");
    assert_eq!(fs::read(temporary.path().join("effect")).unwrap(), b"bound");
}

#[cfg(target_os = "linux")]
fn inject_unknown_exec_flag() -> io::Result<()> {
    // A software fault at the real syscall boundary, not an older-kernel claim:
    // return EINVAL only for memfd_create(... MFD_EXEC), as pre-flag kernels do.
    let flags_offset = std::mem::offset_of!(libc::seccomp_data, args) + std::mem::size_of::<u64>();
    let mut instructions = [
        libc::sock_filter {
            code: (libc::BPF_LD | libc::BPF_W | libc::BPF_ABS) as u16,
            jt: 0,
            jf: 0,
            k: 0,
        },
        libc::sock_filter {
            code: (libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K) as u16,
            jt: 0,
            jf: 3,
            k: libc::SYS_memfd_create as u32,
        },
        libc::sock_filter {
            code: (libc::BPF_LD | libc::BPF_W | libc::BPF_ABS) as u16,
            jt: 0,
            jf: 0,
            k: flags_offset as u32,
        },
        libc::sock_filter {
            code: (libc::BPF_JMP | libc::BPF_JSET | libc::BPF_K) as u16,
            jt: 0,
            jf: 1,
            k: libc::MFD_EXEC,
        },
        libc::sock_filter {
            code: (libc::BPF_RET | libc::BPF_K) as u16,
            jt: 0,
            jf: 0,
            k: libc::SECCOMP_RET_ERRNO | libc::EINVAL as u32,
        },
        libc::sock_filter {
            code: (libc::BPF_RET | libc::BPF_K) as u16,
            jt: 0,
            jf: 0,
            k: libc::SECCOMP_RET_ALLOW,
        },
    ];
    install_filter(&mut instructions)
}

#[cfg(target_os = "linux")]
fn inject_missing_close_range() -> io::Result<()> {
    let mut instructions = [
        libc::sock_filter {
            code: (libc::BPF_LD | libc::BPF_W | libc::BPF_ABS) as u16,
            jt: 0,
            jf: 0,
            k: 0,
        },
        libc::sock_filter {
            code: (libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K) as u16,
            jt: 0,
            jf: 1,
            k: libc::SYS_close_range as u32,
        },
        libc::sock_filter {
            code: (libc::BPF_RET | libc::BPF_K) as u16,
            jt: 0,
            jf: 0,
            k: libc::SECCOMP_RET_ERRNO | libc::ENOSYS as u32,
        },
        libc::sock_filter {
            code: (libc::BPF_RET | libc::BPF_K) as u16,
            jt: 0,
            jf: 0,
            k: libc::SECCOMP_RET_ALLOW,
        },
    ];
    install_filter(&mut instructions)
}

#[cfg(target_os = "linux")]
fn install_filter(instructions: &mut [libc::sock_filter]) -> io::Result<()> {
    let program = libc::sock_fprog {
        len: u16::try_from(instructions.len()).map_err(io::Error::other)?,
        filter: instructions.as_mut_ptr(),
    };
    // SAFETY: no-new-privileges affects this child only and takes no pointer.
    if unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) } < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the filter is a bounded local instruction array; the kernel copies
    // it before returning. The filter affects this child only.
    if unsafe { libc::prctl(libc::PR_SET_SECCOMP, libc::SECCOMP_MODE_FILTER, &program) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
