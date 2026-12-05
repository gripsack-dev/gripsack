//! The model of the planted workspace, with one planted violation.

/// Planted TAU-P001: `unwrap` on a fallible value.
///
/// # Panics
///
/// When `text` is not a number below 256.
#[must_use]
pub fn parse(text: &str) -> u8 {
    text.parse().unwrap()
}

/// What the engine says, so the dependency is used.
#[must_use]
pub fn ambient() -> usize {
    planted_engine::ambient()
}
