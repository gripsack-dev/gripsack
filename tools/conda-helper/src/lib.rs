//! `gripsack-conda`: the out-of-process Conda helper. It solves and it
//! downloads, and nothing else (docs/spec/store.md, "Conda"; D-0025).
//!
//! One process serves one request of protocol 5: one frame on standard
//! input, one frame on standard output, both defined by the engine's
//! `fetch/conda/protocol.rs`, which is compiled here as a module.
//!
//! * `solve` reads the repodata of the given channels over anonymous HTTPS
//!   and solves with `rattler_solve` (resolvo, strict channel priority)
//!   against the virtual packages the request states. It answers with one
//!   record per package and no URL: the engine composes them.
//! * `download` fetches archives by URL into the directory the request
//!   names, one file per archive, named by the SHA-256 it must have.
//!
//! It never sees the store, extracts nothing, links nothing and runs no
//! package's script. Its answer is advisory: the engine checks every record
//! and hashes every file again.

#[path = "../../../crates/gripsack-engine/src/fetch/conda/protocol.rs"]
pub mod protocol;

use std::collections::{BTreeSet, HashMap};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::str::FromStr;
use std::sync::Arc;

use protocol::{
    Archive, CondaVersion, DownloadRequest, DownloadedFile, DownloadedResponse, ErrorResponse,
    Request, Response, SolveRequest, SolvedPackage, SolvedResponse,
};
use rattler_conda_types::{
    Channel, GenericVirtualPackage, MatchSpec, PackageName, ParseStrictness, RepoDataRecord,
    Subdir, Version,
};
use rattler_networking::LazyClient;
use rattler_repodata_gateway::Gateway;
use rattler_solve::{ChannelPriority, RepoDataIter, SolveStrategy, SolverImpl, SolverTask};
use sha2::{Digest, Sha256};

/// The one platform (`PLATFORM-LINUX-X64-2026-10-09`).
const PLATFORM: &str = "linux-64";
/// Archives fetched at a time.
const CONCURRENT_DOWNLOADS: usize = 8;

type HResult<T> = Result<T, String>;

/// Serve requests on standard input.
///
/// Without `--session`, serves exactly one frame and refuses empty, truncated,
/// or trailing bytes (`channel.rs` framing contract). With `--session` (`#863`),
/// serves length-prefixed frames in a loop until clean EOF, reusing one Tokio
/// runtime, one HTTP client, and one cached `Gateway` across requests.
pub fn serve() -> ExitCode {
    if std::env::args_os().skip(1).any(|arg| arg == "--session") {
        return serve_session();
    }
    serve_once()
}

/// Cached repodata gateway keyed by optional persistent cache directory.
struct CachedGateway {
    cache_key: Option<PathBuf>,
    _temp_cache: Option<tempfile::TempDir>,
    gateway: Gateway,
}

impl CachedGateway {
    fn get_or_build<'a>(
        slot: &'a mut Option<Self>,
        http: &reqwest::Client,
        cache_dir: Option<&str>,
    ) -> HResult<&'a Gateway> {
        let key = cache_dir.map(PathBuf::from);
        let reuse = slot
            .as_ref()
            .is_some_and(|existing| existing.cache_key == key);
        if !reuse {
            let (temp_cache, cache_path) = match &key {
                Some(path) => (None, path.clone()),
                None => {
                    let temp = tempfile::Builder::new()
                        .prefix("gripsack-conda-")
                        .tempdir()
                        .map_err(|error| format!("cannot make a cache directory: {error}"))?;
                    let path = temp.path().to_path_buf();
                    (Some(temp), path)
                }
            };
            let gateway = Gateway::builder()
                .with_client(LazyClient::from(http.clone()))
                .with_cache_dir(&cache_path)
                .finish();
            *slot = Some(Self {
                cache_key: key,
                _temp_cache: temp_cache,
                gateway,
            });
        }
        slot.as_ref()
            .map(|entry| &entry.gateway)
            .ok_or_else(|| "gateway cache was not initialized".to_owned())
    }
}

/// Serve one request frame on standard input.
fn serve_once() -> ExitCode {
    let mut output = io::stdout().lock();
    // One byte more than the largest frame, so a longer input is seen.
    let limit = protocol::MAX_REQUEST_BYTES + protocol::FRAME_HEADER_BYTES as u64 + 1;
    let mut input = Vec::new();
    if let Err(error) = io::stdin().lock().take(limit).read_to_end(&mut input) {
        return refuse(
            &mut output,
            None,
            format!("cannot read the request: {error}"),
        );
    }
    // The whole request is admitted before anything is asked of the network.
    let request = match protocol::decode_request(&input) {
        Ok(request) => request,
        Err(error) => return refuse(&mut output, None, error.to_string()),
    };
    let attempt = request.attempt();
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            return refuse(
                &mut output,
                Some(attempt),
                format!("cannot start the runtime: {error}"),
            );
        }
    };
    let http = match client() {
        Ok(http) => http,
        Err(message) => return refuse(&mut output, Some(attempt), message),
    };
    let mut gateway = None;
    let answer = handle_request(&runtime, &http, &mut gateway, request);
    match answer {
        Ok(response) => match send(&mut output, &response) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => refuse(&mut output, Some(attempt), error),
        },
        Err(message) => refuse(&mut output, Some(attempt), message),
    }
}

/// Read one length-prefixed frame from `input`. Returns `Ok(None)` on clean
/// EOF before the header; returns `Err` on partial or oversized frames.
fn read_session_frame(input: &mut impl Read) -> HResult<Option<Vec<u8>>> {
    let mut header = [0u8; protocol::FRAME_HEADER_BYTES];
    let mut read_so_far = 0usize;
    while read_so_far < header.len() {
        let got = input
            .read(&mut header[read_so_far..])
            .map_err(|error| format!("cannot read the request: {error}"))?;
        if got == 0 {
            if read_so_far == 0 {
                return Ok(None);
            }
            return Err(protocol::FrameError::Truncated.to_string());
        }
        read_so_far += got;
    }
    let length = u64::from_le_bytes(header);
    if length > protocol::MAX_REQUEST_BYTES {
        return Err(protocol::FrameError::Oversize {
            limit: protocol::MAX_REQUEST_BYTES,
            actual: length,
        }
        .to_string());
    }
    let body_len = usize::try_from(length).map_err(|_| {
        protocol::FrameError::Oversize {
            limit: protocol::MAX_REQUEST_BYTES,
            actual: length,
        }
        .to_string()
    })?;
    let mut frame = vec![0u8; protocol::FRAME_HEADER_BYTES + body_len];
    frame[..protocol::FRAME_HEADER_BYTES].copy_from_slice(&header);
    input
        .read_exact(&mut frame[protocol::FRAME_HEADER_BYTES..])
        .map_err(|error| {
            if error.kind() == io::ErrorKind::UnexpectedEof {
                protocol::FrameError::Truncated.to_string()
            } else {
                format!("cannot read the request: {error}")
            }
        })?;
    Ok(Some(frame))
}

/// Serve multiple length-prefixed protocol-5 requests until clean EOF (`#863`).
fn serve_session() -> ExitCode {
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            return refuse(
                &mut output,
                None,
                format!("cannot start the runtime: {error}"),
            );
        }
    };
    let http = match client() {
        Ok(http) => http,
        Err(message) => return refuse(&mut output, None, message),
    };
    let mut gateway: Option<CachedGateway> = None;
    loop {
        let frame = match read_session_frame(&mut input) {
            Ok(Some(frame)) => frame,
            Ok(None) => return ExitCode::SUCCESS,
            Err(message) => return refuse(&mut output, None, message),
        };
        let request = match protocol::decode_request(&frame) {
            Ok(request) => request,
            Err(error) => {
                if send(
                    &mut output,
                    &Response::Error(ErrorResponse {
                        attempt: None,
                        message: error.to_string(),
                    }),
                )
                .is_err()
                {
                    return ExitCode::FAILURE;
                }
                continue;
            }
        };
        let attempt = request.attempt();
        let response = match handle_request(&runtime, &http, &mut gateway, request) {
            Ok(response) => response,
            Err(message) => Response::Error(ErrorResponse {
                attempt: Some(attempt),
                message,
            }),
        };
        if send(&mut output, &response).is_err() {
            return ExitCode::FAILURE;
        }
    }
}

fn handle_request(
    runtime: &tokio::runtime::Runtime,
    http: &reqwest::Client,
    gateway: &mut Option<CachedGateway>,
    request: Request,
) -> HResult<Response> {
    let attempt = request.attempt();
    match request {
        Request::Solve(request) => {
            let gw = CachedGateway::get_or_build(gateway, http, request.cache_dir.as_deref())?;
            runtime
                .block_on(solve(request, gw))
                .map(|packages| Response::Solved(SolvedResponse { attempt, packages }))
        }
        Request::Download(request) => runtime
            .block_on(download(request, http))
            .map(|files| Response::Downloaded(DownloadedResponse { attempt, files })),
    }
}

fn send(output: &mut impl Write, response: &Response) -> HResult<()> {
    let frame = protocol::encode_response(response).map_err(|error| error.to_string())?;
    output
        .write_all(&frame)
        .and_then(|()| output.flush())
        .map_err(|error| format!("cannot write the response: {error}"))
}

/// Answer `error` and fail.
fn refuse(output: &mut impl Write, attempt: Option<u64>, message: String) -> ExitCode {
    // When this cannot be written either, the status says the rest.
    let _ = send(output, &Response::Error(ErrorResponse { attempt, message }));
    ExitCode::FAILURE
}

/// An `https` URL without credentials: all this helper ever requests.
fn anonymous_https(text: &str, what: &str) -> HResult<reqwest::Url> {
    let url = reqwest::Url::parse(text).map_err(|error| format!("{what} {text:?}: {error}"))?;
    if url.scheme() != "https" {
        return Err(format!("{what} {text:?} is not an https URL"));
    }
    if !url.username().is_empty() || url.password().is_some() {
        let host = url.host_str().unwrap_or_default();
        return Err(format!("{what} at {host} carries credentials"));
    }
    Ok(url)
}

fn client() -> HResult<reqwest::Client> {
    reqwest::Client::builder()
        .https_only(true)
        .user_agent(concat!("gripsack-conda/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|error| format!("cannot build the HTTP client: {error}"))
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

// ---------------------------------------------------------------------------
// solve
// ---------------------------------------------------------------------------

async fn solve(request: SolveRequest, gateway: &Gateway) -> HResult<Vec<SolvedPackage>> {
    if request.platform != PLATFORM {
        return Err(format!(
            "platform {:?}: only {PLATFORM} is supported",
            request.platform
        ));
    }
    if request.channels.is_empty() {
        return Err("the solve names no channel".into());
    }
    let mut bases = Vec::with_capacity(request.channels.len());
    let mut channels = Vec::with_capacity(request.channels.len());
    for text in &request.channels {
        let url = anonymous_https(text, "channel")?;
        bases.push(format!("{}/", url.as_str().trim_end_matches('/')));
        channels.push(Channel::from_url(url));
    }
    let subdir = Subdir::from_str(&request.platform)
        .map_err(|error| format!("platform {:?}: {error}", request.platform))?;

    let mut virtual_packages = Vec::with_capacity(request.virtual_packages.len());
    for package in &request.virtual_packages {
        let name = PackageName::from_str(&package.name)
            .map_err(|error| format!("virtual package {:?}: {error}", package.name))?;
        let version = Version::from_str(package.version.as_str()).map_err(|error| {
            format!(
                "virtual package {} version {:?}: {error}",
                package.name, package.version
            )
        })?;
        virtual_packages.push(GenericVirtualPackage {
            name,
            version,
            build_string: package.build.clone(),
        });
    }

    if request.specs.is_empty() {
        return Err("the solve names no package".into());
    }
    let mut specs = Vec::with_capacity(request.specs.len());
    for text in &request.specs {
        specs.push(
            MatchSpec::from_str(text, ParseStrictness::Strict)
                .map_err(|error| format!("match specification {text:?}: {error}"))?,
        );
    }

    // The solve needs candidates for the whole dependency graph, so the
    // query follows dependencies.
    let repodata = gateway
        .query(channels, [subdir, Subdir::NoArch], specs.clone())
        .recursive(true)
        .await
        .map_err(|error| format!("cannot read the channels: {}", chain(&error)))?;

    let available: Vec<RepoDataIter<_>> = repodata.repodata.iter().map(RepoDataIter).collect();
    let task = SolverTask {
        available_packages: available,
        locked_packages: Vec::new(),
        pinned_packages: Vec::new(),
        virtual_packages,
        specs,
        constraints: Vec::new(),
        timeout: None,
        channel_priority: ChannelPriority::Strict,
        exclude_newer: None,
        strategy: SolveStrategy::default(),
        dependency_overrides: Vec::new(),
        excluded_candidates: HashMap::new(),
        cancellation_token: None,
    };
    let solution = rattler_solve::resolvo::Solver
        .solve(task)
        .map_err(|error| format!("the solve failed: {error}"))?;

    let mut packages = solution
        .records
        .iter()
        .map(|record| solved(record, &bases))
        .collect::<HResult<Vec<_>>>()?;
    packages.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(packages)
}

/// An error with what caused it, on one line.
fn chain(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}

/// One record of the solve as the protocol carries it. A record that is not
/// at `CHANNEL/SUBDIR/FILE` of a requested channel, or has no SHA-256 or no
/// size, is refused: the engine could not name or check its archive.
fn solved(record: &RepoDataRecord, bases: &[String]) -> HResult<SolvedPackage> {
    let package = &record.package_record;
    let name = package.name.as_normalized().to_owned();
    let url = record.url.as_str();
    // The first channel in priority order that the record's URL is under.
    let (channel, rest) = bases
        .iter()
        .enumerate()
        .find_map(|(index, base)| Some((index, url.strip_prefix(base.as_str())?)))
        .ok_or_else(|| format!("{name}: {url} is in none of the requested channels"))?;
    let file_name = rest
        .strip_prefix(package.subdir.as_str())
        .and_then(|rest| rest.strip_prefix('/'))
        .filter(|file_name| !file_name.is_empty() && !file_name.contains('/'))
        .ok_or_else(|| format!("{name}: {url} is not CHANNEL/{}/FILE", package.subdir))?;
    let sha256 = package
        .sha256
        .as_ref()
        .map(|digest| hex(digest))
        .ok_or_else(|| format!("{name}: the channel gives no sha256 for {file_name}"))?;
    let size = package
        .size
        .ok_or_else(|| format!("{name}: the channel gives no size for {file_name}"))?;
    let version = CondaVersion::try_from(package.version.to_string())
        .map_err(|error| format!("{name}: {error}"))?;
    Ok(SolvedPackage {
        name,
        version,
        build: package.build.clone(),
        subdir: package.subdir.clone(),
        file_name: file_name.to_owned(),
        sha256,
        size,
        channel: channel as u64,
    })
}

// ---------------------------------------------------------------------------
// download
// ---------------------------------------------------------------------------

fn is_sha256(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

async fn download(
    request: DownloadRequest,
    http: &reqwest::Client,
) -> HResult<Vec<DownloadedFile>> {
    let directory = PathBuf::from(&request.directory);
    if !directory.is_absolute() {
        return Err(format!("{:?} is not an absolute path", request.directory));
    }
    let entries = std::fs::read_dir(&directory)
        .map_err(|error| format!("{}: {error}", directory.display()))?;
    if entries.count() != 0 {
        return Err(format!("{} is not empty", directory.display()));
    }
    // Everything is checked before the first request.
    let mut seen = BTreeSet::new();
    let mut wanted = Vec::with_capacity(request.archives.len());
    for archive in request.archives {
        if !is_sha256(&archive.sha256) {
            return Err(format!(
                "{}: {:?} is not a sha256",
                archive.url, archive.sha256
            ));
        }
        let url = anonymous_https(&archive.url, "archive")?;
        if seen.insert(archive.sha256.clone()) {
            wanted.push((url, archive));
        }
    }

    let client = http.clone();
    let limit = Arc::new(tokio::sync::Semaphore::new(CONCURRENT_DOWNLOADS));
    let mut tasks = Vec::with_capacity(wanted.len());
    for (url, archive) in wanted {
        let (client, limit, directory) = (client.clone(), Arc::clone(&limit), directory.clone());
        tasks.push(tokio::spawn(async move {
            let _permit = limit
                .acquire_owned()
                .await
                .map_err(|error| error.to_string())?;
            one(&client, url, &archive, &directory, request.max_bytes.get()).await
        }));
    }
    // In the order of the request; the first failure is the answer.
    let mut files = Vec::with_capacity(tasks.len());
    let mut failure = None;
    for task in tasks {
        match task.await {
            Ok(Ok(file)) => files.push(file),
            Ok(Err(message)) => failure = failure.or(Some(message)),
            Err(error) => failure = failure.or(Some(format!("a download stopped: {error}"))),
        }
    }
    match failure {
        Some(message) => Err(message),
        None => Ok(files),
    }
}

/// Fetch one archive into `directory/SHA256`. A file that is not the one
/// that was asked for is removed before the error is returned.
async fn one(
    client: &reqwest::Client,
    url: reqwest::Url,
    archive: &Archive,
    directory: &Path,
    max_bytes: u64,
) -> HResult<DownloadedFile> {
    let path = directory.join(&archive.sha256);
    let result = fetch(client, url, archive, &path, max_bytes).await;
    if result.is_err() {
        let _ = std::fs::remove_file(&path);
    }
    result
}

async fn fetch(
    client: &reqwest::Client,
    url: reqwest::Url,
    archive: &Archive,
    path: &Path,
    max_bytes: u64,
) -> HResult<DownloadedFile> {
    use std::os::unix::fs::OpenOptionsExt;
    let failed = |error: &dyn std::error::Error| format!("{}: {}", archive.url, chain(error));
    let mut response = client
        .get(url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|error| failed(&error))?;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    let mut digest = Sha256::new();
    let mut size = 0u64;
    while let Some(part) = response.chunk().await.map_err(|error| failed(&error))? {
        size = size.saturating_add(part.len() as u64);
        if size > max_bytes {
            return Err(format!(
                "{} is larger than the limit of {max_bytes} bytes",
                archive.url
            ));
        }
        digest.update(&part);
        file.write_all(&part)
            .map_err(|error| format!("{}: {error}", path.display()))?;
    }
    let actual = hex(&digest.finalize());
    if actual != archive.sha256 {
        return Err(format!(
            "{} has sha256 {actual}, and {} was asked for",
            archive.url, archive.sha256
        ));
    }
    Ok(DownloadedFile {
        sha256: actual,
        size,
    })
}
