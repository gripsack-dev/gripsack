---
rfc: "2026-12-31-observation-execution-and-leases"
title: "Typed Observation Plane, Reified Preview Dualism, Ephemeral Execution, and Unified Lease/Unit Lifecycle"
status: accepted
implementation: not-started
authors:
  - tarek
created: 2026-12-31
updated: 2026-12-31
issue: https://github.com/gripsack-dev/gripsack/issues/951
milestone: "2.0-M4: Typed Observation Plane & Collet B2 Pipelines"
supersedes: []
superseded_by: []
blocked_on: []
---

# RFC: Typed Observation Plane, Reified Preview Dualism, Ephemeral Execution, and Unified Lease/Unit Lifecycle

- **Tracking issues:**
  - `2.0-M4`: [#951](https://github.com/gripsack-dev/gripsack/issues/951) (`M4.1`), [#952](https://github.com/gripsack-dev/gripsack/issues/952) (`M4.2`), [#953](https://github.com/gripsack-dev/gripsack/issues/953) (`M4.3`)
  - `2.0-M5`: [#954](https://github.com/gripsack-dev/gripsack/issues/954) (`M5.1`), [#955](https://github.com/gripsack-dev/gripsack/issues/955) (`M5.2`), [#956](https://github.com/gripsack-dev/gripsack/issues/956) (`M5.3`)
- **Companion RFCs:** [Master Model & Completeness Basis](2026-12-31-model-and-completeness-basis.md), [Monoidal Layers & Spec-Addressed Lock](2026-12-31-monoidal-layers-and-spec-lock.md), [Generalized File Lenses](2026-12-31-generalized-file-lenses.md)
- **Axioms realized:** **A3** (Execution Faithfulness), **A6** (CALM Lease Safety & Lease CRUD), **A7** (Reified Preview Dualism & Collet $\mathcal{B}_2$ $k \le 3$ Completeness)

## Summary and motivation

Even with clean layer composition (`2.0-M2`) and a 6-mode constant-complement home lens (`2.0-M3`), Gripsack 1.7.4 still fails daily workstation workflows across three operational planes:

1. **Unclosed Observation & Preview Plane:** `grip plan` produces a preview that nothing consumes (`apply` can silently execute a different plan if files changed in between, #924); there is no `UnifiedPatch` diff across generations or live files for Collet's `seam`; `--json` emits single-object array envelopes that force `jq` glue ($k = 4 > 3$); diagnostics lack `collet.loc.v1` location streams; `self-update` bypasses diagnostics, `--json`, and mirrors (#934); and `doctor --repair` tells users to edit `$GRIPSACK_HOME` by hand (#927).
2. **Rigid Execution Context:** `-e` accepts only one environment name; running an ad-hoc tool (`--with`) requires editing `gripsack.toml`; there is no strict `--pure` execution mode; and tools cannot declare structured `runtime_contract` env exports (e.g., `CONDA_PREFIX`).
3. **Broken Memory CRUD & Opaque Hooks:** Displaced files can never be restored or dropped (#928), `roots/environments/` has no CLI creator or deleter (#929), generations cannot be pinned or traced to a git commit (#930), CMake/LSP build dirs lose their toolchain on lock update (#689), and `[hooks]` smuggle irreversible side effects into rollback without a command to re-run one hook (#933).

This RFC completes the observation, execution, lease, and lifecycle planes so every non-rebuildable memory has full CRUD and every workflow composes with Collet $\mathcal{B}_2$ in $k \le 3$ stages.

## Observable behaviour

### 1. `grip diff`, `plan` alias, and `apply --expect DIGEST` (`M4.1`, #951)

```sh
# Review live vs target changes directly in Collet seam (k = 2)
grip diff --patch | seam

# Compare two retained generations directly in seam (k = 2)
grip diff gen:12 gen:15 --patch | seam

# Reified preview dualism: apply ONLY the exact reviewed plan
DIGEST=$(grip diff --jsonl | tail -n1 | ...) # or `grip diff --digest`
grip apply --expect "$DIGEST"
```

- `grip diff [A] [B] [--patch | --jsonl | --json | --check]` unifies `live`, `target`/`ENV`, `gen:N`, and `lock`. `grip plan` stays as a permanent ergonomic alias delegating to the same engine driver.
- `plan_digest` hashes both the target generation manifest AND the observed pre-state of every touched destination. `grip apply --expect DIGEST` recomputes it under the exclusive lifecycle lock and refuses atomically (`E0519`) on any mismatch before writing a byte.

### 2. Provenance `grip why` & uniform schema-locked `--jsonl` (`M4.2`, #952)

```sh
# Jump straight from check diagnostics or provenance to exact gripsack.toml:line:col (k = 3, C2)
grip check --jsonl | seam --lens=loc --locate=nul | __collet_edit_loc
grip why ~/.bashrc --jsonl | seam --lens=loc --locate=nul | __collet_edit_loc

# Interactive drifted-file selection without jq (k = 3, C1)
grip status --jsonl | stride pick --jsonl --show destination,action | ...
```

- `grip why <PATH | --cmd NAME | --var NAME | --store DIGEST> [--jsonl | --json]` runs strictly over `FsRead` + `Host` (zero writes, zero network) and returns the exact winning layer, source file + `(line, col)`, mode, `origin` $k_0$, and holding lease roots.
- Every reporting command (`check`, `diff`/`plan`, `status`, `update --check`, `generations`, `doctor`, `env`, `why`, `lease list`) supports `--jsonl` emitting one schema-locked (`#[tauten::persisted]`, `TAU-P001`) record per line (`Rec<s>`), never an array envelope.

### 3. Self-contained `doctor --repair` & harmonized `self-update` (`M4.3`, #953)

- `grip doctor --repair` atomically quarantines unreadable generation manifests (`E0602`) and roots (`E0603`) into `quarantine/` and **conservatively blocks `gc` from deleting unreferenced `private/` objects** until the user explicitly inspects/drops the quarantine lease (`grip lease drop`), eliminating all manual `$GRIPSACK_HOME` edits (Assumption A5 preserved!).
- `grip self-update` returns `Result<Outcome, Report>` with proper diagnostic codes, supports `--json` and `--jsonl`, and routes through the current home generation's mirrors.

### 4. Multi-layer `-e L1,L2`, ephemeral `--with`, `--pure`, and `runtime_contract` (`M5.1`, #954)

```sh
# Compose multiple layers associatively in one command
grip run -e work,cuda --pure -- python3 train.py

# Ephemeral tool injection without touching gripsack.toml or gripsack.lock (k = 1)
grip run --with github:sharkdp/hyperfine -- hyperfine 'grip status'
```

- `-e L1,L2,...` and `grip apply L1,L2,...` construct an **anonymous synthetic environment with `extends = ["L1", "L2", ...]`** and evaluate it via a **single topological pass of `layer_dag::linearize`** so every shared ancestor layer `B` (`B <- L1, B <- L2`) is applied **at most once**, before both `L1` and `L2` (never `default ▷ linearize(L1) ▷ linearize(L2)`, which would re-apply `B` after `L1`, undoing `L1`'s overrides/masks and duplicating `B`'s `prepend` entries — verified in `models/relational/GripsackModel.als` `DiamondLayerLinearizedOnce` and calibrated by `m16`/`m17` in `models/relational/calibrate.py`).
- `--with SPEC...` creates an anonymous top layer in memory extending the selected environment list, fetches into `store/` under a process lease, and leaves workspace files untouched.
- `--pure` strips ambient caller `PATH`/environment variables except declared `[env]`, declarative tool `runtime_contract` exports (e.g. `CONDA_PREFIX` when declared), and explicit fixed host pass-throughs (`TERM`, `LANG`, `HOME`), implying `--declared` (note: `--pure` isolates environment variables, not OS filesystem/network namespaces).
- `grip env --jsonl` reports explicit `purity: "hermetic" | "live_editable" | "impure_host"`.

### 5. Unified Typed Lease Graph CRUD (`grip lease`) & generation provenance (`M5.2`, #955)

```sh
grip lease list [--kind gen|proc|project|pin|displaced] --jsonl
grip lease pin gen:12 --note "known-good before LLVM 20 upgrade"
grip lease pin --build-dir ./build --note "CMake/clangd cache"
grip lease restore <DISPLACED_ID>    # restores exact bytes + all 12 permission bits; refuses if occupied
grip lease drop <LEASE_ID>           # explicit authorized release; never a side effect
```

- Explicit GC root sum type: $\mathcal{R} = \mathcal{R}_{\text{gen}} \sqcup \mathcal{R}_{\text{proc}} \sqcup \mathcal{R}_{\text{project}} \sqcup \mathcal{R}_{\text{pin}} \sqcup \mathcal{R}_{\text{displaced}}$.
- Generations optionally record non-comparing workspace git commit SHA + `dirty` flag (excluded from `deploy::same`), shown in `grip generations` and `grip why`.

### 6. Reversible Units (`up`/`down`/`status`) vs Explicit One-Way Triggers (`M5.3`, #956)

```toml
[units.dconf-theme]
up     = "units/theme-up.sh"
down   = "units/theme-down.sh"
inputs = ["home/.config/theme.toml"]

[triggers.font-cache]
run      = "hooks/fc-cache.sh"
one_way  = true
inputs   = ["~/.local/share/fonts/**"]
```

- `[units.NAME]` runs `up` on enter/input-change and `down` symmetrically on leave/rollback.
- `[triggers.NAME]` (and backward-compatible `[hooks.NAME]`) are explicitly tagged `one_way: true` in `diff`/`status` so rollback non-reversibility is never hidden.
- `grip apply --unit NAME` / `grip apply --hook NAME` re-runs a single unit/trigger explicitly without editing `$GRIPSACK_HOME/hooks/NAME`.

## Proof obligations

| Module / Model | Function / Spec | Proof / Check | Calibrating Mutant |
|---|---|---|---|
| `gripsack-kernel::deploy` | `expect_matches` | Lean: `expect_mismatch_refuses` | Ignoring live-state digest in `expect_matches` breaks theorem |
| `gripsack-kernel::repair` | `repair_plan` | Lean: `quarantine_blocks_private_gc_until_cleared`, `current_generation_quarantine_safe` | Allowing `gc` to sweep `private/` while quarantine is non-empty breaks theorem |
| `gripsack-kernel::retention` | `plan` over unified `Lease` sum type | Lean: `pinned_generation_never_pruned`, `pinned_env_never_collected`, `displaced_lease_protected_until_dropped`, `plan_deletes_nothing_live` | Dropping `Pin` or `Displaced` lease from live roots breaks `plan_deletes_nothing_live` |
| `models/Launch.tla` | Concurrent `lease pin`/`drop`/`restore` vs `gc` & `run` | TLC: `NoUseAfterFree`, `NoWaitCycle` | `models/mutants/Launch-gc-ignores-pin-lease.cfg` must FAIL |

## Design and boundaries

- **Ring 0 (`gripsack-kernel`):** `deploy::expect_matches`, extended `repair.rs`, extended `retention.rs` over unified `Lease` sum type.
- **Ring 1 (`gripsack-manifest`):** multi-layer `Selector`, `[units]`/`[triggers]` lowering, `runtime_contract` lock fields.
- **Ring 2 (`gripsack-engine`):** unified `diff` driver, unified `why` provenance engine, unified `leases` inventory & CRUD, unified `units` runner, mirrored `update` returning `Report`.
- **Ring 4 (`gripsack-cli`):** schema-locked `--jsonl` records (`#[tauten::persisted]`, `tauten-persisted.lock`, `effects = []` preserved).
- **Retire / Delete in same milestone PRs:**
  - `M4.1`: Collapse standalone `commands/deploy/plan*.rs` into unified `diff` driver (`plan` delegates directly).
  - `M4.2`: Delete bespoke `commands/state/owner.rs` ownership logic (`status PATH` delegates directly to `why`).
  - `M4.3`: Delete non-`Report` `self-update` error path & `unbuilt("self-update")`; delete manual state-dir edit help strings in `E0602`/`E0603`.
  - `M5.1`: Replace single `Option<EnvName>` selectors in `layers.rs` and `cli.rs` with `Vec<EnvName>` (no dual single/multi paths).
  - `M5.2`: Delete orphan `roots/environments/` code (`gc/inventory.rs`), specs, and `models/mutants/Launch-gc-ignores-env-root.cfg`; delete manual-copy `private/DIGEST/NAME` advice in `W0512`.
  - `M5.3`: Unify `deploy/hooks.rs` into single `units.rs` runner; delete any manual `hooks/NAME` deletion advice.

## Compatibility and reversibility

- Existing `--json` envelopes remain intact alongside new `--jsonl` streaming records.
- `grip plan` stays as an alias for `grip diff`; `[hooks.NAME]` stays as an alias for one-way `[triggers.NAME]`.
- `roots/environments/` had zero CLI writers (#929); retiring it into `grip lease pin` is clean and lossless.

## Alternatives

1. **Require `jq` in user scripts instead of adding `--jsonl`:** Rejected — violates Collet $\mathcal{B}_2$ $k \le 3$ closure and Zero-Scraping C1/C2.
2. **Keep `[hooks]` opaque without `[units]`:** Rejected — hides irreversible side effects inside a system whose central promise is exact rollback.

## Evidence and rollout

- Delivered across `2.0-M4` ([#951](https://github.com/gripsack-dev/gripsack/issues/951)–[#953](https://github.com/gripsack-dev/gripsack/issues/953)) and `2.0-M5` ([#954](https://github.com/gripsack-dev/gripsack/issues/954)–[#956](https://github.com/gripsack-dev/gripsack/issues/956)), followed by the closing coherence sweep [#957](https://github.com/gripsack-dev/gripsack/issues/957).
- Closes basis tasks `G18`–`G28` in `docs/basis/tasks.toml`, bringing `tests/basis.rs` to **28 / 28**.

## Unresolved questions

None.

## Decision log

- **2026-12-31 (Accepted):** Owner accepted the typed observation plane, Collet $\mathcal{B}_2$ `--jsonl` / `collet.loc.v1` integration, ephemeral execution, unified Lease CRUD, and Reversible Units vs Triggers split.
