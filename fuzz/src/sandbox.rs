//! Spec: docs/spec/store.md

use std::path::Path;
use std::sync::Mutex;

pub static SERIAL: Mutex<()> = Mutex::new(());

/// The variables a case redirects into its own directory.
pub(crate) const VARIABLES: [&str; 6] = [
    "HOME",
    "GRIPSACK_HOME",
    "XDG_DATA_HOME",
    "XDG_CONFIG_HOME",
    "XDG_CACHE_HOME",
    "TMPDIR",
];

/// Their values outside any case.
pub(crate) type Saved = [(&'static str, Option<std::ffi::OsString>); 6];

pub(crate) struct Sandbox {
    temp: tempfile::TempDir,
    old: Saved,
}

impl Sandbox {
    pub fn new(saved: &Saved) -> Self {
        let temp = tempfile::Builder::new()
            .prefix("gripsack-case-")
            .tempdir_in("/tmp")
            .unwrap();
        for key in VARIABLES {
            // SAFETY: all harness entries are serialized, and none starts
            // worker threads, so nothing reads the environment concurrently.
            unsafe { std::env::set_var(key, temp.path()) };
        }
        Self {
            temp,
            old: saved.clone(),
        }
    }

    pub fn home(&self) -> &Path {
        self.temp.path()
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        for (key, value) in &self.old {
            match value {
                // SAFETY: as in `new`, no other thread reads the environment.
                Some(value) => unsafe { std::env::set_var(key, value) },
                // SAFETY: as above.
                None => unsafe { std::env::remove_var(key) },
            }
        }
    }
}
