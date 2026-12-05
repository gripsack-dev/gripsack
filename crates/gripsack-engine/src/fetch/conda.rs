//! Spec: docs/spec/store.md
//!
//! The Conda path: the helper solves and downloads, Gripsack owns the store
//! (D-0025). [`protocol`] is the frames of protocol 5, [`helper`] runs
//! `tools/conda-helper` through `Spawn`, [`records`] turns a solve into the
//! lock's `packages`, [`package`] verifies and extracts what was downloaded
//! into Package objects, and [`scripts`] names the scripts that are not run.
//! The adapter that starts the pinned helper is `gripsack-host::proc::conda`.

pub mod channels;
pub mod helper;
pub mod locate;
pub mod package;
pub mod pins;
pub mod prefix;
pub mod protocol;
pub mod records;
pub mod relocate;
pub mod scripts;
pub mod tool;
pub mod virtuals;

/// The platform a helper release is pinned for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssetTarget {
    /// Linux/WSL x86_64; helper binaries use the portable musl-static triple.
    LinuxX86_64Musl,
}

impl AssetTarget {
    /// The Rust target triple, also the release asset suffix.
    pub fn triple(&self) -> &'static str {
        match self {
            Self::LinuxX86_64Musl => "x86_64-unknown-linux-musl",
        }
    }
}
