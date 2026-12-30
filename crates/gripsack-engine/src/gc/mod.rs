//! Spec: docs/spec/gc.md
//!
//! Collection: the driver of `kernel::retention`. [`collect`] follows the
//! protocol of docs/spec/gc.md in the order `models/Launch.tla` checks: the
//! caller holds the lifecycle lock and has recovered (it has a `Settled`),
//! then the store lock is taken exclusively, the inventory read
//! ([`inventory`]), the plan asked of the kernel, and exactly what it lists
//! moved into `staging/` and removed ([`sweep`]). The directories of
//! `envs/` that no live root names go by the same plan over a second
//! inventory ([`inventory::Found::environments`], #568). [`preview`] reads and
//! plans through `FsRead` alone (`GC-4`). [`prune`] is what `apply` does
//! with the same plan: generations beyond `keep` go, and no object.
//!
//! Nothing under `$HOME` is ever named here: the plan holds digests and
//! generation numbers, and both are names below the state directory.
pub mod inventory;
pub mod sweep;
pub mod verify;

use crate::deploy::{self, DeployError, Settled};
use crate::port::{Fs, FsRead, Locks, Name, ObjectId, ObjectKind};
use crate::state::home::State;
use crate::store::STORE_LOCK;
use crate::store::{Area, Sha256, StoreError};
use crate::workspace;
use gripsack_kernel::GenerationId;
use gripsack_kernel::retention::{self, Inventory, Plan};
use inventory::{Dirs, Found};
use std::collections::BTreeMap;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

/// Why a collection stopped. Nothing was deleted when the inventory could
/// not be read. [`GcError::code`] is the diagnostic's code.
#[derive(Debug)]
pub enum GcError {
    /// `E0602`: a generation's manifest is missing or cannot be read.
    Manifest { generation: u64, why: String },
    /// `E0603`: a root file cannot be read.
    Root { path: PathBuf, why: String },
    /// Recovery or the layout refused.
    Deploy(DeployError),
    /// The state directory cannot be used as it is.
    State(StoreError),
    /// `E0901`: an internal invariant failed; this is a bug in grip.
    Internal(String),
    /// `E0509`: an effect failed.
    Io(io::Error),
}

impl GcError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Manifest { .. } => "E0602",
            Self::Root { .. } => "E0603",
            Self::Deploy(error) => error.code(),
            Self::State(error) => error.code().unwrap_or("E0509"),
            Self::Internal(_) => "E0901",
            Self::Io(_) => "E0509",
        }
    }
}

impl fmt::Display for GcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Manifest { generation, why } => write!(
                f,
                "the manifest of generation {generation} cannot be read: {why}"
            ),
            Self::Root { path, why } => {
                write!(f, "the root `{}` cannot be read: {why}", path.display())
            }
            Self::Deploy(error) => error.fmt(f),
            Self::State(error) => error.fmt(f),
            Self::Internal(why) => write!(f, "internal invariant failed: {why}"),
            Self::Io(error) => write!(f, "io: {error}"),
        }
    }
}

impl std::error::Error for GcError {}

impl From<io::Error> for GcError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<crate::port::InvalidName> for GcError {
    fn from(error: crate::port::InvalidName) -> Self {
        Self::Io(error.into())
    }
}

impl From<DeployError> for GcError {
    fn from(error: DeployError) -> Self {
        match error {
            DeployError::Io(error) => Self::Io(error),
            DeployError::State(error) => Self::State(error),
            other => Self::Deploy(other),
        }
    }
}

impl From<StoreError> for GcError {
    fn from(error: StoreError) -> Self {
        match error {
            StoreError::Io(error) => Self::Io(error),
            other => Self::State(other),
        }
    }
}

/// One object of the plan, where it is and its logical byte total.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Deleted {
    pub object: Sha256,
    pub area: Area,
    /// Sum of entry sizes (`lstat.st_size`) inside this object's tree.
    pub logical_bytes: u64,
}

/// Estimated allocated disk space reclaimable by deleting the scheduled
/// objects (#791).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AllocationEstimate {
    /// Sum of filesystem allocation (`st_blocks * 512`) counted once per
    /// unique `(filesystem, inode)` whose hard links all lie inside the
    /// deletion set.
    Bytes(u64),
    /// Link-count or allocation metadata was unavailable for at least one
    /// scheduled regular file.
    Unknown,
}

impl Default for AllocationEstimate {
    fn default() -> Self {
        Self::Bytes(0)
    }
}

/// One project root in [`RetainedSummary`] (`#792`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptProject {
    pub workspace: PathBuf,
    pub environment: String,
    pub objects: usize,
}

/// One live process root in [`RetainedSummary`] (`#792`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptProcess {
    pub name: String,
    pub objects: usize,
}

/// What stays after a collection and why, by root, built from the same
/// [`Inventory`] passed to `retention::plan` after planning (`#792`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RetainedSummary {
    /// Kept generation numbers, ascending.
    pub generations: Vec<u64>,
    pub current: Option<u64>,
    pub pending: Option<u64>,
    /// Distinct present store/private objects retained by the kept generations.
    pub generation_objects: usize,
    pub projects: Vec<KeptProject>,
    pub processes: Vec<KeptProcess>,
    pub displaced_files: usize,
    pub displaced_objects: usize,
    pub environment_roots: usize,
    pub environment_objects: usize,
}

/// What a collection removed, or a preview would remove.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GcReport {
    /// The generations pruned, ascending.
    pub pruned: Vec<u64>,
    /// The objects deleted, under each root that held them.
    pub deleted: Vec<Deleted>,
    /// The process roots of processes that ended.
    pub ended: usize,
    /// The project roots of workspaces that are gone.
    pub forgotten: usize,
    /// The prepared environments under `envs/` that no live root names.
    pub environments: Vec<Sha256>,
    /// Estimated allocated bytes reclaimable by deleting [`Self::deleted`].
    pub reclaimable_bytes: AllocationEstimate,
    /// Summary of what stays and why, by root (`#792`).
    pub retained: RetainedSummary,
}

impl GcReport {
    /// Sum of logical entry sizes across [`Self::deleted`] (`store/` and
    /// `private/`).
    pub fn logical_bytes(&self) -> u64 {
        self.deleted
            .iter()
            .map(|deleted| deleted.logical_bytes)
            .sum()
    }
}

/// What `collect` reaches the world through: the filesystem, the opened
/// state directory, the locks of `locks/` and those whose files are the
/// process roots.
#[derive(Debug)]
pub struct GcCaps<'a, F: Fs, L> {
    pub fs: &'a F,
    pub state: &'a State<F::Dir>,
    /// The locks of `$GRIPSACK_HOME/locks/`.
    pub locks: &'a L,
    /// The locks on the files of `$GRIPSACK_HOME/roots/processes/`.
    pub roots: &'a L,
}

/// Per-inode accounting across the scheduled deletion set (#791).
struct SeenInode {
    /// Directory entries inside the deletion set that point to this inode.
    seen_links: u64,
    /// Total hard-link count of the inode (`st_nlink`).
    total_links: u64,
    /// Filesystem allocation in bytes (`st_blocks * 512`).
    allocated: u64,
}

#[derive(Default)]
struct SpaceTracker {
    inodes: BTreeMap<ObjectId, SeenInode>,
    unknown: bool,
}

impl SpaceTracker {
    fn observe_file(&mut self, object: ObjectId, links: Option<u64>, allocated: Option<u64>) {
        let (Some(total_links), Some(allocated)) = (links, allocated) else {
            self.unknown = true;
            return;
        };
        if total_links == 0 {
            self.unknown = true;
            return;
        }
        self.inodes
            .entry(object)
            .and_modify(|seen| {
                seen.seen_links = seen.seen_links.saturating_add(1);
                seen.total_links = seen.total_links.max(total_links);
            })
            .or_insert(SeenInode {
                seen_links: 1,
                total_links,
                allocated,
            });
    }

    fn estimate(&self) -> AllocationEstimate {
        if self.unknown {
            return AllocationEstimate::Unknown;
        }
        let mut total = 0u64;
        for seen in self.inodes.values() {
            if seen.seen_links >= seen.total_links {
                total = total.saturating_add(seen.allocated);
            }
        }
        AllocationEstimate::Bytes(total)
    }
}

/// Logical bytes below `dir`, recording every regular file's inode into
/// `space` so hard-linked files are counted once and only when every link is
/// scheduled to go.
fn measure<F: FsRead>(fs: &F, dir: &F::Dir, space: &mut SpaceTracker) -> io::Result<u64> {
    let mut total = 0u64;
    for entry in fs.read_dir(dir)? {
        let meta = fs.metadata(dir, &entry)?;
        total = total.saturating_add(match meta.kind {
            ObjectKind::Dir => measure(fs, &fs.open_dir(dir, &entry)?, space)?,
            ObjectKind::File => {
                space.observe_file(meta.object, meta.links, meta.allocated);
                meta.len
            }
            ObjectKind::Symlink | ObjectKind::Other => meta.len,
        });
    }
    Ok(total)
}

/// What `retention::plan` says of `envs/`: the directories no live root
/// names. The inventory has no generation, so `keep` decides nothing.
fn environments(found: &Found) -> Vec<Sha256> {
    retention::plan(&found.environments, 0)
        .delete
        .iter()
        .map(inventory::sha)
        .collect()
}

/// Build the root-by-root retained summary from the already-built `found`
/// and `plan`, without affecting `plan` (`#792`).
fn summarize_retained(found: &Found, plan: &Plan) -> RetainedSummary {
    let pruned: std::collections::BTreeSet<u64> = plan.prune.iter().map(|id| id.value()).collect();
    let kept_generations: Vec<u64> = found
        .inventory
        .generations
        .as_slice()
        .iter()
        .map(|id| id.value())
        .filter(|num| !pruned.contains(num))
        .collect();
    let kept_set: std::collections::BTreeSet<u64> = kept_generations.iter().copied().collect();
    let mut gen_objects: std::collections::BTreeSet<Sha256> = std::collections::BTreeSet::new();
    for manifest in &found.inventory.manifests {
        if kept_set.contains(&manifest.generation.value()) {
            for digest in manifest.entries.iter().chain(manifest.displaced.iter()) {
                let sha = inventory::sha(digest);
                if found.areas.contains_key(&sha) {
                    gen_objects.insert(sha);
                }
            }
        }
    }
    let count_present = |objs: &[Sha256]| -> usize {
        objs.iter()
            .filter(|sha| found.areas.contains_key(sha))
            .collect::<std::collections::BTreeSet<_>>()
            .len()
    };
    let projects = found
        .root_sources
        .projects
        .iter()
        .map(|proj| KeptProject {
            workspace: proj.workspace.clone(),
            environment: proj.environment.clone(),
            objects: count_present(&proj.objects),
        })
        .collect();
    let processes = found
        .root_sources
        .processes
        .iter()
        .map(|proc_root| KeptProcess {
            name: proc_root.name.clone(),
            objects: count_present(&proc_root.objects),
        })
        .collect();
    RetainedSummary {
        generations: kept_generations,
        current: found.inventory.current.map(|id| id.value()),
        pending: found.inventory.pending.map(|id| id.value()),
        generation_objects: gen_objects.len(),
        projects,
        processes,
        displaced_files: found.root_sources.displaced_files,
        displaced_objects: count_present(&found.root_sources.displaced_objects),
        environment_roots: found.root_sources.environment_roots,
        environment_objects: count_present(&found.root_sources.environment_objects),
    }
}

/// The report of `plan` over what was `found`, before anything is removed.
fn report<F: FsRead>(
    fs: &F,
    dirs: &Dirs<F::Dir>,
    found: &Found,
    plan: &Plan,
) -> io::Result<GcReport> {
    let mut deleted = Vec::new();
    let mut space = SpaceTracker::default();
    for digest in &plan.delete {
        let object = inventory::sha(digest);
        for area in found.areas.get(&object).into_iter().flatten() {
            let Some(root) = dirs.root(*area) else {
                continue;
            };
            let logical_bytes = match fs.metadata(root, &object.name()?)?.kind {
                ObjectKind::Dir => measure(fs, &fs.open_dir(root, &object.name()?)?, &mut space)?,
                ObjectKind::File | ObjectKind::Symlink | ObjectKind::Other => 0,
            };
            deleted.push(Deleted {
                object,
                area: *area,
                logical_bytes,
            });
        }
    }
    Ok(GcReport {
        pruned: plan.prune.iter().map(|id| id.value()).collect(),
        deleted,
        ended: found.ended.len(),
        forgotten: found.forgotten.len(),
        environments: environments(found),
        reclaimable_bytes: space.estimate(),
        retained: summarize_retained(found, plan),
    })
}

fn store_lock() -> io::Result<Name> {
    Ok(Name::new(STORE_LOCK)?)
}

/// Steps 2 to 5 of docs/spec/gc.md: under the store lock, held alone, read
/// the inventory, ask `retention::plan` with `keep`, and remove exactly what
/// it lists. `settled` says the caller holds the lifecycle lock and that no
/// convergence is pending. The process roots of processes that ended go
/// too, the project roots of workspaces whose `gripsack.toml` is gone, and
/// the directories of `envs/` no live root names; nothing under `$HOME`, no
/// record of `roots/displaced/` and no other root file is touched.
///
/// # Errors
///
/// `E0602` or `E0603` when the inventory cannot be read, before anything
/// is removed; `E0509` when an effect failed (what was moved into
/// `staging/` is swept by the next recovery).
pub fn collect<F: Fs, L: Locks>(
    settled: &Settled,
    keep: usize,
    caps: &GcCaps<'_, F, L>,
) -> Result<GcReport, GcError> {
    let (fs, state) = (caps.fs, caps.state);
    let layout = deploy::layout(fs, state)?;
    let held = caps.locks.exclusive(&store_lock()?)?;
    let dirs = Dirs::open(fs, &layout.dir, &layout.path)?;
    let found = inventory::read(fs, &dirs, settled.current(), None, caps.roots)?;
    let plan = retention::plan(&found.inventory, keep);
    let report = report(fs, &dirs, &found, &plan)?;
    let home = state.home();
    if !plan.prune.is_empty() {
        let numbers = inventory::numbers(fs, Some(&layout.generations))?;
        sweep::keep_floor(fs, &layout.generations, numbers.last().copied())?;
    }
    let mut targets: Vec<(&F::Dir, Name)> =
        Vec::with_capacity(plan.prune.len() + report.deleted.len() + report.environments.len());
    let mut sync_roots: Vec<&F::Dir> = Vec::new();
    if !plan.prune.is_empty() {
        sync_roots.push(&layout.generations);
        for generation in &plan.prune {
            targets.push((
                &layout.generations,
                Name::new(generation.value().to_string())?,
            ));
        }
    }
    let mut touched_shared = false;
    let mut touched_private = false;
    for deleted in &report.deleted {
        match deleted.area {
            Area::Shared => touched_shared = true,
            Area::Private => touched_private = true,
        }
        targets.push((home.root(deleted.area), deleted.object.name()?));
    }
    if touched_shared {
        sync_roots.push(home.store());
    }
    if touched_private {
        sync_roots.push(home.private());
    }
    if !report.environments.is_empty() {
        sync_roots.push(state.envs());
        for env in &report.environments {
            targets.push((state.envs(), env.name()?));
        }
    }
    sweep::retire_batch(fs, home, &targets, &sync_roots)?;
    for ended in &found.ended {
        match fs.unlink(state.roots(), ended) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    let views_dir = Name::new(crate::state::roots::VIEWS).ok().and_then(|v| {
        workspace::reach(fs, state.path())
            .ok()
            .and_then(|mut r| r.dirs.pop())
            .and_then(|root| fs.open_dir(&root, &v).ok())
    });
    for forgotten in &found.forgotten {
        match fs.unlink(state.projects(), forgotten) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        if let Some(views) = &views_dir {
            let _ = fs.unlink(views, forgotten);
        }
    }
    if let Some(views) = &views_dir
        && !found.forgotten.is_empty()
    {
        fs.sync_dir(views)?;
    }
    fs.sync_dirs(&[state.roots(), state.projects()])?;
    crate::store::object::sweep(home, fs, &[&layout.generations, state.envs()])?;
    drop(held);
    Ok(report)
}

/// `grip gc --dry-run`: what [`collect`] would remove now, read under the
/// lifecycle and store locks held shared, through `FsRead` alone (`GC-4`).
/// A convergence that is pending keeps both of its generations. No state
/// directory is nothing to remove.
///
/// # Errors
///
/// What [`collect`] refuses before it removes anything; `E0502` for state
/// another release wrote.
pub fn preview<F: FsRead, L: Locks>(
    keep: usize,
    fs: &F,
    state: &Path,
    locks: &L,
    roots: &L,
) -> Result<GcReport, GcError> {
    let dir = match workspace::reach(fs, state) {
        Ok(mut reached) => match reached.dirs.pop() {
            Some(dir) => dir,
            None => return Ok(GcReport::default()),
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(GcReport::default());
        }
        Err(error) => return Err(error.into()),
    };
    crate::state::check(fs, &dir)?;
    let _lifecycle = locks.shared(&Name::new(deploy::LIFECYCLE)?)?;
    let _store = locks.shared(&store_lock()?)?;
    let (current, pending) = match deploy::phase(fs, &dir)? {
        deploy::Phase::Settled { current } => (current, None),
        deploy::Phase::Converging { from, to } => (Some(to), Some(from)),
    };
    let dirs = Dirs::open(fs, &dir, state)?;
    let found = inventory::read(fs, &dirs, current, pending, roots)?;
    let plan = retention::plan(&found.inventory, keep);
    Ok(report(fs, &dirs, &found, &plan)?)
}

/// What `apply` prunes once it has settled: the generations beyond `keep`
/// by the same plan, with no object in the inventory, so it deletes none.
/// The caller holds the lifecycle lock, and the store lock is not taken:
/// only the names this moves into `staging/` are removed.
///
/// # Errors
///
/// `E0509` when an effect failed; what was moved is swept by the next
/// recovery.
pub fn prune<F: Fs>(
    settled: &Settled,
    keep: usize,
    fs: &F,
    state: &State<F::Dir>,
) -> Result<Vec<u64>, GcError> {
    let layout = deploy::layout(fs, state)?;
    let numbers = inventory::numbers(fs, Some(&layout.generations))?;
    let plan = retention::plan(
        &Inventory {
            generations: inventory::generation_list(&numbers)?,
            current: settled.current().map(GenerationId::new),
            pending: None,
            manifests: Vec::new(),
            roots: Vec::new(),
            objects: Vec::new(),
        },
        keep,
    );
    let home = state.home();
    if !plan.prune.is_empty() {
        sweep::keep_floor(fs, &layout.generations, numbers.last().copied())?;
    }
    let mut pruned = Vec::with_capacity(plan.prune.len());
    let mut targets = Vec::with_capacity(plan.prune.len());
    for generation in &plan.prune {
        targets.push((
            &layout.generations,
            Name::new(generation.value().to_string())?,
        ));
        pruned.push(generation.value());
    }
    let moved = sweep::retire_batch(fs, home, &targets, &[&layout.generations])?;
    if !moved.is_empty() {
        for name in &moved {
            crate::store::object::unseal(fs, &fs.open_dir(home.staging(), name)?)?;
            fs.remove_tree(home.staging(), name)?;
        }
        fs.sync_dir(home.staging())?;
    }
    Ok(pruned)
}
