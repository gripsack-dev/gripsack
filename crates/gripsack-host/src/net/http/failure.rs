//! Spec: docs/spec/store.md

use super::retry::{RequestBudget, RetryStopReason};
use std::error::Error;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HttpFailureKind {
    Status(u16),
    RateLimited(u16),
    HostCooldown,
    Connection,
    Timeout,
    InterruptedBody,
    Tls,
    Dns,
    InvalidRequest,
    NotHttps,
    InvalidResponse,
    LoginPage,
}
impl HttpFailureKind {
    pub(crate) fn retryable(self) -> bool {
        matches!(
            self,
            Self::Status(500 | 502 | 503 | 504)
                | Self::RateLimited(_)
                | Self::Connection
                | Self::Timeout
                | Self::InterruptedBody
        )
    }
    pub fn status(self) -> Option<u16> {
        match self {
            Self::Status(status) | Self::RateLimited(status) => Some(status),
            Self::Connection
            | Self::HostCooldown
            | Self::Timeout
            | Self::InterruptedBody
            | Self::Tls
            | Self::Dns
            | Self::InvalidRequest
            | Self::NotHttps
            | Self::InvalidResponse
            | Self::LoginPage => None,
        }
    }
}
impl std::fmt::Display for HttpFailureKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Status(code) => write!(f, "status code {code}"),
            Self::RateLimited(code) => write!(f, "status code {code} (rate limited)"),
            Self::Connection => f.write_str("transient connection failure"),
            Self::HostCooldown => f.write_str("a previous response throttled requests to this host"),
            Self::Timeout => f.write_str("request timed out"),
            Self::InterruptedBody => f.write_str("response body interrupted"),
            Self::Tls => f.write_str("the server's certificate was not accepted; an authority outside the system's trust store is named with SSL_CERT_FILE"),
            Self::Dns => f.write_str("DNS lookup failed"),
            Self::InvalidRequest => f.write_str("invalid URL, proxy or request configuration"),
            Self::NotHttps => f.write_str("only https URLs are requested or followed"),
            Self::InvalidResponse => f.write_str("invalid HTTP response or redirect"),
            Self::LoginPage => f.write_str("server returned an HTML/login page instead of an asset or API response"),
        }
    }
}

/// Contains only redacted locations and non-secret classifications, never headers.
#[derive(Debug)]
pub struct HttpFailure {
    pub(super) url: String,
    pub(super) effective_url: Option<String>,
    pub(super) kind: HttpFailureKind,
    pub(super) attempts: u8,
    pub(super) elapsed: Duration,
    pub(super) waited: Duration,
    pub(super) stop: RetryStopReason,
    pub(super) server_wait: Option<Duration>,
    /// The variable whose token the request carried. Its name, never its
    /// value: this type holds no secret.
    pub(super) token: Option<&'static str>,
    /// What the TLS library said about a certificate it refused.
    pub(super) detail: Option<String>,
}
impl HttpFailure {
    pub(super) fn new(
        url: &str,
        kind: HttpFailureKind,
        budget: &RequestBudget,
        stop: RetryStopReason,
        now: Instant,
    ) -> Self {
        Self {
            url: safe_url(url),
            effective_url: None,
            kind,
            attempts: budget.attempts(),
            elapsed: now.saturating_duration_since(budget.started()),
            waited: budget.waited(),
            stop,
            server_wait: None,
            token: None,
            detail: None,
        }
    }
    pub fn status(&self) -> Option<u16> {
        self.kind.status()
    }
    pub fn kind(&self) -> HttpFailureKind {
        self.kind
    }
    pub fn attempts(&self) -> u8 {
        self.attempts
    }
    pub fn stop_reason(&self) -> RetryStopReason {
        self.stop
    }
    /// What to check when the server refused: the token that was sent, by
    /// the name of its variable, or the variables that would supply one.
    fn hint(&self) -> Option<String> {
        if self.attempts == 0
            || !matches!(
                self.kind,
                HttpFailureKind::Status(401 | 403 | 404)
                    | HttpFailureKind::RateLimited(_)
                    | HttpFailureKind::LoginPage
            )
        {
            return None;
        }
        let url = self.effective_url.as_ref().unwrap_or(&self.url);
        if let Some(variable) = self.token {
            Some(format!(
                "the request carried the token from {variable}; check that it is valid, its scopes and the server's rate limit"
            ))
        } else if url.starts_with("https://api.github.com/") {
            Some(
                "no token was sent; GH_TOKEN or GITHUB_TOKEN supplies one (anonymous requests are limited to 60 an hour per address)"
                    .into(),
            )
        } else if url.contains("/api/v3/") {
            Some(
                "no token was sent; GH_ENTERPRISE_TOKEN supplies one for the host GH_HOST names"
                    .into(),
            )
        } else {
            None
        }
    }
}
impl std::fmt::Display for HttpFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "http error fetching {}: {}; policy attempts {}; stop: {}; elapsed {:.3}s, retry wait {:.3}s",
            self.url,
            self.kind,
            self.attempts,
            self.stop,
            self.elapsed.as_secs_f64(),
            self.waited.as_secs_f64()
        )?;
        if let Some(url) = &self.effective_url {
            write!(f, "; effective URL {url}")?;
        }
        if let Some(detail) = &self.detail {
            write!(f, "; {detail}")?;
        }
        if let Some(wait) = self.server_wait {
            write!(f, "; server cooldown {:.0}s", wait.as_secs_f64())?;
        }
        if let Some(hint) = self.hint() {
            write!(f, "; {hint}")?;
        }
        Ok(())
    }
}
impl Error for HttpFailure {}

pub(crate) fn safe_url(value: &str) -> String {
    match url::Url::parse(value) {
        Ok(mut url) => {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "a URL that cannot carry a username has none to remove"
            )]
            let _ = url.set_username("");
            #[expect(
                clippy::let_underscore_must_use,
                reason = "a URL that cannot carry a password has none to remove"
            )]
            let _ = url.set_password(None);
            url.set_query(None);
            url.set_fragment(None);
            url.to_string()
        }
        Err(_) => "<invalid URL>".into(),
    }
}

pub(super) fn io_kind(error: &std::io::Error, body: bool) -> HttpFailureKind {
    if error
        .get_ref()
        .is_some_and(|inner| inner.is::<rustls::Error>())
    {
        return HttpFailureKind::Tls;
    }
    match error.kind() {
        std::io::ErrorKind::TimedOut => HttpFailureKind::Timeout,
        std::io::ErrorKind::ConnectionRefused
        | std::io::ErrorKind::ConnectionReset
        | std::io::ErrorKind::ConnectionAborted
        | std::io::ErrorKind::BrokenPipe
        | std::io::ErrorKind::UnexpectedEof
        | std::io::ErrorKind::Interrupted => {
            if body {
                HttpFailureKind::InterruptedBody
            } else {
                HttpFailureKind::Connection
            }
        }
        _ => HttpFailureKind::InvalidResponse,
    }
}

/// What rustls said about the certificate it refused, when that is why the
/// transport failed. It describes the certificate, never a request.
pub(super) fn tls_detail(error: &ureq::Transport) -> Option<String> {
    let mut source = error.source();
    while let Some(cause) = source {
        let tls = cause.downcast_ref::<rustls::Error>().or_else(|| {
            cause
                .downcast_ref::<std::io::Error>()
                .and_then(|error| error.get_ref())
                .and_then(|inner| inner.downcast_ref::<rustls::Error>())
        });
        if let Some(tls) = tls {
            return Some(tls.to_string());
        }
        source = cause.source();
    }
    None
}

/// What the proxy answered when it did not open the tunnel: its status.
pub(super) fn tunnel_detail(error: &ureq::Transport) -> Option<String> {
    let mut source = error.source();
    while let Some(cause) = source {
        let refused = cause
            .downcast_ref::<std::io::Error>()
            .and_then(|error| error.get_ref())
            .and_then(|inner| inner.downcast_ref::<super::tunnel::Refused>());
        if let Some(refused) = refused {
            return Some(refused.to_string());
        }
        source = cause.source();
    }
    None
}

pub(super) fn transport_kind(error: &ureq::Transport) -> HttpFailureKind {
    let mut source = error.source();
    let mut io = None;
    while let Some(cause) = source {
        if cause.is::<rustls::Error>() {
            return HttpFailureKind::Tls;
        }
        if cause.is::<rustls::pki_types::InvalidDnsNameError>() {
            return HttpFailureKind::Dns;
        }
        if let Some(error) = cause.downcast_ref::<std::io::Error>() {
            // A proxy that refuses the tunnel will refuse it again.
            if error
                .get_ref()
                .is_some_and(|inner| inner.is::<super::tunnel::Refused>())
            {
                return HttpFailureKind::InvalidRequest;
            }
            let kind = io_kind(error, false);
            if kind == HttpFailureKind::Tls {
                return kind;
            }
            io = Some(kind);
        }
        source = cause.source();
    }
    if let Some(kind) = io {
        return kind;
    }
    match error.kind() {
        ureq::ErrorKind::Dns => HttpFailureKind::Dns,
        ureq::ErrorKind::InvalidUrl
        | ureq::ErrorKind::UnknownScheme
        | ureq::ErrorKind::InvalidProxyUrl
        | ureq::ErrorKind::ProxyUnauthorized
        | ureq::ErrorKind::InsecureRequestHttpsOnly => HttpFailureKind::InvalidRequest,
        _ => HttpFailureKind::InvalidResponse,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failure_locations_redact_credentials_and_queries() {
        let now = Instant::now();
        let mut budget = RequestBudget::new(now).unwrap();
        budget
            .begin(now, crate::authority::authority().clocks().monotonic)
            .unwrap();
        let url = "https://user:PRIVATE-CANARY@api.github.com/repos/a/b?secret=PRIVATE-CANARY";
        let quota = HttpFailure::new(
            url,
            HttpFailureKind::RateLimited(403),
            &budget,
            RetryStopReason::WaitBudget,
            now,
        );
        let text = quota.to_string();
        assert!(!text.contains("PRIVATE-CANARY"));
        assert!(text.contains("GH_TOKEN or GITHUB_TOKEN"), "{text}");
    }
    // claim: NET-4
    #[test]
    fn a_failure_names_the_variable_of_the_token_it_carried() {
        let now = Instant::now();
        let mut budget = RequestBudget::new(now).unwrap();
        budget
            .begin(now, crate::authority::authority().clocks().monotonic)
            .unwrap();
        let mut failure = HttpFailure::new(
            "https://ghe.corp.example/api/v3/repos/o/r/releases",
            HttpFailureKind::Status(401),
            &budget,
            RetryStopReason::NonRetryable,
            now,
        );
        assert!(failure.to_string().contains("GH_ENTERPRISE_TOKEN supplies"));
        failure.token = Some("GH_ENTERPRISE_TOKEN");
        let text = failure.to_string();
        assert!(
            text.contains("carried the token from GH_ENTERPRISE_TOKEN"),
            "{text}"
        );
    }

    #[test]
    fn certificate_failures_are_not_transient_connections() {
        let error = std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            rustls::Error::InvalidCertificate(rustls::CertificateError::UnknownIssuer),
        );
        assert_eq!(io_kind(&error, false), HttpFailureKind::Tls);
        assert!(!io_kind(&error, false).retryable());
    }
}
