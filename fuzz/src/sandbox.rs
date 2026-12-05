//! Spec: docs/spec/store.md

use std::path::Path;
use std::sync::Mutex;

pub static SERIAL: Mutex<()> = Mutex::new(());

pub(crate) struct Sandbox {
    temp: tempfile::TempDir,
    old: Vec<(&'static str, Option<std::ffi::OsString>)>,
}

impl Sandbox {
    pub fn new() -> Self {
        let temp = tempfile::Builder::new()
            .prefix("gripsack-case-")
            .tempdir_in("/tmp")
            .unwrap();
        let mut old = Vec::new();
        for key in [
            "HOME",
            "GRIPSACK_HOME",
            "XDG_DATA_HOME",
            "XDG_CONFIG_HOME",
            "XDG_CACHE_HOME",
            "TMPDIR",
        ] {
            old.push((key, std::env::var_os(key)));
            // SAFETY: all harness entries are serialized, and none starts
            // worker threads, so nothing reads the environment concurrently.
            unsafe { std::env::set_var(key, temp.path()) };
        }
        Self { temp, old }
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
