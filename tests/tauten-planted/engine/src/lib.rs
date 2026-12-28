//! The engine of the planted workspace, with four planted Tauten 2.0 violations.

use planted_kernel::Kind;

/// Planted TAU-E001: ambient filesystem read in a pure component (`effects = []`).
#[must_use]
pub fn ambient() -> usize {
    std::fs::read("planted").map_or(0, |bytes| bytes.len())
}

/// Planted TAU-E001 (unsafe): `unsafe` in a pure component (`effects = []`).
#[must_use]
pub fn first(bytes: &[u8; 1]) -> u8 {
    // SAFETY: the array has one element.
    unsafe { *bytes.as_ptr() }
}

/// Planted TAU-A020: silently dropped `std::thread::JoinHandle`.
pub fn detached() {
    let _ = std::thread::spawn(|| 1u8);
}

/// Planted TAU-U003: `extern "C"` export whose MIR may unwind.
#[unsafe(no_mangle)]
pub extern "C" fn abi_panic(kind: Kind) -> u8 {
    match kind {
        Kind::First => 1,
        Kind::Second => panic!("planted unwind across extern C"),
    }
}
