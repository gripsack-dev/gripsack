//! Spec: docs/spec/store.md

mod attempt;
mod cooldown;
mod operation;

use super::super::Error as FetchError;
use super::Client;
pub(super) use cooldown::Cooldowns;
use gripsack_kernel::mirror::Rule;
use operation::{Judged, Operation};
use std::io::{self, Read};
use std::time::Instant;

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

    fn consume_at<T>(
        &self,
        asked: Asked<'_>,
        token: Option<usize>,
        deadline: Instant,
        limit: u64,
        started: Instant,
        mut consume: impl FnMut(&mut dyn Read) -> io::Result<T>,
    ) -> Result<T, FetchError> {
        let mut operation = Operation::new(self, asked.url(), started, deadline, limit)?;
        operation.admissible()?;
        loop {
            let attempt_deadline = operation.admit()?;
            let answer = self.attempt(asked, token, attempt_deadline);
            match operation.judge(answer, &mut consume)? {
                Judged::Done(value) => return Ok(value),
                Judged::Failed(failed) => operation.retry(failed)?,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::NetEnv;
    use crate::net::http::kind::HttpFailureKind;
    use std::cell::Cell;
    use std::io::Write;
    use std::net::TcpListener;
    use std::time::Duration;

    fn loopback_client() -> Client {
        let mut client = Client::from_env(
            crate::authority::authority().clocks(),
            &crate::authority::authority().system(),
            &NetEnv::default(),
        );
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
            let held = client.cooldowns.hosts.lock();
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
