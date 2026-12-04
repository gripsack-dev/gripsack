//! Spec: docs/spec/store.md
//!
//! The store: `store/HEX64` under the state directory, one immutable object
//! per digest. [`open_home`] opens the state directory and keeps it private,
//! [`object`] stages, seals and publishes, [`tree`] is the one identity
//! function. `fetch` brings a download in through them.
pub mod object;
pub mod tree;

use crate::fetch::unpack::UnpackError;
use crate::port::{Fs, Name, NetError, Permissions};
use sha2::Digest as _;
use std::fmt;
use std::io;

/// A SHA-256: of a download's bytes, of a file's bytes, or a tree digest.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Sha256([u8; 32]);

impl Sha256 {
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    pub fn of(bytes: &[u8]) -> Self {
        Self(sha2::Sha256::digest(bytes).into())
    }

    /// From the 64 lowercase hexadecimal digits a lock holds.
    pub fn from_hex(text: &str) -> Option<Self> {
        let lowercase = text
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
        let mut bytes = [0; 32];
        hex::decode_to_slice(text, &mut bytes).ok()?;
        lowercase.then_some(Self(bytes))
    }

    /// The name of the object under `store/`.
    pub fn name(&self) -> io::Result<Name> {
        Ok(Name::new(self.to_string())?)
    }
}

impl fmt::Display for Sha256 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex::encode(self.0))
    }
}

impl fmt::Debug for Sha256 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// Why bytes did not reach the store. [`StoreError::code`] is the
/// diagnostic's code in docs/spec/cli.md.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("{url} has sha256 {actual}, and the lock names {expected}")]
    DownloadDigest {
        url: String,
        expected: Sha256,
        actual: Sha256,
    },
    #[error("the unpacked tree is {actual}, and the lock names {expected}")]
    TreeDigest { expected: Sha256, actual: Sha256 },
    #[error(transparent)]
    Unpack(UnpackError),
    #[error("{url}: {source}")]
    Download {
        url: String,
        #[source]
        source: NetError,
    },
    #[error("the state directory has mode {mode}, open to group or others: chmod 700 it")]
    HomeNotPrivate { mode: Permissions },
    #[error("io: {0}")]
    Io(#[from] io::Error),
}

impl StoreError {
    pub fn code(&self) -> Option<&'static str> {
        match self {
            Self::DownloadDigest { .. } => Some("E0301"),
            Self::TreeDigest { .. } => Some("E0302"),
            Self::Unpack(UnpackError::UnsafeArchive { .. }) => Some("E0303"),
            Self::Unpack(
                UnpackError::PayloadTooLarge { .. } | UnpackError::TooManyEntries { .. },
            ) => Some("E0304"),
            Self::Download { .. } => Some("E0305"),
            Self::Unpack(UnpackError::Zip(_) | UnpackError::Unsupported(_)) => Some("E0306"),
            Self::HomeNotPrivate { .. } => Some("E0509"),
            Self::Unpack(UnpackError::Io(_)) | Self::Io(_) => None,
        }
    }
}

impl From<UnpackError> for StoreError {
    fn from(error: UnpackError) -> Self {
        match error {
            UnpackError::Io(error) => Self::Io(error),
            other => Self::Unpack(other),
        }
    }
}

/// Only its owner enters: the state directory and what is made in it.
const PRIVATE: Permissions = Permissions::new(0o700);

/// The state directory, opened: its `store/` and its `staging/`, pinned.
/// Both are in one directory, so publishing is a rename within one
/// filesystem (A1).
#[derive(Debug)]
pub struct Home<D> {
    store: D,
    staging: D,
}

impl<D> Home<D> {
    /// `store/`, to read what was published.
    pub fn store(&self) -> &D {
        &self.store
    }

    /// `staging/`: what is not yet an object, and what a crash left.
    pub fn staging(&self) -> &D {
        &self.staging
    }
}

/// Open the state directory `name` of `parent`, making it and its `store/`
/// and `staging/` when they are missing, each `0700` under any umask. One
/// that group or others can read, write or enter is refused: the store
/// keeps displaced files `0444`, and only this directory hides them.
// claim: STORE-11
pub fn open_home<F: Fs>(fs: &F, parent: &F::Dir, name: &Name) -> Result<Home<F::Dir>, StoreError> {
    let home = private_dir(fs, parent, name)?;
    let mode = fs.metadata(parent, name)?.permissions;
    if mode.bits() & 0o077 != 0 {
        return Err(StoreError::HomeNotPrivate { mode });
    }
    Ok(Home {
        store: state_dir(fs, &home, "store")?,
        staging: state_dir(fs, &home, "staging")?,
    })
}

fn state_dir<F: Fs>(fs: &F, home: &F::Dir, name: &str) -> io::Result<F::Dir> {
    private_dir(fs, home, &Name::new(name)?)
}

/// The directory `name` of `parent`; made private and durable when nothing
/// was there.
pub(crate) fn private_dir<F: Fs>(fs: &F, parent: &F::Dir, name: &Name) -> io::Result<F::Dir> {
    match fs.create_dir(parent, name, PRIVATE) {
        Ok(()) => {
            let dir = fs.open_dir(parent, name)?;
            fs.set_dir_mode(&dir, PRIVATE)?;
            fs.sync_dir(&dir)?;
            fs.sync_dir(parent)?;
            Ok(dir)
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => fs.open_dir(parent, name),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_digest_reads_only_the_form_it_prints() {
        let digest = Sha256::of(b"gripsack");
        let text = digest.to_string();
        assert_eq!(text.len(), 64);
        assert_eq!(Sha256::from_hex(&text), Some(digest));
        assert_eq!(Sha256::from_hex(&text.to_uppercase()), None);
        assert_eq!(Sha256::from_hex(&text[1..]), None);
        assert_eq!(Sha256::from_hex(&format!("{text}0")), None);
    }
}
