---
rfc: "2026-12-31-model-and-completeness-basis"
title: "First-Principles Mathematical Model (M_grip), Axioms A1–A7, Executable Completeness Basis (B_grip), and Decommissioning Map"
status: accepted
implementation: in-progress
authors:
  - tarek
created: 2026-12-31
updated: 2026-12-31
issue: https://github.com/gripsack-dev/gripsack/issues/958
milestone: "2.0-M1: Executable Basis & Model Repair"
supersedes: []
superseded_by: []
blocked_on: []
---

# RFC: First-Principles Mathematical Model ($\mathcal{M}_{\text{grip}}$), Axioms A1–A7, Executable Completeness Basis ($\mathcal{B}_{\text{grip}}$), and Decommissioning Map

- **Master Tracking Epic:** [#958](https://github.com/gripsack-dev/gripsack/issues/958)
- **M1 Issues:** [#939](https://github.com/gripsack-dev/gripsack/issues/939) (`M1.1`: `docs/spec/model.md` & `check_spec.py` model checks), [#940](https://github.com/gripsack-dev/gripsack/issues/940) (`M1.2`: `docs/basis/{tools,tasks}.toml` & `tests/basis.rs`), [#935](https://github.com/gripsack-dev/gripsack/issues/935) (docs sync)
- **Closing Coherence Gate:** [#957](https://github.com/gripsack-dev/gripsack/issues/957) (`M5.4`: zero-leftovers full-repository sweep)
- **Companion RFCs:**
  - [Monoidal Layer Algebra, DAG `extends`, Masking, Uniform `EnvExpr` & Spec-Addressed Lock](2026-12-31-monoidal-layers-and-spec-lock.md) (`2.0-M2`: [#941](https://github.com/gripsack-dev/gripsack/issues/941)–[#944](https://github.com/gripsack-dev/gripsack/issues/944))
  - [Generalized Partial Constant-Complement File Lenses, Immutable $k_0$ & Two-Phase Prefix-Tree Switch](2026-12-31-generalized-file-lenses.md) (`2.0-M3`: [#945](https://github.com/gripsack-dev/gripsack/issues/945)–[#950](https://github.com/gripsack-dev/gripsack/issues/950))
  - [Typed Observation Plane, Reified Preview Dualism, Ephemeral Execution & Unified Lease/Unit Lifecycle](2026-12-31-observation-execution-and-leases.md) (`2.0-M4` & `2.0-M5`: [#951](https://github.com/gripsack-dev/gripsack/issues/951)–[#956](https://github.com/gripsack-dev/gripsack/issues/956))
- **Authoritative Wiki Pages:** [The model](https://github.com/gripsack-dev/gripsack/wiki/The-model) · [The model in Lean](https://github.com/gripsack-dev/gripsack/wiki/The-model-in-Lean)

---

## 1. Summary and motivation

Gripsack 1.7.4 has a clean six-crate capability-separated architecture (`gripsack-kernel` → `manifest` → `engine` → `host` / `cli`), Lean 4 Ring 0 decision proofs, and Tauten 2.11.0 zero-effect locks. Yet auditing Fable's earlier model (`The-model.md` / `Home.lean`) from first principles exposed five foundational flaws:

1. **Circular yardstick $\mathbb{D}$ & §10 scope-exclusion excuses:** The earlier model defined completeness against a yardstick $\mathbb{D}$ that merely echoed Gripsack 1.7's existing AST, then used §10 principles ("Own", "Neighbour", etc.) to excuse real workstation gaps (key-level JSON/TOML/INI patching, `seed` initialization, reversible `absent` tombstones, multi-version environments, ephemeral tool runs).
2. **Mathematically false §11 refinement square:** `Home.lean` contradicted `docs/spec/deploy.md` in five ways:
   - Unconditional `--take-over` overwrite contradicting `copy`/drift refusal (no `Consent` model).
   - Single scalar `carried` clobbering the original pre-Gripsack baseline $k_0$ on double-displacement (proved as Lean counterexample `old_single_carried_clobbers_origin`).
   - Directories not restored on rollback (`capture` semantics omitted).
   - Flat `Path := Nat` ignoring prefix-tree paths and `E0518` dead-ends.
   - Ignoring the 2-bit (`exec`, `private`) vs 12-bit permission quotient $\pi$.
3. **Untyped black-box `observe` & smuggled `hooks`:** Observation commands (`plan`, `status`, `generations`, `doctor`, `env`) had no typed carrier algebra, emitted single-object JSON array envelopes requiring `jq` ($k = 4 > 3$), and lacked reified preview consumption (`apply --expect`). Meanwhile, `[hooks]` smuggled arbitrary irreversible side effects into a supposedly reversible switch.
4. **Non-monoidal layers & name-keyed lock:** Depth-1 `extends` (`E0127`), add-only layers, `PATH`-only env restrictions (`E0123`), and globally unique tool names (`E0120`) blocked everyday workstation workflows.
5. **Broken memory CRUD & manual state-dir remedies:** Displaced files had no restore/drop commands (#928), `roots/environments/` had no writer/deleter (#929), generations could not be pinned (#930), and `E0602`/`E0603` told users to manually edit `$GRIPSACK_HOME` (#927), violating Assumption A5.

This Master RFC establishes the replacement first-principles formalization **$\mathcal{M}_{\text{grip}}$** (retaining and repairing the two genuine jewels: the constant-complement lens factorization and the CALM store semilattice), defines the checkable **Executable Completeness Basis $\mathcal{B}_{\text{grip}}$** (mirroring Collet's $\mathcal{B}_2$ methodology), lays out the 5-milestone roadmap (`2.0-M1`–`2.0-M5`), and fixes a mandatory **Decommissioning & Coherence Map** so zero legacy tracks survive into Gripsack 2.0.

---

## 2. The Mathematical Model ($\mathcal{M}_{\text{grip}}$)

### 2.1 Four Irreducible Linux Workstation Substrates

| Substrate | Symbol | Definition |
|---|---|---|
| **Immutable Content DAG** | $\mathcal{O}$ | Byte trees addressed by cryptographic Merkle SHA-256 digest (read-only `store/` and owner-private `private/`). |
| **Ephemeral Process Context** | $\mathcal{E}$ over $\mathcal{A}$ | `execve` command map, environment map, cwd, and inherited `flock` FD leases, parameterized over explicit **Host ABI Coupling $\mathcal{A}$** (`arch, os, libc, glibc, sonames, routes`). |
| **Co-Inhabited Persistent Tree** | $\mathcal{W}$ | Hierarchical prefix tree (`Path := List Seg`, `$HOME` / project worktree) concurrently mutated by the user and stateful applications. |
| **Adversarial Temporal Upstream** | $\mathcal{U}_t$ | Time-varying, partial, untrusted relation from symbolic queries to candidate artifacts + provenance attestations. |

### 2.2 Four Clean Algebraic Structures

1. **Layer Override Monoid $(\mathcal{L}, \triangleright, \mathbf{0})$:** Every intent unit (`default`, `[environments.X]`, project file, machine profile, ephemeral `--with`) is an element of one associative monoid with `Patch<T> ::= Put(T) | Modify(δT) | Mask` tombstones, arbitrary acyclic DAG `extends`, and uniform `EnvExpr` (`Set`, `Prepend`, `Append`, `Unset`, `ToolRef`, `HomeRef`, `Caller`) across all variables.
2. **Spec-Addressed Lock $\Lambda : (\Pi \times \Sigma) \rightharpoonup \mathsf{Pin}$:** Keyed by `(Platform, SpecDigest)` rather than bare `ToolName`. Each `Pin` records `(locator, content_digest, tree_digest, runtime_contract, trust_grade)` with `trust_grade ∈ {Attested, UpstreamDigest, MirrorTOFU}`. Splits `path:` (`Purity::Hermetic` store snapshot) from `editable:` (`Purity::LiveEditable` live mount).
3. **Generalized Partial Home Lenses with Per-Path Origin Ledger Outside Generations ($k_0$):**
   - **Per-destination origin ledger outside immutable generations:** `origin` ($k_0$) lives in a per-destination state ledger under `$GRIPSACK_HOME` (`origins/`) *outside* immutable generation manifests (`generations/N/manifest`). On `unmanaged → managed`, $k_0$ captures the live node (including equal-byte adoptions, #921); across every `managed → managed` transition (including consented `--take-over` over drift and **`rollback` across a prior unmanage + user-edit window**), $k_0$ remains unchanged so subsequent unmanaging restores the user's latest pre-management origin `z` rather than resurrecting a stale generation's `x` (`#945`, `#950`).
   - **Honest mode scope:** Exact constant-complement factorization ($\text{Managed} \times \text{Without}$ on settled, tree-valid homes) holds for the **exact-undo modes** (`link`, `whole`, untouched `copy`, `absent`). `block` and `patch` obey constant-complement **sub-lens** laws with per-key origin $M_0(K)$ (`block` preserves outside bytes verbatim; `patch` preserves complement keys up to parsed document AST unless edited in-place, subject to host assumption E6 that external writers replace by path rather than holding pre-opened FDs). `seed` is an explicit **complement initializer** (not an exact-undo lens): writes once iff `Absent` (recording a `gripsack_created` bit + initial seed digest), never overwrites modified files, and removes on unmanage **only if Gripsack created the file and its bytes are unchanged since seed** (`#947`).
   - **Tree-structured paths & two-phase switch (`E0518` narrowed, not vacuous):** Paths form an explicit tree (`Absent | File | Link | Dir | Other`; nothing lives strictly below a `File` or `Link`). Default strict `apply` refuses all-or-nothing before writes whenever a foreign user file, drift, or a Phase-1 restored ancestor `origin` collides with an incoming descendant (`E0518`); `apply --take-over` archives the blocking restored origin into `roots/displaced/` and installs cleanly (`#946`).
4. **Typed Lease Graph ($\mathcal{R}$) & Reversible Lifecycle Units:** Explicit GC root sum type $\mathcal{R} = \mathcal{R}_{\text{gen}} \sqcup \mathcal{R}_{\text{proc}} \sqcup \mathcal{R}_{\text{project}} \sqcup \mathcal{R}_{\text{pin}} \sqcup \mathcal{R}_{\text{displaced}}$ with complete CLI CRUD (`grip lease`), plus honest separation of reversible **Units** (`up`/`down`/`status`) from explicitly flagged one-way **Triggers** (`one_way = true`).

### 2.3 Seven Minimal, Orthogonal Axioms (A1–A7)

| Axiom | Name | Formal Requirement |
|---|---|---|
| **A1** | **DAG Layer Linearization & Pure Evaluation** | Evaluating an environment list `-e L1,L2,...` constructs an anonymous synthetic environment extending `[L1, L2, ...]` and folds once over `layer_dag::linearize` (each reachable layer at most once, after all it extends, with `Mask` clearing at/below and uniform `EnvExpr`); evaluation is pure (`effects = []`) and refuses invalid folds cleanly. |
| **A2** | **Pin Monotonicity & Admission Integrity** | For a key in $\Lambda : (\Pi \times \Sigma) \rightharpoonup \mathsf{Pin}$, no command except `update` naming it changes its pin; objects enter $\mathcal{O}$ only under their pinned digest; mirrors never alter admitted digests; first lock records `trust_grade`. |
| **A3** | **Explicit Process Context & Host Admission** | Process context is a deterministic function of `eval`, $\Lambda$, host facts, and caller vars (`ENV-14`); `Purity ∈ {Hermetic, LiveEditable, ImpureHost}` is reported explicitly, and `--pure` restricts environment variables (not OS filesystem sandboxing) to declared exports + fixed host pass-throughs. |
| **A4** | **Scoped Constant-Complement Lens & Sub-Lenses** | Consented switch on settled, tree-valid homes over exact-undo modes (`link`, `whole`, untouched `copy`, `absent`) factors as $\text{Managed} \times \text{Without}$ with per-path `origin` ($k_0$) stored outside generations; strict `apply` refuses foreign/drifted/tree-colliding paths without writes; `block`/`patch` form sub-lenses and `seed` is an explicit write-once/unchanged-only-remove complement initializer. |
| **A5** | **By-Path Crash & Concurrent-Edit Conservation** | Against crashes, power loss, and by-path external writers (Host Assumption H6), whatever Gripsack removes or replaces was its own, equal to the entry, or kept in `live`/`origin`/`roots/displaced/` and reported; every recovery remedy is a `grip` command (Host Assumption H5). |
| **A6** | **Lease-Relative GC Safety & Memory CRUD Goal** | Monotone store growth uses shared store coordination; `gc` deletes no object reachable from active leases $\mathcal{R}$ (which uses are assumed to hold, Host Assumption H7); every non-rebuildable memory targets complete CLI C, R, U, D. |
| **A7** | **Reified Preview Dualism & Pipeline Regression Gate** | `apply --expect D` executes only the reviewed `PlanDigest` `D` or refuses before writes; observation surfaces stream schema-locked `--jsonl` (`Rec<s>`), `UnifiedPatch`, or `collet.loc.v1`, tracked by the `tests/basis.rs` pipeline regression gate ($k \le 3$, Collet C1/C2). |

---

## 3. Derived Completeness Basis ($\mathcal{B}_{\text{grip}}$) & 28-Task Audit of Gripsack 1.7.4

Every substrate has Construct/Advance ↔ Dual/Retract ↔ Typed Observation morphisms:

| Substrate | Construct / Advance | Dual / Retract | Typed Observation (`--jsonl` / `Patch` / `Loc`) |
|---|---|---|---|
| **Intent $\mathcal{L}$** | `add`, `adopt [--seed\|--copy\|--block\|--patch]` | `remove`, `{ remove = true }`, `release` (`detach`) | `why <path\|--cmd\|--var>`, `check --jsonl` (`collet.loc.v1`) |
| **Lock $\Lambda$** | `lock` | `update [SPEC...]` | `diff lock`, `update --check --jsonl` |
| **Store & Leases $(\mathcal{S}, \mathcal{R})$** | `sync`, `lease pin` | `gc`, `lease drop`, `lease restore` | `lease list --jsonl`, `why --store`, `doctor --jsonl` |
| **Home Tree $\mathcal{W}$** | `apply [L1,L2...] [--expect DIGEST]` | `rollback [N]`, `apply empty` | `diff [A] [B] [--patch\|--jsonl]` (`plan` alias), `status --jsonl` |
| **Execution $\mathcal{E}$** | `run`/`shell [-e L1,L2] [--with SPEC] [--pure]` | process exit / `unit.down` | `env --jsonl` |

### Worked Catalogue ($T$, 28 Tasks) — Honest Audit of Gripsack 1.7.4 vs 2.0

Stage-counting rule (shared with Collet $\mathcal{B}_2$): every distinct command invocation counts as `1` stage; zero-fork shell passing (`__collet_edit_loc`, `xargs -r`) adds `0`; any intermediate reshaping process (`jq`, `cut`, `awk`) counts as `1`. Bound: **$k \le 3$**, satisfying C1 (Zero-Scraping), C2 (Zero-Retyping), and zero manual `$GRIPSACK_HOME` edits.

| ID | Task | Gripsack 1.7.4 Status | Target Chain in $\mathcal{B}_{\text{grip}}$ | $k$ | Milestone |
|---|---|---|---|---:|---|
| `G01` | Multi-level machine specialization (`extends` depth $\ge 2$) | **FAIL** (`E0127`) | `grip check` ; `grip apply laptop-docked` | 2 | `2.0-M2` (#941) |
| `G02` | Retract an inherited tool/file/var in a derived layer | **FAIL** (add-only) | `grip apply laptop-minimal` | 1 | `2.0-M2` (#941) |
| `G03` | Extend `MANPATH`/`PKG_CONFIG_PATH`/`PATH` across layers | **FAIL** (`E0123`/replace-only) | `grip run -- env` | 1 | `2.0-M2` (#942) |
| `G04` | Deploy portable `~/` external symlink across machines | **FAIL** (`E0106`) | `grip apply` | 1 | `2.0-M2` (#942) |
| `G05` | Bind two versions of `python` in disjoint environments of one lock | **FAIL** (`E0120`) | `grip lock` ; `grip run -e py312 -- python3` | 2 | `2.0-M2` (#943) |
| `G06` | Audit lock provenance / publisher trust grades in stream | **FAIL** (no `trust_grade`/`--jsonl`) | `grip update --check --jsonl \| seam` | 2 | `2.0-M2` (#943) |
| `G07` | Roll back a local `path:` tool byte-for-byte across generations | **FAIL** (`path:` is unhashed live) | `grip apply` ; `grip rollback` | 2 | `2.0-M2` (#944) |
| `G08` | Mount a live-editable dev tool with explicit purity reporting | **PASS** *(via `path:`, mislabeled)* → clean `editable:` | `grip env --jsonl` | 1 | `2.0-M2` (#944) |
| `G09` | Double-displacement rollback restores true original $k_0$ & keeps drift | **FAIL** (`carried` clobbers $k_0$) | `grip apply --take-over` ; `grip rollback` | 2 | `2.0-M3` (#945) |
| `G10` | Switch `whole = true` dir link ↔ per-leaf files in one `apply`/`rollback` | **FAIL** (`E0518`) | `grip apply` ; `grip rollback` | 2 | `2.0-M3` (#946) |
| `G11` | Clean up Gripsack-created empty directories when last file leaves | **FAIL** (empty dirs left behind) | `grip apply` | 1 | `2.0-M3` (#946) |
| `G12` | Initialize an app-mutated config once (`seed`) with zero false drift | **FAIL** (perpetual copy drift) | `grip apply` ; `grip diff --check` | 2 | `2.0-M3` (#947) |
| `G13` | Deploy a `0600` private copy on a fresh machine | **FAIL** (`E0102` unknown `private`) | `grip apply` | 1 | `2.0-M3` (#947) |
| `G14` | Assert a path absent reversibly and restore pre-existing file on rollback | **FAIL** (no `absent` mode) | `grip apply --take-over` ; `grip rollback` | 2 | `2.0-M3` (#947) |
| `G15` | Own declared keys in `~/.claude/settings.json` while app mutates $K^c$ | **FAIL** (no `patch` mode) | `grip apply` ; `grip diff --check` | 2 | `2.0-M3` (#948) |
| `G16` | Stop managing a file while keeping its current live bytes | **FAIL** (no `release`/`detach`) | `grip release ~/.bashrc` | 1 | `2.0-M3` (#949) |
| `G17` | Adopt an edited managed block (or patch subset) back into workspace | **FAIL** (`E0707`) | `grip adopt ~/.bashrc` | 1 | `2.0-M3` (#949) |
| `G18` | Review exact live-vs-target file diffs in Collet `seam` | **FAIL** (no `UnifiedPatch`) | `grip diff --patch \| seam` | 2 | `2.0-M4` (#951) |
| `G19` | Compare two retained generations directly in `seam` | **FAIL** (no `diff gen:A gen:B`) | `grip diff gen:12 gen:15 --patch \| seam` | 2 | `2.0-M4` (#951) |
| `G20` | Apply only the exact reviewed plan (refuse mid-review drift) | **FAIL** (no `--expect DIGEST`) | `grip diff --jsonl` ; `grip apply --expect D` | 2 | `2.0-M4` (#951) |
| `G21` | Interactively select a drifted file and act on it (zero `jq`) | **FAIL** ($k = 4$ with `jq` envelope) | `grip status --jsonl \| stride pick --jsonl \| xargs -r grip adopt` | 3 | `2.0-M4` (#952) |
| `G22` | Jump from `check`/`why` diagnostic straight to `gripsack.toml:line:col` | **FAIL** (C2 retype, no `collet.loc.v1`) | `grip check --jsonl \| seam --lens=loc --locate=nul \| __collet_edit_loc` | 3 | `2.0-M4` (#952) |
| `G23` | Trace which layer, tool, or lease owns a path/cmd/var/store digest | **PARTIAL** (`status PATH` only) | `grip why --cmd rg` | 1 | `2.0-M4` (#952) |
| `G24` | Recover from an unreadable generation/root without editing `$GRIPSACK_HOME` | **FAIL** (`E0602`/`E0603` manual edit) | `grip doctor --repair` | 1 | `2.0-M4` (#953) |
| `G25` | Check/apply `self-update` behind corporate mirrors with structured output | **FAIL** (bypasses mirrors & `--json`) | `grip self-update --check --jsonl` | 1 | `2.0-M4` (#953) |
| `G26` | Run a one-off tool without editing `gripsack.toml` or `gripsack.lock` | **FAIL** (no `--with`) | `grip run --with github:sharkdp/hyperfine -- hyperfine ...` | 1 | `2.0-M5` (#954) |
| `G27` | Compose multiple layers in a strict hermetic shell (`-e L1,L2 --pure`) | **FAIL** (single `-e`, no `--pure`) | `grip shell -e work,cuda --pure` | 1 | `2.0-M5` (#954) |
| `G28` | Pin/restore/drop a generation, build dir, or displaced file interactively | **FAIL** (no `grip lease` CRUD) | `grip lease list --jsonl \| stride pick --jsonl \| grip lease restore` | 3 | `2.0-M5` (#955) |

*(Note: Per [D-0127](../spec/decisions.md) and `crates/gripsack/tests/basis.rs`, Gripsack 1.7.4 passes **1 / 28** of `G01`–`G28` (`3 / 28` on `main` after [#941](https://github.com/gripsack-dev/gripsack/issues/941)), alongside **13 / 13** core 1.7.4 workflows tracked separately as `W01`–`W13` in `docs/basis/tasks.toml`, progressing `ROADMAP = [1, 8, 17, 25, 28]` across `2.0-M1`–`2.0-M5` as a compiled pipeline regression gate with `effects = []`.)*

---

## 4. Decommissioning & Coherence Map (Zero Leftovers Policy)

Gripsack 2.0 must read like **one single coherent codebase**, never 1.7 and 2.0 stitched together. Every PR that introduces a 2.0 abstraction **must delete its superseded 1.7 path in the same PR** (tracked by each issue's *Retire / Delete* section and enforced by the closing sweep [#957](https://github.com/gripsack-dev/gripsack/issues/957)):

| Legacy Artifact / Code Path / Code | Superseded By | Milestone / Issue | Action |
|---|---|---|---|
| `scripts/test_command_table.py` hardcoded pin to `2026-12-04-gripsack-0-7.md` & `SHIPPED_RELEASES` | `docs/spec/cli.md` + `docs/spec/model.md` | `2.0-M1` (#939) | Replace source of truth; delete `E0701` dead `reserved(...)` scaffolding |
| `AGENTS.md` stale opening (`add`/`remove`/`adopt`/`env`/`hook` answer `E0701`) | Shipped CLI reality + 2.0 model | `2.0-M1` (#935) | Rewrite opening & command notes |
| Depth-1 `extends` restriction in `gripsack-manifest/src/layers.rs::order` & `lower/` | `gripsack_kernel::layer_dag::linearize` | `2.0-M2` (#941) | Delete flat-only guard; narrow `E0127` to self-ref/dup/cycle |
| Add-only ("nothing removed") `overlay.rs` & D-0016 prose | `Patch<T> ::= Put \| Modify \| Mask` in `overlay.rs` | `2.0-M2` (#941) | Evolve `overlay.rs` in place (no `overlay_v2.rs`) |
| Three separate value ASTs/lowerers (`EnvValue`, `HookValue`, `LaunchArg`) & `ExternalTarget` `~/` ban & `VarName` `PATH` ban | Unified `ValueAtom` / `EnvExpr` AST + lowerer | `2.0-M2` (#942) | Delete duplicate ASTs/lowerers and `~/`/`PATH` special-case bans |
| Global cross-env `DeclarationCode::DuplicateTool` (`E0120`), `layers::declaring`, bare `NameId`-keyed `lock::plan`, lossy single-platform `LockedTool` | Spec-Addressed Lock v2 `(Platform, SpecDigest)` | `2.0-M2` (#943) | Delete `E0120` code/fixtures, `layers::declaring`, old `NameId` planner |
| Unhashed live-symlink path for `Source::Path` & `path:` branches in `EnvDigest::with_trees` / `doctor` | Hermetic `path:` (store) vs explicit `editable:` (live) | `2.0-M2` (#944) | Delete `Source::Path` live bypass; narrow `with_trees` to `Source::Editable` |
| Single-scalar `Entry.displaced` clobbering & `deploy::dropped` in `deploy.rs` / `converge.rs` | Immutable `Entry.origin` ($k_0$) + `takeover_preimage` | `2.0-M3` (#945) | Replace in place across kernel, engine, and `proofs/Kernel/Deploy.lean` |
| `deploy::whole_overlap` (`DEP-52`), `DeployCode::WholeOverlap` (`E0518` code + fixtures + callers), flat 1-pass `worklist_linear`/`worklist_sorted` | Two-phase prefix-tree `worklist_two_phase` | `2.0-M3` (#946) | Delete `whole_overlap`, `E0518` (mark 518 reserved), and flat worklists |
| D-0037 "private cannot be declared" & "Own: never asserts absence" prose | `copy` (`private = true`), `seed`, `absent` | `2.0-M3` (#947) | Amend specs & `decisions.md` |
| `E0707` refusal for managed blocks in `author/adopt/` | Block/seed/patch `adopt` + `release` (`detach`) | `2.0-M3` (#949) | Delete block refusal & manual-edit help fixture |
| Obsolete single-`displaced` assumptions in `proofs/Model/World.lean` | `proofs/Model/Refinement.lean` (with `Consent`, $k_0$, $\pi$) | `2.0-M3` (#950) | Update `World.lean` cleanly; zero orphaned claims in `Audit.lean` |
| Standalone `commands/deploy/plan*.rs` duplicating preview logic | Unified `diff` driver (`plan` as thin alias) | `2.0-M4` (#951) | Collapse `plan*.rs` into `diff` |
| Bespoke `commands/state/owner.rs` (`status PATH` ad-hoc ownership) | Unified `why` provenance engine | `2.0-M4` (#952) | Delegate `status PATH` to `why`; delete duplicate logic |
| Non-`Report` `self-update` error path (`grip: MESSAGE`, `unbuilt("self-update")`) & manual state-dir help in `E0602`/`E0603` | `Result<Outcome, Report>` `self-update` & `doctor --repair` quarantine | `2.0-M4` (#953) | Delete bespoke error path and manual-move help strings |
| Single `Option<EnvName>` selectors in `layers.rs` & `cli.rs` (`EnvArg`) | `Vec<EnvName>` monoidal layer list | `2.0-M5` (#954) | Replace in place (length-1 is single env) |
| Orphan `roots/environments/` (`gc/inventory.rs`, `gc.md`, `deploy.md`, `models/mutants/Launch-gc-ignores-env-root.cfg`) & manual `W0512` copy help | Unified `LeaseKind::Pin` & `grip lease restore/drop` | `2.0-M5` (#955) | Delete `roots/environments/` code, specs, and mutant; replace with `Pin` mutant |
| Separate opaque `deploy/hooks.rs` runner & manual `hooks/NAME` delete advice | Unified `units.rs` (`Unit` `up`/`down` vs `one_way` `Trigger`) & `apply --unit/--hook` | `2.0-M5` (#956) | Replace `hooks.rs` cleanly with unified runner |
| Any residual dead code, orphaned fixtures, stale 1.x terminology, or temporary v1 shims | Full-repo Coherence, Dead-Code & Narrative Audit | `2.0-M5` (#957) | Mandatory closing sweep before `2.0.0` |

---

## 5. Proof obligations

- **Relational and temporal model (`models/relational/GripsackModel.als`, Alloy 6.2, run by `models/relational/calibrate.py`):** a bounded check, on the whole switch and not on the shipped Rust. The user may create, replace or remove one file at a time between two commands, and upstream may offer anything at any moment. Each run `Attack*` shows that one scenario can be reached.
  - **Checked:** the file that stood at a path returns when the path is let go, if the path showed its entry when Gripsack took it, whatever updates, edits, take-overs and rollbacks came between, for two generations; not a directory that was taken over, which goes to a record and does not return (D-0088) (L8, `OriginReturns`); the `without` part of the lens over the exact-undo modes, for files (L6, `WithoutInvariantAcrossSwitches`); nothing is lost, where bytes equal to the managed entry count as Gripsack's (#989) (L9, `NothingLost`); what a strict `apply` of a new generation and a `rollback` may replace, in the model: the code also replaces an origin that the user put back by hand (#988) (L7, `DEP-20`, `StrictAndRollbackHonorConsent`, `AllOrNothing`); when a seed is written and removed (L12, `SeedNeverOverwritesAppEdit`); no switch puts anything below a file (#946, `TreePathNoFileUnderFile`); a held pin was offered when it was last locked or updated, and stays until an `update` names it, for a spec that stays declared (L2, `PinsMoveOnlyByUpdate`); what `gc` keeps: leases, the files kept for the user, and the objects of every generation (L13, L14, `CollectionRespectsLeases`).
  - **Not modelled there:** the folding of layers and `-e L1,L2` (L1 is proved in Lean over the shipped kernel, `MACH-14`, `MACH-15`, `OVR-2` to `OVR-8`); `put-get`, `get-put`, `put-put` and `undo` of L6 as laws of their own; crashes and power loss, and an edit while a switch runs (L9 is checked between whole commands only; `proofs/Model/`, `Splice.tla` and the crash explorer have the rest); a re-apply of an unchanged manifest, which repairs (#988); consent to some paths only (`--take-over PATH`); `block`, `patch`, `release`, permission bits, empty directories, pruned generations (by `gc --keep` and by `apply`), and lock files and processes (`Launch.tla`).
  - **Calibrated** by the alloy-referee of Tauten: it deletes each clause of the model in turn, and a clause that no law needs fails the run unless `models/relational/referee-allow.json` says why it stays. No gate of the repository runs it: a run takes hours.
- **Core Lean model & shipped Rust refinement (`proofs/`):** Move the standalone wiki Lean model specification into `proofs/` under the CI `proofs` gate alongside `proofs/Kernel/` and `proofs/Model/Refinement.lean` ([#950](https://github.com/gripsack-dev/gripsack/issues/950)), calibrated by `Tauten.Calibrate` in `proofs/Audit.lean` (`python3 scripts/local_ci.py proofs`) so no un-gated wiki proof can drift.
- **Pipeline regression gate:** Verified in `tests/basis.rs` (`include_str!` over `docs/basis/{tools,tasks}.toml`), keeping `[components.*] effects = []` intact.

## 6. Design and boundaries

No new crates are added. Gripsack stays six crates (`kernel` → `manifest` → `engine` → `host` | `cli` → `gripsack`), zero Tauten baselines, zero ratchets, rustls-only, Linux/WSL x86_64.

## 7. Compatibility and reversibility

All 1.7.4 `gripsack.toml` files remain valid (with `path:` upgrading to hermetic store snapshots and `editable:` opt-in for live mounts). Lock v2 and state format upgrades fail closed cleanly on older 1.x binaries (`E0201`/`E0502`).

## 8. Alternatives

1. **Patch 1.7 incrementally around Fable's `The-model.md` (rejected):** Leaves `E0120`, `E0123`, `E0127`, `E0518`, double-displacement $k_0$ corruption, unclosed JSON envelopes, and missing `seed`/`patch`/`absent`/`lease` unaddressed as permanent structural debt.
2. **Rewrite from scratch in a new workspace (rejected):** Gripsack's six-crate ring separation, Tauten 2.11.0 locks, Charon/Aeneas pipeline, and `MemFs` crash explorer are already world-class; evolving in place with strict *Retire / Delete* hygiene gives a clean 2.0 with zero throwaway work.

## 9. Evidence and rollout

Sequential 5-milestone execution tracked in [#958](https://github.com/gripsack-dev/gripsack/issues/958):
1. **`2.0-M1`:** [#939](https://github.com/gripsack-dev/gripsack/issues/939), [#940](https://github.com/gripsack-dev/gripsack/issues/940), [#935](https://github.com/gripsack-dev/gripsack/issues/935)
2. **`2.0-M2`:** [#941](https://github.com/gripsack-dev/gripsack/issues/941)–[#944](https://github.com/gripsack-dev/gripsack/issues/944)
3. **`2.0-M3`:** [#945](https://github.com/gripsack-dev/gripsack/issues/945)–[#950](https://github.com/gripsack-dev/gripsack/issues/950)
4. **`2.0-M4`:** [#951](https://github.com/gripsack-dev/gripsack/issues/951)–[#953](https://github.com/gripsack-dev/gripsack/issues/953)
5. **`2.0-M5`:** [#954](https://github.com/gripsack-dev/gripsack/issues/954)–[#957](https://github.com/gripsack-dev/gripsack/issues/957), [#959](https://github.com/gripsack-dev/gripsack/issues/959) (website update)

## 10. Unresolved questions

None.

## 11. Decision log

- **2026-12-31 (Accepted):** Owner replaced Fable's earlier model with $\mathcal{M}_{\text{grip}}$ / $\mathcal{B}_{\text{grip}}$, accepted all four `2026-12-31-*.md` RFCs, established milestones `2.0-M1`–`2.0-M5`, and mandated zero-leftovers decommissioning per PR plus closing audit [#957](https://github.com/gripsack-dev/gripsack/issues/957).
- **2026-12-31 (Amended while delivering #940, owner-delegated):** the baseline is 1 of the 28, not 13. The table above has one PASS; the 13 are the core workflows, now tasks `W01` to `W13` beside the 28. `G12` and `G15` use `grip plan --check` until `diff` ships in `2.0-M4` ([D-0127](../spec/decisions.md)).
- **2026-12-31 (Owner model-audit amendments):** settled five structural refinements: (1) `origin` ($k_0$) lives in a per-destination state ledger *outside* immutable generations so `rollback` never resurrects stale pre-unmanage origins (#945, #950); (2) `seed` is outside A4's exact-undo lens and removes on unmanage only when Gripsack created the file and its bytes are unchanged (#947); (3) tree-structured paths derive `PrefixCoherent` from Phase-1/Phase-2 transition rules under unrestricted `$HOME` adversary edits/deletions, keeping `E0518` as strict `apply`/`rollback`'s refusal when a restored origin or user node blocks an ancestor/descendant (displaced only under `apply --take-over`), and enforcing `DEP-20` on `rollback` (which has no `--take-over` flag and never overwrites unconsented foreign files or drift) (#946, #950); (4) `-e L1,L2` means an anonymous environment extending `[L1, L2]` linearized once over the layer DAG (#954); (5) Lean model specifications move into `proofs/` under CI verification (#950).
- **2027-01-01 (The relational model repaired, #950):** two audits found laws in `GripsackModel.als` that repeated the clause they were meant to check. §5 now says what is checked and what is not. The layer part is gone from it: it assumed the order it then asserted, and the kernel's order is proved in Lean. Two behaviours of the model now follow [deploy.md](../spec/deploy.md): a `rollback` goes on past a file it may not replace and leaves it as drift, and is refused before the switch for what blocks it (`E0518`, `E0508`, `E0519` for `patch`); and `--take-over` does not replace a file of the user's where a directory has to be. A review of the repaired model then found a counterexample to the law of consent at three paths, a directory that returned in the model and not in the code, and a law of pins that did not say that a pin stays; all three are repaired. It also found two cases where the code and a document disagree, #988 and #989, for the owner to decide.
