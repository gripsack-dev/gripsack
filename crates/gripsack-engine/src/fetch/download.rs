//! Spec: docs/spec/store.md
//!
//! Verified-before-unpack (STORE-8). Transport bytes arrive in a seekable
//! source the caller spooled; they are hashed against the digest the lock
//! names, and only then does anything interpret them as an archive. A
//! mismatch leaves the destination untouched.
//!
//! Fetching the bytes (HTTP, `file://`) is an adapter's work: `gripsack-host::net`.

use super::limits::{FetchLimits, Limited};
use super::unpack::{Spool, UnpackError, unpack};
use crate::port::Storage;
use sha2::{Digest, Sha256};
use std::io::{self, Read, Seek, SeekFrom};

#[derive(Debug, thiserror::Error)]
pub enum DownloadError {
    #[error("sha256 mismatch: expected {expected}, got {actual}")]
    HashMismatch { expected: String, actual: String },
    #[error(transparent)]
    Unpack(#[from] UnpackError),
    #[error("io: {0}")]
    Io(io::Error),
}

impl From<io::Error> for DownloadError {
    fn from(error: io::Error) -> Self {
        match UnpackError::from(error) {
            UnpackError::Io(error) => Self::Io(error),
            other => Self::Unpack(other),
        }
    }
}

/// SHA-256 of `source` from its start, as lowercase hex, bounded by `limit` bytes.
pub fn sha256_hex<R: Read + Seek>(source: &mut R, limit: u64) -> io::Result<String> {
    source.seek(SeekFrom::Start(0))?;
    let mut reader = Limited::new(&mut *source, limit, "download");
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
        digest.update(buffer.get(..read).unwrap_or_default());
    }
    source.seek(SeekFrom::Start(0))?;
    Ok(hex::encode(digest.finalize()))
}

/// The file name a URL ends in, or `bin` when it ends in `/`.
pub fn bare_name(url: &str) -> &str {
    url.rsplit('/')
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or("bin")
}

/// Hash `source`; when `expected` is given it must match (else nothing is
/// unpacked); then unpack into `dest`. Returns the digest of the bytes.
pub fn verify_and_unpack<S: Storage, P: Spool, R: Read + Seek>(
    storage: &S,
    dest: &S::Dir,
    spool: &P,
    source: &mut R,
    url: &str,
    expected: Option<&str>,
    limits: FetchLimits,
) -> Result<String, DownloadError> {
    let actual = sha256_hex(source, limits.download_bytes.get())?;
    if let Some(expected) = expected
        && expected != actual
    {
        return Err(DownloadError::HashMismatch {
            expected: expected.into(),
            actual,
        });
    }
    unpack(storage, dest, spool, source, bare_name(url), limits)?;
    Ok(actual)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::port::{MemFs, Name, Permissions};
    use std::io::Cursor;

    struct Memory;
    impl Spool for Memory {
        type File = Cursor<Vec<u8>>;
        fn create(&self) -> io::Result<Self::File> {
            Ok(Cursor::new(Vec::new()))
        }
    }

    fn tarball() -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        let mut header = tar::Header::new_gnu();
        header.set_size(5);
        header.set_mode(0o755);
        header.set_cksum();
        builder
            .append_data(&mut header, "bin/hello", &b"hello"[..])
            .unwrap();
        builder.into_inner().unwrap()
    }

    #[test]
    fn transport_mismatch_never_extracts_payload() {
        let fs = MemFs::new();
        let root = fs.root().unwrap();
        fs.create_dir(&root, &Name::new("out").unwrap(), Permissions::new(0o755))
            .unwrap();
        let out = fs.open_dir(&root, &Name::new("out").unwrap()).unwrap();
        let result = verify_and_unpack(
            &fs,
            &out,
            &Memory,
            &mut Cursor::new(tarball()),
            "https://example.test/hello.tar",
            Some(&"0".repeat(64)),
            FetchLimits::default(),
        );
        assert!(matches!(result, Err(DownloadError::HashMismatch { .. })));
        assert!(fs.read_dir(&out).unwrap().is_empty());
    }

    #[test]
    fn a_matching_digest_unpacks_and_is_returned() {
        let fs = MemFs::new();
        let root = fs.root().unwrap();
        fs.create_dir(&root, &Name::new("out").unwrap(), Permissions::new(0o755))
            .unwrap();
        let out = fs.open_dir(&root, &Name::new("out").unwrap()).unwrap();
        let bytes = tarball();
        let expected = hex::encode(Sha256::digest(&bytes));
        let digest = verify_and_unpack(
            &fs,
            &out,
            &Memory,
            &mut Cursor::new(bytes),
            "https://example.test/hello.tar",
            Some(&expected),
            FetchLimits::default(),
        )
        .unwrap();
        assert_eq!(digest, expected);
        let bin = fs.open_dir(&out, &Name::new("bin").unwrap()).unwrap();
        assert_eq!(
            fs.read(&bin, &Name::new("hello").unwrap()).unwrap(),
            b"hello"
        );
    }

    #[test]
    fn the_download_cap_stops_hashing() {
        let limits = FetchLimits {
            download_bytes: std::num::NonZeroU64::new(8).unwrap(),
            ..FetchLimits::default()
        };
        let error =
            sha256_hex(&mut Cursor::new(vec![0; 64]), limits.download_bytes.get()).unwrap_err();
        assert!(DownloadError::from(error).to_string().contains("cap"));
    }

    #[test]
    fn bare_names_come_from_the_last_segment() {
        assert_eq!(bare_name("https://x.test/a/tool.tar.gz"), "tool.tar.gz");
        assert_eq!(bare_name("https://x.test/a/"), "bin");
    }
}
