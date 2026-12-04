//! Spec: docs/spec/store.md
//!
//! Generated release identity: replace this table only with hashes measured
//! from tools/conda-helper/dist.sh output before building the core release.
use super::AssetTarget;
pub const CONDA_VERSION: &str = "1.0.0-dev";
// PLATFORM-LINUX-X64-2026-10-09: only Linux/WSL x86_64 is supported.
// Measured in one pinned native release build (rust:alpine 1.98.0, 2026-12-04);
// source-input SHA-256
// 5838771693c45dc05760f89298b7ec948a9f3ceb32dbce3bc9e401d36fb1987b.
pub const CONDA_SHA256: &[(AssetTarget, &str)] = &[(
    AssetTarget::LinuxX86_64Musl,
    "40f63b86870284938898f25cae8d32a865cea7ea3671fb2f8b2aae570a54d804",
)];
