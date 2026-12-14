//! Spec: docs/spec/store.md
//!
//! Generated release identity: replace this table only with hashes measured
//! from tools/conda-helper/dist.sh output before building the core release.
use super::AssetTarget;
pub const CONDA_VERSION: &str = "1.1.4";
// PLATFORM-LINUX-X64-2026-10-09: only Linux/WSL x86_64 is supported.
// Measured in one pinned native release build (rust:alpine 1.98.0, 2026-12-14);
// source-input SHA-256
// 10e0f22a99f3f03ac2becb072188edc64eb20eb6c936a326f66b43c0b740d5af.
pub const CONDA_SHA256: &[(AssetTarget, &str)] = &[(
    AssetTarget::LinuxX86_64Musl,
    "216ae9addec2a34a80276f1dd6ebb94677a390492bbcf02117c37904e9eeebff",
)];
