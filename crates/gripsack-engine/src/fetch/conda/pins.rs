//! Spec: docs/spec/store.md
//!
//! Generated release identity: replace this table only with hashes measured
//! from tools/conda-helper/dist.sh output before building the core release.
use super::AssetTarget;
pub const CONDA_VERSION: &str = "1.4.0";
// PLATFORM-LINUX-X64-2026-10-09: only Linux/WSL x86_64 is supported.
// Measured in one pinned native release build (rust:alpine 1.98.0, 2026-12-29);
// source-input SHA-256
// 50c2b7158ca747654d536508b04e80dc86827858f608ee002ae1ccf45c10fb4c.
pub const CONDA_SHA256: &[(AssetTarget, &str)] = &[(
    AssetTarget::LinuxX86_64Musl,
    "6359167d6ed7a1da83d25afc5c388fb3a0082a4cb172397f0693bdd8e231f067",
)];
