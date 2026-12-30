//! Spec: docs/spec/store.md

use super::super::Error as FetchError;
use super::Client;
use super::body::{BodyReadFailure, ResponseReader, TransferBudget};
use super::failure::{
    HttpFailure, HttpFailureKind, safe_url, tls_detail, transport_kind, tunnel_detail,
};
use super::retry::{RequestBudget, RetryDecision, RetryStopReason};
use super::retry_budget::RetryRefusal;
use gripsack_engine::fetch::mirrors::routed;
use gripsack_kernel::mirror::Rule;
use std::io::{self, Read};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The most redirects one attempt follows.
const REDIRECT_LIMIT: u8 = 10;

/// What one attempt came to, redirects followed.
enum Answer {
    /// A 2xx response, with the URL that gave it.
    Body(ureq::Response, Option<&'static str>),
    /// Any other status, 3xx that is no redirect included.
    Status(
        u16,
        ureq::Response,
        ServerDelay,
        Instant,
        Option<&'static str>,
    ),
    Cooldown(Cooldown, String),
    Transport(Box<ureq::Transport>),
    /// A redirect that is not followed: no or an unusable `Location`, a
    /// target that is not `https`, or too many of them.
    Redirect(HttpFailureKind, Option<String>),
}

#[derive(Clone, Copy)]
pub(super) struct Cooldown {
    pub until: Option<Instant>,
    pub kind: HttpFailureKind,
}

#[derive(Clone, Copy)]
enum ServerDelay {
    None,
    Minimum(Duration),
    Unknown,
}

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
fn delay_from_headers(
    response: &ureq::Response,
    primary: bool,
    limited: bool,
    now: SystemTime,
) -> ServerDelay {
    let mut wait = None;
    if let Some(value) = response.header("retry-after") {
        wait = match value.trim().parse::<u64>() {
            Ok(seconds) => Some(Duration::from_secs(seconds)),
            Err(_) => match httpdate::parse_http_date(value) {
                Ok(time) => Some(time.duration_since(now).unwrap_or_default()),
                Err(_) => return ServerDelay::Unknown,
            },
        };
    }
    if primary {
        let Some(reset) = response
            .header("x-ratelimit-reset")
            .and_then(|text| text.parse::<u64>().ok())
            .and_then(|seconds| UNIX_EPOCH.checked_add(Duration::from_secs(seconds)))
        else {
            return ServerDelay::Unknown;
        };
        let reset_wait = reset.duration_since(now).unwrap_or_default();
        wait = Some(wait.map_or(reset_wait, |previous: Duration| previous.max(reset_wait)));
    }
    match wait {
        Some(wait) => ServerDelay::Minimum(wait),
        None if limited => ServerDelay::Minimum(Duration::from_secs(60)),
        None => ServerDelay::None,
    }
}

/// What a request asks for, and where its redirects go.
#[derive(Clone, Copy)]
struct Asked<'a> {
    url: &'a str,
    /// The resource's bytes (`Accept: application/octet-stream`), else
    /// whatever the server gives for the URL.
    bytes: bool,
    /// The mirror rules `url` went through: each redirect target is routed
    /// by them too.
    mirrors: &'a [Rule],
}

impl<'a> Asked<'a> {
    fn anything(url: &'a str, mirrors: &'a [Rule]) -> Self {
        Self {
            url,
            bytes: false,
            mirrors,
        }
    }

    fn url(self) -> &'a str {
        self.url
    }
}

impl Client {
    pub(super) fn now(&self) -> Instant {
        self.clocks.monotonic.now()
    }

    fn cooldown(&self, url: &str, deadline: Instant) -> Result<Option<Cooldown>, RetryRefusal> {
        let Some((host, _)) = super::host_port(url) else {
            return Ok(None);
        };
        let mut hosts = self
            .cooldowns
            .try_lock_until(deadline)
            .ok_or(RetryRefusal::Deadline)?;
        let Some(cooldown) = hosts.get(&host).copied() else {
            return Ok(None);
        };
        if cooldown.until.is_some_and(|until| until <= self.now()) {
            hosts.remove(&host);
            return Ok(None);
        }
        Ok(Some(cooldown))
    }

    fn remember(
        &self,
        url: &str,
        kind: HttpFailureKind,
        observed: Instant,
        delay: ServerDelay,
        deadline: Instant,
    ) -> Result<(), RetryRefusal> {
        let until = match delay {
            ServerDelay::None => return Ok(()),
            ServerDelay::Minimum(wait) => observed.checked_add(wait),
            ServerDelay::Unknown => None,
        };
        if let Some((host, _)) = super::host_port(url) {
            let mut hosts = self
                .cooldowns
                .try_lock_until(deadline)
                .ok_or(RetryRefusal::Deadline)?;
            let new = Cooldown { until, kind };
            // None means no usable reset time: do not guess one. Overlapping
            // responses may extend a known restriction but never shorten it.
            hosts
                .entry(host)
                .and_modify(|old| {
                    let later = old.until.zip(until).is_some_and(|(old, new)| new > old);
                    if gripsack_kernel::cooldown::replace(
                        old.until.is_some(),
                        until.is_some(),
                        later,
                    ) {
                        *old = new;
                    }
                })
                .or_insert(new);
        }
        Ok(())
    }

    /// Request `url` and hand the body to `consume`, within `limit` bytes
    /// and until `deadline`, retries included. `token` is the caller's index
    /// into [`Client::prefixes`]; whether a request carries it is asked
    /// again for every URL that is requested. A redirect target is
    /// requested as `mirrors` route it (#566).
    pub fn consume<T>(
        &self,
        url: &str,
        token: Option<usize>,
        mirrors: &[Rule],
        deadline: Instant,
        limit: u64,
        consume: impl FnMut(&mut dyn Read) -> io::Result<T>,
    ) -> Result<T, FetchError> {
        self.consume_at(
            Asked::anything(url, mirrors),
            token,
            deadline,
            limit,
            self.now(),
            consume,
        )
    }

    /// [`Client::consume`], asking for the resource's bytes: the request
    /// and every redirect it leads to carry `Accept: application/octet-stream`.
    pub fn consume_bytes<T>(
        &self,
        url: &str,
        token: Option<usize>,
        mirrors: &[Rule],
        deadline: Instant,
        limit: u64,
        consume: impl FnMut(&mut dyn Read) -> io::Result<T>,
    ) -> Result<T, FetchError> {
        self.consume_at(
            Asked {
                url,
                bytes: true,
                mirrors,
            },
            token,
            deadline,
            limit,
            self.now(),
            consume,
        )
    }

    /// One attempt: the request and the redirects it leads to. Each hop is
    /// a request of its own: its target is first routed by `asked.mirrors`,
    /// the rules the first URL went through (`mirror::route`, D-0081), and the
    /// token is then decided for the URL requested, so a redirect out of the
    /// token's prefix, or into a mirror, goes without it.
    // claim: NET-2
    fn attempt(&self, asked: Asked<'_>, token: Option<usize>, deadline: Instant) -> Answer {
        let mut url = asked.url().to_owned();
        let mut hops = 0u8;
        loop {
            // The caller checks the original host before admitting an attempt;
            // a redirect is a fresh admission for its actual destination.
            if hops != 0 {
                match self.cooldown(&url, deadline) {
                    Ok(Some(cooldown)) => return Answer::Cooldown(cooldown, safe_url(&url)),
                    Err(_) => {
                        return Answer::Redirect(HttpFailureKind::Timeout, Some(safe_url(&url)));
                    }
                    Ok(None) => {}
                }
            }
            let remaining = deadline.saturating_duration_since(self.now());
            if remaining.is_zero() {
                return Answer::Redirect(HttpFailureKind::Timeout, Some(safe_url(&url)));
            }
            let mut request = self
                .request(&url)
                .set("User-Agent", "gripsack")
                .timeout(remaining);
            if asked.bytes {
                request = request.set("Accept", "application/octet-stream");
            }
            let attached = self.policy.sent(&url, token);
            let variable = attached.map(|token| token.variable);
            if let Some(token) = attached {
                request = request.set("Authorization", &token.header);
            }
            let response = match request.call() {
                Ok(response) | Err(ureq::Error::Status(_, response)) => response,
                Err(ureq::Error::Transport(error)) => return Answer::Transport(Box::new(error)),
            };
            let status = response.status();
            let observed = self.now();
            let primary = response.header("x-ratelimit-remaining") == Some("0");
            let delay = if primary || status == 429 || response.header("retry-after").is_some() {
                delay_from_headers(&response, primary, status == 429, self.clocks.wall.now())
            } else {
                ServerDelay::None
            };
            let kind = match status {
                403 | 429 => HttpFailureKind::RateLimited(status),
                _ => HttpFailureKind::HostCooldown,
            };
            if self
                .remember(&url, kind, observed, delay, deadline)
                .is_err()
            {
                return Answer::Redirect(HttpFailureKind::Timeout, Some(safe_url(&url)));
            }
            if (200..300).contains(&status) {
                return Answer::Body(response, variable);
            }
            if !matches!(status, 301 | 302 | 303 | 307 | 308) {
                return Answer::Status(status, response, delay, observed, variable);
            }
            let refused = |kind| Answer::Redirect(kind, Some(safe_url(&url)));
            let target = response.header("location").and_then(|location| {
                url::Url::parse(&url)
                    .and_then(|base| base.join(location))
                    .ok()
            });
            let Some(target) = target else {
                return refused(HttpFailureKind::InvalidResponse);
            };
            // Where the machine's rules send the target, as for the first
            // URL; the scheme is checked on what is requested.
            let target = routed(asked.mirrors, target.as_str());
            if self.https_only
                && !url::Url::parse(&target).is_ok_and(|target| target.scheme() == "https")
            {
                return refused(HttpFailureKind::NotHttps);
            }
            hops = hops.saturating_add(1);
            if hops > REDIRECT_LIMIT {
                return refused(HttpFailureKind::InvalidResponse);
            }
            url = target;
        }
    }

    fn consume_at<T>(
        &self,
        asked: Asked<'_>,
        token: Option<usize>,
        deadline: Instant,
        limit: u64,
        started: Instant,
        mut consume: impl FnMut(&mut dyn Read) -> io::Result<T>,
    ) -> Result<T, FetchError> {
        let url = asked.url();
        let safe = safe_url(url);
        let mut budget = RequestBudget::until(started, deadline)?;
        let mut transfer = TransferBudget::new(limit);
        let failure = |kind, budget: &RequestBudget, stop| {
            HttpFailure::new(url, kind, budget, stop, self.now())
        };
        let admission_failure = |budget: &RequestBudget, stop: RetryStopReason| -> FetchError {
            if stop == RetryStopReason::ProtocolOrder {
                io::Error::new(io::ErrorKind::InvalidData, stop.to_string()).into()
            } else {
                failure(HttpFailureKind::Timeout, budget, stop).into()
            }
        };
        let not_https =
            self.https_only && !url::Url::parse(url).is_ok_and(|url| url.scheme() == "https");
        let refused = if not_https {
            Some(HttpFailureKind::NotHttps)
        } else if self.proxy_unusable(url) {
            Some(HttpFailureKind::InvalidRequest)
        } else {
            None
        };
        if let Some(kind) = refused {
            budget.stop(super::retry_budget::RetryRefusal::NonRetryable);
            return Err(failure(kind, &budget, RetryStopReason::NonRetryable).into());
        }
        loop {
            if let Some(cooldown) = self.cooldown(url, budget.deadline()).map_err(|reason| {
                let stop = budget.stop(reason);
                admission_failure(&budget, stop)
            })? {
                let stop = budget.stop(RetryRefusal::ServerCooldown);
                let mut error = failure(cooldown.kind, &budget, stop);
                error.server_wait = cooldown
                    .until
                    .map(|end| end.saturating_duration_since(self.now()));
                return Err(error.into());
            }
            let remaining = budget
                .begin(self.now(), self.clocks.monotonic)
                .map_err(|stop| admission_failure(&budget, stop))?;
            let attempt_deadline = self
                .now()
                .checked_add(remaining)
                .map_or(budget.deadline(), |end| end.min(budget.deadline()));
            let mut detail = None;
            let mut variable = None;
            let (failure_kind, effective, server_delay) = match self.attempt(
                asked,
                token,
                attempt_deadline,
            ) {
                Answer::Body(response, attached) => {
                    variable = attached;
                    let effective = safe_url(response.get_url());
                    let expected_remaining = content_length(&response);
                    let html = response.header("content-type").is_some_and(|value| {
                        value
                            .split(';')
                            .next()
                            .is_some_and(|media| media.trim().eq_ignore_ascii_case("text/html"))
                    });
                    if html {
                        (
                            HttpFailureKind::LoginPage,
                            Some(effective),
                            ServerDelay::None,
                        )
                    } else {
                        let mut reader = ResponseReader {
                            inner: response.into_reader(),
                            budget: &mut transfer,
                            deadline: budget.deadline(),
                            clock: self.clocks.monotonic,
                            expected_remaining,
                        };
                        match consume(&mut reader) {
                            Ok(value) => {
                                budget
                                    .complete(self.now())
                                    .map_err(|stop| admission_failure(&budget, stop))?;
                                return Ok(value);
                            }
                            Err(error) => {
                                let classified = error
                                    .get_ref()
                                    .and_then(|cause| cause.downcast_ref::<BodyReadFailure>())
                                    .map(|failure| failure.kind);
                                match classified {
                                    Some(kind) => (kind, Some(effective), ServerDelay::None),
                                    None => {
                                        budget
                                            .stop(super::retry_budget::RetryRefusal::NonRetryable);
                                        return Err(error.into());
                                    }
                                }
                            }
                        }
                    }
                }
                Answer::Status(status, response, delay, headers_at, attached) => {
                    variable = attached;
                    let effective = safe_url(response.get_url());
                    let expected_remaining = content_length(&response);
                    let primary = response.header("x-ratelimit-remaining") == Some("0");
                    let has_delay = response.header("retry-after").is_some();
                    let mut error_body = Vec::new();
                    let mut reader = ResponseReader {
                        inner: response.into_reader(),
                        budget: &mut transfer,
                        deadline: budget.deadline(),
                        clock: self.clocks.monotonic,
                        expected_remaining,
                    };
                    // Only classification is retained; never echo response bodies or header values.
                    #[expect(
                        clippy::let_underscore_must_use,
                        reason = "the body only classifies the refusal; the status is the error reported"
                    )]
                    let _ = reader.by_ref().take(8192).read_to_end(&mut error_body);
                    let secondary = status == 403
                        && String::from_utf8_lossy(&error_body)
                            .to_ascii_lowercase()
                            .contains("secondary rate limit");
                    let limited =
                        status == 429 || (status == 403 && (primary || has_delay || secondary));
                    let delay = if secondary && matches!(delay, ServerDelay::None) {
                        let delay = ServerDelay::Minimum(Duration::from_secs(60));
                        self.remember(
                            &effective,
                            HttpFailureKind::RateLimited(status),
                            headers_at,
                            delay,
                            budget.deadline(),
                        )
                        .map_err(|reason| {
                            let stop = budget.stop(reason);
                            admission_failure(&budget, stop)
                        })?;
                        delay
                    } else {
                        delay
                    };
                    let delay = match delay {
                        ServerDelay::Minimum(wait) => ServerDelay::Minimum(
                            wait.saturating_sub(self.now().saturating_duration_since(headers_at)),
                        ),
                        ServerDelay::None => ServerDelay::None,
                        ServerDelay::Unknown => ServerDelay::Unknown,
                    };
                    (
                        if limited {
                            HttpFailureKind::RateLimited(status)
                        } else {
                            HttpFailureKind::Status(status)
                        },
                        Some(effective),
                        delay,
                    )
                }
                Answer::Transport(error) => {
                    detail = tls_detail(&error).or_else(|| tunnel_detail(&error));
                    (
                        transport_kind(&error),
                        error.url().map(|url| safe_url(url.as_str())),
                        ServerDelay::None,
                    )
                }
                Answer::Cooldown(cooldown, effective) => {
                    let stop = budget.stop(RetryRefusal::ServerCooldown);
                    let mut error = failure(HttpFailureKind::HostCooldown, &budget, stop);
                    error.effective_url = Some(effective);
                    error.server_wait = cooldown
                        .until
                        .map(|end| end.saturating_duration_since(self.now()));
                    return Err(error.into());
                }
                Answer::Redirect(kind, effective) => (kind, effective, ServerDelay::None),
            };
            let server_wait = match server_delay {
                ServerDelay::Minimum(wait) => Some(wait),
                ServerDelay::None | ServerDelay::Unknown => None,
            };
            let decision = if matches!(server_delay, ServerDelay::Unknown) {
                RetryDecision::Stop(
                    budget.stop(super::retry_budget::RetryRefusal::UnknownServerDelay),
                )
            } else {
                budget.decide(self.now(), failure_kind, server_wait)
            };
            match decision {
                RetryDecision::RetryAfter(wait) if transfer.remaining != 0 => {
                    std::thread::sleep(wait);
                }
                RetryDecision::RetryAfter(_) => {
                    budget.stop(super::retry_budget::RetryRefusal::NonRetryable);
                    return Err(FetchError::PayloadTooLarge {
                        what: "HTTP transfer across attempts".into(),
                        limit,
                    });
                }
                RetryDecision::Stop(stop) => {
                    let mut error = failure(failure_kind, &budget, stop);
                    error.token = variable;
                    error.effective_url = effective.filter(|effective| *effective != safe);
                    error.server_wait = server_wait;
                    error.detail = detail;
                    return Err(error.into());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::NetEnv;
    use std::cell::Cell;
    use std::io::Write;
    use std::net::TcpListener;

    fn loopback_client() -> Client {
        let mut client =
            Client::from_env(crate::authority::authority().clocks(), &NetEnv::default());
        client.https_only = false;
        client
    }

    #[test]
    fn a_successful_body_consumer_cannot_complete_after_the_operation_deadline() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}/payload", listener.local_addr().unwrap());
        let client = loopback_client();
        // Load platform CA locations before the short, already-spent operation.
        // This builds the real agent but does not open a network connection.
        let _ = client.request(&url);
        std::thread::scope(|scope| {
            let server = scope.spawn(move || {
                let end = Instant::now() + Duration::from_secs(2);
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(error)
                            if error.kind() == io::ErrorKind::WouldBlock
                                && Instant::now() < end =>
                        {
                            std::thread::sleep(Duration::from_millis(2));
                        }
                        Err(error) => panic!("loopback HTTP admission failed: {error}"),
                    }
                };
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut request = [0u8; 4096];
                let mut used = 0;
                while !request[..used].ends_with(b"\r\n\r\n") {
                    assert!(used < request.len());
                    let count = stream.read(&mut request[used..]).unwrap();
                    assert!(count > 0);
                    used += count;
                }
                stream
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\nbody",
                    )
                    .unwrap();
            });
            let end = Instant::now() + Duration::from_millis(500);
            let started = end - crate::net::http::retry::OPERATION_TIMEOUT;
            let consumed = Cell::new(false);
            let result = client.consume_at(
                Asked::anything(&url, &[]),
                None,
                end,
                8,
                started,
                |reader| {
                    let mut body = String::new();
                    reader.read_to_string(&mut body)?;
                    consumed.set(true);
                    std::thread::sleep(
                        end.saturating_duration_since(Instant::now()) + Duration::from_millis(20),
                    );
                    Ok(body)
                },
            );
            server.join().unwrap();
            assert!(
                consumed.get(),
                "late-completion fixture did not exercise the real body consumer"
            );
            assert!(
                matches!(&result, Err(FetchError::Http(failure)) if failure.kind() == HttpFailureKind::Timeout),
                "late_http_consumer_was_reported_successfully: {result:?}",
            );
        });
    }

    #[test]
    fn cooldown_contention_cannot_extend_the_original_operation_deadline() {
        let client = loopback_client();
        std::thread::scope(|scope| {
            let held = client.cooldowns.lock();
            let (send, receive) = std::sync::mpsc::channel();
            let shared = &client;
            let worker = scope.spawn(move || {
                let end = Instant::now() + Duration::from_millis(30);
                let started = end - crate::net::http::retry::OPERATION_TIMEOUT;
                let result = shared.consume_at(
                    Asked::anything("http://127.0.0.1:9/never-requested", &[]),
                    None,
                    end,
                    8,
                    started,
                    |_| Ok(()),
                );
                send.send(result).unwrap();
            });
            let result = receive.recv_timeout(Duration::from_secs(2));
            drop(held);
            worker.join().unwrap();
            let result = result.expect("deadline_blocked_by_http_cooldown_lock");
            assert!(
                matches!(&result, Err(FetchError::Http(failure)) if failure.kind() == HttpFailureKind::Timeout && failure.attempts() == 0),
                "expired_http_cooldown_admitted_work: {result:?}",
            );
        });
    }
}
