//! Spec: docs/spec/store.md
//!
//! Narrow OS runtime authority for coherent Conda prefixes and packages with
//! explicit GNU host-runtime policy; never ld.so.cache, PATH or host packages.
//! Pure functions over names and a [`HostFacts`] snapshot: finding the files is
//! the `FsRead` caller's work, and it may only look where these functions point.

use super::elf::{Abi, platform_loader};
use std::path::{Path, PathBuf};

const HOST_PLATFORM_LIBRARIES: &[&str] = &[
    // X11 client libraries.
    "libX11.so.6",
    "libX11-xcb.so.1",
    "libxcb.so.1",
    "libXau.so.6",
    "libXdmcp.so.6",
    "libXext.so.6",
    "libXrender.so.1",
    "libXft.so.2",
    "libXss.so.1",
    // OpenGL / EGL (the vendor-neutral dispatch libraries).
    "libGL.so.1",
    "libEGL.so.1",
    "libGLX.so.0",
    "libOpenGL.so.0",
    "libGLdispatch.so.0",
    // ALSA.
    "libasound.so.2",
];

/// Public SONAMEs that belong to glibc. X11, OpenSSL, libstdc++, GPU drivers
/// and other independent packages never inherit this authority.
const GNU_RUNTIME_LIBRARIES: &[&str] = &[
    "libc.so.6",
    "libm.so.6",
    "libdl.so.2",
    "libpthread.so.0",
    "librt.so.1",
    "libutil.so.1",
    "libresolv.so.2",
    "libanl.so.1",
];

/// The explicit directories a GNU runtime library may come from, in order.
pub const GNU_LIBRARY_DIRECTORIES: &[&str] = &[
    "/lib/x86_64-linux-gnu",
    "/usr/lib/x86_64-linux-gnu",
    "/lib64",
    "/usr/lib64",
    "/lib",
    "/usr/lib",
];

/// A snapshot of what the host is, taken once (the `Host` port's `glibc` and
/// library-directory fields): no function here asks the world.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostFacts {
    pub abi: Option<Abi>,
    pub glibc: Option<(u32, u32)>,
    pub library_directories: Vec<PathBuf>,
}

impl HostFacts {
    /// A glibc host with the standard directories.
    pub fn gnu(glibc: (u32, u32)) -> Self {
        Self {
            abi: Some(Abi::Gnu),
            glibc: Some(glibc),
            library_directories: GNU_LIBRARY_DIRECTORIES.iter().map(PathBuf::from).collect(),
        }
    }
}

/// Whether `name` is one of the platform libraries conda-forge leaves to the host.
pub fn is_host_platform_library(name: &str) -> bool {
    HOST_PLATFORM_LIBRARIES.contains(&name)
}

/// The measured platform libraries a prefix takes from the host under its
/// policy; empty unless `host_provided` (the opposite of `strict: true`, where
/// admission refuses them instead).
pub fn host_provided(libraries: &[String], host_provided: bool) -> impl Iterator<Item = &str> {
    libraries
        .iter()
        .map(String::as_str)
        .filter(move |name| host_provided && is_host_platform_library(name))
}

/// A prefix's declared loaders must each be the host ABI's platform loader.
#[tauten::pure]
pub fn loaders_compatible(loaders: &[String], host: &HostFacts) -> bool {
    let expected = host.abi.map(platform_loader);
    loaders
        .iter()
        .all(|loader| expected == Some(loader.as_str()))
}

/// What to do about one library a prefix needs from the system.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Need {
    /// Left to the host's loader at import time (policy allows it).
    LeaveToHost,
    /// Look for it at exactly these paths, in order; absent from all is a refusal.
    Find(Vec<PathBuf>),
    /// A host platform library under `strict: true`: include it in the closure.
    RefuseStrict,
    /// Not part of the narrow OS runtime: include it in the closure.
    RefuseOutsideRuntime,
}

/// Classify one needed system library. On a non-GNU host nothing is granted.
#[tauten::pure]
pub fn need(name: &str, host: &HostFacts, host_provided: bool) -> Need {
    let platform_library = is_host_platform_library(name);
    if platform_library && host_provided {
        return Need::LeaveToHost;
    }
    match gnu_candidates(name, host) {
        Some(paths) => Need::Find(paths),
        None if platform_library => Need::RefuseStrict,
        None => Need::RefuseOutsideRuntime,
    }
}

/// Paths where the GNU loader or a glibc public library may be found: the
/// platform loader itself, else a glibc SONAME in the host's explicit directories.
#[tauten::pure]
pub fn gnu_candidates(name: &str, host: &HostFacts) -> Option<Vec<PathBuf>> {
    if host.abi != Some(Abi::Gnu) {
        return None;
    }
    let loader = Path::new(platform_loader(Abi::Gnu));
    if loader.file_name().is_some_and(|base| base == name) {
        return Some(vec![loader.to_owned()]);
    }
    if !GNU_RUNTIME_LIBRARIES.contains(&name) {
        return None;
    }
    Some(
        host.library_directories
            .iter()
            .map(|directory| directory.join(name))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_platform_libraries_follow_policy() {
        let libraries: Vec<String> = ["libX11.so.6", "libz.so.1", "libGL.so.1"]
            .map(String::from)
            .to_vec();
        assert_eq!(
            host_provided(&libraries, true).collect::<Vec<_>>(),
            ["libX11.so.6", "libGL.so.1"]
        );
        assert_eq!(host_provided(&libraries, false).count(), 0);
    }

    #[test]
    fn needs_are_classified_by_authority() {
        let host = HostFacts::gnu((2, 39));
        assert_eq!(need("libX11.so.6", &host, true), Need::LeaveToHost);
        assert_eq!(need("libX11.so.6", &host, false), Need::RefuseStrict);
        assert_eq!(need("libssl.so.3", &host, true), Need::RefuseOutsideRuntime);
        assert_eq!(
            need("libstdc++.so.6", &host, false),
            Need::RefuseOutsideRuntime
        );
        let Need::Find(paths) = need("libc.so.6", &host, true) else {
            panic!("libc is a glibc library");
        };
        assert_eq!(
            paths.first().unwrap(),
            Path::new("/lib/x86_64-linux-gnu/libc.so.6")
        );
        assert_eq!(paths.len(), GNU_LIBRARY_DIRECTORIES.len());
        assert_eq!(
            need("ld-linux-x86-64.so.2", &host, true),
            Need::Find(vec![PathBuf::from("/lib64/ld-linux-x86-64.so.2")])
        );
    }

    #[test]
    fn a_musl_host_grants_no_gnu_authority() {
        let host = HostFacts {
            abi: Some(Abi::Musl),
            glibc: None,
            library_directories: vec![],
        };
        assert_eq!(gnu_candidates("libc.so.6", &host), None);
        assert_eq!(need("libc.so.6", &host, true), Need::RefuseOutsideRuntime);
    }

    #[test]
    fn declared_loaders_must_be_the_hosts() {
        let host = HostFacts::gnu((2, 39));
        assert!(loaders_compatible(
            &["/lib64/ld-linux-x86-64.so.2".into()],
            &host
        ));
        assert!(loaders_compatible(&[], &host));
        assert!(!loaders_compatible(
            &["/lib/ld-musl-x86_64.so.1".into()],
            &host
        ));
        let musl = HostFacts {
            abi: Some(Abi::Musl),
            ..host
        };
        assert!(!loaders_compatible(
            &["/lib64/ld-linux-x86-64.so.2".into()],
            &musl
        ));
    }
}
