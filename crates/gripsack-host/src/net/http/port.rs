//! Spec: docs/spec/store.md
//!
//! The `Net` adapter: one bounded HTTPS `get` on the carried client. The
//! body is spooled to an unlinked temporary file while it is counted against
//! the byte limit, so what `get` returns is whole and can be sought.
//!
//! Redirects stay on `https` and go where the caller's mirror rules route
//! them, the deadline is the caller's, and a token
//! goes out only with a URL its prefix starts (docs/spec/store.md,
//! Credentials): the caller names the token by its index in `tokens()` and
//! never holds it.

use super::{Client, HttpFailureKind};
use crate::authority::{Clocks, Root};
use crate::net::{Error, NetEnv};
use gripsack_engine::port::{Credentials, Net, NetError, NetLimits};
use gripsack_engine::store::Hasher;
use gripsack_kernel::mirror::Rule;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};

/// A spooled HTTP response body paired with the SHA-256 computed in-flight
/// while copying from the network (`#860`).
#[derive(Debug)]
pub struct SpooledBody {
    file: File,
    sha256: [u8; 32],
}

impl Read for SpooledBody {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.file.read(buf)
    }
}

impl Seek for SpooledBody {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.file.seek(pos)
    }
}

struct HashingWriter<'a, W> {
    inner: &'a mut W,
    hasher: Hasher,
}

impl<W: Write> Write for HashingWriter<'_, W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let written = self.inner.write(buf)?;
        if let Some(slice) = buf.get(..written) {
            self.hasher.update(slice);
        }
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

pub struct RealNet {
    client: Client,
}

impl RealNet {
    /// A client with the proxy, the certificates and the tokens of `env`.
    pub fn from_env(clocks: Clocks, root: &Root, env: &NetEnv) -> Self {
        Self {
            client: Client::from_env(clocks, root, env),
        }
    }
}

fn fetch(
    client: &Client,
    url: &str,
    token: Option<usize>,
    mirrors: &[Rule],
    limits: NetLimits,
    bytes: bool,
) -> Result<SpooledBody, NetError> {
    let deadline = client
        .now()
        .checked_add(limits.time)
        .ok_or_else(|| NetError::Other(io::ErrorKind::InvalidInput.into()))?;
    let mut file = tempfile::tempfile().map_err(NetError::Other)?;
    let mut sha256 = [0u8; 32];
    let spool = |reader: &mut dyn io::Read| {
        // An attempt that is retried starts the body and its digest again.
        rustix::fs::ftruncate(&file, 0)?;
        file.rewind()?;
        let mut writer = HashingWriter {
            inner: &mut file,
            hasher: Hasher::new(),
        };
        io::copy(reader, &mut writer)?;
        sha256 = *writer.hasher.finalize().as_bytes();
        Ok(())
    };
    let done = if bytes {
        client.consume_bytes(url, token, mirrors, deadline, limits.bytes, spool)
    } else {
        client.consume(url, token, mirrors, deadline, limits.bytes, spool)
    };
    done.map_err(|error| refusal(error, limits))?;
    file.rewind().map_err(NetError::Other)?;
    Ok(SpooledBody { file, sha256 })
}

fn refusal(error: Error, limits: NetLimits) -> NetError {
    match error {
        Error::PayloadTooLarge { .. } => NetError::TooLarge {
            limit: limits.bytes,
        },
        Error::Http(failure) => match (failure.status(), failure.kind()) {
            (Some(status), _) if failure.attempts() != 0 => NetError::response(
                status,
                failure.effective_url.as_deref().unwrap_or(&failure.url),
                failure.token,
            ),
            (Some(_), _) => NetError::Other(io::Error::other(failure)),
            (None, HttpFailureKind::Timeout) => NetError::TimedOut,
            (None, HttpFailureKind::NotHttps) => NetError::NotHttps,
            (None, _) => NetError::Other(io::Error::other(failure)),
        },
        Error::Io(error) if error.kind() == io::ErrorKind::TimedOut => NetError::TimedOut,
        Error::Io(error) => NetError::Other(error),
    }
}

impl Net for RealNet {
    type Body = SpooledBody;

    fn get(
        &self,
        url: &str,
        token: Option<usize>,
        mirrors: &[Rule],
        limits: NetLimits,
    ) -> Result<SpooledBody, NetError> {
        if !url::Url::parse(url).is_ok_and(|url| url.scheme() == "https") {
            return Err(NetError::NotHttps);
        }
        fetch(&self.client, url, token, mirrors, limits, false)
    }

    fn get_bytes(
        &self,
        url: &str,
        token: Option<usize>,
        mirrors: &[Rule],
        limits: NetLimits,
    ) -> Result<SpooledBody, NetError> {
        if !url::Url::parse(url).is_ok_and(|url| url.scheme() == "https") {
            return Err(NetError::NotHttps);
        }
        fetch(&self.client, url, token, mirrors, limits, true)
    }

    fn tokens(&self) -> &[String] {
        self.client.prefixes()
    }

    fn credentials(&self) -> &Credentials {
        self.client.credentials()
    }

    fn prehashed_sha256(body: &SpooledBody) -> Option<[u8; 32]> {
        Some(body.sha256)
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
        conformance::net_refusals(&RealNet::from_env(
            crate::authority::authority().clocks(),
            crate::authority::authority().tree(),
            &NetEnv::default(),
        ));
    }

    /// The adapter's transfer path on plain HTTP, for the suite's bounds.
    /// TLS, the proxy and the tokens are exercised in `tests/net.rs`.
    struct Loopback(Client);

    impl Net for Loopback {
        type Body = SpooledBody;

        fn get(
            &self,
            url: &str,
            token: Option<usize>,
            mirrors: &[Rule],
            limits: NetLimits,
        ) -> Result<SpooledBody, NetError> {
            fetch(&self.0, url, token, mirrors, limits, false)
        }

        fn get_bytes(
            &self,
            url: &str,
            token: Option<usize>,
            mirrors: &[Rule],
            limits: NetLimits,
        ) -> Result<SpooledBody, NetError> {
            fetch(&self.0, url, token, mirrors, limits, true)
        }

        fn tokens(&self) -> &[String] {
            self.0.prefixes()
        }

        fn credentials(&self) -> &Credentials {
            self.0.credentials()
        }

        fn prehashed_sha256(body: &SpooledBody) -> Option<[u8; 32]> {
            Some(body.sha256)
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
        let mut client = Client::from_env(
            crate::authority::authority().clocks(),
            crate::authority::authority().tree(),
            &NetEnv::default(),
        );
        client.https_only = false;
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
