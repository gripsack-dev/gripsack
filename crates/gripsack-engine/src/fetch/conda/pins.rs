//! Spec: docs/spec/store.md
//!
//! Generated release identity: replace this table only with hashes measured
//! from tools/conda-helper/dist.sh output before building the core release.
use super::AssetTarget;
pub const CONDA_VERSION: &str = "1.0.0-rc.2";
// PLATFORM-LINUX-X64-2026-10-09: only Linux/WSL x86_64 is supported.
// Measured in one pinned native release build (rust:alpine 1.98.0, 2026-12-05);
// source-input SHA-256
// 0cb87ae5780a305fe9e69a07ea07f0c9663d0b7f5be1ff8864d36d13dca83c31.
pub const CONDA_SHA256: &[(AssetTarget, &str)] = &[(
    AssetTarget::LinuxX86_64Musl,
    "93f82705bdaf27403edd3d5567fe7b51a4efe730f8b28f269be22923d5e6e1d4",
)];
