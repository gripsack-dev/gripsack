//! The helper binary against a local channel, offline: a TLS server on
//! loopback serves two `repodata.json` files and the archives they name,
//! under an authority only `SSL_CERT_FILE` knows. Each test starts the real
//! `gripsack-conda` with a closed environment and speaks protocol 5 to it,
//! as the engine does.

use gripsack_conda_helper::protocol::{
    self, Archive, CondaVersion, DownloadRequest, Request, Response, SolveRequest, SolvedPackage,
    VirtualPackage,
};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::num::NonZeroU64;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const TLS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../crates/gripsack-host/tests/fixtures/tls"
);

fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// One archive of the channel. The helper never opens one, so the bytes
/// only have to be the ones the index names.
struct Entry {
    subdir: &'static str,
    file_name: &'static str,
    name: &'static str,
    version: &'static str,
    depends: &'static [&'static str],
    body: &'static [u8],
}

const ENTRIES: [Entry; 4] = [
    Entry {
        subdir: "linux-64",
        file_name: "tool-1.0-h0_0.conda",
        name: "tool",
        version: "1.0",
        depends: &["libdep >=1", "__glibc >=2.17"],
        body: b"tool 1.0 archive",
    },
    Entry {
        subdir: "linux-64",
        file_name: "tool-2.0-h0_0.conda",
        name: "tool",
        version: "2.0",
        depends: &["libdep >=1", "__glibc >=2.34"],
        body: b"tool 2.0 archive",
    },
    Entry {
        subdir: "noarch",
        file_name: "libdep-1.5-pyh_0.tar.bz2",
        name: "libdep",
        version: "1.5",
        depends: &[],
        body: b"libdep archive",
    },
    Entry {
        subdir: "noarch",
        file_name: "unrelated-9-0.conda",
        name: "unrelated",
        version: "9",
        depends: &[],
        body: b"unrelated archive",
    },
];

fn repodata(subdir: &str) -> Vec<u8> {
    let mut modern = serde_json::Map::new();
    let mut legacy = serde_json::Map::new();
    for entry in ENTRIES.iter().filter(|entry| entry.subdir == subdir) {
        let build = entry
            .file_name
            .rsplit('-')
            .next()
            .and_then(|rest| rest.split('.').next())
            .unwrap();
        let record = serde_json::json!({
            "name": entry.name, "version": entry.version, "build": build,
            "build_number": 0, "depends": entry.depends, "subdir": subdir,
            "sha256": sha256(entry.body), "size": entry.body.len(),
        });
        let table = if entry.file_name.ends_with(".conda") {
            &mut modern
        } else {
            &mut legacy
        };
        table.insert(entry.file_name.to_owned(), record);
    }
    serde_json::to_vec(&serde_json::json!({
        "info": {"subdir": subdir}, "packages": legacy, "packages.conda": modern,
    }))
    .unwrap()
}

/// The channel `https://localhost:PORT/chan`, and every path it was asked.
struct Channel {
    port: u16,
    asked: Arc<Mutex<Vec<String>>>,
}

impl Channel {
    fn start() -> Self {
        let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        for subdir in ["linux-64", "noarch"] {
            files.insert(format!("/chan/{subdir}/repodata.json"), repodata(subdir));
        }
        for entry in &ENTRIES {
            files.insert(
                format!("/chan/{}/{}", entry.subdir, entry.file_name),
                entry.body.to_vec(),
            );
        }
        // An archive whose bytes are not the ones its name promises.
        files.insert("/chan/noarch/swapped-1-0.conda".into(), b"other".to_vec());
        let certificates = CertificateDer::pem_file_iter(Path::new(TLS).join("leaf.pem"))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        let key = PrivateKeyDer::from_pem_file(Path::new(TLS).join("leaf.key")).unwrap();
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let tls = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(certificates, key)
            .unwrap();
        let tls = Arc::new(tls);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let files = Arc::new(files);
        let record = Arc::clone(&asked);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (tls, files, record) =
                    (Arc::clone(&tls), Arc::clone(&files), Arc::clone(&record));
                // A client that refuses the certificate ends the handshake.
                std::thread::spawn(move || answer(stream, tls, &files, &record).ok());
            }
        });
        Self { port, asked }
    }

    fn url(&self) -> String {
        format!("https://localhost:{}/chan", self.port)
    }

    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
}

fn answer(
    stream: TcpStream,
    tls: Arc<rustls::ServerConfig>,
    files: &BTreeMap<String, Vec<u8>>,
    asked: &Mutex<Vec<String>>,
) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let connection = rustls::ServerConnection::new(tls).map_err(io::Error::other)?;
    let mut stream = rustls::StreamOwned::new(connection, stream);
    let mut head = Vec::new();
    let mut byte = [0];
    while !head.ends_with(b"\r\n\r\n") {
        if stream.read(&mut byte)? == 0 || head.len() > 16 * 1024 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        head.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&head).into_owned();
    let mut words = head.split(' ');
    let (method, path) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
    asked.lock().unwrap().push(format!("{method} {path}"));
    let (status, body): (&str, &[u8]) = match files.get(path) {
        Some(body) => ("200 OK", body),
        None => ("404 Not Found", b""),
    };
    let headers = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(headers.as_bytes())?;
    if method != "HEAD" {
        stream.write_all(body)?;
    }
    stream.conn.send_close_notify();
    stream.flush()
}

/// What one helper process did.
struct Run {
    response: Response,
    success: bool,
}

/// Start the helper with exactly `env`, give it `input` and read its frame.
fn run_raw(input: &[u8], env: &[(&str, &str)], dir: &Path) -> Run {
    let mut child = Command::new(env!("CARGO_BIN_EXE_gripsack-conda"))
        .env_clear()
        .envs(env.iter().copied())
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    let output = child.wait_with_output().unwrap();
    let response = protocol::decode_response(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "{error}; stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        )
    });
    Run {
        response,
        success: output.status.success(),
    }
}

fn run(request: &Request, trusted: bool, dir: &Path) -> Run {
    let authority = format!("{TLS}/ca.pem");
    let env: &[(&str, &str)] = if trusted {
        &[("SSL_CERT_FILE", &authority)]
    } else {
        &[]
    };
    run_raw(&protocol::encode_request(request).unwrap(), env, dir)
}

fn conda_version(text: &str) -> CondaVersion {
    text.to_owned().try_into().unwrap()
}

fn bytes(limit: u64) -> NonZeroU64 {
    NonZeroU64::new(limit).unwrap()
}

fn solve(channel: &Channel, specs: &[&str], glibc: &str) -> Request {
    Request::Solve(SolveRequest {
        attempt: 11,
        channels: vec![channel.url()],
        specs: specs.iter().map(|spec| (*spec).to_owned()).collect(),
        platform: "linux-64".into(),
        virtual_packages: [("__unix", "0"), ("__linux", "0"), ("__glibc", glibc)]
            .map(|(name, version)| VirtualPackage {
                name: name.into(),
                version: conda_version(version),
                build: "0".into(),
            })
            .to_vec(),
        cache_dir: None,
    })
}

fn solved(run: Run) -> Vec<SolvedPackage> {
    match run.response {
        Response::Solved(solved) if run.success => {
            assert_eq!(solved.attempt, 11);
            solved.packages
        }
        other => panic!("{other:?}"),
    }
}

fn refused(run: Run) -> String {
    assert!(!run.success);
    match run.response {
        Response::Error(error) => error.message,
        other => panic!("{other:?}"),
    }
}

fn record(entry: &Entry) -> SolvedPackage {
    SolvedPackage {
        name: entry.name.into(),
        version: conda_version(entry.version),
        build: if entry.name == "libdep" {
            "pyh_0"
        } else {
            "h0_0"
        }
        .into(),
        subdir: entry.subdir.into(),
        file_name: entry.file_name.into(),
        sha256: sha256(entry.body),
        size: entry.body.len() as u64,
        channel: 0,
    }
}

#[test]
fn a_solve_is_the_records_of_the_closure_and_follows_the_stated_glibc() {
    let channel = Channel::start();
    let scratch = tempfile::tempdir().unwrap();
    // The newest tool needs glibc 2.34: a lock stated for 2.28 gets 1.0.
    let old = solved(run(
        &solve(&channel, &["tool"], "2.28"),
        true,
        scratch.path(),
    ));
    assert_eq!(old, [record(&ENTRIES[2]), record(&ENTRIES[0])]);
    let new = solved(run(
        &solve(&channel, &["tool"], "2.39"),
        true,
        scratch.path(),
    ));
    assert_eq!(new, [record(&ENTRIES[2]), record(&ENTRIES[1])]);
    // A version limits the package, and `with` adds one.
    let limited = solved(run(
        &solve(&channel, &["tool 1.*", "unrelated"], "2.39"),
        true,
        scratch.path(),
    ));
    let names: Vec<&str> = limited.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["libdep", "tool", "unrelated"]);
    assert_eq!(limited[1].version.as_str(), "1.0");
    // Nothing but the index was asked for, and nothing was left behind.
    assert!(
        channel
            .asked()
            .iter()
            .all(|line| !line.ends_with(".conda") && !line.ends_with(".tar.bz2")),
        "{:?}",
        channel.asked()
    );
    assert_eq!(std::fs::read_dir(scratch.path()).unwrap().count(), 0);
}

#[test]
fn a_solve_that_cannot_be_satisfied_or_trusted_is_an_error_response() {
    let channel = Channel::start();
    let scratch = tempfile::tempdir().unwrap();
    let message = refused(run(
        &solve(&channel, &["tool 3.*"], "2.39"),
        true,
        scratch.path(),
    ));
    assert!(message.starts_with("the solve failed"), "{message}");
    let message = refused(run(
        &solve(&channel, &["tool"], "2.12"),
        true,
        scratch.path(),
    ));
    assert!(message.contains("__glibc"), "{message}");
    // claim: NET-5
    // Without the authority the channel's certificate is refused, and the
    // message says it is the certificate.
    let message = refused(run(
        &solve(&channel, &["tool"], "2.39"),
        false,
        scratch.path(),
    ));
    assert!(message.to_lowercase().contains("certificate"), "{message}");
}

#[test]
fn a_download_writes_one_file_per_archive_named_by_its_digest() {
    let channel = Channel::start();
    let directory = tempfile::tempdir().unwrap();
    let archives: Vec<Archive> = [&ENTRIES[0], &ENTRIES[2]]
        .map(|entry| Archive {
            url: format!("{}/{}/{}", channel.url(), entry.subdir, entry.file_name),
            sha256: sha256(entry.body),
        })
        .to_vec();
    let request = Request::Download(DownloadRequest {
        attempt: 12,
        archives: archives.clone(),
        directory: directory.path().to_str().unwrap().to_owned(),
        max_bytes: bytes(1024),
    });
    let done = run(&request, true, directory.path());
    assert!(
        done.success,
        "{:?}; requests: {:?}",
        done.response,
        channel.asked()
    );
    let Response::Downloaded(done) = done.response else {
        panic!("{:?}", done.response);
    };
    assert_eq!(done.attempt, 12);
    let named: Vec<(&str, u64)> = done
        .files
        .iter()
        .map(|file| (file.sha256.as_str(), file.size))
        .collect();
    assert_eq!(
        named,
        [
            (archives[0].sha256.as_str(), ENTRIES[0].body.len() as u64),
            (archives[1].sha256.as_str(), ENTRIES[2].body.len() as u64),
        ]
    );
    let mut written: Vec<String> = std::fs::read_dir(directory.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    written.sort();
    let mut expected = vec![archives[0].sha256.clone(), archives[1].sha256.clone()];
    expected.sort();
    assert_eq!(written, expected);
    for (archive, entry) in archives.iter().zip([&ENTRIES[0], &ENTRIES[2]]) {
        assert_eq!(
            std::fs::read(directory.path().join(&archive.sha256)).unwrap(),
            entry.body
        );
    }
}

#[test]
fn a_download_that_is_not_what_was_asked_for_leaves_no_file() {
    let channel = Channel::start();
    let download = |url: String, sha256: String, max_bytes: u64, dir: &Path| {
        let request = Request::Download(DownloadRequest {
            attempt: 13,
            archives: vec![Archive { url, sha256 }],
            directory: dir.to_str().unwrap().to_owned(),
            max_bytes: bytes(max_bytes),
        });
        refused(run(&request, true, dir))
    };
    let entry = &ENTRIES[0];
    let good = format!("{}/{}/{}", channel.url(), entry.subdir, entry.file_name);
    let cases: [(String, String, u64, &str); 5] = [
        (
            format!("{}/noarch/swapped-1-0.conda", channel.url()),
            sha256(b"what the lock names"),
            1024,
            "has sha256",
        ),
        (good.clone(), sha256(entry.body), 4, "larger than the limit"),
        (
            format!("{}/noarch/absent-1-0.conda", channel.url()),
            sha256(b"x"),
            1024,
            "404",
        ),
        (
            good.replace("https://", "http://"),
            sha256(entry.body),
            1024,
            "not an https URL",
        ),
        (good.clone(), "ABC".into(), 1024, "is not a sha256"),
    ];
    for (url, sha256, max_bytes, expected) in cases {
        let directory = tempfile::tempdir().unwrap();
        let message = download(url, sha256, max_bytes, directory.path());
        assert!(message.contains(expected), "{expected}: {message}");
        assert_eq!(
            std::fs::read_dir(directory.path()).unwrap().count(),
            0,
            "{expected}"
        );
    }
    // A directory that already holds something is not written into.
    let occupied = tempfile::tempdir().unwrap();
    std::fs::write(occupied.path().join("kept"), b"x").unwrap();
    let message = download(good, sha256(entry.body), 1024, occupied.path());
    assert!(message.contains("is not empty"), "{message}");
    assert_eq!(std::fs::read_dir(occupied.path()).unwrap().count(), 1);
}

#[test]
fn only_protocol_5_solve_and_download_are_served() {
    let scratch = tempfile::tempdir().unwrap();
    let framed = |json: &str| {
        let mut frame = (json.len() as u64).to_le_bytes().to_vec();
        frame.extend_from_slice(json.as_bytes());
        frame
    };
    for kind in ["materialize", "import_pixi", "resolve"] {
        let input = framed(&format!(
            r#"{{"protocol":5,"payload":{{"kind":"{kind}","attempt":1}}}}"#
        ));
        let run = run_raw(&input, &[], scratch.path());
        assert!(!run.success, "{kind}");
        let Response::Error(error) = run.response else {
            panic!("{kind}");
        };
        assert_eq!(error.attempt, None, "{kind}");
        assert!(
            error.message.contains("unknown variant"),
            "{}",
            error.message
        );
    }
    let old = framed(r#"{"protocol":4,"payload":{"kind":"resolve","attempt":1}}"#);
    let message = refused(run_raw(&old, &[], scratch.path()));
    assert!(message.contains("protocol 4"), "{message}");
    // No frame, half a frame, and bytes after the frame.
    let whole = protocol::encode_request(&Request::Download(DownloadRequest {
        attempt: 1,
        archives: Vec::new(),
        directory: scratch.path().to_str().unwrap().to_owned(),
        max_bytes: bytes(1),
    }))
    .unwrap();
    let mut longer = whole.clone();
    longer.push(0);
    for input in [&b""[..], &whole[..whole.len() - 1], &longer] {
        let run = run_raw(input, &[], scratch.path());
        assert!(!run.success);
        assert!(matches!(run.response, Response::Error(_)));
    }
    // Other platforms are not solved for.
    let channel_free = Request::Solve(SolveRequest {
        attempt: 2,
        channels: vec!["https://localhost:1/chan".into()],
        specs: vec!["tool".into()],
        platform: "osx-arm64".into(),
        virtual_packages: Vec::new(),
        cache_dir: None,
    });
    let message = refused(run(&channel_free, true, scratch.path()));
    assert!(message.contains("only linux-64"), "{message}");
}

#[test]
fn persistent_session_serves_multiple_requests_and_reuses_gateway() {
    let channel = Channel::start();
    let scratch = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let download_dir = tempfile::tempdir().unwrap();
    let cert = format!("{TLS}/ca.pem");
    let mut child = Command::new(env!("CARGO_BIN_EXE_gripsack-conda"))
        .arg("--session")
        .env_clear()
        .env("SSL_CERT_FILE", &cert)
        .current_dir(scratch.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();

    let mut exchange = |request: &Request| -> Response {
        let frame = protocol::encode_request(request).unwrap();
        stdin.write_all(&frame).unwrap();
        stdin.flush().unwrap();
        let mut header = [0u8; protocol::FRAME_HEADER_BYTES];
        stdout.read_exact(&mut header).unwrap();
        let len = usize::try_from(u64::from_le_bytes(header)).unwrap();
        let mut resp = vec![0u8; protocol::FRAME_HEADER_BYTES + len];
        resp[..protocol::FRAME_HEADER_BYTES].copy_from_slice(&header);
        stdout
            .read_exact(&mut resp[protocol::FRAME_HEADER_BYTES..])
            .unwrap();
        protocol::decode_response(&resp).unwrap()
    };

    let req1 = Request::Solve(SolveRequest {
        attempt: 10,
        channels: vec![channel.url()],
        specs: vec!["tool".into()],
        platform: "linux-64".into(),
        virtual_packages: vec![VirtualPackage {
            name: "__glibc".into(),
            version: conda_version("2.35"),
            build: "0".into(),
        }],
        cache_dir: Some(cache.path().to_str().unwrap().to_owned()),
    });
    let Response::Solved(s1) = exchange(&req1) else {
        panic!("expected Solved for req1");
    };
    assert_eq!(s1.attempt, 10);
    assert!(
        s1.packages
            .iter()
            .any(|p| p.name == "tool" && p.version.as_str() == "2.0")
    );
    let asks_after_first = channel.asked().len();

    // Second solve in the same session reuses the in-memory Gateway without re-fetching repodata.
    let req2 = Request::Solve(SolveRequest {
        attempt: 11,
        channels: vec![channel.url()],
        specs: vec!["tool".into()],
        platform: "linux-64".into(),
        virtual_packages: vec![VirtualPackage {
            name: "__glibc".into(),
            version: conda_version("2.17"),
            build: "0".into(),
        }],
        cache_dir: Some(cache.path().to_str().unwrap().to_owned()),
    });
    let Response::Solved(s2) = exchange(&req2) else {
        panic!("expected Solved for req2");
    };
    assert_eq!(s2.attempt, 11);
    assert!(
        s2.packages
            .iter()
            .any(|p| p.name == "tool" && p.version.as_str() == "1.0")
    );
    assert_eq!(
        channel.asked().len(),
        asks_after_first,
        "second solve in persistent session should reuse in-memory repodata gateway"
    );

    // Third request in the same session downloads one archive.
    let entry = &ENTRIES[0];
    let expected_sha = sha256(entry.body);
    let req3 = Request::Download(DownloadRequest {
        attempt: 12,
        archives: vec![Archive {
            url: format!("{}/{}/{}", channel.url(), entry.subdir, entry.file_name),
            sha256: expected_sha.clone(),
        }],
        directory: download_dir.path().to_str().unwrap().to_owned(),
        max_bytes: bytes(1024),
    });
    let Response::Downloaded(d3) = exchange(&req3) else {
        panic!("expected Downloaded for req3");
    };
    assert_eq!(d3.attempt, 12);
    assert_eq!(d3.files.len(), 1);
    assert_eq!(d3.files[0].sha256, expected_sha);

    // Closing stdin cleanly ends the session with exit code 0.
    drop(stdin);
    let status = child.wait().unwrap();
    assert!(status.success(), "session exited with {status}");
}
