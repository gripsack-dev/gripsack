//! Spec: docs/spec/store.md

use super::kind::{HttpFailureKind, hint, io_kind};
use super::retry::{RequestBudget, RetryStopReason};
use std::error::Error;
use std::time::{Duration, Instant};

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
        if let Some(hint) = hint(
            self.kind,
            self.attempts,
            self.effective_url.as_ref().unwrap_or(&self.url),
            self.token,
        ) {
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
}
