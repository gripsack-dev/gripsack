//! Generated release identity: replace this table only with hashes measured
//! from tools/conda-helper/dist.sh output before building the core release.
use crate::host::AssetTarget;
pub const CONDA_VERSION: &str = "0.62.0";
// PLATFORM-LINUX-X64-2026-10-09: only Linux/WSL x86_64 is supported.
// Measured in two independent pinned native release builds; source-input SHA-256
// 8c019a8dc25d4f239523a1db232b37b7ac227e500102e4e6638353c7094ded8a.
pub const CONDA_SHA256: &[(AssetTarget, &str)] = &[(
    AssetTarget::LinuxX86_64Musl,
    "280a8260a3a9e3cd6b44d21a255378885f32428306567427c603241a86003097",
)];
