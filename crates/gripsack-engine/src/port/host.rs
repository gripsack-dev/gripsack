//! Spec: docs/spec/architecture.md
//!
//! `Host`: what the machine is and how the user set it up, taken once. It is
//! a value, not a trait: after the snapshot nothing asks the world again, so
//! two drivers in one run cannot see two different homes. The adapter fills
//! it (`gripsack_host::host::host_facts`); a test writes one down.
//!
//! It holds no host name, user name or machine identifier, so none can select
//! anything (`MACH-6`).

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Host {
    variables: BTreeMap<String, OsString>,
    glibc: Option<(u32, u32)>,
    library_directories: Vec<PathBuf>,
}

/// Whether the snapshot keeps an environment variable: `HOME`, `SHELL`,
/// `PATH`, and every `XDG_*` and `GRIPSACK_*`.
pub fn admits(name: &str) -> bool {
    matches!(name, "HOME" | "SHELL" | "PATH")
        || name.starts_with("XDG_")
        || name.starts_with("GRIPSACK_")
}

impl Host {
    /// A snapshot of `variables` (those [`admits`] keeps; a name that is not
    /// UTF-8 is not one of them), the glibc version as `(major, minor)` when
    /// the host has one, and the absolute directories its loader searches.
    pub fn new(
        variables: impl IntoIterator<Item = (OsString, OsString)>,
        glibc: Option<(u32, u32)>,
        library_directories: impl IntoIterator<Item = PathBuf>,
    ) -> Self {
        Self {
            variables: variables
                .into_iter()
                .filter_map(|(name, value)| Some((name.into_string().ok()?, value)))
                .filter(|(name, _)| admits(name))
                .collect(),
            glibc,
            library_directories: library_directories
                .into_iter()
                .filter(|directory| directory.is_absolute())
                .collect(),
        }
    }

    /// The value of an admitted variable, when it was set.
    pub fn var(&self, name: &str) -> Option<&OsStr> {
        self.variables.get(name).map(OsString::as_os_str)
    }

    /// Every variable of the snapshot, in name order.
    pub fn variables(&self) -> impl Iterator<Item = (&str, &OsStr)> {
        self.variables
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_os_str()))
    }

    pub fn glibc(&self) -> Option<(u32, u32)> {
        self.glibc
    }

    pub fn library_directories(&self) -> &[PathBuf] {
        &self.library_directories
    }
}

/// The suite a snapshot must pass whoever made it; `conformance::host` runs it.
pub(super) fn check(host: &Host) -> Result<(), String> {
    if let Some((name, _)) = host.variables().find(|(name, _)| !admits(name)) {
        return Err(format!("{name} is not a variable the snapshot keeps"));
    }
    if let Some(directory) = host
        .library_directories()
        .iter()
        .find(|directory| !Path::is_absolute(directory))
    {
        return Err(format!("{directory:?} is not absolute"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_snapshot_keeps_only_what_the_port_names() {
        let host = Host::new(
            [
                ("HOME", "/home/u"),
                ("SHELL", "/bin/sh"),
                ("PATH", "/usr/bin"),
                ("XDG_CONFIG_HOME", "/home/u/.config"),
                ("GRIPSACK_HOME", "/home/u/.gripsack"),
                ("USER", "u"),
                ("HOSTNAME", "box"),
                ("GITHUB_TOKEN", "secret"),
                ("LD_LIBRARY_PATH", "/evil"),
            ]
            .map(|(name, value)| (name.into(), value.into())),
            Some((2, 39)),
            ["/lib64".into(), "relative".into()],
        );
        let names: Vec<&str> = host.variables().map(|(name, _)| name).collect();
        assert_eq!(
            names,
            ["GRIPSACK_HOME", "HOME", "PATH", "SHELL", "XDG_CONFIG_HOME"]
        );
        assert_eq!(host.var("HOME"), Some(OsStr::new("/home/u")));
        assert_eq!(host.var("USER"), None);
        assert_eq!(host.glibc(), Some((2, 39)));
        assert_eq!(host.library_directories(), [PathBuf::from("/lib64")]);
        check(&host).unwrap();
    }
}
