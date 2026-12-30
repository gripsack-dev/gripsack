//! Spec: docs/spec/env.md
//!
//! Sealed executable materialization. Linux seals a memfd and executes its
//! retained descriptor. This does not bind dynamic libraries or native
//! subprocesses selected by the launched program.
#[cfg(target_os = "linux")]
mod seal;
use super::Sha256Digest;
use crate::authority::{Processes, Root};
use rustix::fs::{FileType, Mode, OFlags};
use sha2::{Digest, Sha256};
#[cfg(target_os = "linux")]
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, Read, Write},
    os::unix::fs::FileExt,
    path::{Path, PathBuf},
};

pub(crate) const EXECUTABLE_BYTES: u64 = 512 * 1024 * 1024;

pub(crate) struct Image {
    pub(crate) path: PathBuf,
    pub(crate) file: File,
}

impl Image {
    fn copy(
        processes: &Processes,
        source: &Path,
        expected: Option<Sha256Digest>,
        deadline: std::time::Instant,
    ) -> io::Result<Self> {
        let mut input =
            processes
                .root
                .open(source, OFlags::RDONLY | OFlags::NOFOLLOW, Mode::empty())?;
        let metadata = rustix::fs::fstat(&input)?;
        if !FileType::from_raw_mode(metadata.st_mode).is_file() || metadata.st_mode & 0o111 == 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "selected native executable is not an executable regular file",
            ));
        }
        if u64::try_from(metadata.st_size).map_or(true, |size| size > EXECUTABLE_BYTES) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "native executable exceeds its admission budget",
            ));
        }
        #[cfg(target_os = "linux")]
        let (mut output, path) = {
            let flags = libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING;
            // SAFETY: the name is a static terminated C string; a successful
            // return is a new owned descriptor, transferred immediately.
            let descriptor = unsafe {
                libc::memfd_create(c"gripsack-native-image".as_ptr(), flags | libc::MFD_EXEC)
            };
            let fd = if descriptor < 0 {
                let error = io::Error::last_os_error();
                if error.raw_os_error() != Some(libc::EINVAL) {
                    return Err(error);
                }
                // Pre-MFD_EXEC kernels reject the new bit. The legacy form
                // remains sealed/descriptor-bound, not a pathname fallback.
                // SAFETY: as above, without the MFD_EXEC bit.
                unsafe { libc::memfd_create(c"gripsack-native-image".as_ptr(), flags) }
            } else {
                descriptor
            };
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: memfd_create returned a new descriptor that only this
            // File owns.
            let file = super::descriptors::retain_above_stdio(unsafe { File::from_raw_fd(fd) })?;
            let fd = file.as_raw_fd();
            (file, PathBuf::from(format!("/proc/self/fd/{fd}")))
        };
        let mut hasher = Sha256::new();
        let mut buffer = [0; 32 * 1024];
        let mut total = 0_u64;
        loop {
            if processes.clock.now() >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "native image admission deadline expired",
                ));
            }
            let length = input.read(&mut buffer)?;
            if length == 0 {
                break;
            }
            total = total.checked_add(length as u64).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "native executable size overflow",
                )
            })?;
            if total > EXECUTABLE_BYTES {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "native executable exceeds its admission budget",
                ));
            }
            let bytes = &buffer[..length];
            hasher.update(bytes);
            output.write_all(bytes)?;
        }
        let digest = Sha256Digest::from_bytes(hasher.finalize().into());
        if expected.is_some_and(|approved| approved != digest) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "selected executable bytes no longer match their approved digest",
            ));
        }
        rustix::fs::fchmod(&output, Mode::RUSR | Mode::XUSR)?;
        #[cfg(target_os = "linux")]
        seal::executable(&output, deadline, processes.clock, std::thread::sleep)?;
        Ok(Self { path, file: output })
    }

    fn interpreter(&self) -> io::Result<Option<(PathBuf, Option<OsString>)>> {
        let mut header = [0; super::shebang::LINE_BYTES];
        let mut read = 0;
        while read < header.len() {
            let count = self.file.read_at(&mut header[read..], read as u64)?;
            if count == 0 {
                break;
            }
            read += count;
        }
        let header = &header[..read];
        if !header.starts_with(b"#!") {
            return Ok(None);
        }
        let (program, argument) = super::shebang::interpreter(header)?;
        let interpreter = PathBuf::from(program);
        if !interpreter.is_absolute() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "native script interpreter must be absolute",
            ));
        }
        Ok(Some((interpreter, argument)))
    }
}

/// An absolute path, without symbolic links.
fn absolute(root: &Root, path: &Path) -> io::Result<PathBuf> {
    if !path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a native executable is named by an absolute path",
        ));
    }
    root.resolve(path)
}

/// The bytes of a program, selected once and sealed: what runs is what was
/// measured, even when the file changes afterwards. A `#!` script runs
/// through its interpreter, whose bytes are sealed as well.
pub struct SelectedProgram {
    /// What selected it is what starts it.
    pub(crate) processes: Processes,
    pub(crate) executable: Image,
    pub(crate) script: Option<Image>,
    pub(crate) interpreter_argument: Option<OsString>,
    pub(crate) argument_zero: OsString,
}

impl SelectedProgram {
    /// Select the program at `name`, an absolute path. Its bytes must hash to
    /// `expected` when one is given.
    pub fn select(
        processes: &Processes,
        name: &Path,
        expected: Option<Sha256Digest>,
        deadline: std::time::Instant,
    ) -> io::Result<Self> {
        let selected = Image::copy(
            processes,
            &absolute(&processes.root, name)?,
            expected,
            deadline,
        )?;
        let Some((interpreter, argument)) = selected.interpreter()? else {
            return Ok(Self {
                processes: processes.clone(),
                executable: selected,
                script: None,
                interpreter_argument: None,
                argument_zero: name.as_os_str().to_owned(),
            });
        };
        let executable = Image::copy(
            processes,
            &absolute(&processes.root, &interpreter)?,
            None,
            deadline,
        )?;
        if executable.interpreter()?.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "recursive native script interpreters are not an admitted execution form",
            ));
        }
        Ok(Self {
            processes: processes.clone(),
            executable,
            script: Some(selected),
            interpreter_argument: argument,
            argument_zero: interpreter.into_os_string(),
        })
    }

    /// The arguments before the caller's: `argv[0]`, the interpreter's
    /// argument and the sealed script, for a script.
    pub(crate) fn leading_arguments(&self) -> impl Iterator<Item = &OsStr> + Clone {
        std::iter::once(self.argument_zero.as_os_str())
            .chain(self.interpreter_argument.as_deref())
            .chain(self.script.as_ref().map(|script| script.path.as_os_str()))
    }

    /// The descriptor the child keeps open: the sealed script its
    /// interpreter reads.
    pub(crate) fn inherited(&self) -> Option<RawFd> {
        self.script.as_ref().map(|image| image.file.as_raw_fd())
    }
}
