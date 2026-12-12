//! Spec: docs/spec/store.md
//!
//! Generated release identity: replace this table only with hashes measured
//! from tools/conda-helper/dist.sh output before building the core release.
use super::AssetTarget;
pub const CONDA_VERSION: &str = "1.1.1";
// PLATFORM-LINUX-X64-2026-10-09: only Linux/WSL x86_64 is supported.
// Measured in one pinned native release build (rust:alpine 1.98.0, 2026-12-12);
// source-input SHA-256
// 2e88a2e13fc3b9f0a281ca33d6da67f2c705cda98c87e55b65ea5061e94e34a5.
pub const CONDA_SHA256: &[(AssetTarget, &str)] = &[(
    AssetTarget::LinuxX86_64Musl,
    "acc44c1e5b457ea9668e017bc6dedcf851698230dbeaf57552664cc57f17cbd0",
)];
