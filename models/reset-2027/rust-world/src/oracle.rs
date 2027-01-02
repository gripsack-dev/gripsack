//! Independent `W9` reference oracle operating directly over raw [`CrashFs`] durable/volatile
//! storage and emitted diagnostics.
//!
//! **Honesty rule:** No function in this module calls any planner, drift detector, or recovery
//! helper from [`crate::engine`]. Every invariant is checked from raw bytes on disk alone.

use std::collections::{BTreeMap, BTreeSet};

use crate::crash_fs::{CrashFs, FsNode};
use crate::engine::{
    Diag, DisplacedRecord, GenerationManifest, PlanReport, SlotMode, WorkspaceTarget,
};

/// Specific named invariant violations checked by the independent oracle and `W5` mutants.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ViolationKind {
    /// A user-written regular file disappeared without an intact backup in `private/` + `roots/displaced/` or `origins/`.
    LostUserBytes { path: String },
    /// `pending.json` remained wedged with no enabled recovery remedy (`#969`).
    StuckPendingUnrecoverable,
    /// State settled (`pending.json` removed, `current` updated) while durable `$HOME` disagrees with `current` (`#995`).
    UnsyncedHomeAfterSettle { path: String },
    /// `gc` deleted a live store object or a `private/` object while quarantine held it (`#953`).
    LiveOrQuarantinedObjectDeleted { key: String },
    /// `--take-over` displaced unmanaged user bytes without emitting `W0520` ephemeral-host warning.
    MissingEphemeralHostWarning { path: String },
    /// `rollback` overwrote a user-edited file that differed from the active generation without consent.
    UnconsentedOverwriteOnRollback { path: String },
    /// Repeating a settled command mutated durable state.
    IdempotenceBroken,
    /// `plan` actions disagreed with what `apply` actually wrote.
    PreviewDisagreedWithAction { path: String },
    /// Two worlds differing in a managed aspect produced identical observer output.
    FaithfulnessBlindSpot,
}

fn parse_raw_json<T: for<'de> serde::Deserialize<'de>>(
    map: &BTreeMap<String, FsNode>,
    key: &str,
) -> Option<T> {
    match map.get(key)? {
        FsNode::File { bytes, .. } => serde_json::from_slice(bytes).ok(),
        FsNode::Symlink { .. } => None,
    }
}

fn raw_private_payloads(state_map: &BTreeMap<String, FsNode>) -> BTreeSet<Vec<u8>> {
    let mut out = BTreeSet::new();
    for (k, node) in state_map {
        if k.starts_with("private/")
            && let FsNode::File { bytes, .. } = node
        {
            out.insert(bytes.clone());
        }
    }
    out
}

fn raw_displaced_paths(state_map: &BTreeMap<String, FsNode>) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for k in state_map.keys() {
        if k.starts_with("roots/displaced/")
            && let Some(rec) = parse_raw_json::<DisplacedRecord>(state_map, k)
            && state_map.contains_key(&rec.private_key)
        {
            out.insert(rec.path);
        }
    }
    out
}

/// Independent check 1 (Safety conservation): every user-created byte snapshot either still stands
/// at `path` in `$HOME` OR is intact inside `private/` with a record under `roots/displaced/` or `origins/`.
#[must_use]
pub fn check_user_bytes_conserved(
    fs: &CrashFs,
    user_written: &BTreeMap<String, Vec<u8>>,
) -> Option<ViolationKind> {
    let private_blobs = raw_private_payloads(&fs.durable_state);
    let displaced_paths = raw_displaced_paths(&fs.durable_state);

    for (path, user_bytes) in user_written {
        let still_live = matches!(
            fs.durable_home.get(path),
            Some(FsNode::File { bytes, .. }) if bytes == user_bytes
        );
        if still_live {
            continue;
        }
        let origin_backed = fs
            .durable_state
            .keys()
            .filter(|k| k.starts_with("origins/"))
            .filter_map(|k| parse_raw_json::<DisplacedRecord>(&fs.durable_state, k))
            .any(|rec| rec.path == *path && fs.durable_state.contains_key(&rec.private_key));
        let backed =
            private_blobs.contains(user_bytes) && (displaced_paths.contains(path) || origin_backed);
        if !backed {
            return Some(ViolationKind::LostUserBytes { path: path.clone() });
        }
    }
    None
}

/// Independent check 2 (Two-filesystem durability, `#995`): once settled (`pending.json` absent
/// in `durable_state`), every non-drifted managed file of `durable_state["current"]` MUST already
/// be present in `durable_home` (not merely `volatile_home`)!
#[must_use]
pub fn check_settled_home_durable(
    fs: &CrashFs,
    user_overrides: &BTreeSet<String>,
) -> Option<ViolationKind> {
    if fs.durable_state.contains_key("pending.json") {
        return None;
    }
    let cur_id: u64 = parse_raw_json(&fs.durable_state, "current")?;
    let manifest: GenerationManifest = parse_raw_json(
        &fs.durable_state,
        &format!("generations/{cur_id}/manifest.json"),
    )?;

    for (path, slot) in &manifest.slots {
        if user_overrides.contains(path) || slot.mode == SlotMode::Absent {
            continue;
        }
        let durable_node = fs.durable_home.get(path);
        let ok = match (slot.mode, durable_node) {
            (SlotMode::Link, Some(FsNode::Symlink { .. })) => true,
            (SlotMode::Copy, Some(FsNode::File { bytes, mode })) => {
                bytes == &slot.content && *mode == slot.perm
            }
            (SlotMode::Block, Some(FsNode::File { bytes, .. })) => {
                bytes.starts_with(b"# >>> gripsack\n") && bytes.ends_with(b"# <<< gripsack\n")
            }
            _ => false,
        };
        if !ok {
            return Some(ViolationKind::UnsyncedHomeAfterSettle { path: path.clone() });
        }
    }
    None
}

/// Independent check 3 (`#953` quarantine safety): if any `quarantine/` entry exists before `gc`,
/// every `private/` key present before `gc` MUST still exist in `durable_state` after `gc`.
#[must_use]
pub fn check_gc_preserves_quarantined_private(
    before_state: &BTreeMap<String, FsNode>,
    after_state: &BTreeMap<String, FsNode>,
) -> Option<ViolationKind> {
    let quarantined = before_state.keys().any(|k| k.starts_with("quarantine/"));
    if !quarantined {
        return None;
    }
    for key in before_state.keys().filter(|k| k.starts_with("private/")) {
        if !after_state.contains_key(key) {
            return Some(ViolationKind::LiveOrQuarantinedObjectDeleted { key: key.clone() });
        }
    }
    None
}

/// Independent check 4 (Ephemeral-host `--take-over` warning): if `--take-over` displaced a user
/// file at `path`, emitted diagnostics MUST contain `W0520` referencing `path`.
#[must_use]
pub fn check_take_over_warning(
    displaced_path: &str,
    diagnostics: &[Diag],
) -> Option<ViolationKind> {
    let has_warn = diagnostics
        .iter()
        .any(|d| d.code == "W0520" && d.path.as_deref() == Some(displaced_path));
    if !has_warn {
        return Some(ViolationKind::MissingEphemeralHostWarning {
            path: displaced_path.to_owned(),
        });
    }
    None
}

/// Independent check 5 (Rollback honors user drift): if `path` held `user_bytes` differing from
/// the active generation before `rollback`, `durable_home[path]` MUST still hold `user_bytes` after `rollback`.
#[must_use]
pub fn check_rollback_preserves_drift(
    fs: &CrashFs,
    path: &str,
    user_bytes: &[u8],
) -> Option<ViolationKind> {
    let preserved = matches!(
        fs.durable_home.get(path),
        Some(FsNode::File { bytes, .. }) if bytes.as_slice() == user_bytes
    );
    if !preserved {
        return Some(ViolationKind::UnconsentedOverwriteOnRollback {
            path: path.to_owned(),
        });
    }
    None
}

/// Independent check 6 (Preview agrees with action): every non-`noop`/non-`drift` path listed in
/// `plan` must actually match `target` on disk after `apply`.
#[must_use]
pub fn check_preview_matches_apply(
    plan: &PlanReport,
    target: &WorkspaceTarget,
    fs: &CrashFs,
) -> Option<ViolationKind> {
    for act in &plan.actions {
        if act.action == "drift" || act.action == "noop" {
            continue;
        }
        if act.action == "remove" {
            if fs.durable_home.contains_key(&act.path) {
                return Some(ViolationKind::PreviewDisagreedWithAction {
                    path: act.path.clone(),
                });
            }
            continue;
        }
        let Some(slot) = target.slots.get(&act.path) else {
            return Some(ViolationKind::PreviewDisagreedWithAction {
                path: act.path.clone(),
            });
        };
        let matches = match (act.action.as_str(), fs.durable_home.get(&act.path)) {
            ("link", Some(FsNode::Symlink { .. })) => true,
            ("copy", Some(FsNode::File { bytes, mode })) => {
                bytes == &slot.content && *mode == slot.perm
            }
            ("block", Some(FsNode::File { bytes, .. })) => {
                bytes.starts_with(b"# >>> gripsack\n") && bytes.ends_with(b"# <<< gripsack\n")
            }
            _ => false,
        };
        if !matches {
            return Some(ViolationKind::PreviewDisagreedWithAction {
                path: act.path.clone(),
            });
        }
    }
    None
}
