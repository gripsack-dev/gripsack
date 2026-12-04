//! Spec: docs/spec/architecture.md
//!
//! `Net`: one bounded HTTPS `get`. The body is complete when `get` returns:
//! it can be read and sought, so a caller hashes it and then unpacks the same
//! bytes. Nothing but `https` is ever requested, and what a response says
//! about itself is not part of the port: a caller trusts a body only after
//! it has compared its digest.

use std::collections::BTreeMap;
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
    #[error("the server answered with status {0}")]
    Status(u16),
    #[error("the body exceeds the {limit} byte limit")]
    TooLarge { limit: u64 },
    #[error("the request did not finish in time")]
    TimedOut,
    /// Anything else: no route, a failed handshake, a broken transfer.
    #[error("{0}")]
    Other(#[source] io::Error),
}

pub trait Net {
    /// A whole response body, positioned at its start.
    type Body: Read + Seek;

    fn get(&self, url: &str, limits: NetLimits) -> Result<Self::Body, NetError>;
}

#[derive(Debug)]
enum Canned {
    Body(Vec<u8>),
    Status(u16),
}

#[derive(Debug, Default)]
struct State {
    requests: Vec<String>,
    /// Fail the next request once with this error, whatever its URL.
    fail_next: Option<NetError>,
}

/// An in-memory [`Net`]: canned answers by URL, a record of every request
/// and one injected failure. A URL nobody canned is a 404.
#[derive(Debug, Default)]
pub struct MemNet {
    answers: BTreeMap<String, Canned>,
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

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    /// Fail the next `get` once with `error`.
    pub fn fail_next(&self, error: NetError) {
        self.lock().fail_next = Some(error);
    }

    /// The URL of every `get` so far, in order, refused and failed ones
    /// included.
    pub fn requests(&self) -> Vec<String> {
        self.lock().requests.clone()
    }
}

impl Net for MemNet {
    type Body = Cursor<Vec<u8>>;

    fn get(&self, url: &str, limits: NetLimits) -> Result<Self::Body, NetError> {
        let mut state = self.lock();
        state.requests.push(url.to_owned());
        if !url.starts_with("https://") {
            return Err(NetError::NotHttps);
        }
        if let Some(error) = state.fail_next.take() {
            return Err(error);
        }
        if limits.time.is_zero() {
            return Err(NetError::TimedOut);
        }
        match self.answers.get(url) {
            Some(Canned::Body(body)) if body.len() as u64 > limits.bytes => {
                Err(NetError::TooLarge {
                    limit: limits.bytes,
                })
            }
            Some(Canned::Body(body)) => Ok(Cursor::new(body.clone())),
            Some(Canned::Status(status)) => Err(NetError::Status(*status)),
            None => Err(NetError::Status(404)),
        }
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
        net.fail_next(NetError::Status(503));
        assert!(matches!(
            net.get("https://h.test/a", LIMITS),
            Err(NetError::Status(503))
        ));
        net.get("https://h.test/a", LIMITS).unwrap();
        assert!(matches!(
            net.get("https://h.test/b", LIMITS),
            Err(NetError::Status(404))
        ));
        assert_eq!(
            net.requests(),
            ["https://h.test/a", "https://h.test/a", "https://h.test/b"]
        );
    }
}
