//! Spec: docs/spec/store.md
//!
//! The Conda helper path, core side: the helper protocol, record conversion and
//! virtual packages. The helper process itself is `tools/conda-helper`; the
//! adapter that runs it is `gripsack-host::proc::conda`.
//!
//! This is the 0.63 helper protocol (v4), carried until the helper moves to the
//! 1.0 solve-and-download protocol (store.md, "Conda"). `protocol`, `records` and
//! `virtuals` are on #497's carry list. `channels`, `receipt`, `wheels`, `lock`
//! and `pins` are carried only because `tools/conda-helper` imports them: they
//! disappear with its materialize, wheel and Pixi-import paths.

pub mod channels;
pub mod lock;
pub mod pins;
pub mod protocol;
pub mod receipt;
pub mod records;
pub mod virtuals;
pub mod wheels;

pub use channels::{InvalidChannel, canonicalize_channel};
pub use virtuals::{VirtualConstraintError, evaluate_requirements};

/// The platform a helper release is pinned for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssetTarget {
    /// Linux/WSL x86_64; helper binaries use the portable musl-static triple.
    LinuxX86_64Musl,
}

impl AssetTarget {
    pub fn current() -> Option<Self> {
        match (std::env::consts::OS, std::env::consts::ARCH) {
            ("linux", "x86_64") => Some(Self::LinuxX86_64Musl),
            _ => None,
        }
    }

    /// The Rust target triple, also the release asset suffix.
    pub fn triple(&self) -> &'static str {
        match self {
            Self::LinuxX86_64Musl => "x86_64-unknown-linux-musl",
        }
    }
}
