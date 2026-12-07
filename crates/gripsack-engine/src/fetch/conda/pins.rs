//! Spec: docs/spec/store.md
//!
//! Generated release identity: replace this table only with hashes measured
//! from tools/conda-helper/dist.sh output before building the core release.
use super::AssetTarget;
pub const CONDA_VERSION: &str = "1.0.2";
// PLATFORM-LINUX-X64-2026-10-09: only Linux/WSL x86_64 is supported.
// Measured in one pinned native release build (rust:alpine 1.98.0, 2026-12-07);
// source-input SHA-256
// f0b3a188313a5aa09204f44b61a48951c09979e7836a1ee52d060d5ed331cd00.
pub const CONDA_SHA256: &[(AssetTarget, &str)] = &[(
    AssetTarget::LinuxX86_64Musl,
    "609b02b2356094832dcb63d170f71a178cd869af4df7b9fa6788a3b53ce8768c",
)];
