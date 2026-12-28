//! Spec: docs/spec/deploy.md
//!
//! Pure hook input selection, Merkle-atom canonicalization, per-input diffing,
//! topological hook-DAG scheduling, and due-hook disposition (RFC 2026-12-27,
//! #795, #813).
//!
//! Proved (proofs/Kernel/Inputs.lean):
//! - `select_paths`: total, exact, strictly ascending, invariant under pattern
//!   permutation/duplication (`HOOK-3`).
//! - `canonicalize`: total, strictly ascending by `(kind, key)`, idempotent,
//!   and permutation/duplication-invariant when equal keys carry equal digests
//!   (`HOOK-5`).
//! - `diff_atoms`: total; empty iff two canonical slices are equal (`HOOK-6`).
//! - `schedule_hooks`: total; `Ok(order)` is a topological permutation with
//!   min-ID tie-breaking (reduces to `[0..n)` when edgeless), and returns
//!   `Err` iff no topological ordering exists (`HOOK-7`).
//! - `decide_due`: total; blocks on any failed predecessor even under repair,
//!   otherwise classifies repair, unrecorded, up-to-date, or changed with
//!   non-empty diffs (`HOOK-8`).
use crate::glob;
use alloc::vec::Vec;

/// Closed namespace discriminant for a hook input atom (wire tags `0..=8`).
pub enum InputKind {
    Script,
    Interpreter,
    CommandDir,
    HookEnv,
    Destination,
    Variable,
    Tool,
    Hook,
    WorkspaceFile,
}

/// One canonical input atom feeding `gripsack-hook-v2`.
pub struct AtomDigest {
    pub kind: InputKind,
    pub key: Vec<u8>,
    pub digest: [u8; 32],
}

/// How an input atom changed between a recorded receipt and a target generation.
pub enum DiffOp {
    Added,
    Removed,
    Modified,
}

/// One changed input reported by `grip plan`.
pub struct AtomDiff {
    pub kind: InputKind,
    pub key: Vec<u8>,
    pub op: DiffOp,
}

/// A hook's Merkle root digest and canonical (strictly ascending) atom list.
pub struct HookRecord {
    pub digest: [u8; 32],
    pub atoms: Vec<AtomDigest>,
}

/// Why a hook is due to run.
pub enum DueReason {
    Repair,
    Unrecorded,
    Changed(Vec<AtomDiff>),
}

/// Disposition of a hook during `apply`, `rollback`, `recover`, or `plan`.
pub enum HookDisposition {
    UpToDate,
    Due(DueReason),
    Blocked { failed_predecessor: u32 },
}

/// Canonical wire tag for an [`InputKind`].
pub fn kind_tag(kind: &InputKind) -> u8 {
    match kind {
        InputKind::Script => 0,
        InputKind::Interpreter => 1,
        InputKind::CommandDir => 2,
        InputKind::HookEnv => 3,
        InputKind::Destination => 4,
        InputKind::Variable => 5,
        InputKind::Tool => 6,
        InputKind::Hook => 7,
        InputKind::WorkspaceFile => 8,
    }
}

fn copy_kind(kind: &InputKind) -> InputKind {
    match kind {
        InputKind::Script => InputKind::Script,
        InputKind::Interpreter => InputKind::Interpreter,
        InputKind::CommandDir => InputKind::CommandDir,
        InputKind::HookEnv => InputKind::HookEnv,
        InputKind::Destination => InputKind::Destination,
        InputKind::Variable => InputKind::Variable,
        InputKind::Tool => InputKind::Tool,
        InputKind::Hook => InputKind::Hook,
        InputKind::WorkspaceFile => InputKind::WorkspaceFile,
    }
}

fn clone_bytes(src: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < src.len() {
        out.push(src[i]);
        i += 1;
    }
    out
}

fn clone_atom(atom: &AtomDigest) -> AtomDigest {
    AtomDigest {
        kind: copy_kind(&atom.kind),
        key: clone_bytes(&atom.key),
        digest: atom.digest,
    }
}

fn bytes_same(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

fn bytes_lt(a: &[u8], b: &[u8]) -> bool {
    let mut i = 0;
    while i < a.len() && i < b.len() {
        if a[i] != b[i] {
            return a[i] < b[i];
        }
        i += 1;
    }
    a.len() < b.len()
}

pub fn digest_same(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut i = 0;
    while i < 32 {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

pub fn key_lt(a_kind: &InputKind, a_key: &[u8], b_kind: &InputKind, b_key: &[u8]) -> bool {
    let ka = kind_tag(a_kind);
    let kb = kind_tag(b_kind);
    if ka != kb {
        ka < kb
    } else {
        bytes_lt(a_key, b_key)
    }
}

pub fn key_same(a_kind: &InputKind, a_key: &[u8], b_kind: &InputKind, b_key: &[u8]) -> bool {
    kind_tag(a_kind) == kind_tag(b_kind) && bytes_same(a_key, b_key)
}

fn any_pattern_matches(patterns: &[Vec<Vec<u8>>], candidate: &[Vec<u8>]) -> bool {
    let mut j = 0;
    while j < patterns.len() {
        if glob::path(&patterns[j], candidate) {
            return true;
        }
        j += 1;
    }
    false
}

/// Ascending, deduplicated indices `i` of `candidates` matched by some pattern
/// in `patterns` via [`glob::path`] (`HOOK-3`).
pub fn select_paths(patterns: &[Vec<Vec<u8>>], candidates: &[Vec<Vec<u8>>]) -> Vec<usize> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < candidates.len() {
        if any_pattern_matches(patterns, &candidates[i]) {
            out.push(i);
        }
        i += 1;
    }
    out
}

fn make_diff(atom: &AtomDigest, op: DiffOp) -> AtomDiff {
    AtomDiff {
        kind: copy_kind(&atom.kind),
        key: clone_bytes(&atom.key),
        op,
    }
}

fn atom_key_lt(a: &AtomDigest, b: &AtomDigest) -> bool {
    key_lt(&a.kind, &a.key, &b.kind, &b.key)
}

fn atom_key_same(a: &AtomDigest, b: &AtomDigest) -> bool {
    key_same(&a.kind, &a.key, &b.kind, &b.key)
}

/// Insert `atom` into a strictly ascending slice `sorted`, keeping the first
/// entry on duplicate `(kind, key)`.
fn insert_atom(sorted: &[AtomDigest], atom: &AtomDigest) -> Vec<AtomDigest> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < sorted.len() && atom_key_lt(&sorted[i], atom) {
        out.push(clone_atom(&sorted[i]));
        i += 1;
    }
    let duplicate = i < sorted.len() && atom_key_same(&sorted[i], atom);
    if !duplicate {
        out.push(clone_atom(atom));
    }
    while i < sorted.len() {
        out.push(clone_atom(&sorted[i]));
        i += 1;
    }
    out
}

/// Sorts atoms strictly ascending by `(kind, key)` and deduplicates equal
/// `(kind, key)` entries (`HOOK-5`).
pub fn canonicalize(atoms: &[AtomDigest]) -> Vec<AtomDigest> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < atoms.len() {
        out = insert_atom(&out, &atoms[i]);
        i += 1;
    }
    out
}

enum DiffStep {
    Removed(AtomDiff),
    Added(AtomDiff),
    Modified(AtomDiff),
    Same,
}

fn diff_step(prior: &AtomDigest, tgt: &AtomDigest) -> DiffStep {
    if atom_key_lt(prior, tgt) {
        DiffStep::Removed(make_diff(prior, DiffOp::Removed))
    } else if atom_key_lt(tgt, prior) {
        DiffStep::Added(make_diff(tgt, DiffOp::Added))
    } else if !digest_same(&prior.digest, &tgt.digest) {
        DiffStep::Modified(make_diff(tgt, DiffOp::Modified))
    } else {
        DiffStep::Same
    }
}

/// Exact symmetric difference and digest modifications between two canonical
/// (strictly ascending) atom slices (`HOOK-6`).
pub fn diff_atoms(recorded: &[AtomDigest], target: &[AtomDigest]) -> Vec<AtomDiff> {
    let mut out = Vec::new();
    let mut i = 0;
    let mut j = 0;
    while i < recorded.len() && j < target.len() {
        match diff_step(&recorded[i], &target[j]) {
            DiffStep::Removed(d) => {
                out.push(d);
                i += 1;
            }
            DiffStep::Added(d) => {
                out.push(d);
                j += 1;
            }
            DiffStep::Modified(d) => {
                out.push(d);
                i += 1;
                j += 1;
            }
            DiffStep::Same => {
                i += 1;
                j += 1;
            }
        }
    }
    while i < recorded.len() {
        let d = make_diff(&recorded[i], DiffOp::Removed);
        out.push(d);
        i += 1;
    }
    while j < target.len() {
        let d = make_diff(&target[j], DiffOp::Added);
        out.push(d);
        j += 1;
    }
    out
}

fn contains_u32(items: &[u32], needle: u32) -> bool {
    let mut i = 0;
    while i < items.len() {
        if items[i] == needle {
            return true;
        }
        i += 1;
    }
    false
}

fn edges_in_range(hook_count: usize, edges: &[(u32, u32)]) -> bool {
    let mut i = 0;
    while i < edges.len() {
        let (u, v) = edges[i];
        if (u as usize) >= hook_count || (v as usize) >= hook_count {
            return false;
        }
        i += 1;
    }
    true
}

fn is_ready(v: u32, order: &[u32], edges: &[(u32, u32)]) -> bool {
    if contains_u32(order, v) {
        return false;
    }
    let mut i = 0;
    while i < edges.len() {
        let (u, w) = edges[i];
        if w == v && !contains_u32(order, u) {
            return false;
        }
        i += 1;
    }
    true
}

fn next_ready(hook_count: usize, order: &[u32], edges: &[(u32, u32)]) -> Option<u32> {
    let mut v = 0;
    while v < hook_count {
        let id = v as u32;
        if is_ready(id, order, edges) {
            return Some(id);
        }
        v += 1;
    }
    None
}

fn collect_unscheduled(hook_count: usize, order: &[u32]) -> Vec<u32> {
    let mut missing = Vec::new();
    let mut v = 0;
    while v < hook_count {
        let id = v as u32;
        if !contains_u32(order, id) {
            missing.push(id);
        }
        v += 1;
    }
    missing
}

/// Pure topological schedule over `0..hook_count` with min-ID tie-breaking
/// (`HOOK-7`). `edges` holds `(predecessor, dependent)` pairs. Returns
/// `Ok(order)` or `Err(unscheduled_cycle_vertices)`.
pub fn schedule_hooks(hook_count: usize, edges: &[(u32, u32)]) -> Result<Vec<u32>, Vec<u32>> {
    if hook_count > (u32::MAX as usize) || !edges_in_range(hook_count, edges) {
        return Err(Vec::new());
    }
    let mut order = Vec::new();
    while order.len() < hook_count {
        match next_ready(hook_count, &order, edges) {
            Some(v) => order.push(v),
            None => return Err(collect_unscheduled(hook_count, &order)),
        }
    }
    Ok(order)
}

/// Decides whether a hook is blocked by a failed predecessor, up-to-date, or
/// due with its exact reason (`HOOK-8`).
pub fn decide_due(
    recorded: Option<&HookRecord>,
    target: &HookRecord,
    repair: bool,
    required_predecessors: &[u32],
    failed_in_run: &[u32],
) -> HookDisposition {
    let mut i = 0;
    while i < required_predecessors.len() {
        let pred = required_predecessors[i];
        if contains_u32(failed_in_run, pred) {
            return HookDisposition::Blocked {
                failed_predecessor: pred,
            };
        }
        i += 1;
    }
    if repair {
        return HookDisposition::Due(DueReason::Repair);
    }
    match recorded {
        None => HookDisposition::Due(DueReason::Unrecorded),
        Some(prior) => {
            let diffs = diff_atoms(&prior.atoms, &target.atoms);
            if !diffs.is_empty() {
                HookDisposition::Due(DueReason::Changed(diffs))
            } else if digest_same(&prior.digest, &target.digest) {
                HookDisposition::UpToDate
            } else {
                HookDisposition::Due(DueReason::Unrecorded)
            }
        }
    }
}
