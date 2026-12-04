//! Spec: docs/spec/store.md
//!
//! Bounded HTTPS (rustls only), the byte limits and the download spool.
//!
//! Carried from `gripsack-fetch` (0.63): the HTTP client with its credential
//! routing, retry budget and proxy policy, the spool and the limits. Not
//! carried: the per-URL rate limiter (`throttle`) and `FetchContext`; the
//! `Net` port that fronts this module is #501.

pub mod budget;
pub mod http;
pub mod limits;
pub mod spool;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io;

pub use http::{HttpFailure, HttpFailureKind, RetryStopReason};
pub use spool::DownloadHash;

/// A snapshot of the environment variables the HTTP client reads (proxy,
/// certificate locations). The adapter takes it once; nothing here reads the
/// process environment after that.
#[derive(Debug, Default, Clone)]
pub struct NetEnv {
    values: BTreeMap<String, OsString>,
}

impl NetEnv {
    /// The variables of this process that the client consults.
    pub fn capture() -> Self {
        const NAMES: &[&str] = &[
            "ALL_PROXY",
            "all_proxy",
            "HTTPS_PROXY",
            "https_proxy",
            "HTTP_PROXY",
            "http_proxy",
            "NO_PROXY",
            "no_proxy",
            "SSL_CERT_FILE",
            "SSL_CERT_DIR",
        ];
        Self::from_pairs(
            NAMES
                .iter()
                .filter_map(|name| Some((name.to_string(), std::env::var_os(name)?))),
        )
    }

    pub fn from_pairs(pairs: impl IntoIterator<Item = (String, OsString)>) -> Self {
        Self {
            values: pairs.into_iter().collect(),
        }
    }

    pub(crate) fn var(&self, name: &str) -> Option<String> {
        self.values
            .get(name)
            .and_then(|value| value.to_str())
            .map(str::to_owned)
    }

    pub(crate) fn var_os(&self, name: &str) -> Option<OsString> {
        self.values.get(name).cloned()
    }
}

/// Why a bounded transfer failed.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("io: {0}")]
    Io(io::Error),
    #[error(transparent)]
    Http(Box<HttpFailure>),
    #[error("sha256 mismatch for {}: expected {expected}, got {actual}", http::safe_location(.url))]
    HashMismatch {
        url: String,
        expected: String,
        actual: String,
    },
    #[error("{what} exceeds the {limit} byte cap: refusing to truncate silently")]
    PayloadTooLarge { what: String, limit: u64 },
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        let inner = error.get_ref();
        if let Some(limit) = inner.and_then(|inner| inner.downcast_ref::<spool::LimitExceeded>()) {
            Self::PayloadTooLarge {
                what: limit.what.into(),
                limit: limit.limit,
            }
        } else if let Some(limit) = inner
            .and_then(|inner| inner.downcast_ref::<gripsack_engine::fetch::limits::LimitExceeded>())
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

impl From<HttpFailure> for Error {
    fn from(error: HttpFailure) -> Self {
        Self::Http(Box::new(error))
    }
}

impl Error {
    pub fn http_status(&self) -> Option<u16> {
        match self {
            Self::Http(error) => error.status(),
            _ => None,
        }
    }
}
