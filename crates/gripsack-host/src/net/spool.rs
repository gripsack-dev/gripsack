//! Spec: docs/spec/store.md
//!
//! The hashing download and the unlinked temporary file behind `Spool`:
//! fixed-buffer streams, never payload-sized Vecs. The byte cap is the
//! engine's `Limited`.

use gripsack_engine::fetch::limits::Limited;
use sha2::{Digest, Sha256};
use std::io::{self, Read, Write};

/// SHA-256 of transport bytes, lowercase hex.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadHash(String);

impl DownloadHash {
    pub fn parse(value: &str) -> io::Result<Self> {
        if value.len() != 64
            || !value
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "download hash must be 64 lowercase hexadecimal digits",
            ));
        }
        Ok(Self(value.to_owned()))
    }

    pub fn finish(hasher: Sha256) -> Self {
        use std::fmt::Write;
        let mut value = String::with_capacity(64);
        for byte in hasher.finalize() {
            write!(&mut value, "{byte:02x}").expect("writing a string");
        }
        Self(value)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for DownloadHash {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl From<DownloadHash> for String {
    fn from(hash: DownloadHash) -> Self {
        hash.0
    }
}

pub struct Download {
    pub file: tempfile::NamedTempFile,
    pub hash: DownloadHash,
}

pub fn download(reader: impl Read, limit: u64) -> io::Result<Download> {
    let mut file = tempfile::Builder::new()
        .prefix("grip-download-")
        .tempfile()?;
    let hash = copy_hashed(reader, file.as_file_mut(), limit)?;
    Ok(Download { file, hash })
}

pub fn copy_hashed(
    reader: impl Read,
    mut output: impl Write,
    limit: u64,
) -> io::Result<DownloadHash> {
    let mut reader = Limited::new(reader, limit, "download");
    let mut digest = Sha256::new();
    let mut buffer = [0; 64 * 1024];
    loop {
        let read = match reader.read(&mut buffer) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
        output.write_all(&buffer[..read])?;
    }
    Ok(DownloadHash::finish(digest))
}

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
