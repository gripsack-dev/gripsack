//! Spec: docs/spec/store.md
//!
//! The `Net` adapter: one bounded HTTPS `get` on the carried client. The
//! body is spooled to an unlinked temporary file while it is counted against
//! the byte limit, so what `get` returns is whole and can be sought.
//!
//! A request is the client's `Tool` kind: redirects stay on `https`, the
//! deadline is the caller's, and no credential is attached.

use super::{Client, HttpFailureKind, RequestKind};
use crate::net::{Error, NetEnv};
use gripsack_engine::port::{Net, NetError, NetLimits};
use std::fs::File;
use std::io::{self, Seek};
use std::time::Instant;

pub struct RealNet {
    client: Client,
}

impl RealNet {
    /// A client with the proxy and certificate settings of `env`.
    pub fn from_env(env: &NetEnv) -> Self {
        Self {
            client: Client::from_env(env),
        }
    }
}

fn fetch(
    client: &Client,
    url: &str,
    kind: RequestKind<'_>,
    limits: NetLimits,
) -> Result<File, NetError> {
    let mut file = tempfile::tempfile().map_err(NetError::Other)?;
    client
        .consume(url, kind, limits.bytes, |reader| {
            // An attempt that is retried starts the body again.
            file.set_len(0)?;
            file.rewind()?;
            io::copy(reader, &mut file).map(drop)
        })
        .map_err(|error| refusal(error, limits))?;
    file.rewind().map_err(NetError::Other)?;
    Ok(file)
}

fn refusal(error: Error, limits: NetLimits) -> NetError {
    match error {
        Error::PayloadTooLarge { .. } => NetError::TooLarge {
            limit: limits.bytes,
        },
        Error::Http(failure) => match (failure.status(), failure.kind()) {
            (Some(status), _) => NetError::Status(status),
            (None, HttpFailureKind::Timeout) => NetError::TimedOut,
            (None, HttpFailureKind::InsecureCredential) => NetError::NotHttps,
            (None, _) => NetError::Other(io::Error::other(failure)),
        },
        Error::Io(error) if error.kind() == io::ErrorKind::TimedOut => NetError::TimedOut,
        Error::Io(error) => NetError::Other(error),
        other @ Error::HashMismatch { .. } => NetError::Other(io::Error::other(other)),
    }
}

impl Net for RealNet {
    type Body = File;

    fn get(&self, url: &str, limits: NetLimits) -> Result<File, NetError> {
        if !url::Url::parse(url).is_ok_and(|url| url.scheme() == "https") {
            return Err(NetError::NotHttps);
        }
        let deadline = Instant::now()
            .checked_add(limits.time)
            .ok_or_else(|| NetError::Other(io::ErrorKind::InvalidInput.into()))?;
        fetch(&self.client, url, RequestKind::Tool { deadline }, limits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gripsack_engine::port::conformance::{self, NET_BODY, Served};
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    #[test]
    fn real_net_refuses_what_every_net_refuses() {
        conformance::net_refusals(&RealNet::from_env(&NetEnv::default()));
    }

    /// The adapter's transfer path on plain HTTP. TLS is the one step this
    /// cannot show: `get` itself asks for nothing but `https`.
    struct Loopback(Client);

    impl Net for Loopback {
        type Body = File;

        fn get(&self, url: &str, limits: NetLimits) -> Result<File, NetError> {
            fetch(
                &self.0,
                url,
                RequestKind::Artifact { api_url: None },
                limits,
            )
        }
    }

    /// Answer connections until `done`: `/present` with the suite's body,
    /// anything else with 404.
    fn serve(listener: TcpListener, done: &AtomicBool) {
        listener.set_nonblocking(true).unwrap();
        while !done.load(Ordering::Relaxed) {
            let mut stream = match listener.accept() {
                Ok((stream, _)) => stream,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(2));
                    continue;
                }
                Err(error) => panic!("loopback accept failed: {error}"),
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut request = Vec::new();
            let mut byte = [0];
            while !request.ends_with(b"\r\n\r\n") {
                assert_eq!(stream.read(&mut byte).unwrap(), 1);
                request.push(byte[0]);
            }
            let answer = if request.starts_with(b"GET /present ") {
                let mut answer = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    NET_BODY.len()
                )
                .into_bytes();
                answer.extend_from_slice(NET_BODY);
                answer
            } else {
                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec()
            };
            // A client that refuses the body may hang up before it is sent.
            let _ = stream.write_all(&answer);
        }
    }

    /// Stops the server when the suite returns or panics.
    struct Stop<'a>(&'a AtomicBool);

    impl Drop for Stop<'_> {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }

    #[test]
    fn the_transfer_path_meets_the_suite_over_loopback() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let mut client = Client::from_env(&NetEnv::default());
        client.proxy = None;
        client.policy.no_proxy = "*".into();
        client.policy.github = None;
        client.policy.enterprise = None;
        client.policy.enterprise_host = None;
        let done = AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| serve(listener, &done));
            let _stop = Stop(&done);
            conformance::net_transfers(
                &Loopback(client),
                Served {
                    present: &format!("{origin}/present"),
                    absent: &format!("{origin}/absent"),
                },
            );
        });
    }
}
