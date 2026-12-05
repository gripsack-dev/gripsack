//! Spec: docs/spec/store.md
//!
//! Generated release identity: replace this table only with hashes measured
//! from tools/conda-helper/dist.sh output before building the core release.
use super::AssetTarget;
pub const CONDA_VERSION: &str = "1.0.0-rc.1";
// PLATFORM-LINUX-X64-2026-10-09: only Linux/WSL x86_64 is supported.
// Measured in one pinned native release build (rust:alpine 1.98.0, 2026-12-05);
// source-input SHA-256
// 1ce92c85fc3f7b0cefe341486c026d04498837437158eb1f09e0d1787a1f44a5.
pub const CONDA_SHA256: &[(AssetTarget, &str)] = &[(
    AssetTarget::LinuxX86_64Musl,
    "47436c4cce3bd722aa884a4c1c7af6dfea1bcbad70986872543e3882068e394c",
)];
