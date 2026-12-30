//! Spec: docs/spec/store.md
//!
//! What kind of failure a request met, and what follows from the kind alone:
//! whether to try again, what to say and what the port calls it. Pure
//! (component `host_pure`, D-0122).

use gripsack_engine::port::NetError;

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

/// What to check when the server refused: the token that was sent, by
/// the name of its variable, or the variables that would supply one.
pub(super) fn hint(
    kind: HttpFailureKind,
    attempts: u8,
    url: &str,
    token: Option<&str>,
) -> Option<String> {
    if attempts == 0
        || !matches!(
            kind,
            HttpFailureKind::Status(401 | 403 | 404)
                | HttpFailureKind::RateLimited(_)
                | HttpFailureKind::LoginPage
        )
    {
        return None;
    }
    if let Some(variable) = token {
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
            "no token was sent; GH_ENTERPRISE_TOKEN supplies one for the host GH_HOST names".into(),
        )
    } else {
        None
    }
}

/// The port's word for a request that failed. None: the port has none, and the
/// failure itself is what there is to say.
pub(super) fn refusal(
    kind: HttpFailureKind,
    attempts: u8,
    url: &str,
    token: Option<&'static str>,
) -> Option<NetError> {
    match (kind.status(), kind) {
        (Some(status), _) => (attempts != 0).then(|| NetError::response(status, url, token)),
        (None, HttpFailureKind::Timeout) => Some(NetError::TimedOut),
        (None, HttpFailureKind::NotHttps) => Some(NetError::NotHttps),
        (None, _) => None,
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

#[cfg(test)]
mod tests {
    use super::*;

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
