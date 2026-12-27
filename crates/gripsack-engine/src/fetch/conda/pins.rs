//! Spec: docs/spec/store.md
//!
//! Generated release identity: replace this table only with hashes measured
//! from tools/conda-helper/dist.sh output before building the core release.
use super::AssetTarget;
pub const CONDA_VERSION: &str = "1.1.5";
// PLATFORM-LINUX-X64-2026-10-09: only Linux/WSL x86_64 is supported.
// Measured in one pinned native release build (rust:alpine 1.98.0, 2026-12-27);
// source-input SHA-256
// e457cd334e429700919ffdc6512ff8af94e5ee5123746bd08465d56080f511bc.
pub const CONDA_SHA256: &[(AssetTarget, &str)] = &[(
    AssetTarget::LinuxX86_64Musl,
    "1cc24ceafdbc3d8167c9dbcf8cace27a3fa2fd51adf96ce5cfe5e1b38e48322d",
)];
