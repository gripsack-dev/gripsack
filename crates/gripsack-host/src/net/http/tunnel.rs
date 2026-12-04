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

use std::io::{self, Read, Write};
use std::net::{SocketAddr, ToSocketAddrs};
use std::sync::Arc;

/// The most bytes of a proxy's answer to `CONNECT` that are read.
const ANSWER_BYTES: usize = 16 * 1024;

/// An HTTP proxy. Deliberately not `Debug`: its URL may carry a password.
pub(super) struct Proxy {
    host: String,
    port: u16,
    /// The whole `Proxy-Authorization` value, when the URL names a user.
    authorization: Option<String>,
}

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
    /// `http://[USER[:PASSWORD]@]HOST[:PORT]`, or the same without the
    /// scheme. Anything else is not a proxy this client can use: another
    /// scheme (a SOCKS or an `https` proxy), a path, a query.
    pub(super) fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let url = if text.contains("://") {
            url::Url::parse(text)
        } else {
            url::Url::parse(&format!("http://{text}"))
        }
        .ok()?;
        if url.scheme() != "http" || url.path() != "/" || url.query().is_some() {
            return None;
        }
        let host = url.host_str()?.trim_matches(['[', ']']).to_owned();
        let authorization = (!url.username().is_empty() || url.password().is_some()).then(|| {
            let user = unescaped(url.username());
            let password = unescaped(url.password().unwrap_or_default());
            let mut pair = user;
            pair.push(b':');
            pair.extend(password);
            format!("Basic {}", base64(&pair))
        });
        Some(Self {
            host,
            port: url.port().unwrap_or(80),
            authorization,
        })
    }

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

/// `text` with its `%XX` escapes replaced by the bytes they stand for.
fn unescaped(text: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((first, tail)) = rest.split_first() {
        let escaped = (*first == b'%')
            .then(|| tail.get(..2))
            .flatten()
            .and_then(|digits| std::str::from_utf8(digits).ok())
            .and_then(|digits| u8::from_str_radix(digits, 16).ok());
        match escaped {
            Some(byte) => {
                bytes.push(byte);
                rest = tail.get(2..).unwrap_or_default();
            }
            None => {
                bytes.push(*first);
                rest = tail;
            }
        }
    }
    bytes
}

/// Base64 with padding (RFC 4648, 4).
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::new();
    for chunk in bytes.chunks(3) {
        let mut group = [0u8; 3];
        for (slot, byte) in group.iter_mut().zip(chunk) {
            *slot = *byte;
        }
        let [a, b, c] = group;
        let sextets = [
            a >> 2,
            (a & 0x03) << 4 | b >> 4,
            (b & 0x0f) << 2 | c >> 6,
            c & 0x3f,
        ];
        for (index, sextet) in sextets.into_iter().enumerate() {
            if index <= chunk.len() {
                let letter = ALPHABET.get(usize::from(sextet)).copied().unwrap_or(b'=');
                text.push(char::from(letter));
            } else {
                text.push('=');
            }
        }
    }
    text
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
    fn a_proxy_is_an_http_url_or_a_bare_authority_and_nothing_else() {
        let at = |text: &str| Proxy::parse(text).map(|proxy| (proxy.host, proxy.port));
        assert_eq!(
            at("http://proxy.corp.example:3128"),
            Some(("proxy.corp.example".into(), 3128))
        );
        assert_eq!(
            at(" http://proxy.corp.example/ "),
            Some(("proxy.corp.example".into(), 80))
        );
        assert_eq!(
            at("proxy.corp.example:8080"),
            Some(("proxy.corp.example".into(), 8080))
        );
        assert_eq!(at("http://[::1]:3128"), Some(("::1".into(), 3128)));
        for text in [
            "",
            "nonsense://proxy.corp.example",
            "https://proxy.corp.example",
            "socks5://proxy.corp.example:1080",
            "http://proxy.corp.example/path",
            "http://proxy.corp.example?query",
            "http://",
        ] {
            assert!(at(text).is_none(), "{text:?}");
        }
    }

    #[test]
    fn a_user_in_the_url_is_basic_authorization_for_the_proxy() {
        let authorization = |text: &str| Proxy::parse(text).and_then(|proxy| proxy.authorization);
        assert_eq!(authorization("http://proxy.corp.example:3128"), None);
        // RFC 7617's example, and an escaped `@` in a password.
        assert_eq!(
            authorization("http://Aladdin:open%20sesame@proxy.corp.example").as_deref(),
            Some("Basic QWxhZGRpbjpvcGVuIHNlc2FtZQ==")
        );
        assert_eq!(
            authorization("user:p%40ss@proxy.corp.example:3128").as_deref(),
            Some("Basic dXNlcjpwQHNz")
        );
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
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
