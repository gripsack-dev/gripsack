//! Spec: docs/spec/cli.md
//!
//! `grip self-update`: replace the running binary with a verified release.
//! Every effect goes through a port: the release and its checksum through
//! `Net`, so the proxy, the certificates and a token reach them as they reach
//! every other request (docs/spec/store.md); the installed file through `Fs`;
//! the `--version` of a binary through `Spawn`; the time it may take through
//! `Clock`. The binary builds the adapters and says what it found.
//!
//! The steps are those of `install.sh`. The newest release is what the
//! GitHub API's `releases/latest` names, which is never a pre-release; one
//! that `--version` names must have a published checksum. The archive is
//! downloaded with its `.sha256` sidecar and compared, and its `grip` is
//! written beside the installed one, asked for its version and renamed over
//! it, under a lock on a file in the installation's directory. A release
//! older than the installed one is never installed.

use crate::fetch::bearer::{bearer, token_help};
use crate::port::{
    Clock, Fs, FsRead, Launch, Locks, Metadata, Name, Net, NetError, NetLimits, ObjectId,
    ObjectKind, Permissions, Spawn,
};
use crate::workspace::reach;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::io::{self, Read, Seek, SeekFrom};
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

/// The platform the release archives are built for.
pub const TARGET: &str = "x86_64-unknown-linux-musl";
/// The newest release that is not a pre-release.
pub const LATEST: &str = "https://api.github.com/repos/gripsack-dev/gripsack/releases/latest";
/// Where a release's assets are downloaded from.
pub const DOWNLOADS: &str = "https://github.com/gripsack-dev/gripsack/releases/download";
/// What `updated` points to.
const CHANGES: &str = "https://github.com/gripsack-dev/gripsack/blob/main/CHANGELOG.md";

const ANSWER_BYTES: u64 = 1024 * 1024;
const SIDECAR_BYTES: u64 = 4096;
const TARBALL_BYTES: u64 = 512 * 1024 * 1024;
const BINARY_BYTES: u64 = 512 * 1024 * 1024;
/// More links than an installation path has: a cycle.
const LINKS: usize = 40;
/// The whole time a self-update may take.
pub const TIME: Duration = Duration::from_secs(15 * 60);

/// One identifier of a pre-release. A numeric one sorts before any other and
/// by its value; the others sort by their ASCII bytes (semver 2.0.0, 11).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Identifier {
    Number(u64),
    Text(String),
}

impl fmt::Display for Identifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Number(number) => write!(f, "{number}"),
            Self::Text(text) => f.write_str(text),
        }
    }
}

/// A release version: `X.Y.Z`, or the pre-release `X.Y.Z-PRE` of it.
/// Ordered as semver orders them: a pre-release before its release, and
/// pre-releases identifier by identifier, so `rc.2 < rc.10`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    core: [u64; 3],
    pre: Vec<Identifier>,
}

impl Version {
    /// Parse `X.Y.Z` or `X.Y.Z-PRE`, with an optional leading `v`. A number
    /// has no sign and no leading zero; `PRE` is dot-separated identifiers
    /// of ASCII letters, digits and `-`.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.strip_prefix('v').unwrap_or(text);
        let (core, pre) = match text.split_once('-') {
            Some((core, pre)) => (core, Some(pre)),
            None => (text, None),
        };
        let mut numbers = core.split('.').map(number);
        let core = [numbers.next()??, numbers.next()??, numbers.next()??];
        if numbers.next().is_some() {
            return None;
        }
        let pre = match pre {
            None => Vec::new(),
            Some(pre) => pre.split('.').map(identifier).collect::<Option<_>>()?,
        };
        Some(Self { core, pre })
    }

    /// Not a pre-release.
    pub fn stable(&self) -> bool {
        self.pre.is_empty()
    }
}

/// A number without a sign or a leading zero.
fn number(text: &str) -> Option<u64> {
    let digits = !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    let padded = text.len() > 1 && text.starts_with('0');
    if digits && !padded {
        text.parse().ok()
    } else {
        None
    }
}

fn identifier(text: &str) -> Option<Identifier> {
    if text.is_empty()
        || !text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    {
        return None;
    }
    if text.bytes().all(|byte| byte.is_ascii_digit()) {
        return number(text).map(Identifier::Number);
    }
    Some(Identifier::Text(text.to_owned()))
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        self.core
            .cmp(&other.core)
            .then_with(|| match (self.stable(), other.stable()) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => self.pre.cmp(&other.pre),
            })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [major, minor, patch] = self.core;
        write!(f, "{major}.{minor}.{patch}")?;
        let mut separator = '-';
        for part in &self.pre {
            write!(f, "{separator}{part}")?;
            separator = '.';
        }
        Ok(())
    }
}

/// The version `--version` names: spelled exactly as it is published
/// (`0.47.0`, `1.0.0-rc.2`), never a path, a tag or another spelling.
pub fn requested(value: &str) -> Result<Version, String> {
    match Version::parse(value) {
        Some(version) if version.to_string() == value => Ok(version),
        _ => Err("expected a release version such as 0.47.0".into()),
    }
}

/// How `grip` was installed, read from where it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    /// `install.sh`, or a release archive unpacked by hand.
    Tarball,
    Cargo,
    Mise,
    Other,
}

impl Channel {
    pub fn of(exe: &Path) -> Self {
        let path = exe.to_string_lossy();
        if path.contains(".cargo/bin") {
            Self::Cargo
        } else if path.contains("/mise/") {
            Self::Mise
        } else if path.contains("/.local/") || path.contains("/usr/local/") {
            Self::Tarball
        } else {
            Self::Other
        }
    }

    /// A release archive was unpacked here: self-update replaces it.
    pub fn direct(self) -> bool {
        matches!(self, Self::Tarball | Self::Other)
    }
}

/// What a self-update asks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// Only say whether a newer release exists.
    pub check: bool,
    /// Replace the installed release with itself.
    pub reinstall: bool,
    /// The release `--version` names.
    pub version: Option<Version>,
}

/// Whether `selected` replaces `current`. A release older than the installed
/// one is never installed: asked for by `--version`, it is refused.
pub fn should_replace(
    request: &Request,
    selected: &Version,
    current: &Version,
) -> Result<bool, String> {
    if request.version.is_some() && selected < current {
        return Err(format!(
            "refusing to replace {current} with older state reader {selected}; self-update does not downgrade"
        ));
    }
    Ok(selected > current || (request.reinstall && selected == current))
}

/// What a self-update that did not fail found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    /// The line that says it.
    pub line: String,
    /// A newer release exists and was not installed: what `--check` asks.
    pub newer: bool,
}

impl Answer {
    fn done(line: String) -> Self {
        Self { line, newer: false }
    }
}

/// The time left before `deadline` on `clock`.
fn remaining<C: Clock>(clock: &C, deadline: Duration) -> Result<Duration, String> {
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

fn archive(version: &Version) -> String {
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
fn expected_digest(sidecar: &str, name: &str) -> Result<String, String> {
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
fn download<N: Net>(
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

/// What `grip --version` printed: one line, `grip VERSION`.
fn reported(stdout: &[u8]) -> Option<Version> {
    let text = std::str::from_utf8(stdout).ok()?;
    let mut lines = text.lines();
    let line = lines.next()?;
    if lines.next().is_some() {
        return None;
    }
    let mut words = line.split_whitespace();
    if words.next()? != "grip" {
        return None;
    }
    let version = Version::parse(words.next()?)?;
    words.next().is_none().then_some(version)
}

/// The version the binary at `program` reports. It is started in `dir`
/// with an empty environment.
pub fn probe<S: Spawn>(spawn: &S, program: &Path, dir: &Path) -> Result<Version, String> {
    let status = spawn
        .run(&Launch {
            program: program.as_os_str().to_owned(),
            args: vec![OsString::from("--version")],
            env: Vec::new(),
            dir: dir.to_owned(),
            input: Vec::new(),
        })
        .map_err(|error| format!("cannot execute {} --version: {error}", program.display()))?;
    if !status.success() {
        return Err(format!(
            "{} --version failed: {}",
            program.display(),
            String::from_utf8_lossy(&status.stderr)
        ));
    }
    reported(&status.stdout)
        .ok_or_else(|| format!("{} returned an invalid grip version", program.display()))
}

/// The installed binary: its directory, pinned, and its name there. Reached
/// from the root with every link followed, the install link included, so the
/// file that is replaced is the link's target and not the link.
pub struct Installed<D> {
    dir: D,
    parent: PathBuf,
    /// The directory's identity, to see it moved: none for the root.
    identity: Option<ObjectId>,
    name: Name,
}

/// The parent of `path` and its last name.
fn split(path: &Path) -> io::Result<(&Path, Name)> {
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => Ok((parent, Name::new(name)?)),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the executable has no name",
        )),
    }
}

/// The identity of the directory reached last, seen from the one above it.
fn identity<F: FsRead>(fs: &F, dirs: &[F::Dir], names: &[Name]) -> io::Result<Option<ObjectId>> {
    match (dirs.iter().rev().nth(1), names.last()) {
        (Some(above), Some(name)) => Ok(Some(fs.metadata(above, name)?.object)),
        _ => Ok(None),
    }
}

/// The name Linux gives a replaced binary, `NAME (deleted)`, without the
/// suffix.
fn deleted(name: &Name) -> Option<&OsStr> {
    name.as_os_str()
        .as_bytes()
        .strip_suffix(b" (deleted)")
        .filter(|kept| !kept.is_empty())
        .map(OsStr::from_bytes)
}

impl<D> Installed<D> {
    /// Find the binary `exe` names: `std::env::current_exe` of the running
    /// one. Linux spells a replaced binary `PATH (deleted)`; that suffix is
    /// dropped only when no file has the name with it.
    pub fn find<F: FsRead<Dir = D>>(fs: &F, exe: &Path) -> io::Result<Self> {
        let mut path = exe.to_owned();
        let mut links = 0_usize;
        loop {
            let (parent, name) = split(&path)?;
            let reached = reach(fs, parent)?;
            let parent = reached.path();
            let identity = identity(fs, &reached.dirs, &reached.names)?;
            let Some(dir) = reached.dirs.into_iter().next_back() else {
                return Err(io::ErrorKind::NotADirectory.into());
            };
            let metadata = match fs.metadata(&dir, &name) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    let Some(kept) = deleted(&name) else {
                        return Err(error);
                    };
                    path = parent.join(kept);
                    continue;
                }
                found => found?,
            };
            match metadata.kind {
                ObjectKind::File => {
                    return Ok(Self {
                        dir,
                        parent,
                        identity,
                        name,
                    });
                }
                ObjectKind::Symlink => {
                    links = links.saturating_add(1);
                    if links > LINKS {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidInput,
                            "too many links to follow",
                        ));
                    }
                    path = parent.join(fs.read_link(&dir, &name)?);
                }
                ObjectKind::Dir | ObjectKind::Other => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "the executable is not a regular file",
                    ));
                }
            }
        }
    }

    /// Its path, without a link in it.
    pub fn path(&self) -> PathBuf {
        self.parent.join(self.name.as_path())
    }

    /// The directory it is in.
    pub fn parent(&self) -> &Path {
        &self.parent
    }

    /// The lock that one self-update at a time holds, a file beside the
    /// binary. It is never removed: a waiter must lock the same file.
    pub fn lock_name(&self) -> io::Result<Name> {
        let digest = hex::encode(Sha256::digest(self.name.as_os_str().as_bytes()));
        Ok(Name::new(format!(".grip-self-update-{digest}.flock"))?)
    }

    /// The name the new binary is written under before it is renamed.
    fn staged(&self) -> io::Result<Name> {
        let mut name = OsString::from(".");
        name.push(self.name.as_os_str());
        name.push(".self-update");
        Ok(Name::new(name)?)
    }

    /// The directory is still the one its path reaches from the root.
    fn check_parent<F: FsRead<Dir = D>>(&self, fs: &F) -> io::Result<()> {
        let reached = reach(fs, &self.parent)?;
        let identity = identity(fs, &reached.dirs, &reached.names)?;
        if reached.path() != self.parent || identity != self.identity {
            return Err(io::Error::other(
                "executable parent changed during self-update",
            ));
        }
        Ok(())
    }

    /// The installed file as it is now.
    pub fn snapshot<F: FsRead<Dir = D>>(&self, fs: &F) -> io::Result<Metadata> {
        self.check_parent(fs)?;
        let metadata = fs.metadata(&self.dir, &self.name)?;
        if metadata.kind != ObjectKind::File {
            return Err(io::Error::other(
                "installed executable is no longer a regular file",
            ));
        }
        Ok(metadata)
    }

    /// The installed file is still `seen`.
    fn unchanged<F: FsRead<Dir = D>>(&self, fs: &F, seen: &Metadata) -> io::Result<()> {
        if self.snapshot(fs)? != *seen {
            return Err(io::Error::other(
                "installed executable changed outside the self-update lock; retry",
            ));
        }
        Ok(())
    }
}

/// Why a replacement did not finish.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// The installed binary is as it was.
    Kept(String),
    /// The new binary is in place, but it may not survive a power loss.
    Unconfirmed(String),
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Kept(why) | Self::Unconfirmed(why) => f.write_str(why),
        }
    }
}

/// The ports a self-update uses.
pub struct Ports<'a, F, N, S, C> {
    pub fs: &'a F,
    pub net: &'a N,
    pub spawn: &'a S,
    pub clock: &'a C,
}

/// `grip self-update` for the binary at `exe`, a build of `running`. A
/// binary another tool installed is never replaced: the answer says how to
/// update it. `locks` gives the locks of a directory, the installation's.
pub fn self_update<F: Fs, N: Net, S: Spawn, C: Clock, L: Locks>(
    ports: &Ports<'_, F, N, S, C>,
    locks: impl FnOnce(&Path) -> L,
    exe: &Path,
    running: &Version,
    request: &Request,
) -> Result<Answer, String> {
    let deadline = ports.clock.now().saturating_add(TIME);
    let channel = Channel::of(exe);
    let direct = channel.direct();
    if request.reinstall && !direct {
        return Err("--reinstall applies only to direct release installations; use the installation manager's repair operation".into());
    }
    // Found before any request, and only where a binary is replaced.
    let installed = if direct && !request.check {
        Some(Installed::find(ports.fs, exe).map_err(|error| error.to_string())?)
    } else {
        None
    };
    let latest = resolve(ports.net, ports.clock, deadline, request.version.as_ref())?;
    let Some(installed) = installed else {
        if !should_replace(request, &latest, running)? {
            return Ok(Answer::done(format!("grip {running} is current")));
        }
        let line = match channel {
            Channel::Cargo => format!(
                "{running} → {latest} — you installed via cargo: run `cargo install gripsack`"
            ),
            Channel::Mise => {
                format!("{running} → {latest} — you installed via mise: run `mise up gripsack`")
            }
            Channel::Tarball | Channel::Other => {
                format!("{running} → {latest} available (run `grip self-update`)")
            }
        };
        return Ok(Answer { line, newer: true });
    };
    let locks = locks(installed.parent());
    let lock = installed.lock_name().map_err(|error| error.to_string())?;
    let _held = locks
        .exclusive(&lock)
        .map_err(|error| format!("cannot lock executable: {error}"))?;
    // The running build is not evidence of what is at the path now: ask the
    // installed binary, under the lock, and see it unchanged afterwards.
    let before = installed
        .snapshot(ports.fs)
        .map_err(|error| error.to_string())?;
    let current = probe(ports.spawn, &installed.path(), installed.parent())?;
    installed
        .unchanged(ports.fs, &before)
        .map_err(|error| error.to_string())?;
    if !should_replace(request, &latest, &current)? {
        return Ok(Answer::done(format!("grip {current} is current")));
    }
    replace_binary(ports, &installed, &before, &latest, deadline)
        .map_err(|failure| failure.to_string())?;
    if request.reinstall && latest == current {
        return Ok(Answer::done(format!(
            "reinstalled {latest} — replacement takes effect on next launch"
        )));
    }
    Ok(Answer::done(format!(
        "updated {current} → {latest} — takes effect on next launch · what's new: {CHANGES}"
    )))
}

/// The failure of a write next to the installed binary.
fn refused(path: &Path, error: &io::Error) -> Failure {
    if error.kind() == io::ErrorKind::PermissionDenied {
        Failure::Kept(format!(
            "cannot replace {}: {error} — rerun with sudo, or reinstall via install.sh",
            path.display()
        ))
    } else {
        Failure::Kept(format!("cannot replace {}: {error}", path.display()))
    }
}

/// Write the verified binary of `version` beside the installed one, ask it
/// for its version and rename it over the installed one, which must still
/// be `before`. The caller holds the installation's lock.
pub fn replace_binary<F: Fs, N: Net, S: Spawn, C: Clock>(
    ports: &Ports<'_, F, N, S, C>,
    installed: &Installed<F::Dir>,
    before: &Metadata,
    version: &Version,
    deadline: Duration,
) -> Result<(), Failure> {
    let fs = ports.fs;
    let path = installed.path();
    let staged = installed
        .staged()
        .map_err(|error| Failure::Kept(error.to_string()))?;
    // What an earlier self-update left; the lock says none is running.
    match fs.unlink(&installed.dir, &staged) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            return Err(refused(&path, &error));
        }
        _ => {}
    }
    let written = stage(ports, installed, &staged, version, deadline).and_then(|()| {
        let staged_path = installed.parent().join(staged.as_path());
        let reports =
            probe(ports.spawn, &staged_path, installed.parent()).map_err(Failure::Kept)?;
        if reports != *version {
            return Err(Failure::Kept(format!(
                "release binary reports {reports}, expected {version}"
            )));
        }
        installed
            .unchanged(fs, before)
            .map_err(|error| Failure::Kept(error.to_string()))?;
        fs.rename(&installed.dir, &staged, &installed.dir, &installed.name)
            .map_err(|error| refused(&path, &error))
    });
    if let Err(failure) = written {
        // Best effort: the failure is the one reported, and the next
        // self-update removes a leftover.
        let _ = fs.unlink(&installed.dir, &staged);
        return Err(failure);
    }
    fs.sync_dir(&installed.dir).map_err(|error| {
        Failure::Unconfirmed(format!(
            "executable changed to {version}, but publication durability could not be confirmed: {error}; no rollback attempted"
        ))
    })
}

/// Write the verified binary under `staged`, executable and durable. The
/// handle is closed on return, before the binary is started: a file open
/// for writing cannot be executed (`ETXTBSY`).
fn stage<F: Fs, N: Net, S: Spawn, C: Clock>(
    ports: &Ports<'_, F, N, S, C>,
    installed: &Installed<F::Dir>,
    staged: &Name,
    version: &Version,
    deadline: Duration,
) -> Result<(), Failure> {
    let fs = ports.fs;
    let path = installed.path();
    let time = remaining(ports.clock, deadline).map_err(Failure::Kept)?;
    let mut file = fs
        .create_file(&installed.dir, staged, Permissions::new(0o700))
        .map_err(|error| refused(&path, &error))?;
    download(ports.net, version, time, |chunk| fs.write(&mut file, chunk))
        .map_err(Failure::Kept)?;
    fs.set_mode(&file, Permissions::new(0o755))
        .map_err(|error| refused(&path, &error))?;
    fs.sync_file(&file).map_err(|error| refused(&path, &error))
}

#[cfg(test)]
mod tests;
