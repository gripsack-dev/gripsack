//! Spec: docs/spec/store.md
//!
//! Generated release identity: replace this table only with hashes measured
//! from tools/conda-helper/dist.sh output before building the core release.
use super::AssetTarget;
pub const CONDA_VERSION: &str = "1.7.4";
// PLATFORM-LINUX-X64-2026-10-09: only Linux/WSL x86_64 is supported.
// Measured in one pinned native release build (rust:alpine 1.98.0, 2026-12-31).
pub const CONDA_SHA256: &[(AssetTarget, &str)] = &[(
    AssetTarget::LinuxX86_64Musl,
    "9a9d39fbe30ff96b92a640caf8d822274efaf6ea96ffb79d7d6074f910806bf9",
)];
