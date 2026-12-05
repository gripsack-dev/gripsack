//! Spec: docs/spec/store.md
//!
//! The unlinked temporary file behind `Spool`.

use std::io;

/// The engine's scratch space for expanded payloads: an unlinked temporary
/// file, so nothing outlives the process.
#[derive(Debug, Default, Clone, Copy)]
pub struct TempSpool;

impl gripsack_engine::port::Spool for TempSpool {
    type File = std::fs::File;

    fn create(&self) -> io::Result<Self::File> {
        tempfile::tempfile()
    }
}
