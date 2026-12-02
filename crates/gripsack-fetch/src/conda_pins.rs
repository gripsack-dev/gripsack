//! Generated release identity: replace this table only with hashes measured
//! from tools/conda-helper/dist.sh output before building the core release.
use crate::host::AssetTarget;
pub const CONDA_VERSION: &str = "0.63.0";
// PLATFORM-LINUX-X64-2026-10-09: only Linux/WSL x86_64 is supported.
// Measured in two independent pinned native release builds; source-input SHA-256
// 3a919d57c02665f8a38e89bf9832e844b41325f05fada11192a11f20a16e44b6.
pub const CONDA_SHA256: &[(AssetTarget, &str)] = &[(
    AssetTarget::LinuxX86_64Musl,
    "60d9f22ba2252528d5db2b094967ca95e40da90683e798cf62c7b2851b4b3975",
)];
