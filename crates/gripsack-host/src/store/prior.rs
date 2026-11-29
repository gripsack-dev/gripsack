//! Admitted prior identities and private capability-backed blob storage.
//! Both generation restoration and journal recovery use this boundary.
//! Wire hashes/modes remain compatible with valid historical records.

use crate::fs::Dir;
use serde::{Deserialize, Deserializer, Serialize};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

/// Raw SHA-256 of pre-adoption file bytes, not a payload/manifest hash.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(transparent)]
pub struct PriorBlobId(String);

impl PriorBlobId {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// For inventory/report comparison only. Effects use `directory`/`read_blob`.
    pub fn path_in(&self, home: &Path) -> PathBuf {
        home.join("prior").join(&self.0)
    }
}

impl TryFrom<String> for PriorBlobId {
    type Error = io::Error;

    fn try_from(value: String) -> io::Result<Self> {
        if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "prior blob identity must be exactly 64 ASCII hexadecimal characters",
            ));
        }
        Ok(Self(value))
    }
}

impl<'de> Deserialize<'de> for PriorBlobId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::try_from(String::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

/// Full saved Unix permissions, distinct from a file-type bitfield.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct FileMode(u32);

impl FileMode {
    pub fn bits(self) -> u32 {
        self.0
    }
}

impl TryFrom<u32> for FileMode {
    type Error = io::Error;

    fn try_from(mode: u32) -> io::Result<Self> {
        if mode > 0o7777 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid prior file mode",
            ));
        }
        Ok(Self(mode))
    }
}

impl<'de> Deserialize<'de> for FileMode {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::try_from(u32::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

/// The pre-adoption object carried through every generation of its ownership
/// epoch. Absent is represented by the enclosing Option, never invented on read.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Prior {
    File { hash: PriorBlobId, mode: FileMode },
    Symlink { target: String },
}

/// Generations written before 2026-09-27 recorded a prior as
/// `{"kind", "content", "mode"}`: `content` was the blob hash for a file
/// and the link target for a symlink. Without this decoder one such
/// generation made every `gc` and rollback fail with "data did not match
/// any variant of untagged enum Wire". Both shapes admit the same
/// identities; only the current one is ever written.
impl<'de> Deserialize<'de> for Prior {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
        enum Current {
            File { hash: PriorBlobId, mode: FileMode },
            Symlink { target: String },
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "snake_case")]
        enum LegacyKind {
            File,
            Symlink,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Legacy {
            kind: LegacyKind,
            content: String,
            #[serde(default)]
            mode: Option<u32>,
        }
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Wire {
            Current(Current),
            Legacy(Legacy),
        }
        let wire = Wire::deserialize(deserializer).map_err(|_| {
            serde::de::Error::custom(
                "prior must be {kind: file, hash, mode}, {kind: symlink, target}, \
                 or the pre-2026-09-27 {kind, content, mode}",
            )
        })?;
        Ok(match wire {
            Wire::Current(Current::File { hash, mode }) => Self::File { hash, mode },
            Wire::Current(Current::Symlink { target }) => Self::Symlink { target },
            Wire::Legacy(Legacy {
                kind: LegacyKind::File,
                content,
                mode,
            }) => Self::File {
                hash: PriorBlobId::try_from(content).map_err(serde::de::Error::custom)?,
                // A restore is faithful or it is not a restore: no invented mode.
                mode: FileMode::try_from(mode.ok_or_else(|| {
                    serde::de::Error::custom("legacy file prior has no recorded mode")
                })?)
                .map_err(serde::de::Error::custom)?,
            },
            Wire::Legacy(Legacy {
                kind: LegacyKind::Symlink,
                content,
                mode: _,
            }) => Self::Symlink { target: content },
        })
    }
}

/// Pin the prior directory itself. A planted directory symlink is not authority
/// to restore, chmod or collect its target, even inside the Gripsack home.
pub fn directory(home: &Dir) -> io::Result<Dir> {
    crate::fs::open_dir_nofollow(home, Path::new("prior"))
}

fn verified_bytes(
    file: &mut crate::fs::cap_std::fs::File,
    identity: &PriorBlobId,
) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    if !crate::store::hash::hex_sha256(&bytes).eq_ignore_ascii_case(identity.as_str()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "prior blob content hash mismatch",
        ));
    }
    Ok(bytes)
}

/// Observe the bytes of a prior without granting authority to restore them.
pub(super) fn observe_blob(home: &Dir, identity: &PriorBlobId) -> io::Result<Vec<u8>> {
    let directory = directory(home)?;
    let mut file = crate::fs::open_file_nofollow(&directory, Path::new(identity.as_str()))?;
    verified_bytes(&mut file, identity)
}

/// Verify and seal the same open file and namespace before granting restore authority.
pub fn read_blob(home: &Dir, identity: &PriorBlobId) -> io::Result<Vec<u8>> {
    let directory = directory(home)?;
    let mut file = crate::fs::open_file_nofollow(&directory, Path::new(identity.as_str()))?;
    let bytes = verified_bytes(&mut file, identity)?;
    crate::store::private_state::seal_file(&file, Path::new(identity.as_str()))?;
    crate::fs::fsync_dir(&directory, Path::new("."))?;
    crate::fs::fsync_dir(home, Path::new("."))?;
    Ok(bytes)
}

/// Preserve originals at 0600 in a 0700 directory; deduplicate by raw bytes.
/// Corrupt existing regular bytes are quarantined, never accepted by pathname.
/// A cache hit is only visible evidence: seal its bytes/mode and namespace
/// before returning an identity that can authorize a journaled mutation.
pub fn store_blob(home: &Dir, bytes: &[u8]) -> io::Result<PriorBlobId> {
    let identity = PriorBlobId(crate::store::hash::hex_sha256(bytes));
    let directory = crate::store::private_state::ensure_directory(home, Path::new("prior"))?;
    match crate::fs::open_file_nofollow(&directory, Path::new(identity.as_str())) {
        Ok(mut file) => {
            let mut existing = Vec::new();
            file.read_to_end(&mut existing)?;
            if existing == bytes {
                crate::store::private_state::seal_file(&file, Path::new(identity.as_str()))?;
                crate::fs::fsync_dir(&directory, Path::new("."))?;
                return Ok(identity);
            }
            crate::fs::rename(
                &directory,
                Path::new(identity.as_str()),
                &directory,
                &PathBuf::from(format!("{}.corrupt", identity.as_str())),
            )?;
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    crate::fs::atomic_write_with_mode(&directory, Path::new(identity.as_str()), bytes, 0o600)?;
    Ok(identity)
}

#[cfg(test)]
mod tests;
