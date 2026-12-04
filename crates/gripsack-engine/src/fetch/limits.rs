//! Spec: docs/spec/store.md
//!
//! Bounds on acquisition: bytes, entries and decoder memory, and the fixed-buffer
//! reader that enforces a byte cap on decoder output. The host re-exports
//! `FetchLimits` from `gripsack_host::net`.

use std::io::{self, Read};
use std::num::{NonZeroU64, NonZeroUsize};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FetchLimits {
    pub concurrent: NonZeroUsize,
    pub download_bytes: NonZeroU64,
    pub expanded_bytes: NonZeroU64,
    pub archive_entries: NonZeroUsize,
    pub decoder_bytes: NonZeroU64,
}

impl Default for FetchLimits {
    fn default() -> Self {
        Self {
            concurrent: NonZeroUsize::MIN.saturating_add(1),
            download_bytes: NonZeroU64::new(512 * 1024 * 1024).unwrap_or(NonZeroU64::MIN),
            expanded_bytes: NonZeroU64::new(4 * 1024 * 1024 * 1024).unwrap_or(NonZeroU64::MIN),
            archive_entries: NonZeroUsize::new(100_000).unwrap_or(NonZeroUsize::MIN),
            decoder_bytes: NonZeroU64::new(128 * 1024 * 1024).unwrap_or(NonZeroU64::MIN),
        }
    }
}

/// The cause carried inside an `io::Error` when a [`Limited`] reader hits its cap.
#[derive(Debug)]
pub struct LimitExceeded {
    pub what: &'static str,
    pub limit: u64,
}

impl std::fmt::Display for LimitExceeded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} exceeds the {} byte cap", self.what, self.limit)
    }
}

impl std::error::Error for LimitExceeded {}

/// A reader that fails, rather than truncates, once `limit` bytes were read and more remain.
pub struct Limited<R> {
    reader: R,
    remaining: u64,
    limit: u64,
    what: &'static str,
}

impl<R> Limited<R> {
    pub fn new(reader: R, limit: u64, what: &'static str) -> Self {
        Self {
            reader,
            remaining: limit,
            limit,
            what,
        }
    }
}

impl<R: Read> Read for Limited<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        if self.remaining == 0 {
            let mut probe = [0];
            return match self.reader.read(&mut probe)? {
                0 => Ok(0),
                _ => Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    LimitExceeded {
                        what: self.what,
                        limit: self.limit,
                    },
                )),
            };
        }
        let max = usize::try_from(self.remaining).map_or(buffer.len(), |r| r.min(buffer.len()));
        let slice = buffer.get_mut(..max).unwrap_or_default();
        let read = self.reader.read(slice)?;
        self.remaining = self.remaining.saturating_sub(read as u64);
        Ok(read)
    }
}
