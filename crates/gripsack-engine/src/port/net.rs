//! Spec: docs/spec/architecture.md
//!
//! `Net`: one bounded HTTPS `get`. The body is complete when `get` returns:
//! it can be read and sought, so a caller hashes it and then unpacks the same
//! bytes. Nothing but `https` is ever requested, and what a response says
//! about itself is not part of the port: a caller trusts a body only after
//! it has compared its digest.
//!
//! Credentials (docs/spec/store.md, D-0028): the adapter holds the tokens and
//! the engine never sees one. [`Net::tokens`] says which URL prefixes have a
//! token, `fetch::bearer` (the kernel's `mirror::bearer`) picks one for a URL,
//! and `get` takes that index. [`Net::credentials`] is what a diagnostic may
//! say about them: the variable a token came from and the host `GH_HOST`
//! names, never a token.
//! [`NetSettings`] is what a program that reaches the network itself is
//! given: the proxy and the certificates, and by construction no token.

use crate::fetch::bearer::sent;
use gripsack_kernel::mirror::Rule;
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::io::{self, Cursor, Read, Seek};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

/// The bounds of one `get`, retries included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NetLimits {
    /// The most bytes a body may have. A longer one is refused, never cut.
    pub bytes: u64,
    /// The time the whole request may take from now.
    pub time: Duration,
}

#[derive(Debug, thiserror::Error)]
pub enum NetError {
    #[error("only https URLs are requested")]
    NotHttps,
    #[error("the server answered with status {code}")]
    Status {
        code: u16,
        /// The API host of the answering request, never a redirect URL or its query.
        api: Option<String>,
        /// Name only, from the header attached to this hop.
        variable: Option<&'static str>,
    },
    #[error("the body exceeds the {limit} byte limit")]
    TooLarge { limit: u64 },
    #[error("the request did not finish in time")]
    TimedOut,
    /// Anything else: no route, a failed handshake, a broken transfer.
    #[error("{0}")]
    Other(#[source] io::Error),
}

impl NetError {
    /// A response from `url`, which may not be the URL originally requested.
    pub fn response(code: u16, url: &str, variable: Option<&'static str>) -> Self {
        let api = url::Url::parse(url).ok().and_then(|url| {
            let host = url.host_str()?;
            (url.scheme() == "https"
                && url.port().is_none()
                && (host == "api.github.com" || url.path().starts_with("/api/v3/")))
            .then(|| host.to_owned())
        });
        Self::Status {
            code,
            api,
            variable,
        }
    }
}

/// What `GH_HOST` holds: the host the machine's owner bound the Enterprise
/// token to.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum TokenHost {
    /// Not set, or set to nothing.
    #[default]
    Unset,
    /// Set to something that is not a bare host name. Its text is not kept:
    /// it may be a URL with a user and a password.
    NotAHost,
    /// The host it names, in lower case.
    Named(String),
}

/// What an adapter says about the credentials it holds, for a diagnostic
/// (docs/spec/store.md, `NET-6`): names, and by construction no token.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Credentials {
    /// The variable that supplied each token, in the order of
    /// [`Net::tokens`].
    pub variables: Vec<&'static str>,
    /// What `GH_HOST` holds, whether or not a token is set for it.
    pub host: TokenHost,
}

/// One command shares a single client (and its host cooldowns) among lookups.
pub trait Net: Sync {
    /// A whole response body, positioned at its start.
    type Body: Read + Seek + Send;

    /// Request `url`. `token` is an index into [`Net::tokens`], as `bearer`
    /// returned it for this URL, or none. The adapter sends that token only
    /// while its prefix starts the URL being requested: not with a URL the
    /// index does not belong to, and not to a redirect target outside it.
    ///
    /// `mirrors` are the rules `url` was routed through: the adapter asks
    /// each redirect target as the kernel's `mirror::route` routes it
    /// ([`crate::fetch::mirrors::routed`]), and decides the token for the
    /// URL it then requests, so a redirect can lose the token and never
    /// gain it (docs/spec/store.md, "Download mirrors", #566).
    fn get(
        &self,
        url: &str,
        token: Option<usize>,
        mirrors: &[Rule],
        limits: NetLimits,
    ) -> Result<Self::Body, NetError>;

    /// Request `url` as [`Net::get`] does, and ask for the resource's bytes
    /// (`Accept: application/octet-stream`). A GitHub API answers the route
    /// of a release asset with the asset only when it is asked this way, and
    /// with the asset's description otherwise (docs/spec/lock.md, "Another
    /// GitHub"). The token and redirect rules are those of `get`.
    fn get_bytes(
        &self,
        url: &str,
        token: Option<usize>,
        mirrors: &[Rule],
        limits: NetLimits,
    ) -> Result<Self::Body, NetError>;

    /// The URL prefixes this adapter holds a token for. Never a token.
    fn tokens(&self) -> &[String];

    /// Where those tokens came from and what `GH_HOST` holds: what a failed
    /// request says about the token it carried or did not. Never a token.
    fn credentials(&self) -> &Credentials;

    /// SHA-256 computed in-flight while the adapter spooled `body` (`#860`).
    /// `None` tells callers to hash `body` by reading it back.
    fn prehashed_sha256(_body: &Self::Body) -> Option<[u8; 32]> {
        None
    }
}

/// Whether [`NetSettings`] keeps an environment variable: the proxy and the
/// certificate locations (docs/spec/store.md), in both spellings of the
/// proxy names. No variable that holds a token is one of them.
pub fn carries(name: &str) -> bool {
    matches!(
        name,
        "HTTPS_PROXY"
            | "https_proxy"
            | "ALL_PROXY"
            | "all_proxy"
            | "NO_PROXY"
            | "no_proxy"
            | "SSL_CERT_FILE"
            | "SSL_CERT_DIR"
    )
}

/// The network settings of this run, taken once like [`Host`](super::Host):
/// what `git` and the Conda helper need to use the same proxy and the same
/// certificates as `Net`. It cannot hold a token (`NET-3`).
#[derive(Clone, PartialEq, Eq, Default)]
pub struct NetSettings {
    variables: BTreeMap<String, OsString>,
}

impl NetSettings {
    /// Those of `variables` that [`carries`] keeps.
    pub fn new(variables: impl IntoIterator<Item = (OsString, OsString)>) -> Self {
        Self {
            variables: variables
                .into_iter()
                .filter_map(|(name, value)| Some((name.into_string().ok()?, value)))
                .filter(|(name, _)| carries(name))
                .collect(),
        }
    }

    /// The value of a kept variable, when it was set.
    pub fn var(&self, name: &str) -> Option<&OsStr> {
        self.variables.get(name).map(OsString::as_os_str)
    }

    /// Every kept variable, in name order.
    pub fn variables(&self) -> impl Iterator<Item = (&str, &OsStr)> {
        self.variables
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_os_str()))
    }
}

/// Names only: a proxy URL may carry a password.
impl fmt::Debug for NetSettings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.variables.keys()).finish()
    }
}

#[derive(Debug)]
enum Canned {
    Body(Vec<u8>),
    Status(u16),
}

#[derive(Debug, Default)]
struct State {
    requests: Vec<String>,
    /// The requests that carried a token: the URL and the token's index.
    authorized: Vec<(String, usize)>,
    /// Fail the next request once with this error, whatever its URL.
    fail_next: Option<NetError>,
    /// The requests that asked for bytes ([`Net::get_bytes`]).
    bytes: Vec<String>,
}

/// An in-memory [`Net`]: canned answers by URL, a record of every request
/// and one injected failure. A URL nobody canned is a 404. It holds token
/// prefixes and no token, and records which requests would have carried one.
/// It answers no redirect, so the mirror rules a request carries go unused.
#[derive(Debug, Default)]
pub struct MemNet {
    answers: BTreeMap<String, Canned>,
    tokens: Vec<String>,
    credentials: Credentials,
    state: Mutex<State>,
}

impl MemNet {
    pub fn new() -> Self {
        Self::default()
    }

    /// Answer `url` with `body`.
    pub fn serve(mut self, url: &str, body: impl Into<Vec<u8>>) -> Self {
        self.answers
            .insert(url.to_owned(), Canned::Body(body.into()));
        self
    }

    /// Answer `url` with an error status.
    pub fn status(mut self, url: &str, status: u16) -> Self {
        self.answers.insert(url.to_owned(), Canned::Status(status));
        self
    }

    /// Hold a token for the URLs `prefix` starts, as the variable an
    /// adapter reads for that prefix supplies it: `GH_TOKEN` for github.com's
    /// API, `GH_ENTERPRISE_TOKEN` for any other.
    pub fn token(mut self, prefix: &str) -> Self {
        self.tokens.push(prefix.to_owned());
        self.credentials
            .variables
            .push(if prefix == "https://api.github.com/" {
                "GH_TOKEN"
            } else {
                "GH_ENTERPRISE_TOKEN"
            });
        self
    }

    /// Say that `GH_HOST` holds `host`.
    pub fn gh_host(mut self, host: TokenHost) -> Self {
        self.credentials.host = host;
        self
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    /// The requests that carried a token, in order: the URL and the index of
    /// the token.
    pub fn authorized(&self) -> Vec<(String, usize)> {
        self.lock().authorized.clone()
    }

    /// Fail the next `get` once with `error`.
    pub fn fail_next(&self, error: NetError) {
        self.lock().fail_next = Some(error);
    }

    /// The URL of every `get` and `get_bytes` so far, in order, refused and
    /// failed ones included.
    pub fn requests(&self) -> Vec<String> {
        self.lock().requests.clone()
    }

    /// The URL of every `get_bytes` so far, in order.
    pub fn asked_for_bytes(&self) -> Vec<String> {
        self.lock().bytes.clone()
    }
}

impl Net for MemNet {
    type Body = Cursor<Vec<u8>>;

    fn get(
        &self,
        url: &str,
        token: Option<usize>,
        _mirrors: &[Rule],
        limits: NetLimits,
    ) -> Result<Self::Body, NetError> {
        let mut state = self.lock();
        state.requests.push(url.to_owned());
        if !url.starts_with("https://") {
            return Err(NetError::NotHttps);
        }
        let attached = sent(url, token, &self.tokens);
        if let Some(index) = attached {
            state.authorized.push((url.to_owned(), index));
        }
        if let Some(error) = state.fail_next.take() {
            return Err(error);
        }
        if limits.time.is_zero() {
            return Err(NetError::TimedOut);
        }
        let refusal = |code| {
            let variable = attached.and_then(|index| self.credentials.variables.get(index));
            NetError::response(code, url, variable.copied())
        };
        match self.answers.get(url) {
            Some(Canned::Body(body)) if body.len() as u64 > limits.bytes => {
                Err(NetError::TooLarge {
                    limit: limits.bytes,
                })
            }
            Some(Canned::Body(body)) => Ok(Cursor::new(body.clone())),
            Some(Canned::Status(code)) => Err(refusal(*code)),
            None => Err(refusal(404)),
        }
    }

    fn get_bytes(
        &self,
        url: &str,
        token: Option<usize>,
        mirrors: &[Rule],
        limits: NetLimits,
    ) -> Result<Self::Body, NetError> {
        self.lock().bytes.push(url.to_owned());
        self.get(url, token, mirrors, limits)
    }

    fn tokens(&self) -> &[String] {
        &self.tokens
    }

    fn credentials(&self) -> &Credentials {
        &self.credentials
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: NetLimits = NetLimits {
        bytes: 16,
        time: Duration::from_secs(1),
    };

    #[test]
    fn an_injected_failure_is_reported_once_and_every_request_is_recorded() {
        let net = MemNet::new().serve("https://h.test/a", "a");
        net.fail_next(NetError::response(503, "https://h.test/a", None));
        assert!(matches!(
            net.get("https://h.test/a", None, &[], LIMITS),
            Err(NetError::Status { code: 503, .. })
        ));
        net.get("https://h.test/a", None, &[], LIMITS).unwrap();
        assert!(matches!(
            net.get("https://h.test/b", None, &[], LIMITS),
            Err(NetError::Status { code: 404, .. })
        ));
        assert_eq!(
            net.requests(),
            ["https://h.test/a", "https://h.test/a", "https://h.test/b"]
        );
    }

    // claim: NET-2
    #[test]
    fn a_token_is_sent_only_where_its_prefix_starts_the_url() {
        let api = "https://api.github.com/";
        let ghe = "https://ghe.corp.example/api/v3/";
        let net = MemNet::new().token(api).token(ghe);
        assert_eq!(net.tokens(), [api, ghe]);
        for (url, token) in [
            ("https://api.github.com/repos/o/r/releases", Some(0)),
            (
                "https://ghe.corp.example/api/v3/repos/o/r/releases",
                Some(1),
            ),
            // No token was named.
            ("https://api.github.com/repos/o/r/tags", None),
            // The index of a token that is not this URL's.
            ("https://api.github.com/repos/o/r", Some(1)),
            ("https://ghe.corp.example/api/v3/repos", Some(0)),
            ("https://github.com/o/r/releases/download/v1/a", Some(0)),
            (
                "https://ghe.corp.example/o/r/releases/download/v1/a",
                Some(1),
            ),
            ("https://mirror.corp.example/a", Some(0)),
            ("https://api.github.com/repos", Some(7)),
        ] {
            let _ = net.get(url, token, &[], LIMITS);
        }
        assert_eq!(
            net.authorized(),
            [
                ("https://api.github.com/repos/o/r/releases".to_owned(), 0),
                (
                    "https://ghe.corp.example/api/v3/repos/o/r/releases".to_owned(),
                    1
                ),
            ]
        );
        assert_eq!(net.requests().len(), 9);
    }

    // claim: NET-3
    #[test]
    fn the_settings_keep_the_proxy_and_the_certificates_and_no_token() {
        let settings = NetSettings::new(
            [
                ("HTTPS_PROXY", "http://user:canary@proxy.corp.example:3128"),
                ("no_proxy", ".corp.example"),
                ("SSL_CERT_FILE", "/etc/corp/ca.pem"),
                ("HTTP_PROXY", "http://proxy.corp.example:3128"),
                ("GH_TOKEN", "canary"),
                ("GITHUB_TOKEN", "canary"),
                ("GH_ENTERPRISE_TOKEN", "canary"),
                ("GITHUB_ENTERPRISE_TOKEN", "canary"),
                ("GH_HOST", "ghe.corp.example"),
                ("NODE_EXTRA_CA_CERTS", "/etc/corp/node.pem"),
            ]
            .map(|(name, value)| (name.into(), value.into())),
        );
        let names: Vec<&str> = settings.variables().map(|(name, _)| name).collect();
        assert_eq!(names, ["HTTPS_PROXY", "SSL_CERT_FILE", "no_proxy"]);
        assert_eq!(
            settings.var("SSL_CERT_FILE"),
            Some(OsStr::new("/etc/corp/ca.pem"))
        );
        assert!(!format!("{settings:?}").contains("canary"));
    }
}
