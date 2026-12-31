//! Spec: docs/spec/store.md
//!
//! The store: `store/HEX64` under the state directory, one immutable object
//! per digest, under two roots: `store/`, which others pass through because
//! every deployed link resolves into it, and `private/`, which only its
//! owner enters (D-0060). [`open_home`] opens the state directory and checks
//! its modes, [`object`] stages, seals and publishes, [`tree`] is the one
//! identity function. `fetch` brings a download in through them.
pub mod directory;
pub mod entry;
pub mod format;
pub mod launcher;
pub mod object;
pub mod replace;
pub mod tree;
pub mod unpacked;
pub mod via;

use self::unpacked::UnpackError;
use self::via::{Through, Via};
use crate::port::{Fs, FsRead, Name, NetError, Permissions};
use sha2::Digest as _;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

/// The third lock of "Locks and concurrency": shared by whoever reads the
/// store, exclusive for the delete phase of `gc`.
pub const STORE_LOCK: &str = "store";

/// Streaming SHA-256 hasher exposed so adapters (Ring 3) can tee-hash bytes
/// without adding `sha2` to their dependency allowlist (`#860`).
#[derive(Debug, Default, Clone)]
pub struct Hasher(sha2::Sha256);

impl Hasher {
    pub fn new() -> Self {
        Self(sha2::Sha256::new())
    }

    pub fn update(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }

    pub fn finalize(self) -> Sha256 {
        Sha256::from_bytes(self.0.finalize().into())
    }
}

/// A SHA-256: of a download's bytes, of a file's bytes, or a tree digest.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Sha256([u8; 32]);

impl Sha256 {
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    pub fn of(bytes: &[u8]) -> Self {
        Self(sha2::Sha256::digest(bytes).into())
    }

    /// The digest of an open file's content, read a bounded chunk at a time:
    /// `of` the bytes `read_file` would return, without holding them (#676).
    pub fn of_file<F: FsRead>(fs: &F, file: &F::File) -> io::Result<Self> {
        let mut hasher = sha2::Sha256::new();
        fs.read_chunks(file, &mut |chunk| hasher.update(chunk))?;
        Ok(Self(hasher.finalize().into()))
    }

    /// From the 64 lowercase hexadecimal digits a lock holds.
    pub fn from_hex(text: &str) -> Option<Self> {
        let lowercase = text
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
        let mut bytes = [0; 32];
        hex::decode_to_slice(text, &mut bytes).ok()?;
        lowercase.then_some(Self(bytes))
    }

    /// The name of the object under `store/`.
    pub fn name(&self) -> io::Result<Name> {
        Ok(Name::new(self.to_string())?)
    }
}

impl fmt::Display for Sha256 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex::encode(self.0))
    }
}

impl serde::Serialize for Sha256 {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> serde::Deserialize<'de> for Sha256 {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::from_hex(&text).ok_or_else(|| serde::de::Error::custom("not a SHA-256"))
    }
}

impl fmt::Debug for Sha256 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// Why bytes did not reach the store. [`StoreError::code`] is the
/// diagnostic's code in docs/spec/cli.md.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// `via` is the mirror rule that routed the request, when one did
    /// (docs/spec/store.md, "Download mirrors").
    #[error("{url} has sha256 {actual}, and the lock names {expected}{}", Through(via.as_deref()))]
    DownloadDigest {
        url: String,
        expected: Sha256,
        actual: Sha256,
        via: Option<Box<Via>>,
    },
    #[error("the unpacked tree is {actual}, and the lock names {expected}{}", Through(via.as_deref()))]
    TreeDigest {
        expected: Sha256,
        actual: Sha256,
        via: Option<Box<Via>>,
    },
    #[error(transparent)]
    Unpack(UnpackError),
    #[error("{url}{}: {source}", Through(via.as_deref()))]
    Download {
        url: String,
        #[source]
        source: NetError,
        via: Option<Box<Via>>,
    },
    #[error("{dir} has mode {mode}, which lets group or others write to it: `chmod go-w` it")]
    StateWritable { dir: StateDir, mode: Permissions },
    #[error("{dir} has mode {mode}, open to group or others: `chmod 700` it")]
    StateNotPrivate { dir: StateDir, mode: Permissions },
    /// `E0502`: the state directory has no `format`, or another one, and
    /// is not empty: an earlier `grip`, or another program, wrote it.
    #[error("{}", predates(.format.as_deref()))]
    Predates { format: Option<String> },
    #[error(
        "the state directory is incomplete or damaged: 1.0 layout entries remain but `format` is missing"
    )]
    DamagedState,
    /// `E0901`: an internal invariant failed; this is a bug in grip.
    #[error("internal invariant failed: {0}")]
    Internal(String),
    #[error("io: {0}")]
    Io(#[from] io::Error),
}

/// What `E0901` says to do.
pub const INTERNAL_HELP: &str =
    "this is a bug in grip; please report it with the command and state";

/// What `E0502` says to do.
pub const PREDATES_HELP: &str =
    "move the state directory aside and run the command again: 1.0 starts a new one";

/// What `E0514` says to do.
pub const DAMAGED_HELP: &str = "to discard this state, replace DIR with the state directory in `chmod -R u+w DIR && rm -rf DIR`";

fn predates(format: Option<&str>) -> String {
    match format {
        None => "the state directory was written by a grip before 1.0: it has no `format`".into(),
        Some(found) => {
            format!("the state directory has the format `{found}`, which this grip does not read")
        }
    }
}

impl StoreError {
    /// The same failure, said to have come through `via`: a digest that
    /// was compared after a routed download.
    #[must_use]
    pub fn through(self, routed: Option<&Via>) -> Self {
        match (self, routed) {
            (
                Self::TreeDigest {
                    expected,
                    actual,
                    via: None,
                },
                Some(routed),
            ) => Self::TreeDigest {
                expected,
                actual,
                via: Some(Box::new(routed.clone())),
            },
            (other, _) => other,
        }
    }

    /// The mirror rule that routed the request that failed, when one did.
    pub fn via(&self) -> Option<&Via> {
        match self {
            Self::DownloadDigest { via, .. }
            | Self::TreeDigest { via, .. }
            | Self::Download { via, .. } => via.as_deref(),
            Self::Unpack(_)
            | Self::StateWritable { .. }
            | Self::StateNotPrivate { .. }
            | Self::DamagedState
            | Self::Predates { .. }
            | Self::Internal(_)
            | Self::Io(_) => None,
        }
    }

    /// The error, with the absolute path of the state directory's
    /// directory it names: `holder` is the directory that holds its name,
    /// or the state directory itself when it names none.
    #[must_use]
    pub fn under(self, holder: &Path) -> Self {
        let locate = |dir: StateDir| {
            let path = match &dir.name {
                Some(name) => holder.join(name.as_path()),
                None => holder.to_path_buf(),
            };
            StateDir {
                path: Some(path),
                ..dir
            }
        };
        match self {
            Self::StateWritable { dir, mode } => Self::StateWritable {
                dir: locate(dir),
                mode,
            },
            Self::StateNotPrivate { dir, mode } => Self::StateNotPrivate {
                dir: locate(dir),
                mode,
            },
            other => other,
        }
    }

    /// `E0509`'s help line: the `chmod` to run, when the path is known.
    pub fn chmod(&self) -> Option<String> {
        let (bits, dir) = match self {
            Self::StateWritable { dir, .. } => ("go-w", dir),
            Self::StateNotPrivate { dir, .. } => ("700", dir),
            Self::DownloadDigest { .. }
            | Self::TreeDigest { .. }
            | Self::Unpack(_)
            | Self::Download { .. }
            | Self::DamagedState
            | Self::Predates { .. }
            | Self::Internal(_)
            | Self::Io(_) => return None,
        };
        let path = dir.path.as_deref()?;
        Some(format!(
            "run `chmod {bits} {}`, then the command again",
            word(path)
        ))
    }

    pub fn code(&self) -> Option<&'static str> {
        match self {
            Self::DownloadDigest { .. } => Some("E0301"),
            Self::TreeDigest { .. } => Some("E0302"),
            Self::Unpack(UnpackError::UnsafeArchive { .. }) => Some("E0303"),
            Self::Unpack(
                UnpackError::PayloadTooLarge { .. } | UnpackError::TooManyEntries { .. },
            ) => Some("E0304"),
            Self::Download { .. } => Some("E0305"),
            Self::Unpack(UnpackError::Zip(_) | UnpackError::Unsupported(_)) => Some("E0306"),
            Self::StateWritable { .. } | Self::StateNotPrivate { .. } => Some("E0509"),
            Self::DamagedState => Some("E0514"),
            Self::Predates { .. } => Some("E0502"),
            Self::Internal(_) => Some("E0901"),
            Self::Unpack(UnpackError::Io(_)) | Self::Io(_) => None,
        }
    }
}

impl From<UnpackError> for StoreError {
    fn from(error: UnpackError) -> Self {
        match error {
            UnpackError::Io(error) => Self::Io(error),
            other => Self::Unpack(other),
        }
    }
}

/// A directory of the state directory, as a diagnostic names it: its name,
/// and its absolute path once the caller that knows it has said it
/// ([`StoreError::under`]), so that the help line is the `chmod` to run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateDir {
    name: Option<Name>,
    path: Option<PathBuf>,
}

impl StateDir {
    fn new(name: Option<Name>) -> Self {
        Self { name, path: None }
    }
}

impl fmt::Display for StateDir {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.name {
            None => f.write_str("the state directory"),
            Some(name) => write!(f, "`{}/` in the state directory", name.as_path().display()),
        }
    }
}

/// `path` as a shell word: bare when it has nothing a shell reads, else in
/// single quotes.
fn word(path: &Path) -> String {
    let text = path.to_string_lossy();
    if !text.is_empty()
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"/._-+,:@%".contains(&byte))
    {
        return text.into_owned();
    }
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// Others pass through by name and list nothing: the state directory,
/// `store/`, and a generation with its `home/`, `root/` and `bin/`.
const SHARED: Permissions = Permissions::new(0o711);

/// Only its owner enters: every other directory outside an object.
const PRIVATE: Permissions = Permissions::new(0o700);

/// Which of the two roots holds an object (docs/spec/store.md, "Shared and
/// private"). Known from what refers to the object, like its kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Area {
    /// `store/`: what a link in `$HOME` resolves to. Tools, and the object
    /// of a `link` entry. Filled only from the lock and the workspace.
    Shared,
    /// `private/`: every other object, and whatever was read from a
    /// destination.
    Private,
}

/// The state directory, opened: its `store/`, its `private/` and their one
/// `staging/`, pinned. All are in one directory, so publishing is a rename
/// within one filesystem (A1).
#[derive(Debug)]
pub struct Home<D> {
    store: D,
    private: D,
    staging: D,
}

impl<D> Home<D> {
    /// `store/`, to read what was published for everyone who reaches it.
    pub fn store(&self) -> &D {
        &self.store
    }

    /// `private/`, to read what was published for its owner alone.
    pub fn private(&self) -> &D {
        &self.private
    }

    /// The root that holds the objects of `area`.
    pub fn root(&self, area: Area) -> &D {
        match area {
            Area::Shared => &self.store,
            Area::Private => &self.private,
        }
    }

    /// `staging/`: what is not yet an object, and what a crash left.
    pub fn staging(&self) -> &D {
        &self.staging
    }
}

/// Open the state directory `name` of `parent`, making it when it is
/// missing: `0711` with its `store/` and `generations/`, and `0700` for
/// `private/` and `staging/`, under any umask, and its `format` first
/// ([`format::mark`]): state another release wrote is refused before
/// anything else is read from it or made in it. The mode of one that exists
/// is its owner's and is never changed. One whose shared directories group
/// or others can write, or whose private directories give them any bit, is
/// refused before anything is read from it: whoever writes beside `current`
/// replaces every command, and `private/` keeps displaced files `0444`.
// claim: STORE-11
pub fn open_home<F: Fs>(fs: &F, parent: &F::Dir, name: &Name) -> Result<Home<F::Dir>, StoreError> {
    let home = state_dir(fs, parent, name, StateDir::new(None), SHARED)?;
    format::mark(fs, &home)?;
    let sub = |text: &str, mode| {
        let name = Name::new(text).map_err(io::Error::from)?;
        state_dir(fs, &home, &name, StateDir::new(Some(name.clone())), mode)
    };
    let store = sub("store", SHARED)?;
    sub("generations", SHARED)?;
    Ok(Home {
        store,
        private: sub("private", PRIVATE)?,
        staging: sub("staging", PRIVATE)?,
    })
}

/// The directory `name` of `parent`, which others pass through: made `0711`
/// and durable when nothing was there, refused when group or others can
/// write it. A generation's `home/`, `root/` and `bin/` trees are made with
/// it.
pub fn shared_dir<F: Fs>(fs: &F, parent: &F::Dir, name: &Name) -> Result<F::Dir, StoreError> {
    state_dir(fs, parent, name, StateDir::new(Some(name.clone())), SHARED)
}

/// The directory `name` of `parent`, which only its owner enters: made
/// `0700` and durable when nothing was there, refused when it gives group
/// or others any bit.
pub fn private_dir<F: Fs>(fs: &F, parent: &F::Dir, name: &Name) -> Result<F::Dir, StoreError> {
    state_dir(fs, parent, name, StateDir::new(Some(name.clone())), PRIVATE)
}

fn state_dir<F: Fs>(
    fs: &F,
    parent: &F::Dir,
    name: &Name,
    dir: StateDir,
    made: Permissions,
) -> Result<F::Dir, StoreError> {
    // Looked at first: an attempt to make a directory that is there is an
    // effect, and a command with nothing to do makes none.
    let there = match fs.metadata(parent, name) {
        Ok(_) => Err(io::Error::from(io::ErrorKind::AlreadyExists)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => fs.create_dir(parent, name, made),
        Err(error) => Err(error),
    };
    match there {
        Ok(()) => {
            let created = fs.open_dir(parent, name)?;
            // The umask has no say.
            fs.set_dir_mode(&created, made)?;
            fs.sync_dir(&created)?;
            fs.sync_dir(parent)?;
            Ok(created)
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            let mode = fs.metadata(parent, name)?.permissions;
            if made == PRIVATE && mode.bits() & 0o077 != 0 {
                return Err(StoreError::StateNotPrivate { dir, mode });
            }
            if mode.bits() & 0o022 != 0 {
                return Err(StoreError::StateWritable { dir, mode });
            }
            Ok(fs.open_dir(parent, name)?)
        }
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_digest_reads_only_the_form_it_prints() {
        let digest = Sha256::of(b"gripsack");
        let text = digest.to_string();
        assert_eq!(text.len(), 64);
        assert_eq!(Sha256::from_hex(&text), Some(digest));
        assert_eq!(Sha256::from_hex(&text.to_uppercase()), None);
        assert_eq!(Sha256::from_hex(&text[1..]), None);
        assert_eq!(Sha256::from_hex(&format!("{text}0")), None);
    }
}
