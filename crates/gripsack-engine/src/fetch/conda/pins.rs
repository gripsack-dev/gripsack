//! Spec: docs/spec/store.md
//!
//! Generated release identity: replace this table only with hashes measured
//! from tools/conda-helper/dist.sh output before building the core release.
use super::AssetTarget;
pub const CONDA_VERSION: &str = "1.5.0";
// PLATFORM-LINUX-X64-2026-10-09: only Linux/WSL x86_64 is supported.
// Measured in one pinned native release build (rust:alpine 1.98.0, 2026-12-29).
pub const CONDA_SHA256: &[(AssetTarget, &str)] = &[(
    AssetTarget::LinuxX86_64Musl,
    "6bbf4993c842ccabccfc0717a7f08b4e23bed06dc4c4f4509d14b8dfbebfecd7",
)];
