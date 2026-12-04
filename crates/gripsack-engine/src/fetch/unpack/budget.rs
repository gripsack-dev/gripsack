//! Spec: docs/spec/store.md

use super::UnpackError;
use crate::fetch::limits::FetchLimits;
use std::io::Read;

/// Entry and byte accounting for one unpack. Dropped with the filesystem-tree
/// copy helpers of 0.63 (`copy_tree_filtered`, `clone_immutable_tree`,
/// `validate_tree`): the store (#506) hashes and seals trees; unpacking only
/// ever writes archive entries.
pub(super) struct Budget {
    limits: FetchLimits,
    entries: usize,
    bytes: u64,
}

impl Budget {
    pub(super) fn new(limits: FetchLimits) -> Self {
        Self {
            limits,
            entries: 0,
            bytes: 0,
        }
    }

    pub(super) fn entry(&mut self) -> Result<(), UnpackError> {
        if self.entries == self.limits.archive_entries.get() {
            return Err(UnpackError::TooManyEntries {
                limit: self.limits.archive_entries.get(),
            });
        }
        self.entries = self.entries.saturating_add(1);
        Ok(())
    }

    pub(super) fn bytes(&mut self, bytes: u64) -> Result<(), UnpackError> {
        self.bytes = self
            .bytes
            .checked_add(bytes)
            .filter(|sum| *sum <= self.limits.expanded_bytes.get())
            .ok_or_else(|| UnpackError::PayloadTooLarge {
                what: "expanded payload".into(),
                limit: self.limits.expanded_bytes.get(),
            })?;
        Ok(())
    }

    /// Copy `input` through `sink` in fixed-size parts, charging every byte.
    pub(super) fn copy(
        &mut self,
        mut input: impl Read,
        mut sink: impl FnMut(&[u8]) -> Result<(), UnpackError>,
    ) -> Result<u64, UnpackError> {
        let mut buffer = [0; 64 * 1024];
        let mut copied = 0u64;
        loop {
            let read = match input.read(&mut buffer) {
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                result => result?,
            };
            if read == 0 {
                break;
            }
            self.bytes(read as u64)?;
            copied = copied.saturating_add(read as u64);
            sink(buffer.get(..read).unwrap_or_default())?;
        }
        Ok(copied)
    }
}
