//! Spec: docs/spec/store.md
//!
//! Generated release identity: replace this table only with hashes measured
//! from tools/conda-helper/dist.sh output before building the core release.
use super::AssetTarget;
pub const CONDA_VERSION: &str = "1.0.1";
// PLATFORM-LINUX-X64-2026-10-09: only Linux/WSL x86_64 is supported.
// Measured in one pinned native release build (rust:alpine 1.98.0, 2026-12-06);
// source-input SHA-256
// 5aa129a22840edb285d782c8c7e03a01ce5dccad6e455fc7b1374cfa306becbd.
pub const CONDA_SHA256: &[(AssetTarget, &str)] = &[(
    AssetTarget::LinuxX86_64Musl,
    "7dfc2c058fe2febd55d7991f0270120d71c826cccf4c5781fb36c95caea9b0e7",
)];
