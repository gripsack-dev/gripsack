//! Spec: docs/spec/store.md
//!
//! Generated release identity: replace this table only with hashes measured
//! from tools/conda-helper/dist.sh output before building the core release.
use super::AssetTarget;
pub const CONDA_VERSION: &str = "1.1.0";
// PLATFORM-LINUX-X64-2026-10-09: only Linux/WSL x86_64 is supported.
// Measured in one pinned native release build (rust:alpine 1.98.0, 2026-12-11);
// source-input SHA-256
// 36cefc88517c9ccc9d2561164b9bdce5aaf5ebfa332c2eadf9d091878505b20b.
pub const CONDA_SHA256: &[(AssetTarget, &str)] = &[(
    AssetTarget::LinuxX86_64Musl,
    "970c9212e06f48ac255311011ad968d34d9b6a48fc4bc81d75500abbdefb37d4",
)];
