//! Spec: docs/spec/store.md
//!
//! Ring 0 capability-FS barrier calculus (`docs/rfcs/2026-12-27-ring0-calculi.md`,
//! `#843`): one typed capability-relative command bytecode mirroring
//! `gripsack_engine::port::Boundary`, one pure barrier checker
//! (`check_barriers`), and canonical plan compilers for store publication,
//! Conda prefix sealing, directory capture, atomic repair exchange, and
//! two-phase GC retirement.
//!
//! Proved in `proofs/Kernel/FsPlan.lean` and `proofs/Model/FsSemantics.lean`:
//! `check_barriers` is total (`FSP-1`), every plan compiler produces a program
//! accepted by `check_barriers`, and any program accepted by `check_barriers`
//! never exposes a partial or unsynced object under `published_roots` under any
//! kill or power-loss writeback subset (`FSP-2`) and never deletes before
//! durable archive/staging barriers (`FSP-3`).

use alloc::vec::Vec;

pub type DirSlot = u16;
pub type NameSlot = u16;
pub type ContentId = u32;

/// One capability-relative filesystem command, mirroring `port::Boundary`.
pub enum Op {
    CreateDir {
        parent: DirSlot,
        name: NameSlot,
        dst_slot: DirSlot,
        mode: u16,
    },
    WriteTemp {
        dir: DirSlot,
        name: NameSlot,
        content: ContentId,
        mode: u16,
    },
    HardLink {
        src_dir: DirSlot,
        src_name: NameSlot,
        dst_dir: DirSlot,
        dst_name: NameSlot,
    },
    Symlink {
        dir: DirSlot,
        name: NameSlot,
        target: ContentId,
    },
    SetFileMode {
        dir: DirSlot,
        name: NameSlot,
        mode: u16,
    },
    SetDirMode {
        dir: DirSlot,
        mode: u16,
    },
    SyncFile {
        dir: DirSlot,
        name: NameSlot,
    },
    SyncFiles {
        dir: DirSlot,
        names_start: u16,
        names_len: u16,
    },
    SyncDir {
        dir: DirSlot,
    },
    RenameNoReplace {
        src_dir: DirSlot,
        src_name: NameSlot,
        dst_dir: DirSlot,
        dst_name: NameSlot,
    },
    RenameReplace {
        src_dir: DirSlot,
        src_name: NameSlot,
        dst_dir: DirSlot,
        dst_name: NameSlot,
    },
    Exchange {
        dir: DirSlot,
        first: NameSlot,
        second: NameSlot,
    },
    Unlink {
        dir: DirSlot,
        name: NameSlot,
    },
    RemoveTree {
        dir: DirSlot,
        name: NameSlot,
    },
}

/// Why a filesystem plan failed `check_barriers`.
pub enum WellFormedError {
    /// A publish/rename/exchange exposes an entry whose content or sealed mode
    /// is not yet durable (`STORE-21`, `FSP-2`).
    UnsyncedPublish { op_index: usize },
    /// A directory is moved across parent directories while sealed read-only
    /// (`D-0049`).
    CrossParentReadOnlyMove { op_index: usize },
    /// An `Unlink`/`RemoveTree` runs in a published root or before pending
    /// archive/parent barriers are durable (`DEP-18`, `DEP-19`, `GC-5`, `FSP-3`).
    UnprotectedDelete { op_index: usize },
}

/// Abstract barrier state tracked across one linear `Op` program.
struct BarrierState {
    unsynced_files: Vec<(DirSlot, NameSlot)>,
    dirty_dirs: Vec<DirSlot>,
    readonly_dirs: Vec<DirSlot>,
    dir_entries: Vec<(DirSlot, NameSlot, DirSlot)>,
}

/// A directory mode without the owner write bit (`0o200` = `128`).
fn is_readonly(mode: u16) -> bool {
    (mode / 128) % 2 != 1
}

fn contains_dir(dirs: &[DirSlot], target: DirSlot) -> bool {
    let mut i = 0usize;
    while let Some(&d) = dirs.get(i) {
        if d == target {
            return true;
        }
        i = i.saturating_add(1);
    }
    false
}

fn add_dir(mut dirs: Vec<DirSlot>, target: DirSlot) -> Vec<DirSlot> {
    if !contains_dir(&dirs, target) {
        dirs.push(target);
    }
    dirs
}

fn remove_dir(dirs: &[DirSlot], target: DirSlot) -> Vec<DirSlot> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while let Some(&d) = dirs.get(i) {
        if d != target {
            out.push(d);
        }
        i = i.saturating_add(1);
    }
    out
}

fn any_dir_in(dirty: &[DirSlot], roots: &[DirSlot]) -> bool {
    let mut i = 0usize;
    while let Some(&r) = roots.get(i) {
        if contains_dir(dirty, r) {
            return true;
        }
        i = i.saturating_add(1);
    }
    false
}

fn contains_file(files: &[(DirSlot, NameSlot)], dir: DirSlot, name: NameSlot) -> bool {
    let mut i = 0usize;
    while let Some(&(d, n)) = files.get(i) {
        if d == dir && n == name {
            return true;
        }
        i = i.saturating_add(1);
    }
    false
}

fn has_unsynced_in_dir(files: &[(DirSlot, NameSlot)], dir: DirSlot) -> bool {
    let mut i = 0usize;
    while let Some(&(d, _)) = files.get(i) {
        if d == dir {
            return true;
        }
        i = i.saturating_add(1);
    }
    false
}

fn add_file(
    mut files: Vec<(DirSlot, NameSlot)>,
    dir: DirSlot,
    name: NameSlot,
) -> Vec<(DirSlot, NameSlot)> {
    if !contains_file(&files, dir, name) {
        files.push((dir, name));
    }
    files
}

fn remove_file(
    files: &[(DirSlot, NameSlot)],
    dir: DirSlot,
    name: NameSlot,
) -> Vec<(DirSlot, NameSlot)> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while let Some(&(d, n)) = files.get(i) {
        if d != dir || n != name {
            out.push((d, n));
        }
        i = i.saturating_add(1);
    }
    out
}

fn in_name_range(name: NameSlot, start: u16, len: u16) -> bool {
    let end = start.saturating_add(len);
    name >= start && name < end
}

fn remove_file_range(
    files: &[(DirSlot, NameSlot)],
    dir: DirSlot,
    start: u16,
    len: u16,
) -> Vec<(DirSlot, NameSlot)> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while let Some(&(d, n)) = files.get(i) {
        if d != dir || !in_name_range(n, start, len) {
            out.push((d, n));
        }
        i = i.saturating_add(1);
    }
    out
}

fn lookup_dir_entry(
    entries: &[(DirSlot, NameSlot, DirSlot)],
    parent: DirSlot,
    name: NameSlot,
) -> Option<DirSlot> {
    let mut i = 0usize;
    while let Some(&(p, n, child)) = entries.get(i) {
        if p == parent && n == name {
            return Some(child);
        }
        i = i.saturating_add(1);
    }
    None
}

fn unbind_dir_entry(
    entries: &[(DirSlot, NameSlot, DirSlot)],
    parent: DirSlot,
    name: NameSlot,
) -> Vec<(DirSlot, NameSlot, DirSlot)> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while let Some(&(p, n, child)) = entries.get(i) {
        if p != parent || n != name {
            out.push((p, n, child));
        }
        i = i.saturating_add(1);
    }
    out
}

fn bind_dir_entry(
    entries: &[(DirSlot, NameSlot, DirSlot)],
    parent: DirSlot,
    name: NameSlot,
    child: DirSlot,
) -> Vec<(DirSlot, NameSlot, DirSlot)> {
    let mut out = unbind_dir_entry(entries, parent, name);
    out.push((parent, name, child));
    out
}

fn check_published_entry(
    state: &BarrierState,
    dir: DirSlot,
    name: NameSlot,
    op_index: usize,
) -> Result<(), WellFormedError> {
    if contains_file(&state.unsynced_files, dir, name) {
        return Err(WellFormedError::UnsyncedPublish { op_index });
    }
    if let Some(child) = lookup_dir_entry(&state.dir_entries, dir, name)
        && (contains_dir(&state.dirty_dirs, child)
            || has_unsynced_in_dir(&state.unsynced_files, child))
    {
        return Err(WellFormedError::UnsyncedPublish { op_index });
    }
    Ok(())
}

fn step_rename(
    mut state: BarrierState,
    src_dir: DirSlot,
    src_name: NameSlot,
    dst_dir: DirSlot,
    dst_name: NameSlot,
    op_index: usize,
    published_roots: &[DirSlot],
) -> Result<BarrierState, WellFormedError> {
    let moved = lookup_dir_entry(&state.dir_entries, src_dir, src_name);
    if src_dir != dst_dir
        && let Some(child) = moved
        && contains_dir(&state.readonly_dirs, child)
    {
        return Err(WellFormedError::CrossParentReadOnlyMove { op_index });
    }
    if contains_dir(published_roots, dst_dir) {
        check_published_entry(&state, src_dir, src_name, op_index)?;
    }
    let cleared = unbind_dir_entry(&state.dir_entries, src_dir, src_name);
    state.dir_entries = match moved {
        Some(child) => bind_dir_entry(&cleared, dst_dir, dst_name, child),
        None => unbind_dir_entry(&cleared, dst_dir, dst_name),
    };
    state.dirty_dirs = add_dir(state.dirty_dirs, src_dir);
    state.dirty_dirs = add_dir(state.dirty_dirs, dst_dir);
    Ok(state)
}

fn step_delete(
    mut state: BarrierState,
    dir: DirSlot,
    name: NameSlot,
    op_index: usize,
    published_roots: &[DirSlot],
) -> Result<BarrierState, WellFormedError> {
    if contains_dir(published_roots, dir)
        || contains_dir(&state.dirty_dirs, dir)
        || any_dir_in(&state.dirty_dirs, published_roots)
    {
        return Err(WellFormedError::UnprotectedDelete { op_index });
    }
    state.dir_entries = unbind_dir_entry(&state.dir_entries, dir, name);
    state.dirty_dirs = add_dir(state.dirty_dirs, dir);
    Ok(state)
}

fn step_op(
    mut state: BarrierState,
    op: &Op,
    op_index: usize,
    published_roots: &[DirSlot],
) -> Result<BarrierState, WellFormedError> {
    match op {
        Op::CreateDir {
            parent,
            name,
            dst_slot,
            mode,
        } => {
            state.dirty_dirs = add_dir(state.dirty_dirs, *parent);
            state.dirty_dirs = add_dir(state.dirty_dirs, *dst_slot);
            state.readonly_dirs = if is_readonly(*mode) {
                add_dir(state.readonly_dirs, *dst_slot)
            } else {
                remove_dir(&state.readonly_dirs, *dst_slot)
            };
            state.dir_entries = bind_dir_entry(&state.dir_entries, *parent, *name, *dst_slot);
            Ok(state)
        }
        Op::WriteTemp { dir, name, .. } => {
            state.unsynced_files = add_file(state.unsynced_files, *dir, *name);
            state.dirty_dirs = add_dir(state.dirty_dirs, *dir);
            Ok(state)
        }
        Op::HardLink {
            dst_dir, dst_name, ..
        } => {
            state.unsynced_files = add_file(state.unsynced_files, *dst_dir, *dst_name);
            state.dirty_dirs = add_dir(state.dirty_dirs, *dst_dir);
            Ok(state)
        }
        Op::Symlink { dir, .. } => {
            state.dirty_dirs = add_dir(state.dirty_dirs, *dir);
            Ok(state)
        }
        Op::SetFileMode { dir, name, .. } => {
            state.unsynced_files = add_file(state.unsynced_files, *dir, *name);
            Ok(state)
        }
        Op::SetDirMode { dir, mode } => {
            state.dirty_dirs = add_dir(state.dirty_dirs, *dir);
            state.readonly_dirs = if is_readonly(*mode) {
                add_dir(state.readonly_dirs, *dir)
            } else {
                remove_dir(&state.readonly_dirs, *dir)
            };
            Ok(state)
        }
        Op::SyncFile { dir, name } => {
            state.unsynced_files = remove_file(&state.unsynced_files, *dir, *name);
            Ok(state)
        }
        Op::SyncFiles {
            dir,
            names_start,
            names_len,
        } => {
            state.unsynced_files =
                remove_file_range(&state.unsynced_files, *dir, *names_start, *names_len);
            Ok(state)
        }
        Op::SyncDir { dir } => {
            state.dirty_dirs = remove_dir(&state.dirty_dirs, *dir);
            Ok(state)
        }
        Op::RenameNoReplace {
            src_dir,
            src_name,
            dst_dir,
            dst_name,
        }
        | Op::RenameReplace {
            src_dir,
            src_name,
            dst_dir,
            dst_name,
        } => step_rename(
            state,
            *src_dir,
            *src_name,
            *dst_dir,
            *dst_name,
            op_index,
            published_roots,
        ),
        Op::Exchange { dir, first, second } => {
            if contains_dir(published_roots, *dir) {
                check_published_entry(&state, *dir, *first, op_index)?;
                check_published_entry(&state, *dir, *second, op_index)?;
            }
            let a = lookup_dir_entry(&state.dir_entries, *dir, *first);
            let b = lookup_dir_entry(&state.dir_entries, *dir, *second);
            let stripped = unbind_dir_entry(&state.dir_entries, *dir, *first);
            let stripped = unbind_dir_entry(&stripped, *dir, *second);
            let with_a = match a {
                Some(child) => bind_dir_entry(&stripped, *dir, *second, child),
                None => stripped,
            };
            state.dir_entries = match b {
                Some(child) => bind_dir_entry(&with_a, *dir, *first, child),
                None => with_a,
            };
            state.dirty_dirs = add_dir(state.dirty_dirs, *dir);
            Ok(state)
        }
        Op::Unlink { dir, name } | Op::RemoveTree { dir, name } => {
            step_delete(state, *dir, *name, op_index, published_roots)
        }
    }
}

/// claim: FSP-1
/// Verify every S1/S2 publish barrier, D-0049 cross-parent read-only move
/// prohibition, and DEP-18/DEP-19/GC-5 destructive-delete barrier on `ops`.
pub fn check_barriers(ops: &[Op], published_roots: &[DirSlot]) -> Result<(), WellFormedError> {
    let mut state = BarrierState {
        unsynced_files: Vec::new(),
        dirty_dirs: Vec::new(),
        readonly_dirs: Vec::new(),
        dir_entries: Vec::new(),
    };
    let mut i = 0usize;
    while let Some(op) = ops.get(i) {
        state = step_op(state, op, i, published_roots)?;
        i = i.saturating_add(1);
    }
    Ok(())
}

// ---- Canonical pure plan compilers -----------------------------------------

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
