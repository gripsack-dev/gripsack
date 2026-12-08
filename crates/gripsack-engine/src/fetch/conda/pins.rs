//! Spec: docs/spec/store.md
//!
//! Generated release identity: replace this table only with hashes measured
//! from tools/conda-helper/dist.sh output before building the core release.
use super::AssetTarget;
pub const CONDA_VERSION: &str = "1.0.3";
// PLATFORM-LINUX-X64-2026-10-09: only Linux/WSL x86_64 is supported.
// Measured in one pinned native release build (rust:alpine 1.98.0, 2026-12-07);
// source-input SHA-256
// 36288e5c04c2fb9eee7036bc7b33bba7bee8b78301b160b64dd86e15cc2cc115.
pub const CONDA_SHA256: &[(AssetTarget, &str)] = &[(
    AssetTarget::LinuxX86_64Musl,
    "0febb9e15991fec5cac3f54b3b30af15aef714deb96c8296bff73e8eef1b6ed4",
)];
