//! Spec: docs/spec/store.md
//!
//! Generated release identity: replace this table only with hashes measured
//! from tools/conda-helper/dist.sh output before building the core release.
use super::AssetTarget;
pub const CONDA_VERSION: &str = "1.1.2";
// PLATFORM-LINUX-X64-2026-10-09: only Linux/WSL x86_64 is supported.
// Measured in one pinned native release build (rust:alpine 1.98.0, 2026-12-13);
// source-input SHA-256
// 0530bffe304ea42affe42d22e79f64024d05cc01d9e971cad0de719ba561ea9c.
pub const CONDA_SHA256: &[(AssetTarget, &str)] = &[(
    AssetTarget::LinuxX86_64Musl,
    "05a1bd6ca86b814af51dff8190cefdac9f22ef6035d712b9bb0d28149abad909",
)];
