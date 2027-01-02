# Step 3–5 Blueprint: `froe` Gate, Step-4 Verification, and `tauten` 3.0 Migration

This document specifies the mechanical boundary gate (Step 3), the clean verification stack (Step 4: small relational Alloy + `assay`, plus executable Rust world `W1`–`W10` emitting `--facts`), and the Ring-0 / K1–K4 `tauten` 3.0 migration plan (Step 5) for `gripsack`.

---

## 1. Step 3: `froe` Target Manifests & Verified Gate Output

The de-bloated target splits Gripsack along its real crash-transaction and authority-boundary grain into two companion manifests:

1. **[`froe.target.toml`](froe.target.toml) (`gripsack`, `authority_boundary = "user-home-generations"`):**
   - Owns the single connected durable crash component `[generation_store, home_targets]`.
   - Reclassifies rebuildable caches (`content_store`, `prepared_envs`) as `ephemeral`.
   - Treats Git-backed workspace files (`manifest`, `lockfile`) and `upstream_network` as `external`.
   - Ejects `self-update`/`grip_binary`, drops derivable `shell` and satellite `hook`, removes write-dead `env_pins`, and emits `collet.loc.v1` JSONL alongside `gripsack.plan.v1` and `gripsack.status.v1`.
2. **[`froe.workspace.target.toml`](froe.workspace.target.toml) (`gripsack-workspace`, `authority_boundary = "workspace-lock"`):**
   - Owns the single Git-backed durable store `[lockfile]` (`gripsack.lock`), folding `update` into `lock --update` and emitting `collet.loc.v1` from `check`.
   - Pure manifest authoring helpers (`init`, `add`, `remove`, `adopt`) edit Git-tracked `gripsack.toml` (where Git provides undo/history) and share no crash window with `$HOME` generations.

### Recorded `froe check` and `froe seam` Verification Output

Executed with `froe` (zero errors across all three gates; zero cut-vertex hubs under `--strict-hubs`):

```text
$ froe check --strict-hubs docs/reset-2027/froe.target.toml --facts models/reset-2027/froe-facts.jsonl
froe check  gripsack  [PASS]
  GATE    VERDICT  SUMMARY
  cleave  PASS     1 components (facts verified)
  basis   PASS     11 primitives (0 transition, 11 name-only)
exit: 0

$ froe check --strict-hubs docs/reset-2027/froe.workspace.target.toml
froe check  gripsack-workspace  [PASS]
  GATE    VERDICT  SUMMARY
  cleave  PASS     1 components (declared, 0 multi-store without --facts)
  basis   PASS     2 primitives (0 transition, 2 name-only)
exit: 0

$ froe seam docs/reset-2027/froe.target.toml docs/reset-2027/froe.workspace.target.toml
froe seam  (2 tools)  [PASS]
exit: 0
```

> **Discharged `FROE-F004` warnings:** `models/reset-2027/froe-facts.jsonl` is derived strictly from real intercepted `std::fs` operations in `models/reset-2027/rust-world` (`traced_fs_emits_froe_facts_and_discharges_all_warnings`), verifying both multi-store atomic verbs (`rollback`, `release`) and all 7 mutators with **0 errors and 0 warnings**.

---

## 2. Step 4A: Small Relational Alloy + `assay` (`<= 180 LOC`)

### Relationship to Open Pull Request `#990` (`fix/alloy-foundations`)

Open pull request `#990` (`fix/alloy-foundations`) revised `models/relational/GripsackModel.als` and identified real edge cases (`#988`, `#989`). As documented in `#1001`, that model still carries structural limits: `Admitted` requires `Arg not in Committed` (banning unchanged re-apply and blocking post-rollback apply at `2 Gen`), `Platform`/`Pin` is disconnected from `Store`/`Gen` (failing `referee.py` on `PinsMoveOnlyByUpdate`), and temporal crash traces do not belong in a bounded relational model.

**Policy:** Do not edit or close `#990` prematurely. Once `#990` is reviewed or superseded, replace the large temporal relational model with a **pure static/one-step relational specification (`<= 180 LOC`)** checked by `assay` (referee + mutation calibration; zero vacuity flags, zero `conjunct-core-size` flags):

| Module / Slice | Budget | What It Checks (Static / One-Step Relational Only) | Known Defect It Prevents |
|---|---|---|---|
| **A1. Lock -> Store -> Generation Closure** | `~60 LOC` | Every `Pin` on `(Platform, SpecDigest)` resolves to a `StoreDigest` referenced by a `Generation` entry; completing missing pins moves no existing pin; moving a pin updates only the target `(Platform, SpecDigest)` closure. | Fixes disconnected `Platform`/`Pin` (`PinsMoveOnlyByUpdate` referee failure, `#1001`). |
| **A2. Consent & Displacement Ownership (`3 Gen`)** | `~70 LOC` | Models unchanged re-apply separately from switching to a new generation (deleting `Arg not in Committed`); checks `3 Gen` so post-rollback apply is reachable; verifies `Origin` vs. `Displaced` vs. `Live` ownership and consent rules. | Reproduces `#988` / `#989` without vacuity; fixes `2 Gen` rollback blind spot (`#1001`). |
| **A3. GC Lease & Quarantine Reachability** | `~50 LOC` | Computes transitive reachability from `Current`, `Pending`, `Retained`, `ProcessRoot`, `ProjectRoot`, `Displaced`, and `Quarantine` to `Store` and `Private` objects; asserts `gc` deletes no reachable object and preserves all `Private` objects while any `Quarantine` record exists. | Directly guards `#953` (`doctor --repair` quarantine) and `#955` (displaced restore/drop). |

Everything temporal, crash-interleaved, or OS-dependent moves out of Alloy and into the executable Rust world (`W1`–`W10`).

### Shipped Step-4A Artifact & Recorded Run (`models/reset-2027/GripsackReset.als`)

- **Model & Manifest:** [`models/reset-2027/GripsackReset.als`](../../models/reset-2027/GripsackReset.als) (`180 LOC`, zero `env_pins`, zero `grip_binary`) and [`models/reset-2027/GripsackReset.assay.toml`](../../models/reset-2027/GripsackReset.assay.toml) (complete M5 `[[charter]]` and M6 `[[seam]]` mappings).
- **`assay inspect` result:** `commands 9, clauses 82, findings 0` (`exit 0`, planned M1 controls: `33`, M2 mutants: `4`, M3 scenarios: `3`).
- **`alloy-capped exec` result (`exit 0`):**
  - `check LockCompleteMovesNoPin for 4 expect 0` — **`UNSAT`**
  - `check LockUpdateMovesOnlyTarget for 4 expect 0` — **`UNSAT`**
  - `check ReapplyPreservesSettledHome for 4 expect 0` — **`UNSAT`**
  - `check ApplyPreservesUnconsentedAndSavesDisplaced for 4 expect 0` — **`UNSAT`**
  - `check RollbackHonorsConsent for 4 expect 0` — **`UNSAT`**
  - `check GcPreservesReachableAndQuarantinedPrivate for 4 expect 0` — **`UNSAT`**
  - `run ScenarioReapplySameGen for 2 expect 1` — **`SAT`**
  - `run ScenarioPostRollbackThirdGenApply for 3 expect 1` — **`SAT`**
  - `run ScenarioGcQuarantineHoldsPrivate for 2 expect 1` — **`SAT`**

---

## 3. Step 4B: Executable Rust World (`W1`–`W10`) Over `gripsack-engine` Ports

All multi-step crash, concurrency, faithfulness, closure, and idempotence checks run directly over shipped `gripsack-engine` ports (`Fs`, `FsRead`, `Net`, `Spawn`, `Locks`) and `MemFs` — plus replay against the compiled `grip` binary.

| World Harness | Objective / Issues Covered | Concrete Scope Over Shipped Ports & Binary |
|---|---|---|
| **`W1` Single-command crash cuts** | Safety (`4.1`), `#969`, `#980` | Exhaustive write/rename/fsync cut exploration over `MemFs` for `apply`, `rollback`, `release`, `gc`, `doctor --repair`; reproduces `#969` (block over symlink `pending` loop). |
| **`W2` Multi-command power-loss explorer** | Safety (`4.1`), `#994`–`#999` | Explores `"command -> power loss -> any command -> power loss -> any command"` over `MemFs` with separate durable vs. buffered directory/file visibility and two-filesystem mode (`HOME` != `GRIPSACK_HOME`), reproducing `#994`, `#995`, `#996`, `#997`, `#998`, `#999`. |
| **`W3` Real-binary `SIGKILL` replay** | Safety (`4.1`), `#980` | Replays every `W1`/`W2` counterexample and sampled crash trace against the real `grip` binary in throwaway tempdirs (`SIGKILL` at syscall boundaries), verifying recovery reaches a valid state with zero lost user bytes. |
| **`W4` Concurrency & `flock` races** | Safety (`4.1`), `#980` | Exercises second-`grip` lifecycle lock contention (`flock`) and concurrent `run` (`ProcessRoot`) vs. `gc` deletion, verifying serialized transitions and zero deletion of live process roots. |
| **`W5` Controllability matrix** | Controllability (`4.2`), `#979`, `#977`, `#969`, `#953`, `#972` | Table-driven executable check over every refusing diagnostic (`E0501`–`E0603`) outside the permanent list (`E0301`, `E0502`, `E0514`, lost bytes of `E0508`), verifying an enabled `grip` or workspace-edit remedy lowers distance to settled + re-runnable on the real binary. |
| **`W6` Two-world faithfulness diff** | Faithfulness (`4.3`), `#981`, `#974` | Mutates one managed aspect at a time (all 7 slot modes, store object bytes, lockfile pin, hook receipt, displaced record, unrun recovery hook) and asserts the designated observer (`status`, `plan`, `doctor --store`) changes output. |
| **`W7` Closure & `collet.loc.v1` golden seams** | Closure (`4.4`), `#982`, `#952`, `#975`, `#978` | Feeds actual producer outputs (`plan --json`, `status --json`, `check --jsonl`, `adopt`, `release`, `apply --yes --json`) to their declared consumers; verifies stderr is prose-free under `--json` (`#975`), remedy argv arrays execute cleanly (`#978`), and `froe seam --fixtures` passes on `collet.loc.v1` fixtures. |
| **`W8` Property-based idempotence** | Idempotence (`4.5`), `#983` | `proptest` generator over workspaces + `$HOME` states running `apply`, `lock`, `sync`, recovery, and `gc` twice on the real binary and asserting byte-for-byte state equivalence (catching `#805` / `#824` regressions). |
| **`W9` Round-trip laws (preview & exact undo)** | Admitted candidates (`#984`), `#950`, `#988`, `#989` | Property tests verifying (a) `plan` matches `apply` effects on the same world, and (b) `apply -> rollback` and `adopt -> release` restore exact bytes and all 12 mode bits while respecting user rewrites (`#988`, `#989`). |
| **`W10` `froe --facts` emitter** | Step 3–4 bridge (`FROE-F004`) | Emits deterministic `facts.jsonl` (`verb`, `observed_writes`, `observed_atomic_groups`, `evidence`) from `W1`/`W2` `MemFs` traces so `froe check --facts` verifies multi-store atomicity for `apply`, `rollback`, and `release` with zero `FROE-F004` warnings. |

### Shipped Step-4B Design Sketch & Observed Run (`models/reset-2027/rust-world/`)

Standalone Cargo package (`models/reset-2027/rust-world/`, isolated from root `Cargo.toml` and production `crates/`) with an independent `W9` raw-filesystem oracle (`src/oracle.rs`), dual-layer `CrashFs` supporting two-filesystem power loss (`src/crash_fs.rs`), 7 honest `W5` standing negative-control mutants toggled inside `src/engine.rs`, and real Linux `TracedFs` (`src/traced_fs.rs`):

| Test (`tests/world_suite.rs`) | Observed Result (`cargo test --offline --release --jobs 1`) |
|---|---|
| `exhaustive_bfs_multi_cut_crash_and_recovery` | **`ok`** — `states_visited=23`, `transitions_checked=427`, `depth_pruned=0`, `bound_hit=false`, `exhausted=true` (also caught real two-filesystem `save_private` fsync ordering and `#994`/`#996` uncommitted-generation rollback bugs before passing). |
| `proptest_10k_schedules_safety_idempotence_faithfulness_controllability` | **`ok`** — `10,000` randomized multi-file, `3+ Gen`, crash-cut, power-loss, `release`, `gc`, and `doctor_repair` schedules verified against the independent oracle (also caught `#969` in `rollback` and `DEP-20` release-then-rollback consent before passing). |
| `real_sigkill_child_process_replay_recovers_cleanly` | **`ok`** — spawns a real child process, delivers `SIGKILL` mid-switch, and recovers cleanly on real Linux FS with zero lost user bytes. |
| `standing_negative_control_mutants_trip_exact_violations` | **`ok`** — all 7 engine mutants trip their exact named violation (`SkipDisplaceSave` -> `LostUserBytes`, `BlockOverSymlinkLeavesPending` -> `StuckPendingUnrecoverable`, `SkipHomeFsyncBeforeSettle` -> `UnsyncedHomeAfterSettle`, `GcIgnoresQuarantine` -> `LiveOrQuarantinedObjectDeleted`, `OmitTakeOverLocalWarning` -> `MissingEphemeralHostWarning`, `RollbackOverwritesDrift` -> `UnconsentedOverwriteOnRollback`, `UndeclaredSideStoreWrite` -> real `froe` exit `1` with `FROE-F001`). |
| `traced_fs_emits_froe_facts_and_discharges_all_warnings` | **`ok`** — replays all 7 mutators on real Linux FS via `TracedFs`, writes [`models/reset-2027/froe-facts.jsonl`](../../models/reset-2027/froe-facts.jsonl), and verifies `froe check --strict-hubs --facts` exits `0` with `0` errors, `0` warnings, `facts_supplied=true`, and `verified_multi_store_verbs=2`. |

---

## 4. Step 5: `tauten` 3.0 Migration Plan (Ring-0 Kernel + K1–K4 Ratchet)

### Current Empirical Baseline (`gripsack` at `origin/main`)

Measured directly across `crates/`:

| Rule / Criterion (`tauten` 3.0 Ring-0 / Workspace) | Current Baseline | Gap to Close |
|---|---|---|
| `build.rs` files across workspace | **`0`** | Already clean (`0`). |
| Body-changing Cargo `[features]` across `crates/*` | **`0`** | Already clean (`0`). |
| `#[cfg(...)]` inside `crates/gripsack-kernel/src/` | **`0`** | Already clean (`0`). |
| Non-test `#[cfg(...)]` in other crates | `28` (`gripsack` musl allocator `1`; `gripsack-engine` `kani`/`unix` `7`; `gripsack-host` `kani`/`linux` `20`) | Isolate platform `#[cfg]` to narrow Ring-3 `gripsack-host` adapter leaf modules and move `#[cfg(kani)]` harnesses out of production `src/` into a dedicated harness crate. |
| `crates/gripsack-kernel/src/` structure | `36` decision module files + `5` files in `convenience/` | Move `convenience/` out of Ring-0 (`gripsack-kernel`) into Ring-1 (`gripsack-manifest` or `gripsack-types`). |
| `for` loops in `gripsack-kernel/src/` | `1` (`convenience/numbering.rs:238`; **`0`** in decision modules) | Automatically drops to **`0`** once `convenience/` leaves Ring-0. |
| `impl` blocks in `gripsack-kernel/src/` | `131` total (`122` in `convenience/`, **`9`** inherent `impl` blocks in decision modules; **`0`** trait impls outside `convenience/`) | Convert the `9` inherent `impl` blocks (`ids.rs`, `block.rs`, `generation.rs`, `converge.rs`, `deploy.rs`) to plain module-level functions (`fn op(x: &T) -> U`). |
| `&mut` references in decision modules | `57` (outside `convenience/`) | Refactor deciding functions to pure value-returning steps over `while` + `match` + sorted slices (zero `&mut` mutation). |
| `#[derive(...PartialEq...)]` in decision modules | `5` (outside `convenience/`; `22` in `convenience/`) | Replace derived equality in Ring-0 decision types with explicit structural equality functions (`fn eq_*(a: &T, b: &T) -> bool`) where K1 requires it. |

### Phased K1–K4 Adoption Roadmap

1. **Phase K1 — Ring-0 Fragment Normalization (Pure `gripsack-kernel`):**
   - Extract `crates/gripsack-kernel/src/convenience/` (`Display`, `FromStr`, `Ord`, `Hash`, iterator adapters) to Ring-1 (`gripsack-manifest`).
   - Convert the 9 inherent `impl` blocks in `gripsack-kernel` decision modules to plain functions (zero trait-impl methods, zero generic methods).
   - Eliminate all 57 `&mut` parameters in deciding functions in favor of pure `while` + `match` + sorted-slice transitions, and replace the 5 derived `PartialEq` uses in decision modules with explicit comparison helpers.
   - Keep `0` `build.rs`, `0` Cargo features, and `0` `#[cfg]` in `gripsack-kernel/src/`; move `#[cfg(kani)]` blocks out of `gripsack-engine/src/` and `gripsack-host/src/`.
   - Pass `tauten` 3.0 K1 fragment check with zero excluded functions.
2. **Phase K2 — Single Pure Verdict (`tauten-verdict`):**
   - Retire overlapping custom architecture/verdict glue (`scripts/check_architecture.py`, hand-parsed proof text summaries) once `tauten` 3.0 K2 computes the sole green/red verdict from derived obligations and engine records.
3. **Phase K3 — Derived Manifest & Single-Baseline Ratchet (`tauten-ratchet`):**
   - Replace tracked `tauten-persisted.lock` and hand-maintained component tables in `tauten.v2.toml` with `tauten` 3.0's derived `target/tauten/manifest.json` compared against the single main-line baseline, keeping only explicit relaxations and bounds in `tauten.toml`.
4. **Phase K4 — Derived Owed Claims & Verifier (`tauten` 3.0 Laws + World):**
   - Express Ring-0 kernel laws as Rust predicates beside `gripsack-kernel` functions so owed claims are derived directly from compiled functions (eliminating uncalibrated-guard drift `#992` and refactor-brittle Lean scripts `#993`).
   - Retire the duplicated hand-written Lean machine mirror (`proofs/Model/`, `#950`) once `tauten` 3.0's Rust World explorer + replay (`W1`–`W10`) and K4 verifier records cover `T1`–`T7`, `DEP-6`, and exact undo directly over shipped Rust.

---

## 5. Crate & Binary Split Decisions

| Decision | Choice | Rationale |
|---|---|---|
| **CLI binary count** | **Keep single `grip` binary** | Preserves workstation ergonomics (`grip lock`, `grip plan`, `grip apply`, `grip run`, `grip status`) while enforcing strict internal plane separation via two `froe` manifests (`froe.target.toml` + `froe.workspace.target.toml`). |
| **Ejected `self-update`** | **Delete** `crates/gripsack-engine/src/update/` (`engine_update`) and `crates/gripsack-cli/src/commands/self_update.rs` | Removes the disjoint `installed-grip-binary` trust plane (`FROE-C002`, `FROE-B002`) and eliminates external `Latest` wire exemptions in `tauten.v2.toml`. |
| **Dropped `shell` & extracted `hook`** | **Delete** `shell` CLI subcommand and `hook` CLI subcommand | `shell` is derivable from `run -- $SHELL` (`FROE-B001`); `hook` is a zero-state satellite (`FROE-C003`) published as static shell glue under `docs/shell/`. |
| **Ring-0 / Ring-1 boundary** | **Extract `gripsack-kernel/src/convenience/` into Ring-1** | Immediately strips 122 trait impls, 22 derives, and the sole `for` loop out of Ring-0 (`gripsack-kernel`), unblocking K1 compliance without bloating engine code. |
| **Kani harnesses** | **Move `#[cfg(kani)]` blocks out of production `src/`** | Eliminates conditional compilation in `gripsack-engine/src/` and `gripsack-host/src/` in preparation for `tauten` 3.0 zero-`cfg` rules. |
