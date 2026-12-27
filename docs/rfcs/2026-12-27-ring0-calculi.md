---
rfc: "2026-12-27-ring0-calculi"
title: "Consolidate Ring 0 into composable overlay and capability-FS barrier calculi"
status: accepted
implementation: not-started
authors:
  - tknawara
  - gemini-4-neon
  - gemini-4-carbon
created: 2026-12-27
updated: 2026-12-27
issue: "https://github.com/gripsack-dev/gripsack/issues/826"
milestone: "1.2: Ring 0 calculi core & proved foundation"
supersedes: []
superseded_by: []
blocked_on: []
---

# RFC: Consolidate Ring 0 into composable overlay and capability-FS barrier calculi

## Summary and motivation

Gripsack's architecture is driven by one rule ([`docs/spec/architecture.md`](../spec/architecture.md)): **every decision is a pure function over data, and every effect is a small command that something else interprets.** Today, `gripsack-kernel` (~5,458 LoC across 24 modules) realizes this rule piecemeal—as a horizontal collection of domain-specific point functions (`cooldown`, `repair`, `script_notice`, `admission`, `capture`, `prefix`, `parts`, `layer`, `lock`, `version`, `mirror`, `select`, `tree`, `deploy`, `converge`, `retention`, `block`, plus dead 0.63 leftovers `selection`, `publication::decide_commit`, and `block::decide_block`)—rather than as a unified calculi core that every outer ring lowers into through shared proved paths.

That fragmentation imposes three structural costs on the 1.1.x tree:

1. **Duplicated staging, barrier, and rename protocols across Ring 2 and TLC.** Six Ring 2 drivers (`deploy/stage.rs`, `deploy/interpret.rs`, `store/object.rs`, `fetch/conda/prefix.rs`, `store/verify.rs` repair exchange, and `gc/sweep.rs`) each hand-assemble slightly different sequences of temporary creation, mode sealing, file/directory `fsync`, `rename_noreplace`/`exchange`, and cleanup. Each barrier change (D-0105, D-0106, D-0107, D-0108) requires bespoke reasoning and multiplies hand-written TLA+ models (`Launch.tla`, `Lifecycle.tla`, `Splice.tla`, `PublicationBatch.tla`).
2. **Imperative overlay composition and ad-hoc clash detection in Ring 1.** `crates/gripsack-manifest/src/home.rs` (1,143 LoC) and `resolve.rs` (472 LoC) imperatively compose `home/`, `home.NAME/`, `[files]`, command `bin` directories, tool parts, and environment command tables around isolated point calls to `kernel::layer::grouped` and `kernel::parts::assemble`, leaving destination-conflict, ancestor/descendant overlap, hidden-leaf, and command-clash (`#511`) invariants tested rather than proved.
3. **High proof-surface-to-leverage ratio and accumulated 0.63/1.x baggage.** Adding a feature (`#795` hook inputs, `#612`/`#738` whole-directory links, `#790`/`#575` live-root repair, `#713` shared `exclude`) risks adding yet another bespoke kernel module, Lean boilerplate, and compatibility shim instead of lowering into one proved core.

Per explicit owner decision (2026-12-27), Gripsack moves **straight to the unified Ring 0 Calculi Core in Milestone `1.2: Ring 0 calculi core & proved foundation`**—as Priority 1 before any additive feature release, with **no splitting across releases**, **no backward-compatibility shims holding back a clean design**, and an explicit **full-codebase deep clean** across all six crates once lowering completes:

1. **Overlay & Conflict Calculus (`kernel::overlay`)**: one pure finite-map overlay and path-tree conflict algebra into which Ring 1 lowers environment layers, `home/` + `home.NAME/` trees, `[files]` rules (including whole-directory links `#738`), environment command namespaces (`#511`), and multi-part `url:` assemblies (`#633`).
2. **Capability-FS Barrier Calculus (`kernel::fs_plan`)**: one typed capability-relative command bytecode mirroring `port::Boundary`, paired with one mechanized Lean 4 crash/power-loss operational semantics (`proofs/Model/FsSemantics.lean`) and **one shared Ring 2 port interpreter (`engine::fs_exec`)**, into which Ring 2 lowers store batch publication, deploy staging, per-turn `converge` & `capture` writes, Conda prefix sealing, live-root `doctor --repair` (`#790`, `#575`, `#489`), and `gc/sweep`.

**Out of scope:** Adding an expression or Turing-complete evaluation language to `gripsack.toml`. `gripsack.toml` remains pure declarative data.

## Observable behaviour and clean-architecture mandate

- **CLI surface and user workflows:** Existing `grip` commands, diagnostic codes, and declarative `gripsack.toml` authoring preserve their documented meaning, except where bug fixes scheduled in `1.2` intentionally tighten correctness:
  - `grip doctor --repair` respects live process roots (`#790`, `Defer` while a root descriptor is held).
  - `grip apply` on an unchanged manifest whose current generation lacks store objects repairs and restores them (`#575`), eliminating the `Kept::Deployed` exception in `doctor --repair` and scoping repair reports per damaged object (`#489`).
- **Clean-break authorization (no legacy compatibility shims):** By explicit owner directive (2026-12-27), internal state representations, generation/pending/displaced manifest records, and crate interfaces are **not** constrained by 1.0/1.1 backward-compatibility or `e2e/test_old_reader.py` shims. Wherever canonicalizing on-disk state records (e.g., unified slot kinds, work-slot receipts, root records, or dropping 1.0 transitional fields) yields a cleaner Ring 0–4 boundary or a smaller Lean model, we take the clean break and reset `e2e/test_old_reader.py` to the clean 1.2 baseline.

## Proof obligations

All Ring 0 code stays `no_std` + `alloc`, `#![forbid(unsafe_code)]`, zero third-party dependencies, and strictly within the checked Charon/Aeneas subset (`while` loops, `checked_*`, `slice::get`, explicit `same` functions, no closures, no `dyn`, bytes/IDs rather than `str`), audited in `proofs/Audit.lean` to Lean's three standard axioms (`propext`, `Classical.choice`, `Quot.sound`) and calibrated by 100% mutant kill coverage (`proofs/mutants.py`) and `cargo tauten proofs` (`proofs/claims.json`).

### 1. Overlay & Conflict Calculus (`gripsack_kernel::overlay`, `#840`)

```rust
pub enum EntryKind {
    /// A leaf discovered from a workspace `home/` or `home.NAME/` tree.
    TreeLeaf,
    /// An explicit `[files]` rule (`copy`, `link`, `block`, `target`, or `#738` whole-dir link).
    FileRule { whole_dir: bool },
    /// A public command exposed in an environment's command namespace (`#511`, `ENV-2`).
    Command,
    /// A part of a multi-part `url:` tool (`#633`, `TREE-6..8`).
    Part,
    /// A scalar keyed setting (environment variable, hook declaration, download mirror).
    Scalar,
}

pub struct OverlayClaim {
    pub path: Vec<u32>,          // interned path components (1-element vector for Scalar/Command)
    pub case_key: Vec<u32>,      // ASCII-case-folded component IDs (identical to `path` when case-exact)
    pub layer: u32,              // 0 = defaults, 1.. = extends chain, max = target environment
    pub kind: EntryKind,
    pub payload: u32,            // caller-owned handle into Ring 1 span/value table
}

pub enum OverlayError {
    /// Two winning entries share a `case_key` within the same layer/namespace (`ENV-2`, `E0129`)
    /// or one's `case_key` is a strict prefix of another's (`E0129`, `parts::clash`, `#738` overlap).
    PathClash { first: u32, second: u32 },
    /// A `TreeLeaf` is shadowed by a `FileRule` at the same or ancestor path without explicit exclusion (`E0128`).
    HiddenLeaf { leaf: u32, rule: u32 },
}

pub struct ResolvedEntry {
    pub path: Vec<u32>,
    pub case_key: Vec<u32>,
    pub layer: u32,
    pub kind: EntryKind,
    pub payload: u32,
}

pub fn resolve_overlay(claims: &[OverlayClaim]) -> Result<Vec<ResolvedEntry>, OverlayError>;
```

**Lean 4 theorems (`proofs/Kernel/Overlay.lean`):**
1. **`overlay_total`** (`Tauten.Total`): `resolve_overlay` never panics, traps, or overflows on any input slice.
2. **`overlay_order_independent`**: permuting `claims` produces the exact same canonical `ResolvedEntry` vector (subsumes `Layer.winners_order_free` / `MACH-3` and `Parts.assemble_perm` / `TREE-7`).
3. **`overlay_latest_wins`**: for every claimed path key when no conflict exists, the winning entry carries the maximum `layer` claiming that key and no unshadowed key is omitted (subsumes `Layer.winners_once`, `Layer.winners_latest`, `Layer.grouped_eq_winners` / `MACH-1`, `MACH-2`).
4. **`overlay_prefix_free`**: whenever `resolve_overlay(claims) = Ok(entries)`, all entries in `entries` have pairwise distinct `case_key` vectors and no entry's `case_key` is a strict prefix of any other entry's `case_key` (subsumes `Parts.placed_disjoint`, `Parts.clean_iff` / `TREE-6`, `TREE-8`, `#511` `ENV-2`, and `#738` whole-directory overlap).
5. **`overlay_complete_refusal`**: whenever two same-layer claims collide on `case_key`, two winning entries stand in strict ancestor/descendant `case_key` containment, or a `TreeLeaf` is covered by an ancestor/same-path `FileRule`, `resolve_overlay` returns `Err`.

**Companion Ring 0 functions from `#511` (proved in the same slice `#840`):**
- `env_admit::admits(needs, host) -> Result<(), Missing>`: proved to admit iff host glibc satisfies `version::admits` and every required shared library is present.
- `discover::choose(ancestors_with_file, home_exists, mode) -> Choice`: proved that home-scoped commands never select a project ancestor and project-scoped commands select the nearest ancestor (`CLI-5`).

**Mutants (`proofs/mutants.py`):**
- Compare `path` instead of `case_key` in clash detection (killed by `overlay_prefix_free` / `overlay_complete_refusal`).
- Flip `<` to `<=` on same-layer tie-break instead of refusing same-layer collisions (killed by `overlay_order_independent` / `overlay_complete_refusal`).
- Check prefix containment only for length difference `1` (killed by `overlay_prefix_free`).
- Ignore missing library or glibc floor in `env_admit::admits`; allow project ancestor in home mode in `discover::choose`.

### 2. Capability-FS Barrier Calculus (`gripsack_kernel::fs_plan` + `proofs/Model/FsSemantics.lean`, `#843`)

```rust
pub type DirSlot = u16;
pub type NameSlot = u16;
pub type ContentId = u32;

pub enum Op {
    CreateDir { parent: DirSlot, name: NameSlot, dst_slot: DirSlot, mode: u16 },
    WriteTemp { dir: DirSlot, name: NameSlot, content: ContentId, mode: u16 },
    HardLink { src_dir: DirSlot, src_name: NameSlot, dst_dir: DirSlot, dst_name: NameSlot },
    Symlink { dir: DirSlot, name: NameSlot, target: ContentId },
    SetFileMode { dir: DirSlot, name: NameSlot, mode: u16 },
    SetDirMode { dir: DirSlot, mode: u16 },
    SyncFile { dir: DirSlot, name: NameSlot },
    SyncFiles { dir: DirSlot, names_start: u16, names_len: u16 },
    SyncDir { dir: DirSlot },
    RenameNoReplace { src_dir: DirSlot, src_name: NameSlot, dst_dir: DirSlot, dst_name: NameSlot },
    RenameReplace { src_dir: DirSlot, src_name: NameSlot, dst_dir: DirSlot, dst_name: NameSlot },
    Exchange { dir: DirSlot, first: NameSlot, second: NameSlot },
    Unlink { dir: DirSlot, name: NameSlot },
    RemoveTree { dir: DirSlot, name: NameSlot },
}

pub enum WellFormedError {
    /// A publish/rename/exchange exposes an entry whose content or sealed mode is not yet synced.
    UnsyncedPublish { op_index: usize },
    /// A directory is moved across parent directories while sealed read-only (D-0049).
    CrossParentReadOnlyMove { op_index: usize },
    /// An `Unlink`/`RemoveTree` runs before its `private/` archive, displaced record, or `staging/` barrier is durable (DEP-18, DEP-19).
    UnprotectedDelete { op_index: usize },
}

pub fn check_barriers(ops: &[Op], published_roots: &[DirSlot]) -> Result<(), WellFormedError>;
```

Ring 0 also provides pure plan compilers (`publish_batch_plan`, `conda_prefix_plan`, `capture_turn_plan`, `repair_exchange_plan`, `sweep_retire_plan`) that emit `Vec<Op>` programs directly.

**Lean 4 operational semantics & theorems (`proofs/Model/FsSemantics.lean` + `proofs/Kernel/FsPlan.lean`):**
- **Operational crash/power-loss world**: `(volatile_tree, durable_tree, pending_bag)` mirroring `MemFs` S1/S2/S3 under host assumptions A1–A5. A process kill halts execution and preserves `volatile_tree`; a power loss applies an arbitrary subset of `pending_bag` to `durable_tree`.
- **`check_barriers_total`** and **`*_plan_well_formed`** (`Tauten.Total` + structural soundness): every Ring 0 plan compiler is total and always passes `check_barriers`.
- **`well_formed_never_exposes_partial`**: for *every* `ops` accepted by `check_barriers`, after *every* prefix of execution and *every* power-loss writeback subset, every object reachable under `published_roots` is either absent or has complete, synced content and sealed permissions (subsumes `PublicationBatch.tla`'s `CompleteOrAbsent` & `PublishedBeforeReference`, `Prefix.plan_spec`, and `Admission.decide_spec`).
- **`well_formed_preserves_durable_records`**: no `Unlink` or `RemoveTree` of a displaced temporary or retired store object can survive power loss unless its corresponding `private/` archive, displaced root/receipt, or `staging/` rename barrier is already in `durable_tree` (subsumes `Capture.step_authority` / `DEP-27` and `DEP-18`/`DEP-19`).

**Mutants (`proofs/mutants.py`):**
- Omit `SyncFile`/`SyncFiles` requirement before `RenameNoReplace` into a published root (killed by `well_formed_never_exposes_partial`).
- Omit `Close` (`SetDirMode(0o555)` + `SyncDir`) on an already-named concurrent hit in `publish_batch_plan` before the root barrier (killed by `publish_batch_plan_well_formed` / `well_formed_never_exposes_partial`).
- Permit `Unlink` before parent/record `SyncDir` (killed by `well_formed_preserves_durable_records`).

### 3. Live-Root Repair & Equal-Manifest Restore (`#790`, `#575`, `#489`)

```rust
pub enum RepairDisposition {
    /// Protected displaced original (`private/` / `roots/displaced/`): never retired.
    KeepTheirs,
    /// Named by a live process root (`roots/processes/ID` flock held): report & defer (`#790`).
    DeferHeldRoot,
    /// Verified replacement tree sealed with matching digest: atomic exchange via `fs_plan` (`STORE-15`).
    ExchangeVerified,
    /// Replacement unavailable or wrong digest: report failure, leave corrupt tree untouched or fail closed.
    CannotExchange(ExchangeRefusal),
    /// Unleased, non-displaced, non-deployed corrupt object: retire via `fs_plan::sweep_retire_plan`.
    Retire,
}
```

**Obligations:**
- **Lean 4 (`proofs/Kernel/Repair.lean`)**: `repair_never_retires_protected` proves `Retire` is never returned when an object is in `theirs`, `deployed`, or `leased` (live process roots), and `ExchangeVerified` holds iff ` candidate == Some(d) && expected.same(&d)` (`STORE-15`, `STORE-22`, `ENV-4`). Equal-manifest stage decision (`deploy::settle` / stage admission, `#575`) proves `Repair` is selected whenever `missing_current_objects` is non-empty, allowing `Kept::Deployed` to be deleted.
- **TLC (`models/Launch.tla`)**: adds `Repair` under exclusive `(lifecycle, store)` lock order probing `pinned`; `NoUseAfterFree` holds across concurrent `run`/`shell`/`sync`/`apply`/`gc`/`repair`, and mutant `models/mutants/repair_ignores_root.cfg` is rejected.

## Clean Rings 0–4 + Wiring architecture

Every ring has one unmistakable role, dependencies point strictly inward (`gripsack-cli` never names `gripsack-host`, D-0022), and every feature lowers through the same proved funnels:

```text
Ring 4 (gripsack-cli)      clap grammar, command orchestration, Output streams, diagnostic rendering
         │
         ▼
Ring 1 (gripsack-manifest) TOML/lock syntax & codecs, ID interning, pure lowering ──► Ring 0::overlay
         │                                                                             Ring 0::env_admit
         ▼
Ring 2 (gripsack-engine)   Capability ports, MemFs, bounded format readers (unpack, elf, relocate),
         │                 thin drivers + ONE shared fs_exec interpreter ───────────► Ring 0::fs_plan
         │                                                                             Ring 0::converge
         ▼                                                                             Ring 0::retention
Ring 3 (gripsack-host)     RealFs (*at + renameat2), RealNet (rustls), FlockLocks, RealSpawn/PinnedHelper
         ▲
         │
Wiring (gripsack)          `main`: snapshots Host/NetEnv once, builds Ring 3 adapters, calls Ring 4
```

| Ring | Crate | Owns after 1.2 consolidation | Never owns |
|---|---|---|---|
| **0** | `gripsack-kernel` | **Calculi core:** `overlay`, `fs_plan`, `deploy` + reactive `converge`.<br>**Orthogonal domain algebras:** `select` + `tree` + `glob` (`#510`), `lock` + `version`, `mirror`, `retention` + `repair` (`#790`), `block` (K5 splice), `generation` + `publication` (monotonic floor), `env_admit` + `discover` (`#511`), `cooldown`, `script_notice`, `ids`. | Any I/O, strings, floats, `dyn`, `unsafe`, third-party crates, dead 0.63 types, or redundant single-call wrappers. |
| **1** | `gripsack-manifest` | `gripsack.toml` & `gripsack.lock` parsers/writers, span tables, deterministic interning into Ring 0 IDs, lowering to `kernel::overlay` & `kernel::env_admit`, projecting Ring 0 refusals to spanned `Diagnostic`s. | Capability ports (`MAN-1`), imperative layer folds, ad-hoc case-folding or path-overlap loops. |
| **2** | `gripsack-engine` | Port traits & `MemFs` crash explorer; bounded untrusted byte readers (`fetch/unpack`, `fetch/elf`, `fetch/conda/relocate`); thin drivers that gather port facts, call Ring 0, and run `fs_plan::Program` via **one `engine::fs_exec` interpreter**. | Policy `if` branches, bespoke staging/sync/rename loops, `std::fs`/`net`/`process`/`env`/clocks, or `unsafe`. |
| **3** | `gripsack-host` | Capability-confined Linux x86_64 adapters: `RealFs` (`*at` FDs), `RealNet` (`rustls` + per-hop token gate), `FlockLocks` (inherited root FDs), `RealSpawn`/`PinnedHelper` (`memfd` + `execve`), `MonotonicClock`/`OperationBudget`. | Any product policy, manifest knowledge, or ambient path traversal outside held directory FDs. |
| **4** | `gripsack-cli` | `clap` CLI types, one function per subcommand over port capabilities, `Output` discipline, `annotate-snippets` & JSON rendering, exit-code mapping. | `gripsack-host` imports, direct I/O, or domain decisions. |
| **Wiring** | `gripsack` | `main.rs`: one-time `host_facts()` / `NetEnv` snapshot, adapter construction, and handoff to `gripsack-cli`. | Business logic or decision branching. |

### How every module and pending feature folds through the unified core

| Existing / pending logic | Current location | Unified 1.2 path |
|---|---|---|
| Environment `[env]`, hooks, mirrors layer fold (`MACH-1..3`) | `kernel::layer` + `manifest::layers` | Lowered as `EntryKind::Scalar` claims into `kernel::overlay` (`layer.rs` deleted in `#842`). |
| Multi-part `url:` tree assembly (`TREE-6..8`) | `kernel::parts` + `engine::fetch::parts` | Lowered as `EntryKind::Part` claims into `kernel::overlay` (`parts.rs` deleted in `#842`). |
| `home/`, `home.NAME/`, `[files]`, `bin` composition & `E0128`/`E0129` | `manifest::home` (1,143 LoC) | Lowered as `TreeLeaf` / `FileRule` claims into `kernel::overlay` (`#840`). |
| Environment command clashes (`#511`, `ENV-2`) | `manifest::resolve` (472 LoC) | Lowered as `EntryKind::Command` claims into `kernel::overlay` (`#840`). |
| Whole-directory links overlap refusal (`#612` / `#738`, milestone `1.4`) | Planned in `deploy` / `home` | Lowered directly as `EntryKind::FileRule { whole_dir: true }` into `kernel::overlay`—ancestor/descendant clash falls out of `overlay_prefix_free` with zero new overlap loops. |
| Home object reuse & batch publication (`#649`, `#650`, `#646`) | `kernel::admission` + `store/object.rs` + `deploy/stage.rs` + `PublicationBatch.tla` | `fs_plan::publish_batch_plan` + `FsSemantics.lean` + `engine::fs_exec` (`admission.rs` & `PublicationBatch.tla` deleted in `#842`). |
| Conda prefix hard-link/relocate sealing (`D-0099`) | `kernel::prefix` + `fetch/conda/prefix.rs` | `fs_plan::conda_prefix_plan` (`Admitted = false` in production) + `engine::fs_exec` (`prefix.rs` deleted in `#842`). |
| Live `$HOME` convergence & directory capture (`T1..T7`, `DEP-27`) | `kernel::converge`, `kernel::capture`, `deploy/interpret.rs`, `Lifecycle.tla` | `converge::step` stays reactive sans-IO (`#504`, `#490` `Tauten.Machine`, deleting `Lifecycle.tla`); each turn's write/capture/receipt actions emit `fs_plan::Op`s run by `engine::fs_exec` (`capture.rs` deleted in `#842`). |
| Live-root `doctor --repair` & missing-object `apply` restore (`#790`, `#575`, `#489`) | `kernel::repair` + `store/verify.rs` (`Kept::Deployed`) + `deploy/stage.rs` | Unified Ring 0 `repair` disposition (respecting live process roots) + `deploy::settle` missing-object repair + `fs_plan::repair_exchange_plan` / `sweep_retire_plan`; `Kept::Deployed` deleted. |
| Two-phase store/env retirement (`GC-1..5`) | `gc/sweep.rs` | `fs_plan::sweep_retire_plan` + `engine::fs_exec`. |

### Architectural resolutions (formerly open questions)

1. **Unconditional barriers only in `fs_plan` (`D-0099` / `#658`):** `fs_plan` enforces unconditional S1/S2 file-and-directory barriers in production (`Admitted = false`). No conditional ext4 mount-reuse op enters Ring 0 unless `#658` passes independent review under its own RFC; unused production scaffolding is pruned in `#842`.
2. **Reactive `converge::step` over linear `fs_plan` turn programs:** `converge::step` must branch dynamically on live `$HOME` observations (concurrent user edits, `ENOENT`/`EEXIST` races), so it stays a reactive `Tauten.Machine` step function (`#490`), while each effectful step (`Capture`, `Create`, `Exchange`, `Keep`, `Splice`, `Sync`, `ClearPending`) lowers to a linear `fs_plan::Program` executed by `engine::fs_exec`.

## Ordered execution plan in Milestone `1.2` (no splits across releases)

Every phase lands inside Milestone **`1.2: Ring 0 calculi core & proved foundation`** (`#48`) before additive feature milestones (`1.3`–`1.6`) begin:

### Phase 1 — Proof-gate velocity & 0.63 dead-code purge (`#810` → `#823`)
1. **`#810` (Port `writfold` proof-speedup architecture):**
   - Port `proofs/split.py` (`writfold` `3b49ee6f`, `#362`, `#388`, `#402`): split `proofs/Extracted/GripsackKernel.lean` into one deterministic, source-ordered Lean module per Rust module (plus per-module `<Module>/Types.lean` and shared `Types.lean` for colliding discriminant names), checked byte-for-byte on every extraction; narrow `proofs/Kernel/**/*.lean` imports; run each mutant from a copy of the passing `.lake` build so Lake rebuilds only the mutant's import cone.
   - Port `writfold` `b0cbbaa09` & `8bc890d81` into Gripsack's proof/release scripts: never force a redundant 40-minute `--full` mutant run when `crates/gripsack-kernel`, `proofs/`, and gate inputs are byte-identical to the last `--level full` record, and avoid duplicate whole-workspace `cargo tauten check` runs when `proofs/claims.json` is already fresh on `HEAD`.
2. **`#823` (Purge dead 0.63 kernel code, theorems, and mutants):**
   - Delete `selection.rs`, `ids::TxId`, `publication::{Commit, CommitFacts, CommitRefusal, decide_commit, vacuous, admit_publication}`, and `block::{decide_block, intact, …}` plus their 8 unused theorems and 7 mutants via D-0095 `[[amend]]` retirements.

### Phase 2 — Closed Lean deployment machine & glob specification (`#504` → `#490` → `#510`)
3. **`#504`:** Land `converge` termination (`run_halts`) and no-skip (`step_visits_each`) theorems and the two-theorem `converge-skips-a-destination` mutant.
4. **`#490`:** Prove closed deployment invariants `T1`–`T7` in `proofs/Model/` over `Tauten.Machine` with crash restarts and user edits; link `MemFs` trace replay (`DEP-8`); **delete `models/Lifecycle.tla`** in the same PR.
5. **`#510`:** Prove `glob::matches` equal to its inductive specification (`SEL-10` from `test` to `lean`).

### Phase 3 — Unified Ring 0 Calculi Core & live-root repair (`#840` → `#843` → `#790` / `#575` / `#489`)
6. **`#840` (`kernel::overlay` + Ring 1 lowering + `#511`):** Land `kernel::overlay` with its five Lean theorems and mutants, lower `gripsack-manifest::home` and `resolve` onto `overlay`, and complete `#511` (`ENV-2` command clash via `overlay`, `env_admit::admits`, `discover::choose` `CLI-5`).
7. **`#843` (`kernel::fs_plan` + `proofs/Model/FsSemantics.lean` + `engine::fs_exec`):** Land `fs_plan` bytecode, `check_barriers`, Ring 0 plan compilers, `FsSemantics.lean` crash/power-loss theorems, and the single Ring 2 `engine::fs_exec` interpreter lowering `store/object`, `deploy/stage`, `deploy/interpret`, `fetch/conda/prefix`, and `gc/sweep`.
8. **`#790` → `#575` → `#489` (Live-root repair & restore on `fs_plan`):** Land live-root-aware `RepairDisposition` in Ring 0 + `Launch.tla` `Repair` action + inherited-FD e2e (`#790`), equal-manifest missing-object `apply` restore removing `Kept::Deployed` (`#575`), and scoped per-object repair diagnostics (`#489`) over `engine::fs_exec`.

### Phase 4 — Full-codebase deep clean & dead-code elimination (`#842`)
9. **`#842` (Workspace-wide purge across all 6 crates, `proofs/`, `models/`, `e2e/`):**
   - Delete all superseded Ring 0 modules (`layer.rs`, `parts.rs`, `prefix.rs`, `admission.rs`, `capture.rs`, `repair.rs`) and their retired Lean files/mutants via D-0095 `[[amend]]` entries pointing to `Overlay` and `FsPlan`.
   - Delete `models/PublicationBatch.tla` (and confirm `Lifecycle.tla` is gone).
   - Purge legacy 0.63/1.0/1.1 compatibility shims, dead Ring 1/2 helpers, and `tauten-baseline.json` allowances across all six crates; reset `e2e/test_old_reader.py` to the clean 1.2 baseline where state records simplify; verify `docs/spec/pending.txt` is empty.

### Phase 5 — Verification boundary hardening & full Tauten workspace gate (`#825` → `#546` → `#804`)
10. **`#825` ([Verification boundaries RFC](2026-12-27-verification-boundaries.md)):** Land Ring 2 binary-parser fuzz targets / surgical Kani boundary harnesses (`fetch/elf`, `conda/relocate`, capability/precondition boundaries).
11. **`#546`:** Bring `gripsack-kernel`, `gripsack-engine`, `gripsack-host`, and `gripsack-fuzz` under the **full** `cargo tauten check` profile with zero baseline entries, alongside `gripsack-manifest`, `gripsack-cli`, and `gripsack`.
12. **`#804`:** Adopt the digest-pinned Tauten 0.11.0 unified toolchain image when upstream tags 0.11.0.

## Alternatives

1. **Defer Ring 0 consolidation until after additive releases (`1.3`–`1.5`) or split it across releases.** Rejected by the owner (2026-12-27): shipping generalized hook inputs, whole-directory links, and authoring commands *before* `overlay` and `fs_plan` would force every additive feature to write throwaway imperative Ring 1/2 code and compatibility migrations twice.
2. **Preserve 1.0/1.1 internal state shims and deprecated Ring 0 wrapper modules.** Rejected by the owner (2026-12-27): keeping dead wrappers inflates the Aeneas extraction, Tauten findings, and cognitive load directly against the survival rule in `AGENTS.md`.
3. **Add a general-purpose evaluation calculus to `gripsack.toml`.** Rejected: `gripsack.toml` remains static declarative data.

## Decision log

- **2026-12-27 (Draft filed):** Initial draft filed on `#826` following the 1.1.4 architecture review, tentatively sequenced in `Later` after `#490`, `#511`, and `#823`.
- **2026-12-27 (Accepted & scheduled as Priority 1 in Milestone `1.2`):** Accepted by owner (`tknawara`). Scheduled immediately in Milestone `1.2: Ring 0 calculi core & proved foundation` (`#48`) ahead of all additive feature releases, with no splitting across releases. Owner explicitly authorized breaking legacy/internal compatibility wherever it yields a cleaner Rings 0–4 architecture and directed an explicit full-codebase deep-clean and dead-code purge (`#842`) across all six crates once lowering lands.
