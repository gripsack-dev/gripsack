//! Spec: docs/spec/store.md
//!
//! The state of one request across its attempts: the budgets, what each
//! answer means and whether to try again.

use super::super::super::Error as FetchError;
use super::super::Client;
use super::super::body::{BodyReadFailure, ResponseReader, TransferBudget};
use super::super::failure::{HttpFailure, safe_url, tls_detail, transport_kind, tunnel_detail};
use super::super::kind::HttpFailureKind;
use super::super::retry::{RequestBudget, RetryDecision, RetryStopReason};
use super::super::retry_budget::RetryRefusal;
use super::attempt::Answer;
use super::cooldown::ServerDelay;
use std::io::{self, Read};
use std::time::{Duration, Instant};

fn content_length(response: &ureq::Response) -> Option<u64> {
    if response.header("transfer-encoding").is_some()
        || response.header("content-encoding").is_some()
    {
        return None;
    }
    response
        .header("content-length")
        .and_then(|value| value.parse().ok())
}

/// An attempt that did not give the body.
pub(super) struct Failed {
    kind: HttpFailureKind,
    effective: Option<String>,
    delay: ServerDelay,
    /// The variable whose token the request carried.
    token: Option<&'static str>,
    detail: Option<String>,
}

impl Failed {
    fn new(kind: HttpFailureKind, effective: Option<String>, delay: ServerDelay) -> Self {
        Self {
            kind,
            effective,
            delay,
            token: None,
            detail: None,
        }
    }

    fn carrying(mut self, token: Option<&'static str>) -> Self {
        self.token = token;
        self
    }
}

/// What an answer came to.
pub(super) enum Judged<T> {
    Done(T),
    Failed(Failed),
}

pub(super) struct Operation<'a> {
    client: &'a Client,
    url: &'a str,
    budget: RequestBudget,
    /// The bytes all attempts together may read.
    transfer: TransferBudget,
    limit: u64,
}

impl<'a> Operation<'a> {
    pub(super) fn new(
        client: &'a Client,
        url: &'a str,
        started: Instant,
        deadline: Instant,
        limit: u64,
    ) -> Result<Self, FetchError> {
        Ok(Self {
            client,
            url,
            budget: RequestBudget::until(started, deadline)?,
            transfer: TransferBudget::new(limit),
            limit,
        })
    }

    fn failure(&self, kind: HttpFailureKind, stop: RetryStopReason) -> HttpFailure {
        HttpFailure::new(self.url, kind, &self.budget, stop, self.client.now())
    }

    fn admission_failure(&self, stop: RetryStopReason) -> FetchError {
        if stop == RetryStopReason::ProtocolOrder {
            io::Error::new(io::ErrorKind::InvalidData, stop.to_string()).into()
        } else {
            self.failure(HttpFailureKind::Timeout, stop).into()
        }
    }

    fn refused(&mut self, reason: RetryRefusal) -> FetchError {
        let stop = self.budget.stop(reason);
        self.admission_failure(stop)
    }

    /// Refuses a URL that is never requested.
    pub(super) fn admissible(&mut self) -> Result<(), FetchError> {
        let client = self.client;
        let not_https = client.https_only
            && !url::Url::parse(self.url).is_ok_and(|url| url.scheme() == "https");
        let kind = if not_https {
            HttpFailureKind::NotHttps
        } else if client.proxy_unusable(self.url) {
            HttpFailureKind::InvalidRequest
        } else {
            return Ok(());
        };
        self.budget.stop(RetryRefusal::NonRetryable);
        Err(self.failure(kind, RetryStopReason::NonRetryable).into())
    }

    /// Admits one more attempt and gives the deadline it must keep.
    pub(super) fn admit(&mut self) -> Result<Instant, FetchError> {
        let client = self.client;
        let held = client
            .cooldowns
            .active(self.url, self.budget.deadline(), client.clocks.monotonic)
            .map_err(|reason| self.refused(reason))?;
        if let Some(cooldown) = held {
            let stop = self.budget.stop(RetryRefusal::ServerCooldown);
            let mut error = self.failure(cooldown.kind, stop);
            error.server_wait = cooldown
                .until
                .map(|end| end.saturating_duration_since(client.now()));
            return Err(error.into());
        }
        let remaining = self
            .budget
            .begin(client.now(), client.clocks.monotonic)
            .map_err(|stop| self.admission_failure(stop))?;
        Ok(client
            .now()
            .checked_add(remaining)
            .map_or(self.budget.deadline(), |end| {
                end.min(self.budget.deadline())
            }))
    }

    /// The body handed to `consume`, or why this attempt gave none.
    pub(super) fn judge<T>(
        &mut self,
        answer: Answer,
        consume: &mut impl FnMut(&mut dyn Read) -> io::Result<T>,
    ) -> Result<Judged<T>, FetchError> {
        let failed = match answer {
            Answer::Body(response, attached) => {
                return self.body(response, attached, consume);
            }
            Answer::Status(status, response, delay, headers_at, attached) => self
                .status(status, response, delay, headers_at)?
                .carrying(attached),
            Answer::Transport(error) => {
                let mut failed = Failed::new(
                    transport_kind(&error),
                    error.url().map(|url| safe_url(url.as_str())),
                    ServerDelay::None,
                );
                failed.detail = tls_detail(&error).or_else(|| tunnel_detail(&error));
                failed
            }
            Answer::Cooldown(cooldown, effective) => {
                let stop = self.budget.stop(RetryRefusal::ServerCooldown);
                let mut error = self.failure(HttpFailureKind::HostCooldown, stop);
                error.effective_url = Some(effective);
                error.server_wait = cooldown
                    .until
                    .map(|end| end.saturating_duration_since(self.client.now()));
                return Err(error.into());
            }
            Answer::Redirect(kind, effective) => Failed::new(kind, effective, ServerDelay::None),
        };
        Ok(Judged::Failed(failed))
    }

    /// The reader of `response`'s body, within what the request may still read.
    fn reader(&mut self, response: ureq::Response) -> ResponseReader<'_> {
        let expected_remaining = content_length(&response);
        ResponseReader {
            inner: response.into_reader(),
            budget: &mut self.transfer,
            deadline: self.budget.deadline(),
            clock: self.client.clocks.monotonic,
            expected_remaining,
        }
    }

    /// A 2xx response.
    fn body<T>(
        &mut self,
        response: ureq::Response,
        attached: Option<&'static str>,
        consume: &mut impl FnMut(&mut dyn Read) -> io::Result<T>,
    ) -> Result<Judged<T>, FetchError> {
        let effective = safe_url(response.get_url());
        let html = response.header("content-type").is_some_and(|value| {
            value
                .split(';')
                .next()
                .is_some_and(|media| media.trim().eq_ignore_ascii_case("text/html"))
        });
        let failed = |kind| {
            Judged::Failed(Failed::new(kind, Some(effective), ServerDelay::None).carrying(attached))
        };
        if html {
            return Ok(failed(HttpFailureKind::LoginPage));
        }
        let consumed = consume(&mut self.reader(response));
        let error = match consumed {
            Ok(value) => {
                self.budget
                    .complete(self.client.now())
                    .map_err(|stop| self.admission_failure(stop))?;
                return Ok(Judged::Done(value));
            }
            Err(error) => error,
        };
        let classified = error
            .get_ref()
            .and_then(|cause| cause.downcast_ref::<BodyReadFailure>())
            .map(|failure| failure.kind);
        match classified {
            Some(kind) => Ok(failed(kind)),
            None => {
                self.budget.stop(RetryRefusal::NonRetryable);
                Err(error.into())
            }
        }
    }

    /// A status that is neither success nor a redirect.
    fn status(
        &mut self,
        status: u16,
        response: ureq::Response,
        delay: ServerDelay,
        headers_at: Instant,
    ) -> Result<Failed, FetchError> {
        let effective = safe_url(response.get_url());
        let primary = response.header("x-ratelimit-remaining") == Some("0");
        let has_delay = response.header("retry-after").is_some();
        let mut error_body = Vec::new();
        // Only classification is retained; never echo response bodies or header values.
        #[expect(
            clippy::let_underscore_must_use,
            reason = "the body only classifies the refusal; the status is the error reported"
        )]
        let _ = self
            .reader(response)
            .by_ref()
            .take(8192)
            .read_to_end(&mut error_body);
        let secondary = status == 403
            && String::from_utf8_lossy(&error_body)
                .to_ascii_lowercase()
                .contains("secondary rate limit");
        let limited = status == 429 || (status == 403 && (primary || has_delay || secondary));
        let delay = if secondary && matches!(delay, ServerDelay::None) {
            self.secondary_delay(&effective, status, headers_at)?
        } else {
            delay
        };
        let delay = match delay {
            ServerDelay::Minimum(wait) => ServerDelay::Minimum(
                wait.saturating_sub(self.client.now().saturating_duration_since(headers_at)),
            ),
            ServerDelay::None => ServerDelay::None,
            ServerDelay::Unknown => ServerDelay::Unknown,
        };
        let kind = if limited {
            HttpFailureKind::RateLimited(status)
        } else {
            HttpFailureKind::Status(status)
        };
        Ok(Failed::new(kind, Some(effective), delay))
    }

    /// The wait after a secondary rate limit that named none, remembered for
    /// its host.
    fn secondary_delay(
        &mut self,
        effective: &str,
        status: u16,
        headers_at: Instant,
    ) -> Result<ServerDelay, FetchError> {
        let delay = ServerDelay::Minimum(Duration::from_secs(60));
        self.client
            .cooldowns
            .remember(
                effective,
                HttpFailureKind::RateLimited(status),
                headers_at,
                delay,
                self.budget.deadline(),
            )
            .map_err(|reason| self.refused(reason))?;
        Ok(delay)
    }

    /// Waits before the next attempt, or gives up with what the last one came
    /// to.
    pub(super) fn retry(&mut self, failed: Failed) -> Result<(), FetchError> {
        let server_wait = match failed.delay {
            ServerDelay::Minimum(wait) => Some(wait),
            ServerDelay::None | ServerDelay::Unknown => None,
        };
        let decision = if matches!(failed.delay, ServerDelay::Unknown) {
            RetryDecision::Stop(self.budget.stop(RetryRefusal::UnknownServerDelay))
        } else {
            self.budget
                .decide(self.client.now(), failed.kind, server_wait)
        };
        match decision {
            RetryDecision::RetryAfter(wait) if self.transfer.remaining != 0 => {
                std::thread::sleep(wait);
                Ok(())
            }
            RetryDecision::RetryAfter(_) => {
                self.budget.stop(RetryRefusal::NonRetryable);
                Err(FetchError::PayloadTooLarge {
                    what: "HTTP transfer across attempts".into(),
                    limit: self.limit,
                })
            }
            RetryDecision::Stop(stop) => {
                let mut error = self.failure(failed.kind, stop);
                error.token = failed.token;
                let safe = safe_url(self.url);
                error.effective_url = failed.effective.filter(|effective| *effective != safe);
                error.server_wait = server_wait;
                error.detail = failed.detail;
                Err(error.into())
            }
        }
    }
}
