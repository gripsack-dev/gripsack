//! Spec: docs/spec/store.md
//!
//! The virtual packages of a solve. A lock serves every machine (D-0020), so
//! none of them is measured: `__glibc` is the glibc the tool is locked for
//! (its own `glibc`, else `[defaults] glibc`, else the locking machine's;
//! D-0029, lock.md) and the others are the same on every machine.

use super::protocol::{CondaVersion, VirtualPackage};

/// The one platform (`PLATFORM-LINUX-X64-2026-10-09`).
pub const PLATFORM: &str = "linux-64";
/// The subdirectory of packages that run on every platform.
pub const NOARCH: &str = "noarch";

fn package(name: &str, version: CondaVersion) -> VirtualPackage {
    VirtualPackage {
        name: name.to_owned(),
        version,
        build: "0".to_owned(),
    }
}

/// What a `linux-64` solve may assume of the machine: a Unix, Linux 4.18 (the
/// kernel of the glibc 2.28 generation, and Pixi's default), the stated glibc,
/// and the baseline `x86_64` processor. No processor level above the baseline
/// and no GPU driver is promised, so a package that needs one is not chosen.
pub fn virtual_packages(glibc: (u32, u32)) -> Vec<VirtualPackage> {
    let (major, minor) = glibc;
    vec![
        package("__unix", CondaVersion::from(0)),
        package("__linux", CondaVersion::major_minor(4, 18)),
        package("__glibc", CondaVersion::major_minor(major, minor)),
        VirtualPackage {
            name: "__archspec".to_owned(),
            version: CondaVersion::from(1),
            build: "x86_64".to_owned(),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_glibc_depends_on_what_was_stated() {
        let old = virtual_packages((2, 28));
        let new = virtual_packages((2, 39));
        let text = |package: &VirtualPackage| {
            format!(
                "{}={}={}",
                package.name,
                package.version.as_str(),
                package.build
            )
        };
        assert_eq!(
            old.iter().map(text).collect::<Vec<_>>(),
            [
                "__unix=0=0",
                "__linux=4.18=0",
                "__glibc=2.28=0",
                "__archspec=1=x86_64"
            ]
        );
        let differing: Vec<_> = old
            .iter()
            .zip(&new)
            .filter(|(a, b)| a != b)
            .map(|(a, _)| a.name.as_str())
            .collect();
        assert_eq!(differing, ["__glibc"]);
    }
}
