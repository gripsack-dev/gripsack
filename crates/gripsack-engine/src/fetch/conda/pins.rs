//! Spec: docs/spec/store.md
//!
//! Generated release identity: replace this table only with hashes measured
//! from tools/conda-helper/dist.sh output before building the core release.
use super::AssetTarget;
pub const CONDA_VERSION: &str = "1.1.6";
// PLATFORM-LINUX-X64-2026-10-09: only Linux/WSL x86_64 is supported.
// Measured in one pinned native release build (rust:alpine 1.98.0, 2026-12-27);
// source-input SHA-256
// 06f7c3e0c12ba7432ff30ffe2d9262ca64a069fc1f2a21692aae6e884532c2ea.
pub const CONDA_SHA256: &[(AssetTarget, &str)] = &[(
    AssetTarget::LinuxX86_64Musl,
    "eea3ec6a0cd87c036ee55a233c1552363cc55c1856715a9c34d214423ae36739",
)];
