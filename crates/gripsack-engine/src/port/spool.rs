//! Spec: docs/spec/architecture.md
//!
//! `Spool`: scratch space that can be read, written and sought, and has no
//! name. The unpacker streams decoder output into one, because that output's
//! size is not known beforehand and must not become RAM. The host's is an
//! unlinked temporary file; [`MemSpool`] is the fake.

use super::errno::Errno;
use std::io::{self, Cursor, Read, Seek, SeekFrom, Write};
use std::sync::{Mutex, MutexGuard};

pub trait Spool: Sync {
    type File: Read + Write + Seek;

    /// A new, empty scratch file positioned at its start. It is gone when
    /// the handle is dropped.
    fn create(&self) -> io::Result<Self::File>;
}

#[derive(Debug, Default)]
struct Faults {
    /// Fail the next `create` once.
    fail_create: Option<Errno>,
    /// The most bytes one file may hold; a write past it is `ENOSPC`.
    capacity: Option<u64>,
}

/// An in-memory [`Spool`] with injected faults: a refused `create` and a
/// full disk.
#[derive(Debug, Default)]
pub struct MemSpool {
    faults: Mutex<Faults>,
}

impl MemSpool {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, Faults> {
        self.faults
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    /// Fail the next `create` once with `errno`.
    pub fn fail_next_create(&self, errno: Errno) {
        self.lock().fail_create = Some(errno);
    }

    /// Files created from now on hold at most `bytes`; a write that would
    /// grow one past it fails with `ENOSPC` and writes nothing.
    pub fn capacity(&self, bytes: u64) {
        self.lock().capacity = Some(bytes);
    }
}

#[derive(Debug)]
pub struct MemSpoolFile {
    bytes: Cursor<Vec<u8>>,
    capacity: Option<u64>,
}

impl Spool for MemSpool {
    type File = MemSpoolFile;

    fn create(&self) -> io::Result<MemSpoolFile> {
        let mut faults = self.lock();
        if let Some(errno) = faults.fail_create.take() {
            return Err(errno.into());
        }
        Ok(MemSpoolFile {
            bytes: Cursor::new(Vec::new()),
            capacity: faults.capacity,
        })
    }
}

impl Read for MemSpoolFile {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.bytes.read(buffer)
    }
}

impl Write for MemSpoolFile {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        let end = self.bytes.position().saturating_add(buffer.len() as u64);
        if self.capacity.is_some_and(|capacity| end > capacity) {
            return Err(Errno::NOSPC.into());
        }
        self.bytes.write(buffer)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Seek for MemSpoolFile {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.bytes.seek(position)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refused_create_fails_once() {
        let spool = MemSpool::new();
        spool.fail_next_create(Errno::IO);
        let error = spool.create().unwrap_err();
        assert_eq!(error.raw_os_error(), Some(Errno::IO.raw_os_error()));
        spool.create().unwrap();
    }

    #[test]
    fn a_full_spool_refuses_the_write_that_crosses_its_capacity() {
        let spool = MemSpool::new();
        spool.capacity(4);
        let mut file = spool.create().unwrap();
        file.write_all(b"abcd").unwrap();
        let error = file.write_all(b"e").unwrap_err();
        assert_eq!(error.raw_os_error(), Some(Errno::NOSPC.raw_os_error()));
        file.seek(SeekFrom::Start(0)).unwrap();
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, b"abcd");
    }
}
