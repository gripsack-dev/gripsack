//! Spec: docs/spec/store.md
//!
//! What the network's settings and URLs say: the enterprise host, which hosts
//! go past the proxy, and the proxy itself. Pure: it takes text and returns
//! names (component `host_pure`, D-0122).

use gripsack_engine::port::TokenHost;
use std::ffi::OsStr;

/// `GH_HOST` as the bare DNS name the spec asks for, in lower case. Anything
/// else (a scheme, a port, a path, a user) binds the enterprise token to
/// nothing, and is not kept: it is not a name to print.
pub(super) fn enterprise_host(host: Option<&OsStr>) -> TokenHost {
    let Some(host) = host else {
        return TokenHost::Unset;
    };
    let host = host.to_string_lossy().trim().to_ascii_lowercase();
    if host.is_empty() {
        return TokenHost::Unset;
    }
    let label = |label: &str| {
        !label.is_empty()
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    };
    if host.split('.').all(label) {
        TokenHost::Named(host)
    } else {
        TokenHost::NotAHost
    }
}

/// The `HOST:PORT` of an `https` URL as a `CONNECT` names it: an IPv6
/// address in brackets, the port always written.
pub(super) fn authority(url: &str) -> Option<String> {
    let url = url::Url::parse(url).ok()?;
    let port = url.port_or_known_default()?;
    Some(format!("{}:{port}", url.host_str()?))
}

/// Use the same URL parser as the transport. Splitting authority text by hand
/// can attach a token to a different host when backslashes/userinfo normalize.
pub(super) fn host_port(value: &str) -> Option<(String, Option<String>)> {
    let url = url::Url::parse(value).ok()?;
    let host = url
        .host_str()?
        .trim_matches(['[', ']'])
        .to_ascii_lowercase();
    Some((host, url.port().map(|port| port.to_string())))
}

pub(super) fn entry_matches(entry: &str, host: &str, port: Option<&str>) -> bool {
    if entry == "*" {
        return true;
    }
    let (entry_host, entry_port) = match entry.rsplit_once(':') {
        Some((host, port)) if port.bytes().all(|byte| byte.is_ascii_digit()) => (host, Some(port)),
        _ => (entry, None),
    };
    if entry_port.is_some_and(|wanted| Some(wanted) != port) {
        return false;
    }
    let entry_host = entry_host.trim_start_matches('.').to_ascii_lowercase();
    host == entry_host
        || host
            .strip_suffix(&entry_host)
            .is_some_and(|prefix| prefix.ends_with('.'))
}

/// An HTTP proxy. Deliberately not `Debug`: its URL may carry a password.
pub(super) struct Proxy {
    pub(super) host: String,
    pub(super) port: u16,
    /// The whole `Proxy-Authorization` value, when the URL names a user.
    pub(super) authorization: Option<String>,
}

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

#[cfg(test)]
mod tests {
    use super::*;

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
}
