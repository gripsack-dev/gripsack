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

### 1. Immutable pre-Gripsack baseline $k_0$ (`M3.1`, #945)

- Cell state is $c = (\ell_{\text{live}}, b_{\text{managed}}, k_0, R_{\text{displaced}})$.
- $k_0$ (`origin`) is captured **only** on `unmanaged → managed` (including equal-byte adoption, #921), carried **unchanged** across every `managed → managed` transition (even consented `--take-over` over a drifted edit!), and cleared **only** on return to `unmanaged` (restoring $k_0$ to `$HOME`).
- An intermediate drifted edit $y$ overwritten by `--take-over` is archived directly to `roots/displaced/` ($R_{\text{displaced}}$) and reported (`W0510`/`W0512`), never overwriting $k_0$.

### 2. Two-phase prefix-tree switch & empty directory cleanup (`M3.2`, #946)

- Switching `~/.config/nvim` from `{ link = "nvim/", whole = true }` to per-leaf `home/.config/nvim/init.lua` (or the reverse, on `apply` or `rollback`) succeeds in **one transaction** with zero `E0518` refusal:
  - **Phase 1 (Withdraw / Restore, deepest-first):** removes/restores every path in `from` absent from `to` or prefix-conflicting with `to`, then runs non-recursive `rmdir` deepest-first on Gripsack-created directories that are now empty.
  - **Phase 2 (Install / Displace, shallowest-first):** creates needed parent directories (recording newly created ones) and installs `to`.

### 3. The six orthogonal home lens modes (`M3.3` #947, `M3.4` #948)

| Mode | Manifest Syntax | Ownership Split ($K$ vs $K^c$) | Drift / Rollback Contract |
|---|---|---|---|
| `link` | `"~/P" = "link"` / `{ link = "REL/", whole = true }` | Gripsack owns entire immutable file or whole tree | Any live edit is drift; rollback restores $k_0$ |
| `seed` | `"~/P" = "seed"` / `{ seed = "REL" [, private = true] }` | Gripsack installs iff `Absent`; complement owns thereafter | Zero drift under app/user edits; unmanage preserves user file |
| `copy` | `{ copy = "REL" [, private = true] }` | Gripsack tracks mutable file (3-way diff, explicit `0600`/`0700` when `private = true`) | Never silently clobbered without `--take-over`; rollback restores $k_0$ |
| `block` | `"~/P" = "block"` / `{ block = "REL" }` | Gripsack owns 1D marked span; user/app owns outside bytes | Concurrent splice preserves outside bytes + 12-bit mode; rollback removes span |
| `patch` | `{ patch = "REL" }` / `{ patch = { k = v } }` | Gripsack owns declared JSON/TOML/INI key paths $K$; app owns $K^c$ | Zero drift on $K^c$ mutations; drift only on $K$; rollback restores $M_0(K)$ verbatim |
| `absent` | `{ absent = true }` | Gripsack asserts path absence | Pre-existing node captured into $k_0$ (with `--take-over`); rollback restores $k_0$ |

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

- **2026-12-31 (Accepted):** Owner accepted the repaired constant-complement lens with immutable $k_0$, 6-mode basis, 2-phase prefix-tree switch, and honest Lean 4 refinement square.
