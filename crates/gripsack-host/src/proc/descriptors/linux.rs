//! Spec: docs/spec/env.md
//!
//! Allocation-free pre_exec fallback when close_range(CLOEXEC) is unavailable.
//! Enumerate the CHILD's live descriptor table, not a racy pre-fork parent
//! snapshot or a potentially lowered RLIMIT_NOFILE. The getdents64 ABI is from
//! Linux getdents(2); no directory-library allocator runs after fork.
use std::io;

#[repr(C)]
struct LinuxDirent64 {
    _inode: u64,
    _offset: i64,
    record_bytes: u16,
    _entry_type: u8,
    name: [u8; 0],
}

struct Directory(libc::c_int);
impl Drop for Directory {
    fn drop(&mut self) {
        // SAFETY: this child owns the descriptor returned by open below.
        unsafe {
            libc::close(self.0);
        }
    }
}

pub(super) fn mark_all_cloexec() -> io::Result<()> {
    let directory = open_descriptor_table()?;
    let mut buffer = [0_u8; 8192];
    loop {
        let count = read_records(&directory, &mut buffer)?;
        if count == 0 {
            return Ok(());
        }
        let mut position = 0;
        while position < count {
            let (length, name) = first_record(&buffer[position..count])?;
            if name != b"." && name != b".." {
                let descriptor = descriptor_number(name)?;
                if descriptor >= 3 {
                    mark_cloexec(descriptor)?;
                }
            }
            position += length;
        }
    }
}

/// `/proc/self/fd` of this process.
fn open_descriptor_table() -> io::Result<Directory> {
    // SAFETY: fixed terminated path; open is async-signal-safe. Opening here,
    // after fork, binds /proc/self to the child rather than the live parent.
    let fd = unsafe {
        libc::open(
            c"/proc/self/fd".as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(Directory(fd))
}

/// The next records of `directory` into `buffer`: their length, 0 at the end.
fn read_records(directory: &Directory, buffer: &mut [u8]) -> io::Result<usize> {
    loop {
        // SAFETY: a live directory descriptor and a valid fixed writable buffer;
        // getdents64 copies at most the supplied buffer size.
        let count = unsafe {
            libc::syscall(
                libc::SYS_getdents64,
                directory.0,
                buffer.as_mut_ptr(),
                buffer.len(),
            )
        };
        if count < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(error);
        }
        let count = count as usize;
        if count > buffer.len() {
            return Err(invalid());
        }
        return Ok(count);
    }
}

/// The length and the name of the record `remaining` starts with.
fn first_record(remaining: &[u8]) -> io::Result<(usize, &[u8])> {
    let name_offset = std::mem::offset_of!(LinuxDirent64, name);
    let size_offset = std::mem::offset_of!(LinuxDirent64, record_bytes);
    if remaining.len() <= name_offset {
        return Err(invalid());
    }
    let length = u16::from_ne_bytes([remaining[size_offset], remaining[size_offset + 1]]) as usize;
    if length <= name_offset || length > remaining.len() {
        return Err(invalid());
    }
    let name = &remaining[name_offset..length];
    let end = name
        .iter()
        .position(|&byte| byte == 0)
        .ok_or_else(invalid)?;
    Ok((length, &name[..end]))
}

/// The number a name of the table spells.
fn descriptor_number(name: &[u8]) -> io::Result<i32> {
    if name.is_empty() {
        return Err(invalid());
    }
    let mut descriptor = 0_i32;
    for &byte in name {
        if !byte.is_ascii_digit() {
            return Err(invalid());
        }
        descriptor = descriptor
            .checked_mul(10)
            .and_then(|value| value.checked_add(i32::from(byte - b'0')))
            .ok_or_else(invalid)?;
    }
    Ok(descriptor)
}

/// Marks `descriptor` close-on-exec, if it is still open.
fn mark_cloexec(descriptor: i32) -> io::Result<()> {
    // SAFETY: only descriptor flags are changed; enumeration is
    // stable because the forked child has no competing thread.
    let flags = unsafe { libc::fcntl(descriptor, libc::F_GETFD) };
    if flags < 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::EBADF) {
            return Err(error);
        }
        return Ok(());
    }
    // SAFETY: as above; F_SETFD only adds FD_CLOEXEC to the flags just read.
    let set = unsafe { libc::fcntl(descriptor, libc::F_SETFD, flags | libc::FD_CLOEXEC) };
    if set < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn invalid() -> io::Error {
    io::Error::from_raw_os_error(libc::EIO)
}
