---
rfc: "2026-12-31-generalized-file-lenses"
title: "Generalized Partial Constant-Complement File Lenses, Immutable Baseline k0, and Two-Phase Prefix-Tree Switch"
status: accepted
implementation: not-started
authors:
  - tarek
created: 2026-12-31
updated: 2026-12-31
issue: https://github.com/gripsack-dev/gripsack/issues/945
milestone: "2.0-M3: Generalized Partial Lenses & Immutable k0"
supersedes: []
superseded_by: []
blocked_on: []
---

# RFC: Generalized Partial Constant-Complement File Lenses, Immutable Baseline $k_0$, and Two-Phase Prefix-Tree Switch

- **Tracking issues:** [#945](https://github.com/gripsack-dev/gripsack/issues/945) (`M3.1`), [#946](https://github.com/gripsack-dev/gripsack/issues/946) (`M3.2`), [#947](https://github.com/gripsack-dev/gripsack/issues/947) (`M3.3`), [#948](https://github.com/gripsack-dev/gripsack/issues/948) (`M3.4`), [#949](https://github.com/gripsack-dev/gripsack/issues/949) (`M3.5`), [#950](https://github.com/gripsack-dev/gripsack/issues/950) (`M3.6`)
- **Companion RFCs:** [Master Model & Completeness Basis](2026-12-31-model-and-completeness-basis.md), [Monoidal Layers & Spec-Addressed Lock](2026-12-31-monoidal-layers-and-spec-lock.md), [Observation, Execution & Leases](2026-12-31-observation-execution-and-leases.md)
- **Axioms realized:** **A4** (Generalized Constant-Complement Factorization), **A5** (Crash & Concurrent-Edit Conservation)

## Summary and motivation

Our first-principles audit of Gripsack 1.7.4 and Fable's `Home.lean` proved five concrete defects in the home deployment lens:

1. **Double-displacement clobbers the pre-Gripsack baseline $k_0$:** `Entry.displaced` is a single scalar. When a user starts with original file $x$, applies $v_1$, edits the live file to drifted $y$, runs `grip apply --take-over` to $v_2$, and later unmanages/rolls back, `Entry.displaced` holds $y$ (having evicted $x$ to `roots/displaced/`), so unmanaging restores $y$ instead of $x$ — breaking constant-complement `without` invariance! (Proved as counterexample `old_single_carried_clobbers_origin` in [The model in Lean](https://github.com/gripsack-dev/gripsack/wiki/The-model-in-Lean).)
2. **Flat `Path` and `E0518` dead-end:** Switching between a whole-directory link (`whole = true`) and per-leaf entries fails with `E0518` on both `apply` and `rollback`, and removing the last file of a Gripsack-created directory leaves empty directories behind (#540).
3. **Incomplete mode basis:** 1.7.4 only has `link`, `copy`, and `block`. It cannot initialize app-owned state once without perpetual drift (`seed`), cannot declare a `0600` private copy on a fresh machine (#926), cannot manage a subset of keys inside JSON/TOML/INI app configs (`~/.claude/settings.json`, `lazy-lock.json`, `git/config`) without clobbering app-owned keys (`patch`), and cannot reversibly assert path absence (`absent`).
4. **Asymmetric authoring:** `grip adopt` brings a file in (while refusing edited blocks with `E0707`, #931), but nothing performs its inverse (`grip release` / `detach`, #925).
5. **False refinement square:** Fable's §11 refinement square omitted `Consent`, the 2-bit vs 12-bit permission quotient, and prefix-tree paths, making it unprovable against shipped code (#923).

This RFC repairs the lens algebra cleanly and proves the honest refinement square in `proofs/Model/Refinement.lean`.

## Observable behaviour

### 1. Per-destination origin ledger $k_0$ OUTSIDE immutable generations (`M3.1`, #945, #950)

- **Why `origin` cannot live inside immutable generation manifests:** If `origin` were stored inside `generations/N/manifest` while `rollback` moves `current` to an older immutable generation `G1`, then the 4-step sequence `manage(x) in G1 -> unmanage (restores x) -> user edits x to z -> manage again in G3 (origin z) -> rollback(G1) -> unmanage` would read stale `x` from `G1` instead of the user's latest edited origin `z`, making `abs (rollback s) = switch g (abs s)` mathematically false (the sequence is the run `AttackStaleOrigin` in `models/relational/GripsackModel.als`, and `OriginReturns` is the law).
- **Exact `rollback` foreign-file & drift consent rule (`DEP-20`, `reenter.rs`, `origins.rs`):** `grip rollback [N]` has **no `--take-over` flag** (`AttackRollback` and `StrictAndRollbackHonorConsent` in `models/relational/GripsackModel.als`). On an already-managed settled path, `rollback` switches to `N`'s target while preserving `origins[p]`. On a path not managed by `current`, `rollback(N)` may displace **only** the exact preimage `slot.displaced` consented when `N` was originally committed (`DEP-20`, capturing it into `origins[p]`), or adopt an equal-byte pre-existing file (`#921`), or install into `Absent`; any other unconsented foreign file or live drift is not to be overwritten by `rollback`; the code does overwrite one, an origin that the user put back by hand at a managed path, and the model does not (#988) (refusing upfront on `E0518` tree collisions / `E0508` missing store objects, and leaving unconsented leaf drift untouched in `$HOME` as `Action::Drift` without recording ownership in `origins`).
- **Settled design:** $k_0$ (`origin`) lives in a **per-destination origin ledger under `$GRIPSACK_HOME` (`origins/`) outside immutable generations**:
  - Captured **only** on `unmanaged → managed` (including equal-byte adoption, #921),
  - Carried **unchanged** across every `managed → managed` transition — **both** consented `--take-over` over drifted edits **and** `rollback` to older generations while the path remains managed,
  - Cleared **only** on `managed → unmanaged` (restoring $k_0$ to `$HOME`, or archiving $k_0$ to `roots/displaced/` if the live file was modified).
- Any intermediate drifted edit $y$ overwritten by `--take-over` is archived directly to `roots/displaced/` ($R_{\text{displaced}}$) and reported (`W0510`/`W0512`), never overwriting $k_0$.

### 2. Tree-structured two-phase switch, `E0518` collision refusal, & empty directory cleanup (`M3.2`, #946)

- Paths are modeled as a **true filesystem tree** (`Node ::= Absent | File | Link | Dir | Other`; no node can exist strictly below a `File` or `Link`, including `whole = true` symlinks):
  - **Phase 1 (Withdraw / Restore, deepest-first):** removes/restores every path in `from` absent from `to` or changing out of `whole`, then runs non-recursive `rmdir` deepest-first on Gripsack-created directories (`created-dirs`) that are now empty.
  - **Phase 2 (Install / Displace, shallowest-first):** computes decisions against the **post-Phase-1 tree state**. When switching `whole = true` ↔ per-leaf entries over Gripsack-created paths (`origin = None`), Phase 1 empties the subtree so Phase 2 succeeds in **one transaction** without `--take-over`.
  - **When a restored `origin` (or foreign user file) blocks an incoming ancestor/descendant** (e.g., `~/.config/foo` had a pre-Gripsack regular file `x` restored in Phase 1, and `to` manages `~/.config/foo/bar`): default strict `grip apply` and `grip rollback` **refuse cleanly before any write** (retaining `E0518` for genuine live/restored path-tree collisions!), whereas `grip apply --take-over` archives the blocking restored `origin` into `roots/displaced/` and installs `to`. Conversely, if an unmanaged ancestor directory above a `WholeDirMode`/`AbsentMode` path was replaced by a user regular file (or an `AbsentMode` path became a non-empty directory via user writes underneath it), Phase 1 treats the path as drifted/ancestor-blocked (`Unrestored`), preserving the user's live tree and archiving `origin` / `coveredOrigin` to `roots/displaced/`, and switching `LinkMode`/`CopyMode` → `WholeDirMode` over intermediate descendant drift archives the drift without clobbering `origin` (that no switch leaves a file below a file is `TreePathNoFileUnderFile` in `GripsackModel.als`; no step of a switch there assumes it).

### 3. The six home modes & honest lens / complement-write boundaries (`M3.3` #947, `M3.4` #948)

| Mode | Manifest Syntax | Lens / Complement Classification | Drift / Unmanage / Rollback Contract |
|---|---|---|---|
| `link` | `"~/P" = "link"` / `{ link = "REL/", whole = true }` | **Exact-undo lens** | Any live edit is drift; rollback/unmanage restores $k_0$ |
| `seed` | `"~/P" = "seed"` / `{ seed = "REL" [, private = true] }` | **Write-once complement initializer** *(not an exact-undo lens)* | Installs iff `Absent` (recording `gripsack_created` + seed digest); zero drift under edits; **unmanage removes iff `gripsack_created` and bytes still equal seed** (preserving pre-existing equal-byte user files and any modified file) |
| `copy` | `{ copy = "REL" [, private = true] }` | **Exact-undo lens (when untouched)** | Compared up to `(bytes, exec, private)`; never silently clobbered without `--take-over` (no 3-way merge claimed); rollback/unmanage restores 12-bit $k_0$ |
| `block` | `"~/P" = "block"` / `{ block = "REL" }` | **Byte-exact 1D sub-lens** *(at most one block per file, D-0019)* | Preserves all outside bytes + 12-bit mode verbatim; unmanage/rollback removes span |
| `patch` | `{ patch = "REL" }` / `{ patch = { k = v } }` | **Key-map sub-lens** with per-key origin $M_0(K)$ | Zero drift on $K^c$ mutations; preserves $K^c$ values up to parsed JSON/TOML/INI document (against by-path writers, Assumption H6; open-FD writers noted); unmanage/key-removal restores $M_0(K)$ |
| `absent` | `{ absent = true }` | **Exact-undo lens** | Pre-existing node captured into $k_0$ (requires `--take-over` if occupied); unmanage/rollback restores $k_0$ |

### 4. Bidirectional authoring symmetry (`M3.5`, #949)

- `grip release PATH...` (alias `grip detach`): keeps live bytes/keys in place (materializing symlinks to plain files, stripping block markers while keeping content, keeping patch keys), removes the manifest entry, commits a settled generation so the next `apply` is a no-op, and preserves any distinct $k_0$ in `roots/displaced/`.
- `grip adopt [--copy|--seed|--block|--patch KEYS...] [-e ENV] PATH`: absorbs edited blocks (#931), seeds, copies, and JSON/TOML/INI key subsets back into workspace sources, obeying `Adopt.no_drift`.

## Proof obligations

| Module | Function / Target | Lean Theorems | Calibrating Mutant |
|---|---|---|---|
| `gripsack-kernel::deploy` | `decide`, `carry`, `worklist_two_phase` | `origin_immutable_while_managed`, `double_displace_preserves_origin`, `nothing_lost_with_origin`, `two_phase_prefix_free`, `seed_never_drifts_after_install`, `absent_preserves_origin_for_rollback`, `private_copy_never_world_readable` | Overwriting `origin` on re-takeover breaks `origin_immutable_while_managed`; dropping Phase 1 ordering breaks `two_phase_prefix_free` |
| `gripsack-kernel::patch` | `patch_put`, `patch_decide` | `patch_preserves_complement`, `patch_put_get`, `patch_get_put`, `patch_put_put`, `patch_undo_exact` | Mutating a key in $K^c$ breaks `patch_preserves_complement` |
| `proofs/Model/Refinement.lean` | `abs : WorldState -> LensWorld` | `settled_outside_tx`, `refinement_apply_commutes` (with explicit `Consent`, 2-bit/12-bit permission quotient $\pi$, crashes & recovery), lifted `put_get`, `get_put`, `put_put`, `undo`, `without_switch` | Skipping `Consent` check or dropping `origin` capture breaks `refinement_apply_commutes` |

## Design and boundaries

- **Ring 0 (`gripsack-kernel`):** evolve `deploy.rs` and `converge.rs` in place (immutable `origin`, 6 modes, 2-phase prefix-tree worklist), add `patch.rs`. Zero dependencies, `no_std`.
- **Ring 1 (`gripsack-manifest`):** extend `FileRule` with `Seed`, `Patch`, `Absent`, and `private: bool` on `Copy`/`Seed`.
- **Ring 2 (`gripsack-engine`):** reuse `deploy/interpret/splice.rs` for both `block` and `patch` (JSON via `serde_json`, TOML via `toml`, zero-dep INI codec); record Gripsack-created dirs in state (`created-dirs`); implement `author::release` alongside `author::adopt`.
- **Retire / Delete in same milestone PRs:**
  - `M3.1`: Delete single-scalar `Entry.displaced` clobbering semantics and `deploy::dropped` in `deploy.rs` & `converge.rs`.
  - `M3.2`: Delete `deploy::whole_overlap` (`DEP-52`), `DeployCode::WholeOverlap` (`E0518` code + fixtures + callers), and flat 1-pass `worklist_linear`/`worklist_sorted`.
  - `M3.3`: Delete D-0037 "private cannot be declared" prose and "Own: never asserts absence" exclusion prose.
  - `M3.5`: Delete `E0707` refusal for managed blocks in `author/adopt/`.
  - `M3.6`: Delete obsolete single-`displaced` assumptions in `proofs/Model/World.lean`.

## Compatibility and reversibility

- Existing 1.7.4 generation manifests with `displaced` decode cleanly as `origin` on read; new generations with `seed`/`patch`/`absent` or separated `origin` bump `$GRIPSACK_HOME/format` cleanly so older 1.x binaries refuse upfront with `E0502` instead of misinterpreting slots (`tauten-persisted.lock` updated via `cargo tauten persisted --record`).
- Every mode (`link`, `copy`, `block`, `patch`, `absent`) is strictly reversible via `rollback` or `release`; `seed` is explicitly complement-owned after initial install.

## Alternatives

1. **Keep `E0518` and require manual two-step transitions:** Rejected — breaks `rollback` across generations that changed tree granularity and violates Axiom A4 controllability.
2. **External template engine (Jinja/Tera) instead of `patch`:** Rejected — templates violate pure data inspectability (`check`/`diff` become undecidable) and destroy app-owned complement keys on every `apply`.

## Evidence and rollout

- Delivered in `2.0-M3` via [#945](https://github.com/gripsack-dev/gripsack/issues/945) → [#946](https://github.com/gripsack-dev/gripsack/issues/946), [#947](https://github.com/gripsack-dev/gripsack/issues/947), [#948](https://github.com/gripsack-dev/gripsack/issues/948) → [#949](https://github.com/gripsack-dev/gripsack/issues/949) & [#950](https://github.com/gripsack-dev/gripsack/issues/950).
- Closes basis tasks `G09`–`G17` in `docs/basis/tasks.toml` (`tests/basis.rs`) and completes the Lean 4 refinement square.

## Unresolved questions

None.

## Decision log

- **Decision log amendment (2026-12-31):** Settled per-destination `origin` ledger outside immutable generations (`#945`, `#950`), write-once/unchanged-only-remove `seed` with `gripsack_created` bit outside A4 exact-undo isomorphism (`#947`), narrowed `E0518` refusal when a Phase-1 restored `origin` blocks a descendant unless `--take-over` (`#946`), per-key origin $M_0(K)$ and parsed-document/by-path-writer scope for `patch` (`#948`), and moving the Lean model specification into `proofs/` under CI verification (`#950`).
