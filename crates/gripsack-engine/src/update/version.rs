//! Spec: docs/spec/cli.md
//!
//! A release version and how two of them are ordered.

use std::cmp::Ordering;
use std::fmt;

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
