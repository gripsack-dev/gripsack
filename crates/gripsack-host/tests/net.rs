//! Spec: docs/spec/store.md
//!
//! `RealNet` against the network it meets behind a company's proxy
//! ("Credentials and the network's settings"): a TLS server on loopback
//! whose certificate is signed by an authority no trust store knows
//! (`fixtures/tls/`), and a forward proxy on loopback that tunnels every
//! `CONNECT` to it, whatever host the client asked for. Together they are a
//! proxy that re-signs TLS, so a request for `https://api.github.com/` is a
//! real request of the adapter: its proxy choice, its roots, its handshake
//! and its headers, with nothing left out but the wire to the internet.

use gripsack_engine::fetch::bearer::bearer;
use gripsack_engine::port::conformance::{self, NET_BODY, Served};
use gripsack_engine::port::{Net, NetError, NetLimits};
use gripsack_host::net::{NetEnv, RealNet};
use gripsack_kernel::mirror::Rule;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const AUTHORITY: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/tls/ca.pem");
const LEAF: &[u8] = include_bytes!("fixtures/tls/leaf.pem");
const LEAF_KEY: &[u8] = include_bytes!("fixtures/tls/leaf.key");

const PUBLIC: &str = "canary-public-0123456789";
const ENTERPRISE: &str = "canary-enterprise-0123456789";

const LIMITS: NetLimits = NetLimits {
    bytes: 1 << 20,
    time: Duration::from_secs(20),
};

/// One request the TLS server answered.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Seen {
    host: String,
    path: String,
    authorization: Option<String>,
}

#[derive(Default)]
struct Record {
    /// Requests that arrived inside TLS, in order.
    seen: Mutex<Vec<Seen>>,
    /// The whole head of every `CONNECT` the proxy received.
    connects: Mutex<Vec<String>>,
    /// The whole head of every request that arrived inside TLS.
    heads: Mutex<Vec<String>>,
    /// The proxy answers every `CONNECT` with 403.
    refuse: AtomicBool,
    done: AtomicBool,
}

/// The origin and the proxy. Both stop when this is dropped.
struct Network {
    record: Arc<Record>,
    origin: u16,
    proxy: u16,
}

impl Drop for Network {
    fn drop(&mut self) {
        self.record.done.store(true, Ordering::Relaxed);
    }
}

fn head(stream: &mut impl Read) -> io::Result<String> {
    let mut head = Vec::new();
    let mut byte = [0];
    while !head.ends_with(b"\r\n\r\n") {
        if stream.read(&mut byte)? == 0 || head.len() > 16 * 1024 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        head.push(byte[0]);
    }
    Ok(String::from_utf8_lossy(&head).into_owned())
}

fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines().skip(1).find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.eq_ignore_ascii_case(name).then_some(value.trim())
    })
}

/// What the origin answers, by path alone:
/// `…/hop/URL` redirects to `URL`, `…/absent` is 404, `…/denied` is 401 and
/// anything else is the conformance body.
fn answer(path: &str) -> Vec<u8> {
    if let Some((_, target)) = path.split_once("/hop/") {
        return format!(
            "HTTP/1.1 302 Found\r\nLocation: {target}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
        .into_bytes();
    }
    let status = if path.ends_with("/absent") {
        "404 Not Found"
    } else if path.ends_with("/denied") {
        "401 Unauthorized"
    } else {
        let mut answer = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            NET_BODY.len()
        )
        .into_bytes();
        answer.extend_from_slice(NET_BODY);
        return answer;
    };
    format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").into_bytes()
}

/// One TLS connection of the origin. A client that refuses the certificate
/// ends the handshake, which is an error here and nothing to report.
fn serve(stream: TcpStream, tls: Arc<rustls::ServerConfig>, record: &Record) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let connection = rustls::ServerConnection::new(tls).map_err(io::Error::other)?;
    let mut stream = rustls::StreamOwned::new(connection, stream);
    let head = head(&mut stream)?;
    // The request target as it was written. Inside a tunnel too it is the
    // origin form (RFC 9112, 3.2.1), so every path asserted below is one.
    let path = head.split(' ').nth(1).unwrap_or_default().to_owned();
    record.heads.lock().unwrap().push(head.clone());
    record.seen.lock().unwrap().push(Seen {
        host: header(&head, "host").unwrap_or_default().to_owned(),
        path: path.clone(),
        authorization: header(&head, "authorization").map(str::to_owned),
    });
    stream.write_all(&answer(&path))?;
    stream.conn.send_close_notify();
    stream.flush()
}

/// One connection of the proxy: a `CONNECT` to anywhere is a tunnel to the
/// origin.
fn tunnel(mut client: TcpStream, origin: u16, record: &Record) -> io::Result<()> {
    client.set_read_timeout(Some(Duration::from_secs(10)))?;
    let head = head(&mut client)?;
    record.connects.lock().unwrap().push(head.clone());
    if !head.starts_with("CONNECT ") {
        return client.write_all(b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\n\r\n");
    }
    if record.refuse.load(Ordering::Relaxed) {
        return client.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n");
    }
    let mut upstream = TcpStream::connect(("127.0.0.1", origin))?;
    client.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")?;
    let (mut client_read, mut upstream_write) = (client.try_clone()?, upstream.try_clone()?);
    let forward = std::thread::spawn(move || {
        let _ = io::copy(&mut client_read, &mut upstream_write);
        let _ = upstream_write.shutdown(Shutdown::Write);
    });
    let _ = io::copy(&mut upstream, &mut client);
    let _ = client.shutdown(Shutdown::Write);
    let _ = forward.join();
    Ok(())
}

/// Accept until `done`, each connection on a thread of its own.
fn listen(
    listener: TcpListener,
    record: Arc<Record>,
    each: impl Fn(TcpStream, &Record) -> io::Result<()> + Send + Sync + 'static,
) {
    listener.set_nonblocking(true).unwrap();
    let each = Arc::new(each);
    std::thread::spawn(move || {
        while !record.done.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((stream, _)) => {
                    stream.set_nonblocking(false).unwrap();
                    let (each, record) = (Arc::clone(&each), Arc::clone(&record));
                    std::thread::spawn(move || {
                        let _ = each(stream, &record);
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(error) => panic!("loopback accept failed: {error}"),
            }
        }
    });
}

impl Network {
    fn start() -> Self {
        let chain: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(LEAF)
            .collect::<Result<_, _>>()
            .unwrap();
        let key = PrivateKeyDer::from_pem_slice(LEAF_KEY).unwrap();
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let tls = Arc::new(
            rustls::ServerConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(chain, key)
                .unwrap(),
        );
        let record = Arc::new(Record::default());
        let origin = TcpListener::bind("127.0.0.1:0").unwrap();
        let proxy = TcpListener::bind("127.0.0.1:0").unwrap();
        let network = Self {
            record: Arc::clone(&record),
            origin: origin.local_addr().unwrap().port(),
            proxy: proxy.local_addr().unwrap().port(),
        };
        listen(origin, Arc::clone(&record), move |stream, record| {
            serve(stream, Arc::clone(&tls), record)
        });
        let port = network.origin;
        listen(proxy, record, move |stream, record| {
            tunnel(stream, port, record)
        });
        network
    }

    fn proxy_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.proxy)
    }

    /// The origin without the proxy.
    fn direct(&self, path: &str) -> String {
        format!("https://127.0.0.1:{}{path}", self.origin)
    }

    fn seen(&self) -> Vec<Seen> {
        self.record.seen.lock().unwrap().clone()
    }

    /// The target of every `CONNECT`, in order.
    fn connects(&self) -> Vec<String> {
        let heads = self.record.connects.lock().unwrap();
        heads
            .iter()
            .map(|head| head.split(' ').nth(1).unwrap_or_default().to_owned())
            .collect()
    }

    fn connect_heads(&self) -> String {
        self.record.connects.lock().unwrap().concat()
    }
}

fn authority() -> gripsack_host::authority::Authority {
    gripsack_host::authority::Authority::acquire().unwrap()
}

fn net(pairs: &[(&str, &str)]) -> RealNet {
    RealNet::from_env(
        authority().clocks(),
        &authority().system(),
        &NetEnv::from_pairs(
            pairs
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).into())),
        ),
    )
}

fn body(net: &RealNet, url: &str) -> Vec<u8> {
    let mut bytes = Vec::new();
    net.get(url, None, &[], LIMITS)
        .unwrap_or_else(|error| panic!("{url}: {error}"))
        .read_to_end(&mut bytes)
        .unwrap();
    bytes
}

/// The text of a failure, as a diagnostic and as a debug print.
fn failure(error: &NetError) -> String {
    format!("{error} {error:?}")
}

// claim: NET-5
#[test]
fn an_authority_in_ssl_cert_file_is_trusted_and_without_it_the_certificate_is_named() {
    let network = Network::start();

    // The whole transfer suite over real TLS, verified against the file.
    let trusting = net(&[("SSL_CERT_FILE", AUTHORITY)]);
    conformance::net_transfers(
        &trusting,
        Served {
            present: &network.direct("/present"),
            absent: &network.direct("/absent"),
        },
    );
    let answered = network.seen().len();
    assert!(answered >= 3, "{answered}");

    // Without it the handshake is refused before any request is sent, and
    // the failure says it was the certificate and what to set.
    let error = net(&[])
        .get(&network.direct("/present"), None, &[], LIMITS)
        .unwrap_err();
    let text = failure(&error);
    assert!(matches!(error, NetError::Other(_)), "{text}");
    assert!(text.contains("certificate"), "{text}");
    assert!(text.contains("SSL_CERT_FILE"), "{text}");
    assert_eq!(network.seen().len(), answered);

    // A file that holds another authority does not help either.
    let other = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(other.path(), LEAF).unwrap();
    let error = net(&[("SSL_CERT_FILE", other.path().to_str().unwrap())])
        .get(&network.direct("/present"), None, &[], LIMITS)
        .unwrap_err();
    assert!(failure(&error).contains("certificate"));
    assert_eq!(network.seen().len(), answered);
}

// claim: NET-5
#[test]
fn the_proxy_is_used_for_every_request_no_proxy_excepts_a_host_and_tls_is_still_verified() {
    let network = Network::start();
    let proxy = network.proxy_url();

    // Each spelling the spec names. The host is one this machine may not
    // even resolve: the proxy is asked, not the name service.
    for (round, name) in ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"]
        .into_iter()
        .enumerate()
    {
        let net = net(&[(name, &proxy), ("SSL_CERT_FILE", AUTHORITY)]);
        assert_eq!(
            body(&net, "https://api.github.com/repos/o/r/releases"),
            NET_BODY,
            "{name}"
        );
        assert_eq!(
            network.connects(),
            vec!["api.github.com:443"; round + 1],
            "{name}"
        );
    }
    let last = network.seen().pop().unwrap();
    assert_eq!(
        (last.host.as_str(), last.path.as_str()),
        ("api.github.com", "/repos/o/r/releases")
    );

    // A redirect to another host goes through the proxy again.
    let through = net(&[("HTTPS_PROXY", &proxy), ("SSL_CERT_FILE", AUTHORITY)]);
    let before = network.connects().len();
    body(
        &through,
        "https://github.com/o/r/hop/https://objects.githubusercontent.com/a",
    );
    assert_eq!(
        network.connects()[before..],
        ["github.com:443", "objects.githubusercontent.com:443"]
    );

    // NO_PROXY excepts a host: it is reached directly, the others are not.
    let excepting = net(&[
        ("HTTPS_PROXY", &proxy),
        ("NO_PROXY", "127.0.0.1"),
        ("SSL_CERT_FILE", AUTHORITY),
    ]);
    let before = network.connects().len();
    assert_eq!(body(&excepting, &network.direct("/present")), NET_BODY);
    assert_eq!(network.connects().len(), before);
    body(&excepting, "https://mirror.corp.example/a");
    assert_eq!(network.connects()[before..], ["mirror.corp.example:443"]);

    // HTTP_PROXY is not ours: nothing but https is requested.
    let before = network.connects().len();
    let plain = net(&[("HTTP_PROXY", &proxy), ("SSL_CERT_FILE", AUTHORITY)]);
    assert_eq!(body(&plain, &network.direct("/present")), NET_BODY);
    assert_eq!(network.connects().len(), before);

    // The proxy re-signs TLS. Without its authority the request fails and
    // names the certificate; nothing was sent inside the tunnel.
    let answered = network.seen().len();
    let error = net(&[("HTTPS_PROXY", &proxy)])
        .get(
            "https://api.github.com/repos/o/r/releases",
            None,
            &[],
            LIMITS,
        )
        .unwrap_err();
    let text = failure(&error);
    assert!(text.contains("certificate"), "{text}");
    assert_eq!(network.seen().len(), answered);

    // A proxy variable that is no proxy URL is refused, not skipped.
    let before = network.connects().len();
    let error = net(&[
        ("HTTPS_PROXY", "nonsense://127.0.0.1:1"),
        ("SSL_CERT_FILE", AUTHORITY),
    ])
    .get(&network.direct("/present"), None, &[], LIMITS)
    .unwrap_err();
    assert!(matches!(error, NetError::Other(_)), "{}", failure(&error));
    assert_eq!(network.seen().len(), answered);
    assert_eq!(network.connects().len(), before);
}

// claim: NET-5
#[test]
fn inside_a_tunnel_the_request_is_written_as_to_the_origin() {
    let network = Network::start();
    // The proxy's URL names a user: that is for the proxy alone.
    let proxy = format!("http://user:canary-proxy@127.0.0.1:{}", network.proxy);
    let net = net(&[("HTTPS_PROXY", &proxy), ("SSL_CERT_FILE", AUTHORITY)]);
    let url = "https://api.github.com/repos/o/r/releases?per_page=100&page=1";
    assert_eq!(body(&net, url), NET_BODY);
    assert_eq!(body(&net, "https://ghe.corp.example:8443"), NET_BODY);

    // The tunnel is asked for by host and port, with the proxy's credentials.
    let heads = network.record.connects.lock().unwrap().clone();
    assert_eq!(
        heads,
        [
            "CONNECT api.github.com:443 HTTP/1.1\r\nHost: api.github.com:443\r\n\
             User-Agent: gripsack\r\nProxy-Authorization: Basic dXNlcjpjYW5hcnktcHJveHk=\r\n\r\n",
            "CONNECT ghe.corp.example:8443 HTTP/1.1\r\nHost: ghe.corp.example:8443\r\n\
             User-Agent: gripsack\r\nProxy-Authorization: Basic dXNlcjpjYW5hcnktcHJveHk=\r\n\r\n",
        ]
    );
    // Inside it: the origin form of the target, the origin's `Host`, and
    // nothing of the proxy's.
    let heads = network.record.heads.lock().unwrap().clone();
    let [list, root] = heads.as_slice() else {
        panic!("{heads:?}");
    };
    assert!(
        list.starts_with("GET /repos/o/r/releases?per_page=100&page=1 HTTP/1.1\r\n"),
        "{list}"
    );
    assert_eq!(header(list, "host"), Some("api.github.com"));
    assert!(root.starts_with("GET / HTTP/1.1\r\n"), "{root}");
    assert_eq!(header(root, "host"), Some("ghe.corp.example:8443"));
    for head in &heads {
        assert!(!head.to_ascii_lowercase().contains("proxy-"), "{head}");
        assert!(!head.contains("dXNlcjpjYW5hcnktcHJveHk="), "{head}");
    }

    // A proxy that refuses the tunnel is named by its status; nothing is
    // sent to the origin and the proxy's password is not printed.
    network.record.refuse.store(true, Ordering::Relaxed);
    let error = net
        .get("https://mirror.corp.example/a", None, &[], LIMITS)
        .unwrap_err();
    let text = failure(&error);
    assert!(
        text.contains("the proxy answered CONNECT with status 403"),
        "{text}"
    );
    assert!(text.contains("proxy or request configuration"), "{text}");
    assert!(!text.contains("canary"), "{text}");
    assert_eq!(network.seen().len(), 2);
    // It was asked once: a refusal is not a broken connection to retry.
    assert_eq!(network.record.connects.lock().unwrap().len(), 3);
}

/// Both tokens, the proxy and the authority: the environment of `NET-2`.
fn credentialed(network: &Network) -> RealNet {
    net(&[
        ("GH_TOKEN", PUBLIC),
        ("GH_ENTERPRISE_TOKEN", ENTERPRISE),
        ("GH_HOST", "ghe.corp.example"),
        ("HTTPS_PROXY", &network.proxy_url()),
        ("SSL_CERT_FILE", AUTHORITY),
    ])
}

// claim: NET-2
#[test]
fn a_token_reaches_only_its_own_api_also_across_redirects() {
    let network = Network::start();
    let net = credentialed(&network);
    assert_eq!(
        net.tokens(),
        [
            "https://api.github.com/",
            "https://ghe.corp.example/api/v3/"
        ]
    );
    let public = format!("Bearer {PUBLIC}");
    let enterprise = format!("Bearer {ENTERPRISE}");

    // As the engine asks: the index `bearer` gives for the URL.
    let asked = |url: &str| {
        let token = bearer(url.as_bytes(), net.tokens());
        net.get(url, token, &[], LIMITS)
            .unwrap_or_else(|error| panic!("{url}: {error}"));
    };
    // A release list of each API.
    asked("https://api.github.com/repos/o/r/releases");
    asked("https://ghe.corp.example/api/v3/repos/o/r/releases");
    // Assets, another path of the enterprise host, a mirror.
    asked("https://github.com/o/r/releases/download/v1/a.tar.gz");
    asked("https://objects.githubusercontent.com/a");
    asked("https://ghe.corp.example/o/r/releases/download/v1/a.tar.gz");
    asked("https://mirror.corp.example/github.com/o/r/a.tar.gz");
    // An asset of the enterprise API redirects to a storage host.
    asked(
        "https://ghe.corp.example/api/v3/repos/o/r/releases/assets/7/hop/https://objects.githubusercontent.com/signed",
    );
    // A redirect inside the API keeps the token; a relative one too.
    asked("https://api.github.com/repos/o/old/hop/https://api.github.com/repositories/1");
    asked("https://api.github.com/repos/o/older/hop//repositories/2");
    // A redirect from one API to the other, to the web host and to a mirror.
    asked("https://api.github.com/a/hop/https://ghe.corp.example/api/v3/b");
    asked("https://ghe.corp.example/api/v3/c/hop/https://api.github.com/d");
    asked("https://api.github.com/e/hop/https://github.com/f");
    asked("https://api.github.com/g/hop/https://mirror.corp.example/h");
    // A redirect into an API from outside it gains nothing.
    asked("https://github.com/i/hop/https://api.github.com/j");

    // A caller that names a token for a URL that is not the token's.
    let before = network.seen().len();
    for (url, token) in [
        ("https://github.com/o/r/releases/download/v1/a", 0),
        ("https://objects.githubusercontent.com/a", 1),
        ("https://mirror.corp.example/a", 0),
        ("https://api.github.com/repos/o/r", 1),
        ("https://ghe.corp.example/api/v3/repos/o/r", 0),
        ("https://ghe.corp.example/o/r", 1),
        ("https://api.github.com/repos/o/r", 2),
    ] {
        net.get(url, Some(token), &[], LIMITS).unwrap();
    }
    let seen = network.seen();
    assert_eq!(seen.len(), before + 7);
    assert!(
        seen[before..]
            .iter()
            .all(|request| request.authorization.is_none())
    );

    let carried: Vec<(&str, &str, &str)> = seen
        .iter()
        .filter_map(|request| {
            Some((
                request.host.as_str(),
                request.path.as_str(),
                request.authorization.as_deref()?,
            ))
        })
        .collect();
    assert_eq!(
        carried,
        [
            ("api.github.com", "/repos/o/r/releases", public.as_str()),
            (
                "ghe.corp.example",
                "/api/v3/repos/o/r/releases",
                enterprise.as_str()
            ),
            (
                "ghe.corp.example",
                "/api/v3/repos/o/r/releases/assets/7/hop/https://objects.githubusercontent.com/signed",
                enterprise.as_str()
            ),
            (
                "api.github.com",
                "/repos/o/old/hop/https://api.github.com/repositories/1",
                public.as_str()
            ),
            ("api.github.com", "/repositories/1", public.as_str()),
            (
                "api.github.com",
                "/repos/o/older/hop//repositories/2",
                public.as_str()
            ),
            ("api.github.com", "/repositories/2", public.as_str()),
            (
                "api.github.com",
                "/a/hop/https://ghe.corp.example/api/v3/b",
                public.as_str()
            ),
            (
                "ghe.corp.example",
                "/api/v3/c/hop/https://api.github.com/d",
                enterprise.as_str()
            ),
            (
                "api.github.com",
                "/e/hop/https://github.com/f",
                public.as_str()
            ),
            (
                "api.github.com",
                "/g/hop/https://mirror.corp.example/h",
                public.as_str()
            ),
        ]
    );
    // Every redirect was followed: each target answered, without a token.
    for (host, path) in [
        ("objects.githubusercontent.com", "/signed"),
        ("ghe.corp.example", "/api/v3/b"),
        ("api.github.com", "/d"),
        ("github.com", "/f"),
        ("mirror.corp.example", "/h"),
        ("api.github.com", "/j"),
    ] {
        let target = seen
            .iter()
            .find(|request| request.host == host && request.path == path)
            .unwrap_or_else(|| panic!("{host}{path} was not requested"));
        assert_eq!(target.authorization, None, "{host}{path}");
    }
    // The proxy is somebody else's server too: it saw host names only.
    let heads = network.connect_heads();
    assert!(!heads.to_ascii_lowercase().contains("authorization"));
    assert!(!heads.contains("canary"));
}

// claim: NET-2
#[test]
fn a_redirect_target_is_routed_by_the_mirror_rules_and_gains_no_token() {
    let network = Network::start();
    let net = credentialed(&network);
    let rule = |from: &str, to: &str| Rule {
        from: from.as_bytes().to_vec(),
        to: to.as_bytes().to_vec(),
    };
    let mirrors = [
        rule(
            "https://objects.githubusercontent.com/",
            "https://mirror.corp.example/objects/",
        ),
        rule(
            "https://api.github.com/repositories/",
            "https://mirror.corp.example/repositories/",
        ),
    ];
    let public = format!("Bearer {PUBLIC}");
    // As the engine asks: the first URL already routed, the index `bearer`
    // gives for it, and the rules it went through.
    let asked = |url: &str| {
        let token = bearer(url.as_bytes(), net.tokens());
        net.get(url, token, &mirrors, LIMITS)
            .unwrap_or_else(|error| panic!("{url}: {error}"));
    };
    // The mirror sends a download on to upstream's storage host, which a
    // rule covers: it is asked from the mirror.
    asked(
        "https://mirror.corp.example/github/o/r/a.tar.gz/hop/https://objects.githubusercontent.com/signed",
    );
    // A redirect inside the API would keep the token; routed to the mirror,
    // it loses it.
    asked("https://api.github.com/repos/o/old/hop/https://api.github.com/repositories/1");
    // A target no rule covers goes where it says.
    asked("https://mirror.corp.example/moved/hop/https://github.com/f");

    let all = network.seen();
    let seen: Vec<(&str, &str, Option<&str>)> = all
        .iter()
        .map(|request| {
            (
                request.host.as_str(),
                request.path.as_str(),
                request.authorization.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        seen,
        [
            (
                "mirror.corp.example",
                "/github/o/r/a.tar.gz/hop/https://objects.githubusercontent.com/signed",
                None
            ),
            ("mirror.corp.example", "/objects/signed", None),
            (
                "api.github.com",
                "/repos/o/old/hop/https://api.github.com/repositories/1",
                Some(public.as_str())
            ),
            ("mirror.corp.example", "/repositories/1", None),
            (
                "mirror.corp.example",
                "/moved/hop/https://github.com/f",
                None
            ),
            ("github.com", "/f", None),
        ]
    );
    // No tunnel was asked to a host a rule covers.
    assert!(
        network
            .connects()
            .iter()
            .all(|target| !target.starts_with("objects.githubusercontent.com:")),
        "{:?}",
        network.connects()
    );
}

// claim: NET-2
#[test]
fn an_enterprise_token_goes_nowhere_when_gh_host_names_another_host_or_none() {
    let network = Network::start();
    for host in [None, Some("other.corp.example")] {
        let mut pairs = vec![
            ("GH_ENTERPRISE_TOKEN", ENTERPRISE),
            ("HTTPS_PROXY", network.proxy_url().leak() as &str),
            ("SSL_CERT_FILE", AUTHORITY),
        ];
        pairs.extend(host.map(|host| ("GH_HOST", host)));
        let net = net(&pairs);
        let url = "https://ghe.corp.example/api/v3/repos/o/r/releases";
        for token in [bearer(url.as_bytes(), net.tokens()), Some(0)] {
            net.get(url, token, &[], LIMITS).unwrap();
        }
    }
    let seen = network.seen();
    assert_eq!(seen.len(), 4);
    assert!(seen.iter().all(|request| request.authorization.is_none()));
}

// claim: NET-4
#[test]
fn a_failed_request_and_the_adapter_itself_print_no_token() {
    let network = Network::start();
    let pairs = [
        ("GH_TOKEN", PUBLIC),
        ("GH_ENTERPRISE_TOKEN", ENTERPRISE),
        ("GH_HOST", "ghe.corp.example"),
        ("HTTPS_PROXY", &network.proxy_url()),
        ("SSL_CERT_FILE", AUTHORITY),
    ];
    let env = NetEnv::from_pairs(
        pairs
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).into())),
    );
    let mut printed = format!("{env:?} {:?}", env.settings());
    let net = RealNet::from_env(authority().clocks(), &authority().system(), &env);

    // Refused by the server with the token attached, short of bytes, out
    // of time, a redirect that leaves https, and a certificate nobody
    // trusts: every way a credentialed request ends badly.
    let tight = NetLimits { bytes: 1, ..LIMITS };
    let spent = NetLimits {
        time: Duration::ZERO,
        ..LIMITS
    };
    for (url, limits) in [
        ("https://api.github.com/repos/o/r/denied", LIMITS),
        ("https://ghe.corp.example/api/v3/repos/o/r/denied", LIMITS),
        ("https://api.github.com/repos/o/r/absent", LIMITS),
        ("https://api.github.com/repos/o/r/releases", tight),
        ("https://api.github.com/repos/o/r/releases", spent),
        (
            "https://api.github.com/repos/o/r/hop/http://api.github.com/x",
            LIMITS,
        ),
    ] {
        let token = bearer(url.as_bytes(), net.tokens());
        assert!(token.is_some(), "{url}");
        let error = net.get(url, token, &[], limits).unwrap_err();
        printed.push_str(&failure(&error));
    }
    let seen = network.seen();
    assert!(
        seen.iter().any(|request| request.authorization.is_some()),
        "the failing requests carried no token: the test shows nothing"
    );
    // The cleartext redirect target was never asked.
    assert!(seen.iter().all(|request| request.path != "/x"));

    let untrusting = RealNet::from_env(
        authority().clocks(),
        &authority().system(),
        &NetEnv::from_pairs(
            pairs
                .iter()
                .filter(|(name, _)| *name != "SSL_CERT_FILE")
                .map(|(name, value)| ((*name).to_owned(), (*value).into())),
        ),
    );
    let url = "https://api.github.com/repos/o/r/releases";
    let error = untrusting.get(url, Some(0), &[], LIMITS).unwrap_err();
    printed.push_str(&failure(&error));

    assert!(printed.contains("certificate"), "{printed}");
    assert!(!printed.contains("canary"), "{printed}");
    assert!(!printed.contains(PUBLIC) && !printed.contains(ENTERPRISE));
}
