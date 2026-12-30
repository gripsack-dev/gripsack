//! Spec: docs/spec/store.md
//!
//! Why a download did not become a tree: what the store is told when
//! `fetch::unpack` refuses one.

use std::io;

#[derive(Debug, thiserror::Error)]
pub enum UnpackError {
    #[error("io: {0}")]
    Io(io::Error),
    #[error("{what} exceeds the {limit} byte cap — refusing to truncate silently")]
    PayloadTooLarge { what: String, limit: u64 },
    #[error("payload exceeds the {limit} entry cap")]
    TooManyEntries { limit: usize },
    #[error("refusing archive entry {entry:?}: {reason}")]
    UnsafeArchive {
        entry: std::path::PathBuf,
        reason: &'static str,
    },
    #[error("zip extract: {0}")]
    Zip(#[from] ::zip::result::ZipError),
    #[error("unsupported fetch: {0}")]
    Unsupported(String),
}

impl From<io::Error> for UnpackError {
    fn from(error: io::Error) -> Self {
        if let Some(limit) = error
            .get_ref()
            .and_then(|inner| inner.downcast_ref::<LimitExceeded>())
        {
            Self::PayloadTooLarge {
                what: limit.what.into(),
                limit: limit.limit,
            }
        } else {
            Self::Io(error)
        }
    }
}

/// The cause carried inside an `io::Error` when a `fetch::limits::Limited` reader hits its cap.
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
