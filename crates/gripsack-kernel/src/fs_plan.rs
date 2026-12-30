//! Spec: docs/spec/store.md
//!
//! Ring 0 capability-FS barrier calculus (`docs/rfcs/2026-12-27-ring0-calculi.md`,
//! `#843`): one typed capability-relative command bytecode mirroring
//! `gripsack_engine::port::Boundary`, one pure barrier checker
//! (`check_barriers`), and canonical plan compilers (`compile`) for store publication,
//! Conda prefix sealing, directory capture, atomic repair exchange, and
//! two-phase GC retirement.
//!
//! Proved in `proofs/Kernel/FsPlan.lean` and `proofs/Model/FsSemantics.lean`:
//! `check_barriers` is total (`FSP-1`), every plan compiler produces a program
//! accepted by `check_barriers`, and any program accepted by `check_barriers`
//! never exposes a partial or unsynced object under `published_roots` under any
//! kill or power-loss writeback subset (`FSP-2`) and never deletes before
//! durable archive/staging barriers (`FSP-3`).

mod compile;

pub use compile::{
    CaptureTurn, PublishBesideItem, SweepRetireItem, capture_turn_plan, conda_prefix_plan,
    publish_beside_batch_plan, publish_beside_plan, publish_cross_dir_plan, repair_exchange_plan,
    sweep_retire_batch_plan, sweep_retire_plan,
};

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
