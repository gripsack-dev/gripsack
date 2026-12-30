//! Spec: docs/spec/manifest.md
//!
//! Conda packages, constraints and channels.

use super::{Checked, HttpsUrl, Invalid, lower_or_digit};
use std::fmt;

/// `[a-z0-9_][a-z0-9._-]*`: the names Conda channels carry.
#[tauten::pure]
fn conda_name(text: &str) -> Checked<()> {
    let bytes = text.as_bytes();
    match bytes.first() {
        None => return Err(Invalid("the package name is empty")),
        Some(first) if !(lower_or_digit(*first) || *first == b'_') => {
            return Err(Invalid(
                "a package name starts with a lower-case letter, a digit or `_`",
            ));
        }
        Some(_) => {}
    }
    if bytes.len() > 128 {
        return Err(Invalid("a package name is at most 128 bytes"));
    }
    if !bytes
        .iter()
        .all(|byte| lower_or_digit(*byte) || matches!(byte, b'.' | b'_' | b'-'))
    {
        return Err(Invalid(
            "a package name has only lower-case letters, digits, `.`, `_` and `-`",
        ));
    }
    Ok(())
}

text_newtype!(
    /// A Conda package name, in lower case.
    PackageName
);

impl PackageName {
    /// Accepts a Conda package name.
    ///
    /// # Errors
    ///
    /// `text` is empty, does not start with a lower-case letter, a digit or `_`, is longer than 128 bytes, or holds a character other than lower-case letters, digits, `.`, `_` and `-`.
    pub fn new(text: &str) -> Checked<Self> {
        conda_name(text).map(|()| PackageName(text.to_owned()))
    }
}

/// The characters of a version or of a constraint on one.
fn version_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'+' | b'-' | b'!' | b'*')
}

/// A Conda version constraint: clauses joined by `,` or `|`, each an optional
/// operator and a version.
#[tauten::pure]
pub(super) fn conda_constraint(text: &str) -> Checked<()> {
    const OPERATORS: [&str; 8] = [">=", "<=", "==", "!=", "~=", ">", "<", "="];
    for clause in text.split([',', '|']) {
        let version = OPERATORS
            .iter()
            .find_map(|operator| clause.strip_prefix(operator))
            .unwrap_or(clause);
        if version.is_empty() {
            return Err(Invalid("a constraint has no version"));
        }
        if !version.bytes().all(version_byte) {
            return Err(Invalid(
                "a constraint is an operator (`>=`, `<`, `==`, …) and a version, joined by `,` or `|`",
            ));
        }
    }
    Ok(())
}

text_newtype!(
    /// A Conda match specification of `with`: a package name, then optionally
    /// a version constraint (`gxx=15`, `numpy>=2,<3`).
    MatchSpec
);

impl MatchSpec {
    /// The declared package, excluding its optional version constraint.
    pub fn package(&self) -> &str {
        Self::parts(self.as_str()).0
    }

    fn parts(text: &str) -> (&str, &str) {
        text.split_at(
            text.find(['=', '<', '>', '!', '~', ' '])
                .unwrap_or(text.len()),
        )
    }

    /// Accepts a match specification.
    ///
    /// # Errors
    ///
    /// Its package name is not a valid Conda package name, or its constraint is not an operator and a version, joined by `,` or `|`.
    pub fn new(text: &str) -> Checked<Self> {
        let (package, constraint) = Self::parts(text);
        conda_name(package)?;
        if !constraint.is_empty() {
            // `gxx=15` and `gxx 15` say the same; the text is kept as written.
            conda_constraint(constraint.strip_prefix(' ').unwrap_or(constraint))?;
        }
        Ok(MatchSpec(text.to_owned()))
    }
}

text_newtype!(
    /// A Conda channel: a name (`conda-forge`, `nvidia/label/cuda-12`) or an
    /// `https` URL without credentials.
    Channel
);

impl Channel {
    /// Accepts a Conda channel.
    ///
    /// # Errors
    ///
    /// `text` is not a name of letters, digits, `.`, `_` and `-` in `/`-separated segments, or is a URL that is not a valid `https` URL.
    pub fn new(text: &str) -> Checked<Self> {
        if text.contains("://") {
            HttpsUrl::new(text)?;
            return Ok(Channel(text.to_owned()));
        }
        if text.is_empty() {
            return Err(Invalid("the channel is empty"));
        }
        let segment = |part: &str| {
            part.bytes()
                .next()
                .is_some_and(|b| b.is_ascii_alphanumeric())
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        };
        if !text.split('/').all(segment) {
            return Err(Invalid(
                "a channel is a name such as `conda-forge` or an `https://` URL",
            ));
        }
        Ok(Channel(text.to_owned()))
    }
}
