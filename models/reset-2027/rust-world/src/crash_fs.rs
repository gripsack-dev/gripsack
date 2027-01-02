//! Dual-layer (`durable` + `volatile`) POSIX crash and two-filesystem power-loss simulator.
//!
//! Models separate durability domains for `$HOME` (`FsDomain::Home`) and `$GRIPSACK_HOME`
//! (`FsDomain::State`) so two-filesystem power-loss bugs (such as `#995`) and unsynced-rename
//! crashes (`#994`–`#999`) are faithfully reproduced.

use std::collections::BTreeMap;

/// Storage durability domain (separate mount points when `separate_filesystems = true`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FsDomain {
    /// Managed `$HOME` destination tree.
    Home,
    /// `$GRIPSACK_HOME` state directory (`generations/`, `origins`, `private/`, `store/`, `envs/`).
    State,
}

/// Entry kind stored on disk.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FsNode {
    /// Regular file with exact byte payload and 12-bit POSIX mode (e.g. `0o644`, `0o755`, `0o600`).
    File { bytes: Vec<u8>, mode: u16 },
    /// Symbolic link pointing to a target path string.
    Symlink { target: String },
}

/// Error returned by simulated filesystem operations (including injected crash cuts).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FsError {
    /// Injected mid-operation process kill (`SIGKILL`) at step `step`.
    CrashCut { step: usize },
    /// Path does not exist.
    NotFound(String),
    /// Attempted to splice a block directly onto a symbolic link (`ELOOP` / `E0509`).
    IsSymlink(String),
}

/// Deterministic, cloneable POSIX-like filesystem with separate `durable` and `volatile` layers.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CrashFs {
    /// Committed, `fsync`-backed `$HOME` entries.
    pub durable_home: BTreeMap<String, FsNode>,
    /// Current visible `$HOME` entries (includes unsynced page-cache writes).
    pub volatile_home: BTreeMap<String, FsNode>,
    /// Committed, `fsync`-backed `$GRIPSACK_HOME` entries.
    pub durable_state: BTreeMap<String, FsNode>,
    /// Current visible `$GRIPSACK_HOME` entries (includes unsynced page-cache writes).
    pub volatile_state: BTreeMap<String, FsNode>,
    /// When `true`, syncing `State` does NOT flush `Home` (models two filesystems, `#995`).
    pub separate_filesystems: bool,
    /// Monotonic write/rename/sync step counter for deterministic crash-cut injection.
    op_counter: usize,
    /// Optional step index at which the next mutating syscall injects `FsError::CrashCut`.
    cut_at: Option<usize>,
}

impl CrashFs {
    /// Construct a fresh empty filesystem.
    #[must_use]
    pub fn new(separate_filesystems: bool) -> Self {
        Self {
            durable_home: BTreeMap::new(),
            volatile_home: BTreeMap::new(),
            durable_state: BTreeMap::new(),
            volatile_state: BTreeMap::new(),
            separate_filesystems,
            op_counter: 0,
            cut_at: None,
        }
    }

    /// Arm a deterministic crash cut at the `cut`-th mutating operation (0-indexed from reset).
    pub fn arm_crash_cut(&mut self, cut: Option<usize>) {
        self.op_counter = 0;
        self.cut_at = cut;
    }

    /// Total mutating/sync operations performed since the last `arm_crash_cut`.
    #[must_use]
    pub const fn ops_executed(&self) -> usize {
        self.op_counter
    }

    fn tick_mut(&mut self) -> Result<(), FsError> {
        let cur = self.op_counter;
        self.op_counter += 1;
        if self.cut_at == Some(cur) {
            self.cut_at = None;
            return Err(FsError::CrashCut { step: cur });
        }
        Ok(())
    }

    fn volatile_map(&self, domain: FsDomain) -> &BTreeMap<String, FsNode> {
        match domain {
            FsDomain::Home => &self.volatile_home,
            FsDomain::State => &self.volatile_state,
        }
    }

    fn volatile_map_mut(&mut self, domain: FsDomain) -> &mut BTreeMap<String, FsNode> {
        match domain {
            FsDomain::Home => &mut self.volatile_home,
            FsDomain::State => &mut self.volatile_state,
        }
    }

    /// Seed an already-durable entry directly (used by test setup / external user actor).
    pub fn seed_durable(&mut self, domain: FsDomain, path: impl Into<String>, node: FsNode) {
        let key = path.into();
        match domain {
            FsDomain::Home => {
                self.durable_home.insert(key.clone(), node.clone());
                self.volatile_home.insert(key, node);
            }
            FsDomain::State => {
                self.durable_state.insert(key.clone(), node.clone());
                self.volatile_state.insert(key, node);
            }
        }
    }

    /// Read a currently visible entry (page-cache view).
    #[must_use]
    pub fn read(&self, domain: FsDomain, path: &str) -> Option<&FsNode> {
        self.volatile_map(domain).get(path)
    }

    /// List all visible keys starting with `prefix`.
    #[must_use]
    pub fn list_prefix(&self, domain: FsDomain, prefix: &str) -> Vec<String> {
        self.volatile_map(domain)
            .keys()
            .filter(|k| k.starts_with(prefix))
            .cloned()
            .collect()
    }

    /// Write an entry to the volatile layer (NOT durable until `fsync`).
    ///
    /// # Errors
    /// Returns [`FsError::CrashCut`] if the armed crash cut triggers on this operation.
    pub fn write(
        &mut self,
        domain: FsDomain,
        path: impl Into<String>,
        node: FsNode,
    ) -> Result<(), FsError> {
        self.tick_mut()?;
        self.volatile_map_mut(domain).insert(path.into(), node);
        Ok(())
    }

    /// Atomically rename `from` to `to` within `domain` (volatile until `fsync`).
    ///
    /// # Errors
    /// Returns [`FsError::CrashCut`] or [`FsError::NotFound`].
    pub fn rename(&mut self, domain: FsDomain, from: &str, to: &str) -> Result<(), FsError> {
        self.tick_mut()?;
        let map = self.volatile_map_mut(domain);
        let Some(node) = map.remove(from) else {
            return Err(FsError::NotFound(from.to_owned()));
        };
        map.insert(to.to_owned(), node);
        Ok(())
    }

    /// Remove an entry from the volatile layer (volatile until `fsync`).
    ///
    /// # Errors
    /// Returns [`FsError::CrashCut`] if the armed crash cut triggers.
    pub fn remove(&mut self, domain: FsDomain, path: &str) -> Result<(), FsError> {
        self.tick_mut()?;
        self.volatile_map_mut(domain).remove(path);
        Ok(())
    }

    /// Persist volatile entries of `domain` to its durable layer (`fsync` barrier).
    ///
    /// When `separate_filesystems == false`, a single sync flushes both domains on the
    /// shared mount. When `separate_filesystems == true`, syncing `State` leaves `Home`
    /// volatile until `fsync(FsDomain::Home)` is explicitly issued.
    ///
    /// # Errors
    /// Returns [`FsError::CrashCut`] if the armed crash cut triggers.
    pub fn fsync(&mut self, domain: FsDomain) -> Result<(), FsError> {
        self.tick_mut()?;
        if !self.separate_filesystems {
            self.durable_home = self.volatile_home.clone();
            self.durable_state = self.volatile_state.clone();
            return Ok(());
        }
        match domain {
            FsDomain::Home => self.durable_home = self.volatile_home.clone(),
            FsDomain::State => self.durable_state = self.volatile_state.clone(),
        }
        Ok(())
    }

    /// Simulate sudden power loss: discard all unsynced volatile writes/renames on both mounts.
    pub fn power_loss(&mut self) {
        self.volatile_home = self.durable_home.clone();
        self.volatile_state = self.durable_state.clone();
        self.cut_at = None;
    }

    /// Simulate `SIGKILL`: process dies immediately, leaving already-executed writes in page cache.
    pub fn sigkill(&mut self) {
        self.cut_at = None;
    }

    /// Canonical state snapshot suitable for BFS visited-set deduplication (ignores counters).
    #[must_use]
    pub fn canonical_state(&self) -> (BTreeMap<String, FsNode>, BTreeMap<String, FsNode>) {
        (self.durable_home.clone(), self.durable_state.clone())
    }
}
