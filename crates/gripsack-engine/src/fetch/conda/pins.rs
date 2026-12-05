//! Spec: docs/spec/store.md
//!
//! Generated release identity: replace this table only with hashes measured
//! from tools/conda-helper/dist.sh output before building the core release.
use super::AssetTarget;
pub const CONDA_VERSION: &str = "1.0.0";
// PLATFORM-LINUX-X64-2026-10-09: only Linux/WSL x86_64 is supported.
// Measured in one pinned native release build (rust:alpine 1.98.0, 2026-12-05);
// source-input SHA-256
// f8da41591a3ee32ac39d7e838a477887d78ab68c3f69d8f551daa56b6294db39.
pub const CONDA_SHA256: &[(AssetTarget, &str)] = &[(
    AssetTarget::LinuxX86_64Musl,
    "4dd024648ef1d1a3751abb756fbd5882ea4359b83085098b166c6488a50626e0",
)];
