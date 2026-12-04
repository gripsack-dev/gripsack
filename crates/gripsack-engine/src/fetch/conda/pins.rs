//! Spec: docs/spec/store.md
//!
//! Generated release identity: replace this table only with hashes measured
//! from tools/conda-helper/dist.sh output before building the core release.
use super::AssetTarget;
pub const CONDA_VERSION: &str = "0.7.0-dev";
// PLATFORM-LINUX-X64-2026-10-09: only Linux/WSL x86_64 is supported.
// Measured in one pinned native release build (rust:alpine 1.98.0, 2026-12-04);
// source-input SHA-256
// 83b619f528f38aedc5b1c308ec8b386d7c7440aebcf1ba7444a4ae72452bf81f.
pub const CONDA_SHA256: &[(AssetTarget, &str)] = &[(
    AssetTarget::LinuxX86_64Musl,
    "25ca4744440a1baab3bae4e9856d515e7e4bf5d9d6598a863c4f03d180f4774e",
)];
