//! The engine of the planted workspace, with three planted violations.

use planted_kernel::Kind;

/// Planted TAU-A001: the filesystem reached without a port.
#[must_use]
pub fn ambient() -> usize {
    std::fs::read("planted").map_or(0, |bytes| bytes.len())
}

/// Planted TAU-U001: `unsafe` in a core crate.
#[must_use]
pub fn first(bytes: &[u8; 1]) -> u8 {
    // SAFETY: the array has one element.
    unsafe { *bytes.as_ptr() }
}

/// Planted TAU-M001: a wildcard arm over the kernel's enum.
#[must_use]
pub const fn number(kind: Kind) -> u8 {
    match kind {
        Kind::First => 1,
        _ => 2,
    }
}
