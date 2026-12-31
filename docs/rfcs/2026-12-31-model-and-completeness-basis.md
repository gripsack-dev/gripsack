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
3. **Generalized Partial Constant-Complement Lenses with Immutable Baseline $k_0$:** Cell state $c = (\ell_{\text{live}}, b_{\text{managed}}, k_0, R_{\text{displaced}})$ where $k_0$ (`origin`) is set *only* on `unmanaged → managed`, preserved verbatim across all `managed → managed` transitions (including consented `--take-over` over drift, which appends drift to $R_{\text{displaced}}$), and cleared *only* on return to `unmanaged`. Six orthogonal modes over prefix-tree paths (`link`, `seed`, `copy`, `block[id]`, `patch`, `absent`), explicit `Consent` (`Refused | Applied`), and 2-phase withdraw-then-install switching.
4. **Typed Lease Graph ($\mathcal{R}$) & Reversible Lifecycle Units:** Explicit GC root sum type $\mathcal{R} = \mathcal{R}_{\text{gen}} \sqcup \mathcal{R}_{\text{proc}} \sqcup \mathcal{R}_{\text{project}} \sqcup \mathcal{R}_{\text{pin}} \sqcup \mathcal{R}_{\text{displaced}}$ with complete CLI CRUD (`grip lease`), plus honest separation of reversible **Units** (`up`/`down`/`status`) from explicitly flagged one-way **Triggers** (`one_way = true`).

### 2.3 Seven Minimal, Orthogonal Axioms (A1–A7)

| Axiom | Name | Formal Requirement |
|---|---|---|
| **A1** | **Monoidal Layer Closure & Pure Evaluation** | $(\mathcal{L}, \triangleright, \mathbf{0})$ is an associative monoid with identity and `Mask` tombstones over acyclic DAG `extends` and uniform `EnvExpr`; evaluation is total and effect-free (`effects = []`). |
| **A2** | **Pin Monotonicity & Transport Invariance** | Completing $\Lambda$ over $(\Pi \times \Sigma)$ never moves existing pins; mirrors/routes never alter admitted digests; `trust_grade` is explicit. |
| **A3** | **Execution Faithfulness** | Host ABI coupling $\mathcal{A}$, `runtime_contract` exports, and `Purity ∈ {Hermetic, LiveEditable, ImpureHost}` are explicit and observable; `--pure` isolates ambient state. |
| **A4** | **Generalized Constant-Complement Factorization** | Settled worlds factor as $\text{Managed} \times \text{Without}$ over prefix-tree paths with immutable $k_0$, six orthogonal modes (`link`, `seed`, `copy`, `block`, `patch`, `absent`), explicit `Consent`, and 2-phase switch. |
| **A5** | **Crash & Concurrent-Edit Conservation** | No live user byte, pre-Gripsack baseline $k_0$, or complement edit ($K^c$ in `block`/`patch`/`seed`) is lost under kill, power loss, or concurrent writer; every remedy stays inside `grip` (preserving Assumption A5). |
| **A6** | **CALM Lease Safety & Complete Lease CRUD** | Monotone store growth needs shared coordination only; non-monotone `gc` excludes writers and never deletes any digest reachable from $\mathcal{R}$; every non-rebuildable memory has C, R, U, D. |
| **A7** | **Reified Preview Dualism & $k \le 3$ Completeness** | Every preview (`diff`/`plan`) emits a cryptographic `PlanDigest` consumable by `apply --expect`; every reporting surface streams schema-locked `--jsonl` (`Rec<s>`) / `UnifiedPatch` / `collet.loc.v1` so every task in $\mathcal{B}_{\text{grip}}$ factors in $k \le 3$ stages under Collet C1 (Zero-Scraping) and C2 (Zero-Retyping). |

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

*(Note: Alongside `G01`–`G28`, the 13 core 1.7.4 workflows that already pass — `init`, `check`, `lock`, `update`, `sync`, `run`, `shell`, `apply`, `rollback`, `generations`, `gc`, `add`/`remove`, `hook` — remain green in `docs/basis/tasks.toml`, giving an exact measurable baseline progression from **13 / 28** in 1.7.4 → **28 / 28** at `2.0-M5`, verified at compile time by `tests/basis.rs` with `include_str!` keeping `effects = []`.)*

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

- **Core model (`The-model-in-Lean`):** Machine-checked in Lean 4.35.0 & 4.37.1 with zero `sorry` and standard axioms only (covering `Layer` monoid, immutable $k_0$, `double_displace_preserves_origin`, `old_forget_breaks_undo`, `old_single_carried_clobbers_origin`, `Consent`, `absent`, `seed`, 2-phase prefix-tree switch, and `patch` key-map lens).
- **Shipped Rust kernel & refinement:** Delivered per milestone (`2.0-M2`..`2.0-M5`) in `proofs/Kernel/` and `proofs/Model/Refinement.lean`, calibrated by `Tauten.Calibrate` in `proofs/Audit.lean` (`python3 scripts/local_ci.py proofs`).
- **Executable completeness:** Verified at compile time via `tests/basis.rs` (`include_str!` over `docs/basis/{tools,tasks}.toml`), keeping `[components.*] effects = []` intact.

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
