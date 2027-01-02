//! De-bloated Step-4 engine implementing the target `gripsack` home-generation and runtime verbs
//! over [`CrashFs`], parameterized by [`Mutant`] for standing `W5` negative controls.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::crash_fs::{CrashFs, FsDomain, FsError, FsNode};

/// Supported home slot deployment modes in the Step-4 world.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum SlotMode {
    /// Managed symbolic link to a sealed store object.
    Link,
    /// Managed regular copy with preserved mode bits.
    Copy,
    /// Managed block spliced inside a user file (must reject symlinks before writing `pending`).
    Block,
    /// Absent slot (detaches/removes managed destination).
    Absent,
}

/// Desired destination entry inside a target workspace generation.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct DesiredSlot {
    pub path: String,
    pub mode: SlotMode,
    pub content: Vec<u8>,
    pub perm: u16,
}

/// Target workspace manifest for `apply` / `plan`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct WorkspaceTarget {
    pub environment: String,
    pub slots: BTreeMap<String, DesiredSlot>,
}

/// Stored generation manifest persisted under `generations/<id>/manifest.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GenerationManifest {
    pub id: u64,
    pub environment: String,
    pub slots: BTreeMap<String, DesiredSlot>,
}

/// Pending phase marker persisted under `pending.json` during converge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingMarker {
    pub target_gen: u64,
    pub take_over: bool,
    pub kind: String,
}

/// Displaced user file metadata persisted under `roots/displaced/<id>.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisplacedRecord {
    pub id: String,
    pub path: String,
    pub private_key: String,
    pub perm: u16,
}

/// Diagnostic code emitted by the engine.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Diag {
    pub code: String,
    pub path: Option<String>,
    pub message: String,
}

/// Preview action reported by `plan`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanAction {
    pub path: String,
    pub action: String,
}

/// Structured output of `plan`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanReport {
    pub new_generation: u64,
    pub pending: bool,
    pub actions: Vec<PlanAction>,
}

/// Structured output of `status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusReport {
    pub current: Option<u64>,
    pub pending: bool,
    pub drifted: Vec<String>,
    pub displaced: Vec<String>,
    pub quarantined: Vec<String>,
}

/// Result of running a mutating command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CmdOutcome {
    pub generation: Option<u64>,
    pub diagnostics: Vec<Diag>,
}

/// Command failure (either a refusal diagnostic or an injected crash cut).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CmdError {
    Refused(Diag),
    Crash(FsError),
}

impl From<FsError> for CmdError {
    fn from(err: FsError) -> Self {
        Self::Crash(err)
    }
}

/// Honest `W5` standing negative-control mutants toggled ONLY inside the engine/writer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mutant {
    /// Clean reference behavior (no planted defect).
    None,
    /// Bug 1: `--take-over` overwrites a drifted file without backing it up into `private/` + `roots/displaced/`.
    SkipDisplaceSave,
    /// Bug 2 (`#969`): `apply` writes `pending` before rejecting a `Block` over a symlink, wedging recovery in `E0509`.
    BlockOverSymlinkLeavesPending,
    /// Bug 3 (`#995`): recovery removes `pending` and syncs `State` without syncing `Home` on a separate filesystem.
    SkipHomeFsyncBeforeSettle,
    /// Bug 4 (`#953`): `gc` deletes unreferenced `private/` objects even while a quarantined record exists.
    GcIgnoresQuarantine,
    /// Bug 5: `--take-over` creates unbacked machine-local displaced/private state without emitting `W0520`.
    OmitTakeOverLocalWarning,
    /// Bug 6: `rollback` overwrites a drifted user file without consent.
    RollbackOverwritesDrift,
    /// Bug 7 (`W8`): `rollback` writes an undeclared side store (`grip_binary`), tripped by `froe check --facts`.
    UndeclaredSideStoreWrite,
}

/// Deterministic content digest key (FNV-1a 64-bit hex, zero external crypto overhead).
#[must_use]
pub fn digest_hex(bytes: &[u8]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

fn read_json<T: for<'de> Deserialize<'de>>(fs: &CrashFs, path: &str) -> Option<T> {
    match fs.read(FsDomain::State, path)? {
        FsNode::File { bytes, .. } => serde_json::from_slice(bytes).ok(),
        FsNode::Symlink { .. } => None,
    }
}

fn write_json_atomic<T: Serialize>(fs: &mut CrashFs, path: &str, val: &T) -> Result<(), FsError> {
    let bytes = serde_json::to_vec(val).expect("serializable JSON value");
    let tmp = format!("{path}.tmp");
    fs.write(
        FsDomain::State,
        tmp.clone(),
        FsNode::File { bytes, mode: 0o644 },
    )?;
    fs.rename(FsDomain::State, &tmp, path)
}

fn read_current_gen(fs: &CrashFs) -> Option<u64> {
    read_json::<u64>(fs, "current")
}

fn read_committed_gens(fs: &CrashFs) -> BTreeSet<u64> {
    read_json::<BTreeSet<u64>>(fs, "committed.json").unwrap_or_default()
}

fn record_committed_gen(fs: &mut CrashFs, id: u64) -> Result<(), FsError> {
    let mut set = read_committed_gens(fs);
    set.insert(id);
    write_json_atomic(fs, "committed.json", &set)
}

fn read_high_water(fs: &CrashFs) -> u64 {
    read_json::<u64>(fs, "high_water").unwrap_or(0)
}

fn allocate_gen_id(fs: &CrashFs) -> u64 {
    let mut max_seen = read_high_water(fs);
    if let Some(cur) = read_current_gen(fs) {
        max_seen = max_seen.max(cur);
    }
    for key in fs.list_prefix(FsDomain::State, "generations/") {
        if let Some(rest) = key.strip_prefix("generations/")
            && let Some((num_str, _)) = rest.split_once('/')
            && let Ok(num) = num_str.parse::<u64>()
        {
            max_seen = max_seen.max(num);
        }
    }
    max_seen + 1
}

fn load_generation(fs: &CrashFs, id: u64) -> Option<GenerationManifest> {
    read_json(fs, &format!("generations/{id}/manifest.json"))
}

fn expected_node_for_slot(slot: &DesiredSlot) -> Option<FsNode> {
    match slot.mode {
        SlotMode::Link => Some(FsNode::Symlink {
            target: format!("store/{}", digest_hex(&slot.content)),
        }),
        SlotMode::Copy => Some(FsNode::File {
            bytes: slot.content.clone(),
            mode: slot.perm,
        }),
        SlotMode::Block => Some(FsNode::File {
            bytes: render_block(&slot.content),
            mode: slot.perm,
        }),
        SlotMode::Absent => None,
    }
}

fn render_block(body: &[u8]) -> Vec<u8> {
    let mut out = Vec::from(&b"# >>> gripsack\n"[..]);
    out.extend_from_slice(body);
    if !body.ends_with(b"\n") {
        out.push(b'\n');
    }
    out.extend_from_slice(b"# <<< gripsack\n");
    out
}

fn is_drifted(fs: &CrashFs, current: Option<&GenerationManifest>, path: &str) -> bool {
    let live = fs.read(FsDomain::Home, path);
    let expected = current
        .and_then(|g| g.slots.get(path))
        .and_then(expected_node_for_slot);
    match (live, expected) {
        (None, _) => false,
        (Some(live_node), Some(exp_node)) => live_node != &exp_node,
        (Some(_), None) => true,
    }
}

fn ensure_store_object(fs: &mut CrashFs, content: &[u8]) -> Result<String, FsError> {
    let key = format!("store/{}", digest_hex(content));
    if fs.read(FsDomain::State, &key).is_none() {
        fs.write(
            FsDomain::State,
            key.clone(),
            FsNode::File {
                bytes: content.to_vec(),
                mode: 0o444,
            },
        )?;
    }
    Ok(key)
}

fn save_private_and_displaced(
    fs: &mut CrashFs,
    path: &str,
    node: &FsNode,
    diagnostics: &mut Vec<Diag>,
    mutant: Mutant,
) -> Result<(), FsError> {
    let (bytes, perm) = match node {
        FsNode::File { bytes, mode } => (bytes.clone(), *mode),
        FsNode::Symlink { target } => (target.as_bytes().to_vec(), 0o777),
    };
    let digest = digest_hex(&bytes);
    let private_key = format!("private/{digest}");
    if mutant != Mutant::SkipDisplaceSave {
        fs.write(
            FsDomain::State,
            private_key.clone(),
            FsNode::File { bytes, mode: perm },
        )?;
        let rec_id = format!("{digest}-{}", path.replace('/', "_"));
        let rec = DisplacedRecord {
            id: rec_id.clone(),
            path: path.to_owned(),
            private_key: private_key.clone(),
            perm,
        };
        write_json_atomic(fs, &format!("roots/displaced/{rec_id}.json"), &rec)?;
        let origin_key = format!("origins/{}", path.replace('/', "_"));
        if fs.read(FsDomain::State, &origin_key).is_none() {
            write_json_atomic(fs, &origin_key, &rec)?;
        }
        // Durability barrier: backup in private/ + roots/displaced/ + origins/ MUST be
        // synced to State BEFORE overwriting a single byte in Home (two-filesystem safety).
        fs.fsync(FsDomain::State)?;
    }
    if mutant != Mutant::OmitTakeOverLocalWarning {
        diagnostics.push(Diag {
            code: "W0520".to_owned(),
            path: Some(path.to_owned()),
            message: format!(
                "displaced unmanaged file to machine-local {private_key} (not Git-backed; lost if ephemeral host is replaced)"
            ),
        });
    }
    Ok(())
}

/// Recover any interrupted `pending.json` transaction before starting a new command.
///
/// # Errors
/// Returns [`CmdError`] on refusal or injected crash cut.
pub fn recover_pending(fs: &mut CrashFs, mutant: Mutant) -> Result<Option<CmdOutcome>, CmdError> {
    let Some(pending) = read_json::<PendingMarker>(fs, "pending.json") else {
        return Ok(None);
    };
    let Some(target_gen) = load_generation(fs, pending.target_gen) else {
        return Err(CmdError::Refused(Diag {
            code: "E0602".to_owned(),
            path: None,
            message: format!("pending target generation {} missing", pending.target_gen),
        }));
    };
    let current_manifest = read_current_gen(fs).and_then(|id| load_generation(fs, id));
    let mut diagnostics = Vec::new();

    // Re-converge every slot of the pending generation.
    converge_slots(
        fs,
        current_manifest.as_ref(),
        &target_gen,
        pending.take_over,
        pending.kind == "rollback",
        &mut diagnostics,
        mutant,
    )?;

    // Sync home targets BEFORE switching `current` and clearing `pending` (#995).
    if mutant != Mutant::SkipHomeFsyncBeforeSettle {
        fs.fsync(FsDomain::Home)?;
    }
    record_committed_gen(fs, target_gen.id)?;
    write_json_atomic(fs, "current", &target_gen.id)?;
    fs.fsync(FsDomain::State)?;
    fs.remove(FsDomain::State, "pending.json")?;
    fs.fsync(FsDomain::State)?;

    Ok(Some(CmdOutcome {
        generation: Some(target_gen.id),
        diagnostics,
    }))
}

fn converge_slots(
    fs: &mut CrashFs,
    current: Option<&GenerationManifest>,
    target: &GenerationManifest,
    take_over: bool,
    is_rollback: bool,
    diagnostics: &mut Vec<Diag>,
    mutant: Mutant,
) -> Result<(), CmdError> {
    // 1. Handle slots present in `target`.
    for (path, slot) in &target.slots {
        if slot.mode == SlotMode::Block
            && matches!(fs.read(FsDomain::Home, path), Some(FsNode::Symlink { .. }))
        {
            return Err(CmdError::Refused(Diag {
                code: "E0509".to_owned(),
                path: Some(path.clone()),
                message: "cannot splice block into a symbolic link".to_owned(),
            }));
        }

        let drifted = is_drifted(fs, current, path);
        let already_matches =
            fs.read(FsDomain::Home, path) == expected_node_for_slot(slot).as_ref();
        if already_matches {
            continue;
        }

        if drifted {
            if is_rollback && mutant != Mutant::RollbackOverwritesDrift {
                continue;
            }
            if !take_over && !is_rollback {
                return Err(CmdError::Refused(Diag {
                    code: "E0501".to_owned(),
                    path: Some(path.clone()),
                    message: "destination drifted; re-run with --take-over".to_owned(),
                }));
            }
            if take_over && let Some(existing) = fs.read(FsDomain::Home, path).cloned() {
                save_private_and_displaced(fs, path, &existing, diagnostics, mutant)?;
            }
        }

        match expected_node_for_slot(slot) {
            Some(node) => fs.write(FsDomain::Home, path.clone(), node)?,
            None => fs.remove(FsDomain::Home, path)?,
        }
    }

    // 2. Remove destinations that were managed by `current` and dropped in `target` (if not drifted).
    if let Some(prev) = current {
        for (path, prev_slot) in &prev.slots {
            if target.slots.contains_key(path) {
                continue;
            }
            if !is_drifted(fs, Some(prev), path) {
                // Restore saved origin if one existed and is still in privateStore; otherwise remove.
                let origin_key = format!("origins/{}", path.replace('/', "_"));
                if let Some(orig) = read_json::<DisplacedRecord>(fs, &origin_key)
                    && let Some(FsNode::File { bytes, mode }) =
                        fs.read(FsDomain::State, &orig.private_key).cloned()
                {
                    fs.write(FsDomain::Home, path.clone(), FsNode::File { bytes, mode })?;
                } else if prev_slot.mode != SlotMode::Absent {
                    fs.remove(FsDomain::Home, path)?;
                }
            }
        }
    }

    Ok(())
}

/// Apply `target` workspace to `$HOME`, committing a new generation atomically.
///
/// # Errors
/// Returns [`CmdError`] on refusal or injected crash cut.
pub fn apply(
    fs: &mut CrashFs,
    target: &WorkspaceTarget,
    take_over: bool,
    mutant: Mutant,
) -> Result<CmdOutcome, CmdError> {
    let mut diagnostics = Vec::new();
    if let Some(rec) = recover_pending(fs, mutant)? {
        diagnostics.extend(rec.diagnostics);
    }

    let current_manifest = read_current_gen(fs).and_then(|id| load_generation(fs, id));

    // Pre-validate BEFORE staging `pending.json` so `#969` (block over symlink) and drift
    // refusals never leave a wedged `pending.json`!
    for (path, slot) in &target.slots {
        let already_matches =
            fs.read(FsDomain::Home, path) == expected_node_for_slot(slot).as_ref();
        if already_matches {
            continue;
        }
        if slot.mode == SlotMode::Block
            && matches!(fs.read(FsDomain::Home, path), Some(FsNode::Symlink { .. }))
            && mutant != Mutant::BlockOverSymlinkLeavesPending
        {
            return Err(CmdError::Refused(Diag {
                code: "E0509".to_owned(),
                path: Some(path.clone()),
                message: "cannot splice block over symbolic link (refused before pending)"
                    .to_owned(),
            }));
        }
        if is_drifted(fs, current_manifest.as_ref(), path) && !take_over {
            return Err(CmdError::Refused(Diag {
                code: "E0501".to_owned(),
                path: Some(path.clone()),
                message: "destination drifted; re-run with --take-over".to_owned(),
            }));
        }
    }

    // Re-apply of identical settled manifest is a clean idempotent no-op!
    if let Some(cur) = &current_manifest
        && cur.environment == target.environment
        && cur.slots == target.slots
    {
        let all_match = target
            .slots
            .iter()
            .all(|(p, s)| fs.read(FsDomain::Home, p) == expected_node_for_slot(s).as_ref());
        if all_match {
            return Ok(CmdOutcome {
                generation: Some(cur.id),
                diagnostics,
            });
        }
    }

    // Stage content store objects first (rebuildable cache).
    for slot in target.slots.values() {
        if slot.mode != SlotMode::Absent {
            let _ = ensure_store_object(fs, &slot.content)?;
        }
    }

    // Stage immutable generation manifest and bump high-water BEFORE writing `pending`.
    let new_id = allocate_gen_id(fs);
    let gen_manifest = GenerationManifest {
        id: new_id,
        environment: target.environment.clone(),
        slots: target.slots.clone(),
    };
    write_json_atomic(
        fs,
        &format!("generations/{new_id}/manifest.json"),
        &gen_manifest,
    )?;
    let next_hw = read_high_water(fs).max(new_id);
    write_json_atomic(fs, "high_water", &next_hw)?;
    fs.fsync(FsDomain::State)?;

    // Enter crash-recoverable `pending` phase.
    write_json_atomic(
        fs,
        "pending.json",
        &PendingMarker {
            target_gen: new_id,
            take_over,
            kind: "apply".to_owned(),
        },
    )?;
    fs.fsync(FsDomain::State)?;

    converge_slots(
        fs,
        current_manifest.as_ref(),
        &gen_manifest,
        take_over,
        false,
        &mut diagnostics,
        mutant,
    )?;

    if mutant != Mutant::SkipHomeFsyncBeforeSettle {
        fs.fsync(FsDomain::Home)?;
    }
    record_committed_gen(fs, new_id)?;
    write_json_atomic(fs, "current", &new_id)?;
    fs.fsync(FsDomain::State)?;
    fs.remove(FsDomain::State, "pending.json")?;
    fs.fsync(FsDomain::State)?;

    Ok(CmdOutcome {
        generation: Some(new_id),
        diagnostics,
    })
}

/// Roll back `$HOME` to a previously committed generation `target_id`.
///
/// # Errors
/// Returns [`CmdError`] if `target_id` does not exist or on crash cut.
pub fn rollback(fs: &mut CrashFs, target_id: u64, mutant: Mutant) -> Result<CmdOutcome, CmdError> {
    let mut diagnostics = Vec::new();
    if let Some(rec) = recover_pending(fs, mutant)? {
        diagnostics.extend(rec.diagnostics);
    }

    let Some(cur_id) = read_current_gen(fs) else {
        return Err(CmdError::Refused(Diag {
            code: "E0502".to_owned(),
            path: None,
            message: "cannot rollback before any generation has been committed".to_owned(),
        }));
    };
    if !read_committed_gens(fs).contains(&target_id) {
        return Err(CmdError::Refused(Diag {
            code: "E0508".to_owned(),
            path: None,
            message: format!("generation {target_id} was never committed"),
        }));
    }
    let Some(target_gen) = load_generation(fs, target_id) else {
        return Err(CmdError::Refused(Diag {
            code: "E0508".to_owned(),
            path: None,
            message: format!("generation {target_id} not found"),
        }));
    };
    let current_manifest = load_generation(fs, cur_id);

    // Pre-validate Block-over-Symlink BEFORE staging `pending.json` (#969 in rollback too).
    for (path, slot) in &target_gen.slots {
        if slot.mode == SlotMode::Block
            && matches!(fs.read(FsDomain::Home, path), Some(FsNode::Symlink { .. }))
            && mutant != Mutant::BlockOverSymlinkLeavesPending
        {
            return Err(CmdError::Refused(Diag {
                code: "E0509".to_owned(),
                path: Some(path.clone()),
                message:
                    "cannot splice block over symbolic link on rollback (refused before pending)"
                        .to_owned(),
            }));
        }
    }

    // Ensure target generation is durable before referencing it from `pending`/`current` (#996).
    fs.fsync(FsDomain::State)?;

    write_json_atomic(
        fs,
        "pending.json",
        &PendingMarker {
            target_gen: target_id,
            take_over: false,
            kind: "rollback".to_owned(),
        },
    )?;
    fs.fsync(FsDomain::State)?;

    converge_slots(
        fs,
        current_manifest.as_ref(),
        &target_gen,
        false,
        true,
        &mut diagnostics,
        mutant,
    )?;

    if mutant != Mutant::SkipHomeFsyncBeforeSettle {
        fs.fsync(FsDomain::Home)?;
    }
    write_json_atomic(fs, "current", &target_id)?;
    fs.fsync(FsDomain::State)?;
    fs.remove(FsDomain::State, "pending.json")?;
    fs.fsync(FsDomain::State)?;

    Ok(CmdOutcome {
        generation: Some(target_id),
        diagnostics,
    })
}

/// Detach a managed path from the current generation, materializing a plain user-owned file.
///
/// # Errors
/// Returns [`CmdError`] if no generation is active or on crash cut.
pub fn release(fs: &mut CrashFs, path: &str, mutant: Mutant) -> Result<CmdOutcome, CmdError> {
    let mut diagnostics = Vec::new();
    if let Some(rec) = recover_pending(fs, mutant)? {
        diagnostics.extend(rec.diagnostics);
    }

    let Some(cur_id) = read_current_gen(fs) else {
        return Err(CmdError::Refused(Diag {
            code: "E0502".to_owned(),
            path: Some(path.to_owned()),
            message: "no active generation".to_owned(),
        }));
    };
    let Some(mut cur_gen) = load_generation(fs, cur_id) else {
        return Err(CmdError::Refused(Diag {
            code: "E0602".to_owned(),
            path: Some(path.to_owned()),
            message: "active generation manifest unreadable".to_owned(),
        }));
    };
    let Some(slot) = cur_gen.slots.remove(path) else {
        return Err(CmdError::Refused(Diag {
            code: "E0503".to_owned(),
            path: Some(path.to_owned()),
            message: "path is not managed by current generation".to_owned(),
        }));
    };

    // Materialize a plain file at `path` if currently a symlink into store.
    if let Some(FsNode::Symlink { .. }) = fs.read(FsDomain::Home, path) {
        fs.write(
            FsDomain::Home,
            path.to_owned(),
            FsNode::File {
                bytes: slot.content,
                mode: slot.perm,
            },
        )?;
    }

    let new_id = allocate_gen_id(fs);
    cur_gen.id = new_id;
    write_json_atomic(fs, &format!("generations/{new_id}/manifest.json"), &cur_gen)?;
    let next_hw = read_high_water(fs).max(new_id);
    write_json_atomic(fs, "high_water", &next_hw)?;
    fs.fsync(FsDomain::Home)?;
    record_committed_gen(fs, new_id)?;
    write_json_atomic(fs, "current", &new_id)?;
    fs.fsync(FsDomain::State)?;

    Ok(CmdOutcome {
        generation: Some(new_id),
        diagnostics,
    })
}

/// Prune old generations and unreferenced store/private objects while preserving live roots
/// and holding ALL `private/` objects when any quarantine record exists (`#953`).
///
/// # Errors
/// Returns [`CmdError`] on crash cut or refusal.
pub fn gc(fs: &mut CrashFs, keep: usize, mutant: Mutant) -> Result<CmdOutcome, CmdError> {
    let mut diagnostics = Vec::new();
    if let Some(rec) = recover_pending(fs, mutant)? {
        diagnostics.extend(rec.diagnostics);
    }

    // Sync state before pruning so `pending` removal and `high_water` are durable (#997, #998).
    fs.fsync(FsDomain::State)?;

    let current = read_current_gen(fs);
    let mut gen_ids: Vec<u64> = fs
        .list_prefix(FsDomain::State, "generations/")
        .into_iter()
        .filter_map(|k| {
            k.strip_prefix("generations/")?
                .split_once('/')?
                .0
                .parse()
                .ok()
        })
        .collect();
    gen_ids.sort_unstable();
    gen_ids.dedup();

    // Persist high_water durably BEFORE removing any generation (#998).
    if let Some(&max_id) = gen_ids.last() {
        let next_hw = read_high_water(fs).max(max_id);
        write_json_atomic(fs, "high_water", &next_hw)?;
        fs.fsync(FsDomain::State)?;
    }

    let keep_start = gen_ids.len().saturating_sub(keep);
    let mut retained: BTreeSet<u64> = gen_ids[keep_start..].iter().copied().collect();
    if let Some(c) = current {
        retained.insert(c);
    }

    for id in &gen_ids {
        if !retained.contains(id) {
            fs.remove(FsDomain::State, &format!("generations/{id}/manifest.json"))?;
        }
    }

    // Compute reachable store digests.
    let mut live_store: BTreeSet<String> = BTreeSet::new();
    for id in &retained {
        if let Some(manifest) = load_generation(fs, *id) {
            for slot in manifest.slots.values() {
                if slot.mode != SlotMode::Absent {
                    live_store.insert(format!("store/{}", digest_hex(&slot.content)));
                }
            }
        }
    }
    for root_key in fs.list_prefix(FsDomain::State, "roots/processes/") {
        if let Some(digest) = read_json::<String>(fs, &root_key) {
            live_store.insert(digest);
        }
    }
    for root_key in fs.list_prefix(FsDomain::State, "roots/projects/") {
        if let Some(digest) = read_json::<String>(fs, &root_key) {
            live_store.insert(digest);
        }
    }

    for store_key in fs.list_prefix(FsDomain::State, "store/") {
        if !live_store.contains(&store_key) {
            fs.remove(FsDomain::State, &store_key)?;
        }
    }

    // Compute reachable private objects; hold ALL `private/` when quarantine exists (#953).
    let has_quarantine = !fs.list_prefix(FsDomain::State, "quarantine/").is_empty();
    if !has_quarantine || mutant == Mutant::GcIgnoresQuarantine {
        let mut live_private: BTreeSet<String> = BTreeSet::new();
        for key in fs
            .list_prefix(FsDomain::State, "origins/")
            .into_iter()
            .chain(fs.list_prefix(FsDomain::State, "roots/displaced/"))
        {
            if let Some(rec) = read_json::<DisplacedRecord>(fs, &key) {
                live_private.insert(rec.private_key);
            }
        }
        for priv_key in fs.list_prefix(FsDomain::State, "private/") {
            if !live_private.contains(&priv_key) {
                fs.remove(FsDomain::State, &priv_key)?;
            }
        }
    }

    fs.fsync(FsDomain::State)?;
    Ok(CmdOutcome {
        generation: current,
        diagnostics,
    })
}

/// Quarantine unreadable generation manifests so `gc` and `doctor` remain controllable (`#953`).
///
/// # Errors
/// Returns [`CmdError`] on crash cut.
pub fn doctor_repair(fs: &mut CrashFs) -> Result<CmdOutcome, CmdError> {
    let mut diagnostics = Vec::new();
    let current = read_current_gen(fs);
    for key in fs.list_prefix(FsDomain::State, "generations/") {
        if read_json::<GenerationManifest>(fs, &key).is_none() {
            let q_key = format!("quarantine/{}", key.replace('/', "_"));
            fs.rename(FsDomain::State, &key, &q_key)?;
            diagnostics.push(Diag {
                code: "W0602".to_owned(),
                path: Some(q_key),
                message:
                    "quarantined unreadable generation manifest; holding private/ until dropped"
                        .to_owned(),
            });
        }
    }
    fs.fsync(FsDomain::State)?;
    Ok(CmdOutcome {
        generation: current,
        diagnostics,
    })
}

/// Read-only preview of applying `target` to `$HOME`.
#[must_use]
pub fn plan(fs: &CrashFs, target: &WorkspaceTarget) -> PlanReport {
    let current = read_current_gen(fs).and_then(|id| load_generation(fs, id));
    let pending = fs.read(FsDomain::State, "pending.json").is_some();
    let mut actions = Vec::new();
    for (path, slot) in &target.slots {
        let live = fs.read(FsDomain::Home, path);
        let desired = expected_node_for_slot(slot);
        let act = if live == desired.as_ref() {
            "noop"
        } else if is_drifted(fs, current.as_ref(), path) {
            "drift"
        } else {
            match slot.mode {
                SlotMode::Link => "link",
                SlotMode::Copy => "copy",
                SlotMode::Block => "block",
                SlotMode::Absent => "remove",
            }
        };
        actions.push(PlanAction {
            path: path.clone(),
            action: act.to_owned(),
        });
    }
    if let Some(prev) = &current {
        for path in prev.slots.keys() {
            if !target.slots.contains_key(path) {
                actions.push(PlanAction {
                    path: path.clone(),
                    action: "remove".to_owned(),
                });
            }
        }
    }
    PlanReport {
        new_generation: allocate_gen_id(fs),
        pending,
        actions,
    }
}

/// Read-only status observer over `$HOME` and `$GRIPSACK_HOME`.
#[must_use]
pub fn status(fs: &CrashFs) -> StatusReport {
    let cur_id = read_current_gen(fs);
    let current = cur_id.and_then(|id| load_generation(fs, id));
    let pending = fs.read(FsDomain::State, "pending.json").is_some();
    let mut drifted = Vec::new();
    if let Some(cur) = &current {
        for path in cur.slots.keys() {
            if is_drifted(fs, Some(cur), path) {
                drifted.push(path.clone());
            }
        }
    }
    let displaced = fs.list_prefix(FsDomain::State, "roots/displaced/");
    let quarantined = fs.list_prefix(FsDomain::State, "quarantine/");
    StatusReport {
        current: cur_id,
        pending,
        drifted,
        displaced,
        quarantined,
    }
}
