//! Spec: docs/spec/store.md
//!
//! Fixed-buffer streams and private seekable spools, never payload-sized Vecs.

use super::Error;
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
        let max = self.remaining.min(buffer.len() as u64) as usize;
        let read = self.reader.read(&mut buffer[..max])?;
        self.remaining -= read as u64;
        Ok(read)
    }
}

pub struct Download {
    pub file: tempfile::NamedTempFile,
    pub hash: DownloadHash,
}

/// A caller's absolute operation deadline also applies to local tool mirrors.
pub struct DeadlineReader<R> {
    pub reader: R,
    pub deadline: std::time::Instant,
}
impl<R: Read> Read for DeadlineReader<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if std::time::Instant::now() >= self.deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "tool acquisition deadline expired",
            ));
        }
        let count = self.reader.read(buffer)?;
        if std::time::Instant::now() >= self.deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "tool acquisition deadline expired",
            ));
        }
        Ok(count)
    }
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

pub fn expanded_spool(reader: impl Read, limit: u64) -> Result<tempfile::NamedTempFile, Error> {
    let mut input = Limited::new(reader, limit, "expanded payload");
    let mut file = tempfile::Builder::new()
        .prefix("grip-expanded-")
        .tempfile()?;
    io::copy(&mut input, file.as_file_mut())?;
    Ok(file)
}

/// The engine's scratch space for expanded payloads: an unlinked temporary
/// file, so nothing outlives the process.
#[derive(Debug, Default, Clone, Copy)]
pub struct TempSpool;

impl gripsack_engine::fetch::unpack::Spool for TempSpool {
    type File = std::fs::File;

    fn create(&self) -> io::Result<Self::File> {
        tempfile::tempfile()
    }
}
