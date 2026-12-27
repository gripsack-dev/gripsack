---
rfc: "2026-12-27-ring0-calculi"
title: "Consolidate Ring 0 into composable overlay and capability-FS barrier calculi"
status: draft
implementation: not-started
authors:
  - tknawara
  - gemini-4-neon
created: 2026-12-27
updated: 2026-12-27
issue: "https://github.com/gripsack-dev/gripsack/issues/826"
milestone: "Later"
supersedes: []
superseded_by: []
blocked_on:
  - "https://github.com/gripsack-dev/gripsack/issues/490"
  - "https://github.com/gripsack-dev/gripsack/issues/511"
  - "https://github.com/gripsack-dev/gripsack/issues/823"
---

# RFC: Consolidate Ring 0 into composable overlay and capability-FS barrier calculi

## Summary and motivation

Gripsack's architecture is driven by one rule ([`docs/spec/architecture.md`](../spec/architecture.md)): **every decision is a pure function over data, and every effect is a small command that something else interprets.** Today, `gripsack-kernel` (~5,458 LoC across 24 modules) realizes this rule piecemeal—as a horizontal set of domain-specific point functions (`cooldown`, `repair`, `script_notice`, `admission`, `capture`, `prefix`, `parts`, `layer`, `lock`, `version`, `mirror`, `select`, `tree`, `deploy`, `converge`, `retention`, `block`)—rather than as a small, closed core calculus that outer rings lower into.

That fragmentation has three concrete costs observed in the 1.1.x tree:

1. **Duplicated staging/barrier/rename protocols across Ring 2 and TLC.** Six Ring 2 drivers (`deploy/stage.rs`, `deploy/interpret.rs`, `store/object.rs`, `fetch/conda/prefix.rs`, `store/verify.rs` repair exchange, and `gc/sweep.rs`) each hand-assemble slightly different sequences of temporary creation, mode sealing, file/directory `fsync`, `rename_noreplace`/`exchange`, and cleanup. Each new barrier optimization (D-0105, D-0106, D-0107, D-0108) requires bespoke reasoning and multiplies hand-written TLA+ models (`Launch.tla`, `Lifecycle.tla`, `Splice.tla`, `PublicationBatch.tla`).
2. **Imperative overlay composition in Ring 1.** `crates/gripsack-manifest/src/home.rs` (1,143 LoC) and `resolve.rs` (472 LoC) imperatively compose `home/`, `home.NAME/`, `[files]`, command `bin` directories, and tool parts around isolated point calls to `kernel::layer::grouped` and `kernel::parts::assemble`, leaving destination-conflict, shadowing, and layer-attribution invariants tested rather than proved.
3. **High proof-surface-to-leverage ratio.** Adding one new product feature often adds a new kernel module, new Lean boilerplate, and new mutants instead of lowering into already-proved primitives.

This RFC proposes—strictly **after** `#823` (retiring unused 0.63 kernel code), `#490` (T1–T7 Lean model over `converge::step`), and `#511` (Ring 1 refusals into kernel) settle—consolidating Ring 0 around **two small, closed, Aeneas-extractable algebras**:

1. **Overlay & Conflict Algebra (`kernel::overlay`)**: a pure finite-map overlay and path-conflict calculus into which Ring 1 lowers environment layers, `home/` + `home.NAME/` trees, `[files]` overrides, command directories, and multi-part `url:` assemblies.
2. **Capability-FS Barrier Calculus (`kernel::fs_plan`)**: a tiny typed command language mirroring `port::Boundary`, paired with one mechanized Lean 4 crash/power-loss operational semantics (`proofs/Model/FsSemantics.lean`), into which Ring 2 lowers `store` publication, `deploy/stage`, `deploy/converge`, `deploy/capture`, `conda/prefix`, `doctor --repair`, and `gc/sweep`.

**Out of scope:** Changing `gripsack.toml`, `gripsack.lock`, CLI commands, on-disk formats, or adding any Turing-complete configuration language. `gripsack.toml` remains pure data.

## Observable behaviour

**Zero user-visible or format change.** Every CLI command, exit code, diagnostic code, lockfile, state directory layout, and `e2e/test_old_reader.py` contract behaves identically before and after.

The observable change is architectural and verification-level:
- Ring 1 planners (`home_plan`, `resolve`) produce identical plans by lowering into `kernel::overlay` instead of hand-coding map folds and path-overlap checks.
- Ring 2 effect drivers become thin interpreters over `kernel::fs_plan::Program` (sharing one `MemFs`/real-adapter interpreter and one crash semantics), retiring bespoke barrier plans (`prefix::plan`, ad-hoc `stage` sync ordering) and redundant hand-written TLA+ models once their Lean trace theorems land.

## Proof obligations

All kernel code remains `no_std` + `alloc`, `#![forbid(unsafe_code)]`, Aeneas-subset (`while` loops, `checked_*`, `slice::get`, no closures, no `dyn`, no string types), extracted by Charon + Aeneas and audited to Lean's three standard axioms.

### Calculus 1: `gripsack_kernel::overlay`

Entry points (over caller-interned `PathId`, `LayerId`, `EntryId` and ascending path-component vectors):

```rust
pub struct OverlayClaim {
    pub path: Vec<u32>,          // interned path components, case-folded companion
    pub case_key: Vec<u32>,      // ASCII-lowercase components for case-clash detection
    pub layer: u32,              // 0 = default, 1.. = extends in order, max = target env
    pub kind: EntryKind,         // TreeLeaf | FileRule | Command | Part
    pub payload: u32,            // caller handle
}

pub enum OverlayError {
    /// Two entries in the winning set share a case-folded path or one lies
    /// strictly inside another (ancestor/descendant clash: `E0129`, `parts::clash`).
    PathClash { first: u32, second: u32 },
    /// A `TreeLeaf` is hidden by a `FileRule` at an ancestor or same path (`E0128`).
    HiddenLeaf { leaf: u32, rule: u32 },
}

pub struct ResolvedEntry {
    pub path: Vec<u32>,
    pub layer: u32,
    pub payload: u32,
}

pub fn resolve_overlay(claims: &[OverlayClaim]) -> Result<Vec<ResolvedEntry>, OverlayError>;
```

Lean 4 theorems over the Aeneas translation:
1. **`overlay_total`**: `resolve_overlay` never panics or overflows on any input (`Tauten.Total`).
2. **`overlay_order_independent`**: permuting `claims` produces the exact same `ResolvedEntry` set (generalizing `MACH-3`).
3. **`overlay_latest_wins`**: for every path in the output, its `layer` is the maximum layer claiming that path, and no claimed path is silently dropped (generalizing `MACH-1`, `MACH-2`).
4. **`overlay_prefix_free`**: whenever `Ok(entries)` is returned, no two distinct entries have equal `case_key` and no entry's `case_key` is a strict prefix of another's (generalizing `parts::assemble` and `E0129`).
5. **`overlay_complete_refusal`**: whenever any two winning entries clash by case-equivalence or ancestor/descendant containment, `resolve_overlay` returns `Err(OverlayError::PathClash { .. })`.

Mutants (one per theorem in `proofs/mutants.py`):
- drop `case_key` comparison (breaks `overlay_prefix_free` / `overlay_complete_refusal`);
- flip `<` to `<=` on layer tie-break (breaks `overlay_order_independent` / `overlay_latest_wins`);
- skip strict-prefix check when lengths differ by more than 1 (breaks `overlay_prefix_free`).

### Calculus 2: `gripsack_kernel::fs_plan` + `proofs/Model/FsSemantics.lean`

Typed effect bytecode mirroring `gripsack_engine::port::Boundary`:

```rust
pub type DirSlot = u16;
pub type FileSlot = u16;
pub type NameSlot = u16;

pub enum Op {
    WriteTemp { dir: DirSlot, name: NameSlot, content: u32, perm: u16 },
    HardLink { src_dir: DirSlot, src_name: NameSlot, dst_dir: DirSlot, dst_name: NameSlot },
    Symlink { dir: DirSlot, name: NameSlot, target: u32 },
    SetDirMode { dir: DirSlot, mode: u16 },
    SyncFile { dir: DirSlot, name: NameSlot },
    SyncDir { dir: DirSlot },
    RenameNoReplace { src_dir: DirSlot, src_name: NameSlot, dst_dir: DirSlot, dst_name: NameSlot },
    RenameReplace { src_dir: DirSlot, src_name: NameSlot, dst_dir: DirSlot, dst_name: NameSlot },
    Exchange { dir: DirSlot, first: NameSlot, second: NameSlot },
    Unlink { dir: DirSlot, name: NameSlot },
}

pub enum WellFormedError {
    /// A publish/rename exposes a file or directory whose bytes/mode were not synced.
    UnsyncedPublish { op_index: usize },
    /// A directory is moved to another parent while sealed read-only (D-0049).
    CrossParentReadOnlyMove { op_index: usize },
    /// A destructive unlink runs before its replacement/record barrier is durable (DEP-18, DEP-19).
    UnprotectedDelete { op_index: usize },
}

pub fn check_barriers(ops: &[Op], published_roots: &[DirSlot]) -> Result<(), WellFormedError>;
```

Lean 4 operational semantics & meta-theorems in `proofs/Model/FsSemantics.lean`:
- **Crash/power-loss world model**: volatile image + durable image + unordered pending update bag, matching `MemFs`'s S1/S2/S3 contract under host assumptions A1–A5.
- **`well_formed_never_exposes_partial`**: for *any* program `ops` passing `check_barriers` (or generated by a Ring 0 compiler such as `stage_plan`, `publish_plan`, `prefix_plan`, `repair_plan`, `sweep_plan`), at *every* step and under *every* subset of surviving pending updates after power loss, every object reachable under a published root is either absent or whole and sealed.
- **`well_formed_preserves_durable_records`**: no `Unlink` of a temporary/backup becomes durable before the corresponding `private/` archive and displaced record are durable.

Host assumptions unchanged (A1–A6). What remains tested rather than proved: the Ring 3 `RealFs` `*at` syscalls and Ring 2 interpreter dispatch (`conformance.rs` + `MemFs::explore`).

## Design and boundaries

- **Ring 0 (`gripsack-kernel`)**: owns `overlay.rs` and `fs_plan.rs`. Existing single-purpose modules (`layer.rs`, `parts.rs`, `prefix.rs`, `admission.rs`, `repair.rs`) are either unified into these two calculi or become thin constructors emitting `overlay` / `fs_plan` values once their theorems are subsumed.
- **Ring 1 (`gripsack-manifest`)**: `home.rs` and `resolve.rs` lower parsed `Manifest` + `WorkspaceListing` into `OverlayClaim` slices and project `Result<Vec<ResolvedEntry>, OverlayError>` back to spanned `Diagnostic` values. Still zero ports (`MAN-1`).
- **Ring 2 (`gripsack-engine`)**: `store/object.rs`, `deploy/stage.rs`, `deploy/interpret.rs`, `fetch/conda/prefix.rs`, `store/verify.rs`, and `gc/sweep.rs` compile operations to `fs_plan::Op` sequences and execute them via one shared `port::Fs` interpreter (`engine::fs_exec`), preserving `MemFs::explore` exhaustive cut testing.
- **Ring 3 (`gripsack-host`) and Ring 4 (`gripsack-cli`)**: untouched. Dependencies continue to point strictly inward (`architecture.md`).

## Compatibility and reversibility

- **Compatibility:** 100% compatible with existing 1.x workspaces, lockfiles, state directories, and `e2e/test_old_reader.py`. No wire, lock, manifest, or state-directory format changes.
- **Reversibility:** Each lowering migration (`parts` → `overlay`, `home` → `overlay`, `prefix::plan` → `fs_plan`, `store::object` → `fs_plan`) is an independent, behaviour-preserving PR. If any lowering proves too complex for Aeneas or inflates Lean proof size beyond `#490`'s complexity budget (~600 lines of model definitions), that slice can be reverted without affecting any user contract.

## Alternatives

1. **Keep the status quo (24+ point-decision modules in Ring 0, 4+ separate TLA+ models).** Works today, and `#490` already proves `T1`–`T7` over `converge::step`. Rejected as the long-term end state because each new 1.x/2.x storage optimization (`D-0105`..`D-0108`, `#658`, `#708`) forces a brand-new bespoke protocol and model instead of lowering into a proved barrier algebra.
2. **Adopt a general-purpose expression/lambda calculus (like Nix) in Ring 0.** Rejected: violates the 1.0 product decision that `gripsack.toml` is pure data with no evaluation language.
3. **Add a separate model checker (e.g. Loom) for Ring 2 drivers.** Rejected: Gripsack's hazards are cross-process `flock`, filesystem renames, and power-loss reorderings, not lock-free shared-memory thread interleavings.

## Evidence and rollout

Sequenced explicitly **after** `#823`, `#490`, and `#511` land in milestone `1.5`:

1. **Slice 1 — `kernel::overlay` + Lean proofs (`overlay_total`, `overlay_order_independent`, `overlay_latest_wins`, `overlay_prefix_free`, `overlay_complete_refusal`) + mutants.** Subsume `kernel::layer` and `kernel::parts` first (zero Ring 1 behaviour change).
2. **Slice 2 — Lower `gripsack-manifest::home` and `resolve` onto `kernel::overlay`.** Shrink `home.rs` by replacing imperative fold/conflict passes with lowering + diagnostic span mapping; verify with all existing `gripsack-manifest` + `e2e` tests.
3. **Slice 3 — `kernel::fs_plan` + `proofs/Model/FsSemantics.lean`.** Build directly on `#490`'s `Tauten.Machine` world model; prove `well_formed_never_exposes_partial` and `well_formed_preserves_durable_records` with mutants.
4. **Slice 4 — Lower `store::object` (home batch publication), `fetch::conda::prefix`, `store::verify` (repair exchange), and `gc::sweep` onto `fs_plan` + one Ring 2 interpreter.** Verify identical traces on `MemFs::explore` crash suites (`store_crash`, `prefix_crash`, `repair_crash`, `gc_crash`, `deploy_crash`). Retire `models/PublicationBatch.tla` once its invariants are Lean theorems over `fs_plan`.

Each slice ends in `local_ci.py test`, `e2e`, `model`, and a fresh committed `cargo tauten proofs` record.

## Unresolved questions

1. Should `kernel::fs_plan` include a conditional-barrier op (for `#658` / D-0099 sealed-inode reuse) or stay strictly on unconditional S1/S2 barriers until `#658` is decided?
2. Should `kernel::converge` remain a reactive sans-IO step machine (`step(state, event) -> Command`, because it branches dynamically on live `$HOME` observations) while `fs_plan` covers the static/linearizable staging, sealing, publication, repair, and sweep protocols—or should `converge` emit `fs_plan::Op` values directly? (Recommended: keep `converge` reactive and have its per-turn write commands lower into `fs_plan::Op`.)

## Decision log

- **2026-12-27 (Draft filed):** Filed per owner direction on #826 following the 1.1.4 architecture review. Status remains `draft` until owner review of the proof obligations and unresolved questions; sequenced in `Later` after #490, #511, and #823.
