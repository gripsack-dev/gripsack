//! Real Linux filesystem interceptor (`W8`) deriving `froe --facts` JSONL strictly from
//! actual executed `std::fs` operations inside a real temporary directory.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::engine::Mutant;

/// Single JSONL record matching `froe`'s `ObservedFact` schema.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FroeFact {
    pub verb: String,
    pub observed_writes: Vec<String>,
    pub observed_atomic_groups: Vec<Vec<String>>,
    pub evidence: String,
}

/// Real Linux filesystem wrapper that intercepts every write/rename/symlink/unlink and maps its
/// canonical path prefix back to the declared `froe` entity (`generation_store`, `home_targets`,
/// `content_store`, `prepared_envs`, or an undeclared entity name if a bug writes outside scope).
pub struct TracedFs {
    root: PathBuf,
    current_writes: BTreeSet<String>,
    active_atomic_window: Option<BTreeSet<String>>,
    committed_atomic_groups: Vec<BTreeSet<String>>,
}

impl TracedFs {
    /// Initialize real Linux directories for every store plane under `root`.
    ///
    /// # Errors
    /// Propagates any `std::io::Error` while creating subdirectories.
    pub fn new(root: &Path) -> io::Result<Self> {
        for dir in [
            "home",
            "state/generations",
            "state/store",
            "state/envs",
            "undeclared/bin",
        ] {
            fs::create_dir_all(root.join(dir))?;
        }
        Ok(Self {
            root: root.to_path_buf(),
            current_writes: BTreeSet::new(),
            active_atomic_window: None,
            committed_atomic_groups: Vec::new(),
        })
    }

    /// Resolve a relative store path under `root`.
    #[must_use]
    pub fn path(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }

    /// Reset per-verb interception buffers before executing the next verb.
    pub fn reset_trace(&mut self) {
        self.current_writes.clear();
        self.active_atomic_window = None;
        self.committed_atomic_groups.clear();
    }

    fn classify_path(&self, rel: &str) -> String {
        if rel.starts_with("home/") {
            "home_targets".to_owned()
        } else if rel.starts_with("state/generations/") {
            "generation_store".to_owned()
        } else if rel.starts_with("state/store/") {
            "content_store".to_owned()
        } else if rel.starts_with("state/envs/") {
            "prepared_envs".to_owned()
        } else if rel.starts_with("undeclared/bin/") {
            "grip_binary".to_owned()
        } else {
            format!("unknown:{rel}")
        }
    }

    fn record_mutation(&mut self, rel: &str) {
        let entity = self.classify_path(rel);
        self.current_writes.insert(entity.clone());
        if let Some(window) = &mut self.active_atomic_window {
            window.insert(entity);
        }
    }

    /// Begin a crash-recoverable atomic commit window (paired with `fsync` + atomic `rename`).
    pub fn begin_atomic_window(&mut self) {
        self.active_atomic_window = Some(BTreeSet::new());
    }

    /// Close and commit the active atomic window after its `fsync` barrier and atomic pointer rename.
    pub fn commit_atomic_window(&mut self) {
        if let Some(window) = self.active_atomic_window.take()
            && !window.is_empty()
        {
            self.committed_atomic_groups.push(window);
        }
    }

    /// Execute a real `std::fs::write` + file `sync_all` and record the intercepted entity write.
    ///
    /// # Errors
    /// Propagates any `std::io::Error`.
    pub fn write_synced(&mut self, rel: &str, bytes: &[u8]) -> io::Result<()> {
        let full = self.path(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut file = fs::File::create(&full)?;
        io::Write::write_all(&mut file, bytes)?;
        file.sync_all()?;
        self.record_mutation(rel);
        Ok(())
    }

    /// Execute a real POSIX atomic `rename` and record the intercepted destination entity write.
    ///
    /// # Errors
    /// Propagates any `std::io::Error`.
    pub fn rename_atomic(&mut self, from_rel: &str, to_rel: &str) -> io::Result<()> {
        let from = self.path(from_rel);
        let to = self.path(to_rel);
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::rename(&from, &to)?;
        self.record_mutation(to_rel);
        Ok(())
    }

    /// Create a real POSIX symbolic link (via temp symlink + atomic rename) and record it.
    ///
    /// # Errors
    /// Propagates any `std::io::Error`.
    pub fn symlink_atomic(&mut self, target_rel: &str, link_rel: &str) -> io::Result<()> {
        let tmp_rel = format!("{link_rel}.tmp");
        let tmp_full = self.path(&tmp_rel);
        if tmp_full.exists() || tmp_full.symlink_metadata().is_ok() {
            fs::remove_file(&tmp_full)?;
        }
        if let Some(parent) = tmp_full.parent() {
            fs::create_dir_all(parent)?;
        }
        symlink(self.path(target_rel), &tmp_full)?;
        self.rename_atomic(&tmp_rel, link_rel)
    }

    /// Remove a real file if present and record the intercepted mutation.
    ///
    /// # Errors
    /// Propagates any `std::io::Error` other than `NotFound`.
    pub fn remove_if_exists(&mut self, rel: &str) -> io::Result<()> {
        let full = self.path(rel);
        match fs::remove_file(&full) {
            Ok(()) => {
                self.record_mutation(rel);
                Ok(())
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Build a [`FroeFact`] strictly from the intercepted real filesystem mutations.
    #[must_use]
    pub fn finish_verb(&mut self, verb: &str, evidence: &str) -> FroeFact {
        let observed_writes: Vec<String> = self.current_writes.iter().cloned().collect();
        let observed_atomic_groups: Vec<Vec<String>> = self
            .committed_atomic_groups
            .iter()
            .map(|g| g.iter().cloned().collect())
            .collect();
        self.reset_trace();
        FroeFact {
            verb: verb.to_owned(),
            observed_writes,
            observed_atomic_groups,
            evidence: evidence.to_owned(),
        }
    }
}

/// Execute all 7 mutating verbs of `docs/reset-2027/froe.target.toml` against a real Linux
/// filesystem via [`TracedFs`] and return their intercepted [`FroeFact`] records.
///
/// # Errors
/// Propagates any real filesystem `std::io::Error`.
pub fn replay_all_mutators_on_real_fs(
    tfs: &mut TracedFs,
    mutant: Mutant,
) -> io::Result<Vec<FroeFact>> {
    let mut facts = Vec::new();

    // 1. `apply`: sequential [content_store] then atomic [generation_store, home_targets]
    tfs.reset_trace();
    tfs.write_synced("state/store/obj-v1", b"alias ll='ls -la'\n")?;
    tfs.begin_atomic_window();
    tfs.write_synced("state/generations/1/manifest.json", b"{\"id\":1}\n")?;
    tfs.write_synced("state/generations/pending.tmp", b"1")?;
    tfs.rename_atomic("state/generations/pending.tmp", "state/generations/pending")?;
    tfs.symlink_atomic("state/store/obj-v1", "home/.bashrc")?;
    tfs.write_synced("state/generations/current.tmp", b"1")?;
    tfs.rename_atomic("state/generations/current.tmp", "state/generations/current")?;
    tfs.remove_if_exists("state/generations/pending")?;
    tfs.commit_atomic_window();
    facts.push(tfs.finish_verb(
        "apply",
        "real-traced-fs:models/reset-2027/rust-world/tests/world_suite.rs::traced_fs_emits_froe_facts_and_discharges_all_warnings",
    ));

    // Stage generation 2 so rollback has a prior generation to restore.
    tfs.write_synced("state/store/obj-v2", b"alias ll='ls -lah'\n")?;
    tfs.write_synced("state/generations/2/manifest.json", b"{\"id\":2}\n")?;
    tfs.symlink_atomic("state/store/obj-v2", "home/.bashrc")?;
    tfs.write_synced("state/generations/current.tmp", b"2")?;
    tfs.rename_atomic("state/generations/current.tmp", "state/generations/current")?;

    // 2. `rollback`: atomic [generation_store, home_targets]
    tfs.reset_trace();
    tfs.begin_atomic_window();
    tfs.write_synced("state/generations/pending.tmp", b"1")?;
    tfs.rename_atomic("state/generations/pending.tmp", "state/generations/pending")?;
    tfs.symlink_atomic("state/store/obj-v1", "home/.bashrc")?;
    tfs.write_synced("state/generations/current.tmp", b"1")?;
    tfs.rename_atomic("state/generations/current.tmp", "state/generations/current")?;
    tfs.remove_if_exists("state/generations/pending")?;
    if mutant == Mutant::UndeclaredSideStoreWrite {
        // Planted bug: mutates undeclared `~/.local/bin/grip` (`grip_binary`).
        tfs.write_synced("undeclared/bin/grip", b"ELF-bogus")?;
    }
    tfs.commit_atomic_window();
    facts.push(tfs.finish_verb(
        "rollback",
        "real-traced-fs:models/reset-2027/rust-world/tests/world_suite.rs::traced_fs_emits_froe_facts_and_discharges_all_warnings",
    ));

    // 3. `release`: atomic [generation_store, home_targets]
    tfs.reset_trace();
    tfs.begin_atomic_window();
    tfs.write_synced("state/generations/3/manifest.json", b"{\"id\":3}\n")?;
    tfs.write_synced("home/.bashrc.tmp", b"alias ll='ls -la'\n")?;
    tfs.rename_atomic("home/.bashrc.tmp", "home/.bashrc")?;
    tfs.write_synced("state/generations/current.tmp", b"3")?;
    tfs.rename_atomic("state/generations/current.tmp", "state/generations/current")?;
    tfs.commit_atomic_window();
    facts.push(tfs.finish_verb(
        "release",
        "real-traced-fs:models/reset-2027/rust-world/tests/world_suite.rs::traced_fs_emits_froe_facts_and_discharges_all_warnings",
    ));

    // 4. `sync`: sequential [content_store], [prepared_envs], [generation_store]
    tfs.reset_trace();
    tfs.write_synced("state/store/tool-rg", b"rg-bin")?;
    tfs.write_synced("state/envs/env-1/activate.sh", b"export PATH=$PATH\n")?;
    tfs.write_synced("state/generations/roots_project_1", b"env-1")?;
    facts.push(tfs.finish_verb(
        "sync",
        "real-traced-fs:models/reset-2027/rust-world/tests/world_suite.rs::traced_fs_emits_froe_facts_and_discharges_all_warnings",
    ));

    // 5. `run`: sequential [content_store], [prepared_envs], [generation_store]
    tfs.reset_trace();
    tfs.write_synced("state/store/tool-jq", b"jq-bin")?;
    tfs.write_synced("state/envs/env-2/activate.sh", b"export PATH=$PATH\n")?;
    tfs.write_synced("state/generations/roots_proc_1", b"env-2")?;
    facts.push(tfs.finish_verb(
        "run",
        "real-traced-fs:models/reset-2027/rust-world/tests/world_suite.rs::traced_fs_emits_froe_facts_and_discharges_all_warnings",
    ));

    // 6. `gc`: sequential [generation_store], [prepared_envs], [content_store]
    tfs.reset_trace();
    tfs.remove_if_exists("state/generations/2/manifest.json")?;
    tfs.remove_if_exists("state/envs/env-2/activate.sh")?;
    tfs.remove_if_exists("state/store/obj-v2")?;
    facts.push(tfs.finish_verb(
        "gc",
        "real-traced-fs:models/reset-2027/rust-world/tests/world_suite.rs::traced_fs_emits_froe_facts_and_discharges_all_warnings",
    ));

    // 7. `doctor`: sequential [generation_store], [content_store]
    tfs.reset_trace();
    tfs.write_synced("state/generations/quarantine_corrupt", b"bad-manifest")?;
    tfs.remove_if_exists("state/store/tool-jq")?;
    facts.push(tfs.finish_verb(
        "doctor",
        "real-traced-fs:models/reset-2027/rust-world/tests/world_suite.rs::traced_fs_emits_froe_facts_and_discharges_all_warnings",
    ));

    Ok(facts)
}
