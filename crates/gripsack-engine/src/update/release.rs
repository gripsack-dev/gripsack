//! Spec: docs/spec/cli.md
//!
//! The published releases: which one to install, and its verified bytes.

use super::{ANSWER_BYTES, BINARY_BYTES, SIDECAR_BYTES, TARBALL_BYTES, Version};
use super::{DOWNLOADS, LATEST, TARGET};
use crate::fetch::bearer::{bearer, token_help};
use crate::port::{Clock, Net, NetError, NetLimits};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::fmt;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Component, Path};
use std::time::Duration;

/// The time left before `deadline` on `clock`.
pub(super) fn remaining<C: Clock>(clock: &C, deadline: Duration) -> Result<Duration, String> {
    deadline
        .checked_sub(clock.now())
        .filter(|left| !left.is_zero())
        .ok_or_else(|| "self-update ran out of time".to_owned())
}

/// A whole body of at most `bytes`, with the token `bearer` gives its URL.
fn fetch<N: Net>(net: &N, url: &str, bytes: u64, time: Duration) -> Result<Vec<u8>, NetError> {
    let token = bearer(url.as_bytes(), net.tokens());
    // Mirror rules do not apply to self-update (D-0083).
    let mut body = net.get(url, token, &[], NetLimits { bytes, time })?;
    let mut read = Vec::new();
    body.read_to_end(&mut read).map_err(NetError::Other)?;
    Ok(read)
}

/// `self-update` has a single error line, rather than a diagnostic help field.
fn refusal(net: &impl Net, url: &str, error: &NetError) -> String {
    match token_help(net, url, None, error) {
        Some(help) => format!("{error}; {help}"),
        None => error.to_string(),
    }
}

pub(super) fn archive(version: &Version) -> String {
    format!("gripsack-{version}-{TARGET}.tar.gz")
}

/// The URL of the release archive of `version`.
pub fn asset(version: &Version) -> String {
    format!("{DOWNLOADS}/core-v{version}/{}", archive(version))
}

#[derive(Deserialize)]
struct Latest {
    tag_name: String,
    #[serde(default)]
    prerelease: bool,
}

/// The newest release: the one the API's `releases/latest` names.
fn latest<N: Net>(net: &N, time: Duration) -> Result<Version, String> {
    let body =
        fetch(net, LATEST, ANSWER_BYTES, time).map_err(|error| refusal(net, LATEST, &error))?;
    let latest: Latest = serde_json::from_slice(&body)
        .map_err(|error| format!("the answer is not a release: {error}"))?;
    let version = latest
        .tag_name
        .strip_prefix("core-v")
        .and_then(Version::parse)
        .ok_or_else(|| format!("unexpected latest release: {}", latest.tag_name))?;
    if latest.prerelease || !version.stable() {
        return Err(format!(
            "the latest release {} is a pre-release",
            latest.tag_name
        ));
    }
    Ok(version)
}

/// The release to install: the one `requested` names once its checksum is
/// published, or the newest. A requested version is not a published one
/// (#379): `--check` never announces a release that cannot be installed.
pub fn resolve<N: Net, C: Clock>(
    net: &N,
    clock: &C,
    deadline: Duration,
    requested: Option<&Version>,
) -> Result<Version, String> {
    let time = remaining(clock, deadline)?;
    let Some(version) = requested else {
        return latest(net, time)
            .map_err(|why| format!("cannot resolve the latest release: {why}"));
    };
    let sidecar = format!("{}.sha256", asset(version));
    match fetch(net, &sidecar, SIDECAR_BYTES, time) {
        Ok(_) => Ok(version.clone()),
        Err(NetError::Status { code: 404, .. }) => Err(format!(
            "grip {version} not found: no published release for {TARGET}"
        )),
        Err(error) => Err(format!(
            "cannot confirm grip {version} is published: {}",
            refusal(net, &sidecar, &error)
        )),
    }
}

/// `<hex>  <name>` as `sha256sum` writes it.
pub(super) fn expected_digest(sidecar: &str, name: &str) -> Result<String, String> {
    let mut words = sidecar.split_whitespace();
    let (Some(digest), Some(listed), None) = (words.next(), words.next(), words.next()) else {
        return Err("malformed checksum file".into());
    };
    if listed.trim_start_matches('*') != name
        || digest.len() != 64
        || !digest.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(format!("checksum file does not describe {name}"));
    }
    Ok(digest.to_ascii_lowercase())
}

/// The SHA-256 of a body, read from its start; the body is left at its start.
fn digest(body: &mut (impl Read + Seek)) -> io::Result<String> {
    body.seek(SeekFrom::Start(0))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; 64 * 1024];
    loop {
        let read = body.read(&mut buffer)?;
        let Some(chunk) = buffer.get(..read).filter(|chunk| !chunk.is_empty()) else {
            break;
        };
        hasher.update(chunk);
    }
    body.seek(SeekFrom::Start(0))?;
    Ok(hex::encode(hasher.finalize()))
}

/// Whether an archive path is the binary: `grip` or `DIR/grip`.
fn is_binary(path: &Path) -> bool {
    let parts: Vec<Component<'_>> = path.components().collect();
    let binary = |part: &Component<'_>| part.as_os_str() == "grip";
    match parts.as_slice() {
        [name] => binary(name),
        [Component::Normal(_), name] => binary(name),
        _ => false,
    }
}

/// Download the release archive of `version` and its checksum, compare them,
/// and hand the bytes of its one `grip` to `out`.
pub(super) fn download<N: Net>(
    net: &N,
    version: &Version,
    time: Duration,
    mut out: impl FnMut(&[u8]) -> io::Result<()>,
) -> Result<(), String> {
    let name = archive(version);
    let url = asset(version);
    let failed = |what: &str, error: &dyn fmt::Display| format!("cannot download {what}: {error}");
    let token = bearer(url.as_bytes(), net.tokens());
    let mut tarball = net
        .get_bytes(
            &url,
            token,
            &[],
            NetLimits {
                bytes: TARBALL_BYTES,
                time,
            },
        )
        .map_err(|error| failed(&name, &refusal(net, &url, &error)))?;
    let actual = digest(&mut tarball).map_err(|error| failed(&name, &error))?;
    let sidecar = format!("{name}.sha256");
    let listed = fetch(net, &format!("{url}.sha256"), SIDECAR_BYTES, time)
        .map_err(|error| failed(&sidecar, &refusal(net, &url, &error)))?;
    let listed = String::from_utf8(listed).map_err(|_| "malformed checksum file".to_owned())?;
    if actual != expected_digest(&listed, &name)? {
        return Err(format!("checksum mismatch for {name}; nothing installed"));
    }
    let mut entries = tar::Archive::new(flate2::read::GzDecoder::new(tarball));
    let mut found = 0_usize;
    let unreadable = |error: io::Error| format!("{name} cannot be read: {error}");
    for entry in entries.entries().map_err(unreadable)? {
        let entry = entry.map_err(unreadable)?;
        let binary = is_binary(&entry.path().map_err(unreadable)?);
        if !entry.header().entry_type().is_file() || !binary {
            continue;
        }
        found = found.saturating_add(1);
        if found > 1 {
            break;
        }
        let mut limited = entry.take(BINARY_BYTES.saturating_add(1));
        let mut buffer = vec![0_u8; 64 * 1024];
        let mut copied = 0_u64;
        loop {
            let read = limited.read(&mut buffer).map_err(unreadable)?;
            let Some(chunk) = buffer.get(..read).filter(|chunk| !chunk.is_empty()) else {
                break;
            };
            copied = copied.saturating_add(u64::try_from(read).unwrap_or(u64::MAX));
            if copied > BINARY_BYTES {
                return Err("grip binary in the release tarball is implausibly large".into());
            }
            out(chunk).map_err(|error| error.to_string())?;
        }
    }
    if found != 1 {
        return Err(format!(
            "the release tarball has no single regular grip binary (found {found})"
        ));
    }
    Ok(())
}
