//! Spec: docs/spec/store.md
//!
//! Generated release identity: replace this table only with hashes measured
//! from tools/conda-helper/dist.sh output before building the core release.
use super::AssetTarget;
pub const CONDA_VERSION: &str = "1.0.4";
// PLATFORM-LINUX-X64-2026-10-09: only Linux/WSL x86_64 is supported.
// Measured in one pinned native release build (rust:alpine 1.98.0, 2026-12-09);
// source-input SHA-256
// 74912075ad739b318c54fcf28bef372fb0e26d47d04a82686ab3b77b12318e69.
pub const CONDA_SHA256: &[(AssetTarget, &str)] = &[(
    AssetTarget::LinuxX86_64Musl,
    "c694a45c45ba21c86294b03618fe78b2e2671fb17d6577be8e08ad236fc8dd00",
)];
