//! Generated release identity: replace this table only with hashes measured
//! from tools/conda-helper/dist.sh output before building the core release.
use crate::host::AssetTarget;
pub const CONDA_VERSION: &str = "0.62.0";
// PLATFORM-LINUX-X64-2026-10-09: only Linux/WSL x86_64 is supported.
// Measured in two independent pinned native release builds; source-input SHA-256
// 41e4f599e68fc49759aef95f69fb36eeca41751c311cffb46e00b95826573a70.
pub const CONDA_SHA256: &[(AssetTarget, &str)] = &[(
    AssetTarget::LinuxX86_64Musl,
    "bf246070f50f7bc5498f2f7efc919495e3318beee5e6ccb8e534936337f27e18",
)];
