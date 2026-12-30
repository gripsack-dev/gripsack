//! Spec: docs/spec/manifest.md
//!
//! Versions: glibc's, and what `version` says of a tool.

use super::{Checked, Invalid, conda::conda_constraint};
use std::fmt;

/// A glibc version: `MAJOR.MINOR`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version {
    major: u32,
    minor: u32,
}

impl Version {
    /// Accepts a glibc version.
    ///
    /// # Errors
    ///
    /// `text` is not two numbers without leading zeros, joined by `.`.
    pub fn new(text: &str) -> Checked<Self> {
        const SHAPE: Invalid = Invalid("a glibc version is two numbers, as in `2.28`");
        let part = |digits: &str| -> Checked<u32> {
            let plain = !digits.is_empty()
                && digits.bytes().all(|byte| byte.is_ascii_digit())
                && (digits == "0" || !digits.starts_with('0'));
            if !plain {
                return Err(SHAPE);
            }
            digits.parse().ok().ok_or(SHAPE)
        };
        let (major, minor) = text.split_once('.').ok_or(SHAPE)?;
        Ok(Version {
            major: part(major)?,
            minor: part(minor)?,
        })
    }

    /// The `MAJOR` part.
    pub fn major(self) -> u32 {
        self.major
    }

    /// The `MINOR` part.
    pub fn minor(self) -> u32 {
        self.minor
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

/// Which grammar a `version` follows: it limits releases, a Conda solve or
/// names a Git ref.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VersionKind {
    /// A release version: the leading parts of a release's version, as `github:` and `url:` tools write it.
    Release,
    /// A Conda constraint, as a `conda:` tool writes it.
    Conda,
    /// A Git branch, tag or commit, as a `git:` tool writes it.
    GitRef,
}

text_newtype!(
    /// What `version` (or `@VERSION`) says: the leading parts of a release
    /// version (`14`, `0.25`), a Conda constraint (`3.13`, `>=3.12,<3.14`),
    /// or a Git branch, tag or commit.
    VersionReq
);

impl VersionReq {
    /// Accepts a `version` of the given kind.
    ///
    /// # Errors
    ///
    /// `text` is empty, is longer than 128 bytes, or does not follow the grammar of `kind`.
    pub fn new(kind: VersionKind, text: &str) -> Checked<Self> {
        if text.is_empty() {
            return Err(Invalid("it is empty"));
        }
        if text.len() > 128 {
            return Err(Invalid("it is longer than 128 bytes"));
        }
        match kind {
            VersionKind::Release => {
                let plain = text
                    .bytes()
                    .next()
                    .is_some_and(|b| b.is_ascii_alphanumeric())
                    && text.bytes().all(|b| {
                        b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'+' | b'-')
                    });
                if !plain {
                    return Err(Invalid(
                        "a release version is the leading parts of a version, as in `14` or `0.25`",
                    ));
                }
            }
            VersionKind::Conda => conda_constraint(text)?,
            VersionKind::GitRef => {
                let plain = text
                    .bytes()
                    .next()
                    .is_some_and(|b| b.is_ascii_alphanumeric())
                    && text.bytes().all(|b| {
                        b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'+' | b'-' | b'/')
                    })
                    && !text.contains("..")
                    && !text.contains("//")
                    && !text.ends_with('/');
                if !plain {
                    return Err(Invalid("a Git ref is a branch, a tag or a commit"));
                }
            }
        }
        Ok(VersionReq(text.to_owned()))
    }
}
