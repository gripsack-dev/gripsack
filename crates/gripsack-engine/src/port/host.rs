//! Spec: docs/spec/architecture.md
//!
//! `Host`: what the machine is and how the user set it up, taken once. It is
//! a value, not a trait: after the snapshot nothing asks the world again, so
//! two drivers in one run cannot see two different homes. The host crate
//! fills it once in `main`; a test writes one down.
//!
//! One fact costs a process to learn, the glibc version, and most commands
//! never ask for it. [`Host::deferred`] takes the question in place of the
//! answer: it is asked when [`Host::glibc`] is first called, once, and the
//! answer is then part of the snapshot like any other (#548).
//!
//! It holds no host name, user name or machine identifier, so none can select
//! anything (`MACH-6`).

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// How the glibc version of a machine is learned: `(major, minor)`, or none
/// on a host without glibc.
pub type GlibcProbe = fn() -> Option<(u32, u32)>;

#[derive(Debug, Clone, Default)]
pub struct Host {
    variables: BTreeMap<String, OsString>,
    /// Empty until the version is known.
    glibc: OnceLock<Option<(u32, u32)>>,
    /// What fills `glibc` when it is first asked for; none says "no glibc".
    probe: Option<GlibcProbe>,
    library_directories: Vec<PathBuf>,
}

/// Two snapshots are equal when they say the same of the machine; whether
/// the glibc version was already asked for is not part of what they say.
impl PartialEq for Host {
    fn eq(&self, other: &Self) -> bool {
        self.variables == other.variables
            && self.library_directories == other.library_directories
            && self.glibc() == other.glibc()
    }
}

impl Eq for Host {}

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
            glibc: OnceLock::from(glibc),
            ..Self::deferred(variables, || None, library_directories)
        }
    }

    /// [`Host::new`] for a machine whose glibc version is not known yet:
    /// `probe` is called when [`Host::glibc`] is first asked, and never
    /// again. A command that does not ask does not pay for the answer.
    pub fn deferred(
        variables: impl IntoIterator<Item = (OsString, OsString)>,
        probe: GlibcProbe,
        library_directories: impl IntoIterator<Item = PathBuf>,
    ) -> Self {
        Self {
            variables: variables
                .into_iter()
                .filter_map(|(name, value)| Some((name.into_string().ok()?, value)))
                .filter(|(name, _)| admits(name))
                .collect(),
            glibc: OnceLock::new(),
            probe: Some(probe),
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

    /// The glibc version as `(major, minor)`, when the host has one. On a
    /// [`Host::deferred`] snapshot the first call asks the machine.
    pub fn glibc(&self) -> Option<(u32, u32)> {
        *self
            .glibc
            .get_or_init(|| self.probe.and_then(|probe| probe()))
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

    // #548: the version is asked for when it is first needed and once.
    #[test]
    fn a_deferred_glibc_is_asked_once_and_only_when_needed() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static ASKED: AtomicUsize = AtomicUsize::new(0);
        fn probe() -> Option<(u32, u32)> {
            ASKED.fetch_add(1, Ordering::SeqCst);
            Some((2, 36))
        }
        let host = Host::deferred(
            [("HOME".into(), "/home/u".into())],
            probe,
            ["/lib64".into()],
        );
        assert_eq!(host.var("HOME"), Some(OsStr::new("/home/u")));
        assert_eq!(host.library_directories(), [PathBuf::from("/lib64")]);
        check(&host).unwrap();
        let copy = host.clone();
        assert_eq!(ASKED.load(Ordering::SeqCst), 0, "nothing asked for it yet");

        assert_eq!(host.glibc(), Some((2, 36)));
        assert_eq!(host.glibc(), Some((2, 36)));
        assert_eq!(ASKED.load(Ordering::SeqCst), 1);
        // The answer is part of the snapshot: equal to one written down.
        assert_eq!(
            host,
            Host::new(
                [("HOME".into(), "/home/u".into())],
                Some((2, 36)),
                ["/lib64".into()]
            )
        );
        assert_eq!(ASKED.load(Ordering::SeqCst), 1);
        // A copy taken before the question asks for itself.
        assert_eq!(copy.glibc(), Some((2, 36)));
        assert_eq!(ASKED.load(Ordering::SeqCst), 2);
        assert_eq!(Host::default().glibc(), None);
    }
}
