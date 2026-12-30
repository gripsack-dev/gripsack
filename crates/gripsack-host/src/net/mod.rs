//! Spec: docs/spec/store.md
//!
//! Bounded HTTPS (rustls only) and the spool.
//!
//! Carried from `gripsack-fetch` (0.63): the HTTP client with its retry
//! budget and proxy policy, and the spool. [`RealNet`] is the `Net` port over
//! it. [`NetEnv`] is the one place the network's settings and credentials are
//! read from the environment (docs/spec/store.md, "Credentials and the
//! network's settings").

pub mod http;
pub mod spool;

use gripsack_engine::port::NetSettings;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io;

pub use http::{HttpFailure, HttpFailureKind, RealNet, RetryStopReason};

/// A snapshot of the environment variables the network reads: the proxy,
/// the certificate locations and the tokens. The adapter takes it once;
/// nothing here reads the process environment after that. It holds secrets,
/// so it prints names only and hands the engine [`NetEnv::settings`], which
/// cannot hold a token.
#[derive(Default, Clone)]
pub struct NetEnv {
    values: BTreeMap<String, OsString>,
}

/// Names only: a token and a proxy password are values.
impl std::fmt::Debug for NetEnv {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_set().entries(self.values.keys()).finish()
    }
}

impl NetEnv {
    /// The variables of this process that the network consults, and no
    /// other: not `HTTP_PROXY` (nothing but `https` is requested) and not
    /// another tool's certificate variable.
    pub fn capture(environment: &crate::authority::Environment) -> Self {
        const NAMES: &[&str] = &[
            "HTTPS_PROXY",
            "https_proxy",
            "ALL_PROXY",
            "all_proxy",
            "NO_PROXY",
            "no_proxy",
            "SSL_CERT_FILE",
            "SSL_CERT_DIR",
            "GH_TOKEN",
            "GITHUB_TOKEN",
            "GH_ENTERPRISE_TOKEN",
            "GITHUB_ENTERPRISE_TOKEN",
            "GH_HOST",
        ];
        Self::from_pairs(
            NAMES
                .iter()
                .filter_map(|name| Some(((*name).to_owned(), environment.var(name)?.to_owned()))),
        )
    }

    pub fn from_pairs(pairs: impl IntoIterator<Item = (String, OsString)>) -> Self {
        Self {
            values: pairs.into_iter().collect(),
        }
    }

    /// What `git` and the Conda helper are given: the proxy and the
    /// certificate locations. The type keeps no token.
    pub fn settings(&self) -> NetSettings {
        NetSettings::new(
            self.values
                .iter()
                .map(|(name, value)| (name.into(), value.clone())),
        )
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
    #[error("{what} exceeds the {limit} byte cap: refusing to truncate silently")]
    PayloadTooLarge { what: String, limit: u64 },
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        let inner = error.get_ref();
        if let Some(limit) = inner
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

#[cfg(test)]
mod tests {
    use super::*;

    // claim: NET-4
    #[test]
    fn the_snapshot_prints_no_value_and_its_settings_hold_no_token() {
        let env = NetEnv::from_pairs(
            [
                ("GH_TOKEN", "canary-public"),
                ("GH_ENTERPRISE_TOKEN", "canary-enterprise"),
                ("GH_HOST", "ghe.corp.example"),
                (
                    "HTTPS_PROXY",
                    "http://user:canary-proxy@proxy.corp.example:3128",
                ),
                ("SSL_CERT_FILE", "/etc/corp/ca.pem"),
            ]
            .map(|(name, value)| (name.to_owned(), value.into())),
        );
        let printed = format!("{env:?} {:?}", env.settings());
        assert!(!printed.contains("canary"), "{printed}");
        let settings = env.settings();
        let names: Vec<&str> = settings.variables().map(|(name, _)| name).collect();
        assert_eq!(names, ["HTTPS_PROXY", "SSL_CERT_FILE"]);
    }
}
