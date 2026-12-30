//! Spec: docs/spec/store.md
//!
//! The canonical plan compilers: each program is accepted by
//! `check_barriers` (`proofs/Kernel/FsPlan.lean`).

use super::*;
use alloc::vec::Vec;

fn emit(ops: &mut Vec<Op>, op: Op) {
    ops.push(op);
}

/// Publish a home object staged beside `root_dir` (`store/` or `private/`):
/// close its root `0o555` and sync it before renaming into `target_name`
/// within the same root, then sync `root_dir` (`STORE-21`, `FSP-2`).
pub fn publish_beside_plan(
    root_dir: DirSlot,
    staged_dir: DirSlot,
    staged_name: NameSlot,
    target_name: NameSlot,
    sync_root: bool,
) -> Vec<Op> {
    let mut ops = Vec::new();
    emit(
        &mut ops,
        Op::SetDirMode {
            dir: staged_dir,
            mode: 0o555,
        },
    );
    emit(&mut ops, Op::SyncDir { dir: staged_dir });
    emit(
        &mut ops,
        Op::RenameNoReplace {
            src_dir: root_dir,
            src_name: staged_name,
            dst_dir: root_dir,
            dst_name: target_name,
        },
    );
    if sync_root {
        emit(&mut ops, Op::SyncDir { dir: root_dir });
    }
    ops
}

/// Publish a staged directory from `staging_dir` into `pub_root` across
/// parents: keep `staged_dir` writable (`0o700`, D-0049) across the rename,
/// sync `pub_root`, then seal `staged_dir` `0o555` and sync it.
pub fn publish_cross_dir_plan(
    staging_dir: DirSlot,
    staged_dir: DirSlot,
    staged_name: NameSlot,
    pub_root: DirSlot,
    target_name: NameSlot,
) -> Vec<Op> {
    let mut ops = Vec::new();
    emit(&mut ops, Op::SyncDir { dir: staged_dir });
    emit(
        &mut ops,
        Op::RenameNoReplace {
            src_dir: staging_dir,
            src_name: staged_name,
            dst_dir: pub_root,
            dst_name: target_name,
        },
    );
    emit(&mut ops, Op::SyncDir { dir: pub_root });
    emit(
        &mut ops,
        Op::SetDirMode {
            dir: staged_dir,
            mode: 0o555,
        },
    );
    emit(&mut ops, Op::SyncDir { dir: staged_dir });
    ops
}

/// One object staged beside its root (`store/` or `private/`) for batched
/// publication (`publish_beside_batch_plan`, `#860`).
pub struct PublishBesideItem {
    pub root_dir: DirSlot,
    pub staged_dir: DirSlot,
    pub staged_name: NameSlot,
    pub target_name: NameSlot,
}

/// Publish a batch of home objects staged beside their roots (`store/` or
/// `private/`): close every staged root `0o555`, sync all staged roots in one
/// contiguous barrier run (`Fs::sync_dirs`), rename all staged roots into place
/// within their own root, and sync `sync_roots` once (`STORE-21`, `FSP-2`, `#860`).
pub fn publish_beside_batch_plan(items: &[PublishBesideItem], sync_roots: &[DirSlot]) -> Vec<Op> {
    let mut ops = Vec::new();
    let mut i = 0usize;
    while let Some(item) = items.get(i) {
        emit(
            &mut ops,
            Op::SetDirMode {
                dir: item.staged_dir,
                mode: 0o555,
            },
        );
        i = i.saturating_add(1);
    }
    let mut j = 0usize;
    while let Some(item) = items.get(j) {
        emit(
            &mut ops,
            Op::SyncDir {
                dir: item.staged_dir,
            },
        );
        j = j.saturating_add(1);
    }
    let mut k = 0usize;
    while let Some(item) = items.get(k) {
        emit(
            &mut ops,
            Op::RenameNoReplace {
                src_dir: item.root_dir,
                src_name: item.staged_name,
                dst_dir: item.root_dir,
                dst_name: item.target_name,
            },
        );
        k = k.saturating_add(1);
    }
    let mut r = 0usize;
    while let Some(&root) = sync_roots.get(r) {
        emit(&mut ops, Op::SyncDir { dir: root });
        r = r.saturating_add(1);
    }
    ops
}

/// Seal and publish a Conda prefix (`D-0099` with unconditional barriers in
/// production): close every interior directory in post-order (`subdirs`),
/// sync all interior directories and the writable root (`0o700`) in one
/// contiguous barrier run (`Fs::sync_dirs`), rename into `store_dir`, sync
/// `store_dir`, close the root `0o555`, and sync the root.
pub fn conda_prefix_plan(
    staging_dir: DirSlot,
    root_dir: DirSlot,
    staged_name: NameSlot,
    store_dir: DirSlot,
    target_name: NameSlot,
    subdirs: &[DirSlot],
) -> Vec<Op> {
    let mut ops = Vec::new();
    let mut i = 0usize;
    while let Some(&sub) = subdirs.get(i) {
        emit(
            &mut ops,
            Op::SetDirMode {
                dir: sub,
                mode: 0o555,
            },
        );
        i = i.saturating_add(1);
    }
    let mut j = 0usize;
    while let Some(&sub) = subdirs.get(j) {
        emit(&mut ops, Op::SyncDir { dir: sub });
        j = j.saturating_add(1);
    }
    emit(&mut ops, Op::SyncDir { dir: root_dir });
    emit(
        &mut ops,
        Op::RenameNoReplace {
            src_dir: staging_dir,
            src_name: staged_name,
            dst_dir: store_dir,
            dst_name: target_name,
        },
    );
    emit(&mut ops, Op::SyncDir { dir: store_dir });
    emit(
        &mut ops,
        Op::SetDirMode {
            dir: root_dir,
            mode: 0o555,
        },
    );
    emit(&mut ops, Op::SyncDir { dir: root_dir });
    ops
}

/// Atomically exchange a verified candidate directory staged beside `root_dir`
/// with a corrupt published tree (`STORE-15`, `STORE-16`).
pub fn repair_exchange_plan(
    root_dir: DirSlot,
    cand_dir: DirSlot,
    sibling_name: NameSlot,
    target_name: NameSlot,
) -> Vec<Op> {
    let mut ops = Vec::new();
    emit(
        &mut ops,
        Op::SetDirMode {
            dir: cand_dir,
            mode: 0o555,
        },
    );
    emit(&mut ops, Op::SyncDir { dir: cand_dir });
    emit(&mut ops, Op::SyncDir { dir: root_dir });
    emit(
        &mut ops,
        Op::Exchange {
            dir: root_dir,
            first: sibling_name,
            second: target_name,
        },
    );
    emit(&mut ops, Op::SyncDir { dir: root_dir });
    ops
}

/// Two-phase retirement of a store object, generation, or environment
/// (`GC-5`, `FSP-3`): reopen `target_dir` writable (`0o700`, D-0049), rename
/// out of `root_dir` into `staging_dir`, sync both parents, and optionally
/// remove the retired tree and sync `staging_dir`.
pub fn sweep_retire_plan(
    root_dir: DirSlot,
    target_dir: DirSlot,
    target_name: NameSlot,
    staging_dir: DirSlot,
    staging_name: NameSlot,
    remove_after: bool,
) -> Vec<Op> {
    let mut ops = Vec::new();
    emit(
        &mut ops,
        Op::SetDirMode {
            dir: target_dir,
            mode: 0o700,
        },
    );
    emit(
        &mut ops,
        Op::RenameNoReplace {
            src_dir: root_dir,
            src_name: target_name,
            dst_dir: staging_dir,
            dst_name: staging_name,
        },
    );
    emit(&mut ops, Op::SyncDir { dir: root_dir });
    emit(&mut ops, Op::SyncDir { dir: staging_dir });
    if remove_after {
        emit(
            &mut ops,
            Op::RemoveTree {
                dir: staging_dir,
                name: staging_name,
            },
        );
        emit(&mut ops, Op::SyncDir { dir: staging_dir });
    }
    ops
}

/// One store object, generation, or environment to retire in a batch
/// (`sweep_retire_batch_plan`, `#860`).
pub struct SweepRetireItem {
    pub root_dir: DirSlot,
    pub target_dir: DirSlot,
    pub target_name: NameSlot,
    pub staging_name: NameSlot,
}

/// Batched phase-1 retirement of `items` into `staging_dir` (`GC-5`, `FSP-3`,
/// `#860`): reopen every target writable (`0o700`, D-0049), rename every target
/// out of its root into `staging_dir`, and sync every touched root plus
/// `staging_dir` in one contiguous barrier run (`Fs::sync_dirs`). Once this
/// plan finishes, every retired name is durably absent from `sync_roots` and
/// durably inside `staging_dir`, ready for parallel deletion + one final
/// `sync_dir(staging_dir)`.
pub fn sweep_retire_batch_plan(
    items: &[SweepRetireItem],
    sync_roots: &[DirSlot],
    staging_dir: DirSlot,
) -> Vec<Op> {
    let mut ops = Vec::new();
    let mut i = 0usize;
    while let Some(item) = items.get(i) {
        emit(
            &mut ops,
            Op::SetDirMode {
                dir: item.target_dir,
                mode: 0o700,
            },
        );
        i = i.saturating_add(1);
    }
    let mut j = 0usize;
    while let Some(item) = items.get(j) {
        emit(
            &mut ops,
            Op::RenameNoReplace {
                src_dir: item.root_dir,
                src_name: item.target_name,
                dst_dir: staging_dir,
                dst_name: item.staging_name,
            },
        );
        j = j.saturating_add(1);
    }
    let mut r = 0usize;
    while let Some(&root) = sync_roots.get(r) {
        emit(&mut ops, Op::SyncDir { dir: root });
        r = r.saturating_add(1);
    }
    emit(&mut ops, Op::SyncDir { dir: staging_dir });
    ops
}

/// Slots for one consented directory capture turn (`capture_turn_plan`).
pub struct CaptureTurn {
    pub captures_dir: DirSlot,
    pub home_dir: DirSlot,
    pub intent_name: NameSlot,
    pub intent_content: ContentId,
    pub live_name: NameSlot,
    pub aside_name: NameSlot,
    pub retained_name: NameSlot,
    pub retained_content: ContentId,
}

/// One-shot consented directory capture turn (`DEP-27`, `FSP-3`): write and
/// sync the capture intent under `captures_dir`, perform the single
/// `RenameNoReplace` within `home_dir`, sync `home_dir`, and write and sync
/// the retained receipt under `captures_dir`.
pub fn capture_turn_plan(turn: &CaptureTurn) -> Vec<Op> {
    let mut ops = Vec::new();
    emit(
        &mut ops,
        Op::WriteTemp {
            dir: turn.captures_dir,
            name: turn.intent_name,
            content: turn.intent_content,
            mode: 0o600,
        },
    );
    emit(
        &mut ops,
        Op::SyncFile {
            dir: turn.captures_dir,
            name: turn.intent_name,
        },
    );
    emit(
        &mut ops,
        Op::SyncDir {
            dir: turn.captures_dir,
        },
    );
    emit(
        &mut ops,
        Op::RenameNoReplace {
            src_dir: turn.home_dir,
            src_name: turn.live_name,
            dst_dir: turn.home_dir,
            dst_name: turn.aside_name,
        },
    );
    emit(&mut ops, Op::SyncDir { dir: turn.home_dir });
    emit(
        &mut ops,
        Op::WriteTemp {
            dir: turn.captures_dir,
            name: turn.retained_name,
            content: turn.retained_content,
            mode: 0o600,
        },
    );
    emit(
        &mut ops,
        Op::SyncFile {
            dir: turn.captures_dir,
            name: turn.retained_name,
        },
    );
    emit(
        &mut ops,
        Op::SyncDir {
            dir: turn.captures_dir,
        },
    );
    ops
}
