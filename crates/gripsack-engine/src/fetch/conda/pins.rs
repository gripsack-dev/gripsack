//! Spec: docs/spec/store.md
//!
//! Generated release identity: replace this table only with hashes measured
//! from tools/conda-helper/dist.sh output before building the core release.
use super::AssetTarget;
pub const CONDA_VERSION: &str = "1.1.3";
// PLATFORM-LINUX-X64-2026-10-09: only Linux/WSL x86_64 is supported.
// Measured in one pinned native release build (rust:alpine 1.98.0, 2026-12-13);
// source-input SHA-256
// b49ca75f670077d8baecbb39677697d1f7b0ee3e23764eed5fd1083c0d64e0eb.
pub const CONDA_SHA256: &[(AssetTarget, &str)] = &[(
    AssetTarget::LinuxX86_64Musl,
    "10466d054b4952ac27e72c7046068796ec1bca4e2990f85a69c1385fd37e1dea",
)];
