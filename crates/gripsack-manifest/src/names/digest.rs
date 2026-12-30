//! Spec: docs/spec/manifest.md
//!
//! SHA-256 values as they are written.

use super::{Checked, Invalid};
use std::fmt;

/// `N` bytes from `2 * N` lower-case hexadecimal digits.
pub(crate) fn hex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let digits = text.as_bytes();
    if digits.len() != N.checked_mul(2)? {
        return None;
    }
    let digit = |byte: u8| -> Option<u8> {
        let lower = byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte);
        let value = char::from(byte).to_digit(16).filter(|_| lower)?;
        u8::try_from(value).ok()
    };
    let mut bytes = [0u8; N];
    let (pairs, _) = digits.as_chunks::<2>();
    for (byte, [high, low]) in bytes.iter_mut().zip(pairs) {
        *byte = digit(*high)?.checked_mul(16)?.checked_add(digit(*low)?)?;
    }
    Some(bytes)
}

/// A SHA-256, or a tree digest: 32 bytes, written as 64 lower-case
/// hexadecimal digits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Sha256([u8; 32]);

impl Sha256 {
    /// The digest that `text` writes as 64 lower-case hexadecimal digits.
    ///
    /// # Errors
    ///
    /// `text` is not exactly 64 digits, or one of them is not `0` to `9` or `a` to `f`.
    pub fn new(text: &str) -> Checked<Self> {
        hex(text)
            .map(Sha256)
            .ok_or(Invalid("a SHA-256 is 64 lower-case hexadecimal digits"))
    }

    /// The digest a hasher produced, taken as it is.
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Sha256(bytes)
    }

    /// The 32 bytes, for comparing with the digest of bytes just read.
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Display for Sha256 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}
