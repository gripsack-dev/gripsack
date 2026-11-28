//! W301 (#425): a Conda C/C++ compiler whose sysroot predates glibc 2.34 does
//! not link on a host with glibc ≥ 2.34. libstdc++ needs `libdl.so.2`; ld
//! resolves that DT_NEEDED through the host's ld.so.conf to glibc's empty
//! post-2.34 stub, and `dladdr@GLIBC_2.2.5` is then undefined. Advisory only:
//! the environment realizes and runs; plain `g++ main.cpp` fails to link.
use super::super::pins::WorkspacePins;
use crate::Repository;
use gripsack_ir::{
    Diagnostic, Ir, codes,
    workspace_model::{WorkspaceOutput, lock::conda::LockedCondaPackage},
};
use std::collections::BTreeSet;

/// glibc merged libdl/libpthread/librt into libc in this release.
const MERGED: (u64, u64) = (2, 34);
const COMPILERS: [&str; 2] = ["gcc_impl_linux-64", "gxx_impl_linux-64"];
const SYSROOT: &str = "sysroot_linux-64";

fn major_minor(version: &str) -> Option<(u64, u64)> {
    let mut parts = version.split('.');
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

/// The locked sysroot version when this closure will not link on `host_glibc`.
pub(super) fn stale_sysroot<'a>(
    packages: &'a [LockedCondaPackage],
    host_glibc: Option<&str>,
) -> Option<&'a str> {
    let host = major_minor(host_glibc?)?;
    if host < MERGED
        || !packages
            .iter()
            .any(|p| COMPILERS.contains(&p.name.as_str()))
    {
        return None;
    }
    let sysroot = packages.iter().find(|p| p.name == SYSROOT)?;
    (major_minor(&sysroot.version)? < MERGED).then_some(sysroot.version.as_str())
}

fn host_glibc() -> Option<String> {
    crate::facts::detect()
        .libc
        .as_deref()
        .and_then(|value| value.strip_prefix("glibc-"))
        .map(str::to_owned)
}

/// W301 for locked Conda packages: every one in the workspace, or only the
/// members of `environment` (run/shell). An unreadable or absent lock yields
/// nothing — this never blocks; frozen acquisition reports lock problems.
pub fn conda_toolchain_warnings(
    ir: &Ir,
    repository: &Repository,
    environment: Option<&str>,
) -> Vec<Diagnostic> {
    let Some(host) = host_glibc() else {
        return Vec::new();
    };
    let Ok(WorkspacePins {
        lock: Some(lock), ..
    }) = WorkspacePins::read(repository)
    else {
        return Vec::new();
    };
    let selected: Option<BTreeSet<&str>> = environment.map(|name| {
        ir.workspace
            .outputs
            .iter()
            .find_map(|output| match output {
                WorkspaceOutput::Environment(env) if env.name == name => {
                    Some(env.packages.iter().map(String::as_str).collect())
                }
                _ => None,
            })
            .unwrap_or_default()
    });
    // Only pins of current package outputs: a lock may still carry pins of
    // outputs since renamed or removed.
    let packages: BTreeSet<&str> = ir
        .workspace
        .outputs
        .iter()
        .filter_map(|output| match output {
            WorkspaceOutput::Package(package) => Some(package.name.as_str()),
            _ => None,
        })
        .collect();
    let mut seen = BTreeSet::new();
    let mut warnings = Vec::new();
    for pin in lock.resolutions.values().flat_map(|r| r.pins.iter()) {
        let Some(closure) = &pin.conda else { continue };
        if !packages.contains(pin.output.as_str())
            || selected
                .as_ref()
                .is_some_and(|s| !s.contains(pin.output.as_str()))
            || !seen.insert(pin.output.as_str())
        {
            continue;
        }
        let Some(sysroot) = stale_sysroot(&closure.packages, Some(&host)) else {
            continue;
        };
        let span = ir
            .workspace
            .outputs
            .iter()
            .find(|output| output.name() == pin.output)
            .map(|output| output.span().clone());
        warnings.push(
            Diagnostic::warning(
                codes::CONDA_TOOLCHAIN_SYSROOT,
                format!(
                    "{}: Conda compiler with sysroot_linux-64 {sysroot} will not link on this host (glibc {host}): \
                     libstdc++ resolves libdl.so.2 to the host's post-2.34 stub (undefined dladdr)",
                    pin.output
                ),
            )
            .with_label(span, "compiler environment declared here")
            .with_help(format!(
                "pin \"sysroot_linux-64\": \"{host}.*\" in its packages (and systemRequirements.libc \
                 version \"{host}\" if declared lower), then `grip update {}`",
                pin.output
            )),
        );
    }
    warnings
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pkg(name: &str, version: &str) -> LockedCondaPackage {
        serde_json::from_value(serde_json::json!({
            "name": name, "version": version, "build": "h0_0", "build_number": 0,
            "subdir": "noarch", "channel": "https://conda.anaconda.org/conda-forge/",
            "url": format!("https://conda.anaconda.org/conda-forge/noarch/{name}-{version}-h0_0.conda"),
            "sha256": "0".repeat(64),
        }))
        .expect("locked package fixture")
    }

    #[test]
    fn warns_only_for_an_old_sysroot_compiler_on_a_merged_glibc_host() {
        let old = [
            pkg("gxx_impl_linux-64", "15.3.0"),
            pkg("sysroot_linux-64", "2.28"),
        ];
        let new = [
            pkg("gxx_impl_linux-64", "15.3.0"),
            pkg("sysroot_linux-64", "2.39"),
        ];
        let no_compiler = [pkg("python", "3.13.1"), pkg("sysroot_linux-64", "2.28")];
        // compiler + 2.28 sysroot on glibc 2.39: the dladdr link failure
        assert_eq!(stale_sysroot(&old, Some("2.39")), Some("2.28"));
        // a sysroot at/after the merge links
        assert_eq!(stale_sysroot(&new, Some("2.39")), None);
        // a pre-merge host still has a real libdl
        assert_eq!(stale_sysroot(&old, Some("2.31")), None);
        // no compiler in the closure, or no measured glibc (musl): nothing
        assert_eq!(stale_sysroot(&no_compiler, Some("2.39")), None);
        assert_eq!(stale_sysroot(&old, None), None);
        assert_eq!(
            stale_sysroot(
                &[
                    pkg("gcc_impl_linux-64", "15.3.0"),
                    pkg("sysroot_linux-64", "2.17")
                ],
                Some("2.34")
            ),
            Some("2.17")
        );
    }
}
