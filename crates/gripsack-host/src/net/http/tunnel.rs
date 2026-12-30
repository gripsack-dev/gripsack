//! Spec: docs/spec/store.md
//!
//! The proxy of this run and the tunnel through it.
//!
//! Nothing but `https` is requested, so a proxy is only ever asked to
//! `CONNECT`: the client connects to the proxy, asks for a tunnel to the
//! origin's `HOST:PORT`, and speaks TLS with the origin inside it. What goes
//! through the tunnel is a request to the origin and is written as one, with
//! the origin form of its target (`GET /path`, RFC 9112, 3.2.1). The HTTP
//! library writes the absolute form whenever it is given a proxy, so it is
//! given none: [`Resolver`] sends its connection to the proxy and
//! [`Proxy::open`] makes the tunnel before the handshake (`tls.rs`).

use super::address::Proxy;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, ToSocketAddrs};
use std::sync::Arc;

/// The most bytes of a proxy's answer to `CONNECT` that are read.
const ANSWER_BYTES: usize = 16 * 1024;

/// The proxy did not open the tunnel: its status, never its answer's text.
#[derive(Debug)]
pub(super) struct Refused(pub(super) u16);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the proxy answered CONNECT with status {}", self.0)?;
        if self.0 == 407 {
            f.write_str("; it asks for a user and a password, which go in the proxy's URL")?;
        }
        Ok(())
    }
}

impl std::error::Error for Refused {}

impl Proxy {
    fn addresses(&self) -> io::Result<Vec<SocketAddr>> {
        (self.host.as_str(), self.port)
            .to_socket_addrs()
            .map(Iterator::collect)
    }

    /// Ask the proxy, over the connection to it, for a tunnel to
    /// `authority` (`HOST:PORT`). When this returns the connection is the
    /// tunnel: nothing was read past the proxy's answer.
    pub(super) fn open(
        &self,
        authority: &str,
        transport: &mut (impl Read + Write + ?Sized),
    ) -> io::Result<()> {
        let mut request = format!(
            "CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\nUser-Agent: gripsack\r\n"
        );
        if let Some(authorization) = &self.authorization {
            request.push_str("Proxy-Authorization: ");
            request.push_str(authorization);
            request.push_str("\r\n");
        }
        request.push_str("\r\n");
        transport.write_all(request.as_bytes())?;
        transport.flush()?;
        // Byte by byte: what follows the blank line belongs to the origin.
        let mut answer = Vec::new();
        let mut byte = [0];
        while !answer.ends_with(b"\r\n\r\n") {
            if answer.len() >= ANSWER_BYTES {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "the proxy's answer to CONNECT is too long",
                ));
            }
            if transport.read(&mut byte)? == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            answer.extend(byte);
        }
        match status(&answer) {
            Some(200..=299) => Ok(()),
            Some(status) => Err(io::Error::other(Refused(status))),
            None => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the proxy's answer to CONNECT is not an HTTP response",
            )),
        }
    }
}

/// The status of `HTTP/1.x NNN …`.
fn status(answer: &[u8]) -> Option<u16> {
    let line = answer.split(|byte| *byte == b'\r').next()?;
    let mut words = std::str::from_utf8(line).ok()?.split(' ');
    words.next()?.strip_prefix("HTTP/1.")?;
    let code = words.next()?;
    (code.len() == 3).then(|| code.parse().ok())?
}

/// Every connection of a tunnelling agent goes to the proxy, whatever host
/// the request names: the proxy resolves that name, not this machine.
pub(super) struct Resolver(pub(super) Arc<Proxy>);

impl ureq::Resolver for Resolver {
    fn resolve(&self, _netloc: &str) -> io::Result<Vec<SocketAddr>> {
        self.0.addresses()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    /// A connection that answers with `answer` and keeps what was written.
    struct Wire {
        answer: Cursor<Vec<u8>>,
        written: Vec<u8>,
    }

    impl Wire {
        fn answering(answer: &str) -> Self {
            Self {
                answer: Cursor::new(answer.as_bytes().to_vec()),
                written: Vec::new(),
            }
        }
    }

    impl Read for Wire {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            self.answer.read(buffer)
        }
    }

    impl Write for Wire {
        fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
            self.written.write(buffer)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn the_tunnel_is_asked_for_by_authority_and_nothing_is_read_past_the_answer() {
        let proxy = Proxy::parse("http://user:secret@proxy.corp.example:3128").unwrap();
        let mut wire = Wire::answering("HTTP/1.1 200 Connection established\r\n\r\nTLS");
        proxy.open("api.github.com:443", &mut wire).unwrap();
        assert_eq!(
            String::from_utf8(wire.written).unwrap(),
            "CONNECT api.github.com:443 HTTP/1.1\r\nHost: api.github.com:443\r\n\
             User-Agent: gripsack\r\nProxy-Authorization: Basic dXNlcjpzZWNyZXQ=\r\n\r\n"
        );
        let mut rest = String::new();
        wire.answer.read_to_string(&mut rest).unwrap();
        assert_eq!(rest, "TLS");
    }

    #[test]
    fn a_proxy_that_refuses_is_named_by_its_status_alone() {
        let proxy = Proxy::parse("http://user:secret@proxy.corp.example:3128").unwrap();
        for (answer, said) in [
            (
                "HTTP/1.1 403 Forbidden\r\nX-Reason: secret\r\n\r\n",
                "the proxy answered CONNECT with status 403",
            ),
            (
                "HTTP/1.0 407 Proxy Authentication Required\r\n\r\n",
                "the proxy answered CONNECT with status 407; it asks for a user and a password, which go in the proxy's URL",
            ),
            (
                "SSH-2.0-OpenSSH\r\n\r\n",
                "the proxy's answer to CONNECT is not an HTTP response",
            ),
        ] {
            let error = proxy
                .open("api.github.com:443", &mut Wire::answering(answer))
                .unwrap_err();
            assert_eq!(error.to_string(), said);
        }
        let cut = proxy
            .open("api.github.com:443", &mut Wire::answering("HTTP/1.1 200"))
            .unwrap_err();
        assert_eq!(cut.kind(), io::ErrorKind::UnexpectedEof);
        let endless = "HTTP/1.1 200 OK\r\n".to_owned() + &"X: y\r\n".repeat(4096);
        let long = proxy
            .open("api.github.com:443", &mut Wire::answering(&endless))
            .unwrap_err();
        assert_eq!(long.kind(), io::ErrorKind::InvalidData);
    }
}
