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
//! Hook launch variables are kept separately. They are not inputs to workspace
//! discovery, environment selection or generation identity (`MACH-6`). So is
//! the rest of the caller's environment, for a variable the file extends
//! (#942): only [`Host::callers`] gives it, one name at a time.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

/// How the glibc version of a machine is learned.
pub trait GlibcProbe: std::fmt::Debug + Send + Sync {
    /// `(major, minor)`, or none on a host without glibc.
    fn ask(&self) -> Option<(u32, u32)>;
}

#[derive(Debug, Clone, Default)]
pub struct Host {
    /// Whether the invoking process has effective UID zero. Not a user setting.
    pub running_as_root: bool,
    variables: BTreeMap<String, OsString>,
    hooks: Unprinted,
    callers: Unprinted,
    /// Empty until the version is known.
    glibc: OnceLock<Option<(u32, u32)>>,
    /// What fills `glibc` when it is first asked for; none says "no glibc".
    probe: Option<Arc<dyn GlibcProbe>>,
    library_directories: Vec<PathBuf>,
}

/// Variables that are not settings, deliberately unavailable through
/// `Host::var`, and whose values are never printed.
#[derive(Clone, Default, PartialEq, Eq)]
struct Unprinted(BTreeMap<String, OsString>);

impl std::fmt::Debug for Unprinted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // A proxy URL can contain a password, and any variable a token.
        f.debug_set().entries(self.0.keys()).finish()
    }
}

fn hook_variable(name: &str) -> bool {
    matches!(
        name,
        "USER"
            | "LOGNAME"
            | "LANG"
            | "TERM"
            | "SSH_AUTH_SOCK"
            | "XDG_RUNTIME_DIR"
            | "DBUS_SESSION_BUS_ADDRESS"
    ) || super::net::carries(name)
        || name.strip_prefix("LC_").is_some_and(|suffix| {
            !suffix.is_empty()
                && suffix
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
}

/// Two snapshots are equal when they say the same of the machine; whether
/// the glibc version was already asked for is not part of what they say.
impl PartialEq for Host {
    fn eq(&self, other: &Self) -> bool {
        self.variables == other.variables
            && self.hooks == other.hooks
            && self.callers == other.callers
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
    /// A snapshot of `variables` (the machine settings and the separate hook
    /// allowlist), the glibc version as `(major, minor)` when the host has
    /// one, and the absolute directories its loader searches.
    pub fn new(
        variables: impl IntoIterator<Item = (OsString, OsString)>,
        glibc: Option<(u32, u32)>,
        library_directories: impl IntoIterator<Item = PathBuf>,
    ) -> Self {
        Self {
            glibc: OnceLock::from(glibc),
            ..Self::snapshot(variables, None, library_directories)
        }
    }

    /// [`Host::new`] for a machine whose glibc version is not known yet:
    /// `probe` is called when [`Host::glibc`] is first asked, and never
    /// again. A command that does not ask does not pay for the answer.
    pub fn deferred(
        variables: impl IntoIterator<Item = (OsString, OsString)>,
        probe: Arc<dyn GlibcProbe>,
        library_directories: impl IntoIterator<Item = PathBuf>,
    ) -> Self {
        Self::snapshot(variables, Some(probe), library_directories)
    }

    fn snapshot(
        variables: impl IntoIterator<Item = (OsString, OsString)>,
        probe: Option<Arc<dyn GlibcProbe>>,
        library_directories: impl IntoIterator<Item = PathBuf>,
    ) -> Self {
        let mut machine = BTreeMap::new();
        let mut hooks = Unprinted::default();
        let mut callers = Unprinted::default();
        for (name, value) in variables {
            if let Ok(name) = name.into_string() {
                if admits(&name) {
                    machine.insert(name.clone(), value.clone());
                }
                if hook_variable(&name) {
                    hooks.0.insert(name.clone(), value.clone());
                }
                callers.0.insert(name, value);
            }
        }
        Self {
            running_as_root: false,
            variables: machine,
            hooks,
            callers,
            glibc: OnceLock::new(),
            probe,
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

    /// What the caller has in the variable `name`, for a program that is
    /// started with that value in its own. Never a setting of `grip`.
    pub fn callers(&self, name: &str) -> Option<&OsStr> {
        self.callers.0.get(name).map(OsString::as_os_str)
    }

    /// Every machine setting (not the hook's variables), in name order.
    pub fn variables(&self) -> impl Iterator<Item = (&str, &OsStr)> {
        self.variables
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_os_str()))
    }

    /// The caller's allowlisted inputs for a due hook, not its saved settings.
    pub fn hook_variables(&self) -> impl Iterator<Item = (&str, &OsStr)> {
        self.hooks
            .0
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_os_str()))
    }

    /// The glibc version as `(major, minor)`, when the host has one. On a
    /// [`Host::deferred`] snapshot the first call asks the machine.
    pub fn glibc(&self) -> Option<(u32, u32)> {
        *self
            .glibc
            .get_or_init(|| self.probe.as_ref().and_then(|probe| probe.ask()))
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

    #[test]
    fn hook_variables_include_session_transports_and_exclude_secrets() {
        let host = Host::new(
            [
                ("HOME", "/home/u"),
                ("XDG_CONFIG_HOME", "/home/u/.config"),
                ("XDG_RUNTIME_DIR", "/run/user/1000"),
                ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/user/1000/bus"),
                ("SSH_AUTH_SOCK", "/run/user/1000/agent.sock"),
                ("USER", "u"),
                ("LC_MESSAGES", "C"),
                ("GH_TOKEN", "secret"),
                ("LD_LIBRARY_PATH", "/evil"),
            ]
            .map(|(name, value)| (name.into(), value.into())),
            None,
            [],
        );
        let hooks: Vec<(&str, &OsStr)> = host.hook_variables().collect();
        assert_eq!(
            hooks,
            [
                (
                    "DBUS_SESSION_BUS_ADDRESS",
                    OsStr::new("unix:path=/run/user/1000/bus")
                ),
                ("LC_MESSAGES", OsStr::new("C")),
                ("SSH_AUTH_SOCK", OsStr::new("/run/user/1000/agent.sock")),
                ("USER", OsStr::new("u")),
                ("XDG_RUNTIME_DIR", OsStr::new("/run/user/1000")),
            ]
        );
        assert_eq!(
            host.var("XDG_RUNTIME_DIR"),
            Some(OsStr::new("/run/user/1000"))
        );
        assert_eq!(host.var("DBUS_SESSION_BUS_ADDRESS"), None);
        check(&host).unwrap();
    }

    // #942: a launch may extend any variable; none of them becomes a setting,
    // and no value reaches a log.
    #[test]
    fn the_callers_value_is_no_setting_and_is_never_printed() {
        let host = Host::new(
            [("MANPATH", "/usr/man"), ("GH_TOKEN", "hunter2")]
                .map(|(name, value)| (name.into(), value.into())),
            None,
            [],
        );
        assert_eq!(host.callers("MANPATH"), Some(OsStr::new("/usr/man")));
        assert_eq!(host.callers("LESS"), None);
        assert_eq!(host.var("MANPATH"), None);
        assert_eq!(host.variables().count(), 0);
        assert_eq!(host.hook_variables().count(), 0);
        let printed = format!("{host:?}");
        assert!(!printed.contains("hunter2") && !printed.contains("/usr/man"));
    }

    // #548: the version is asked for when it is first needed and once.
    #[test]
    fn a_deferred_glibc_is_asked_once_and_only_when_needed() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static ASKED: AtomicUsize = AtomicUsize::new(0);
        #[derive(Debug)]
        struct Counted;
        impl GlibcProbe for Counted {
            fn ask(&self) -> Option<(u32, u32)> {
                ASKED.fetch_add(1, Ordering::SeqCst);
                Some((2, 36))
            }
        }
        let host = Host::deferred(
            [("HOME".into(), "/home/u".into())],
            Arc::new(Counted),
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
