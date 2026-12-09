//! Spec: docs/spec/store.md
//!
//! Generated release identity: replace this table only with hashes measured
//! from tools/conda-helper/dist.sh output before building the core release.
use super::AssetTarget;
pub const CONDA_VERSION: &str = "1.0.5";
// PLATFORM-LINUX-X64-2026-10-09: only Linux/WSL x86_64 is supported.
// Measured in one pinned native release build (rust:alpine 1.98.0, 2026-12-09);
// source-input SHA-256
// 13e1a8582027afeae5f9c28a53d42da65d75791e9ed61ab1a8510c01fac154f8.
pub const CONDA_SHA256: &[(AssetTarget, &str)] = &[(
    AssetTarget::LinuxX86_64Musl,
    "ed5007a1c9e5abc3885f762083c7e7ba15337c78d6e9545a888582145c20674b",
)];
