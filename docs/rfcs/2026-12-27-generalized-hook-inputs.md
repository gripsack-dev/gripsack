---
rfc: "2026-12-27-generalized-hook-inputs"
title: "Generalized hook inputs over the Ring 0 overlay calculus"
status: draft
implementation: not-started
authors:
  - tknawara
  - gemini-carbon
created: 2026-12-27
updated: 2026-12-27
issue: "https://github.com/gripsack-dev/gripsack/issues/795"
milestone: "1.3: generalized hook inputs"
supersedes: []
superseded_by: []
blocked_on:
  - "https://github.com/gripsack-dev/gripsack/issues/826"
  - "https://github.com/gripsack-dev/gripsack/issues/805"
---

# RFC: Generalized hook inputs over the Ring 0 overlay calculus

> **Relationship to existing RFCs:** Builds on and generalizes accepted baseline [`2026-12-25-hook-inputs.md`](2026-12-25-hook-inputs.md) ([#795](https://github.com/gripsack-dev/gripsack/issues/795)) and folds hook dependency selection, scheduling, and invalidation directly into [`2026-12-27-ring0-calculi.md`](2026-12-27-ring0-calculi.md) ([#826](https://github.com/gripsack-dev/gripsack/issues/826), Milestone `1.2: Ring 0 calculi core & proved foundation`). Per the owner's clean-architecture directive (2026-12-27), this design drops 1.1 `watch` / `D1` backward-compatibility constraints (`HOOK-7`) and retires the bespoke `watch.rs` plumbing of [`2026-12-05-hook-watch.md`](2026-12-05-hook-watch.md) ([#608](https://github.com/gripsack-dev/gripsack/issues/608)). Once accepted by the owner, `supersedes` becomes `["2026-12-25-hook-inputs", "2026-12-05-hook-watch"]`.

## Summary and motivation

In Gripsack's architecture ([`docs/spec/architecture.md`](../spec/architecture.md)), a home deployment resolves environment layers, `home/` trees, `[files]` entries, and `bin` commands into one deterministic overlay (`kernel::overlay` in [`2026-12-27-ring0-calculi.md`](2026-12-27-ring0-calculi.md)), stages immutable objects, switches `current`, converges `$HOME`, and then runs every due post-converge hook.

Today, hooks sit half-outside that pure model, split across three ad-hoc mechanisms:

1. **Ad-hoc tuple serialization and host-path leakage in Ring 2 (`deploy/stage.rs`).** A hook's base identity is computed by calling `serde_json::to_vec` on an anonymous Rust tuple `(script_tree, &program, &argument, &env)` (or `((…), bin)`). When `hook.env` or `#!/usr/bin/env` resolves a `{ tool, path }` reference, `stage.rs` hashes the **host-expanded filesystem string** (embedding the local `$GRIPSACK_HOME/store/…` or checkout prefix into the digest), and for a `path:` tool it hashes only the directory path string—so editing files inside a `path:` tool silently leaves dependent hooks stale ([`deploy.md`](../spec/deploy.md#hooks)).
2. **Bespoke per-hook workspace walks (`deploy/watch.rs`, `#608`).** 1.1's `watch = ["glob"]` uses a daemon-like key name, sees only raw workspace paths (firing on shadowed base-layer edits while missing layer switches, tool-generated files, `[env]` changes, and `[tools]` updates), runs a separate recursive filesystem walk per hook using an unproved Ring 1 matcher (`home::matches`), and wraps the JSON-tuple digest in a second SHA-256 layer (`gripsack-hook-watch-v1`).
3. **Compatibility-constrained layering and opaque digests in the 2026-12-25 baseline (`#795`).** [`2026-12-25-hook-inputs.md`](2026-12-25-hook-inputs.md) rightly added deployed destinations (`~/…`, `/…`) and manifest `[env]` variables (`{ env = "NAME" }`), but—to preserve 1.1 digests bit for bit (`HOOK-7`)—kept the `watch` key and `deploy/watch.rs`, wrapped `D1` inside a **third** nested SHA-256 (`gripsack-hook-inputs-v1`), omitted direct `{ tool = "NAME" }` dependencies (forcing users to watch `~/.local/bin/NAME`, which breaks when `[environments.remote] bin = "/usr/local/bin"` moves the command directory under `#610` or when `bin = []`), left multi-hook workflows (`merge-settings` → `bootstrap` → `verify` in the 1.1.4 field report) relying on numeric filename prefixes without failure gating or transitive invalidation, and collapsed all inputs into one opaque 32-byte digest so `grip plan` ([#793](https://github.com/gripsack-dev/gripsack/issues/793)) could never state *which* input made a hook due.

This RFC—scheduled as **Priority 2** (`1.3: generalized hook inputs`, immediately after `1.2: Ring 0 calculi core & proved foundation`)—replaces all legacy hook-watch plumbing with **one unified Ring 0 input-dependency and scheduling algebra (`gripsack_kernel::inputs`)** over `kernel::overlay` and `kernel::glob::path`:

- **One key for declared dependencies (`inputs = […]`)** covering all five closed namespaces of a resolved Gripsack generation:
  1. **Overlay destinations** (`"~/.config/app/**"` or `"/etc/app.conf"`), evaluated over `kernel::overlay`'s resolved slots (covering `home/`, `home.NAME/`, `[files]`, `#612` `whole` directory links, `#613` external links, and `#611` command launchers);
  2. **Workspace source files** (`"inputs/**"`), observed in a single shared confined workspace pass;
  3. **Manifest variables** (`{ env = "EDITOR" }`), over effective folded `[env]` + `hook.env` bindings (never caller env);
  4. **Resolved tools and subtrees** (`{ tool = "bat" }` or `{ tool = "inter", path = "extras/otf/**" }`), independent of `[home] bin` and hashing live workspace content for `path:` tools;
  5. **Predecessor hooks** (`{ hook = "merge-settings" }`), inducing a statically cycle-checked DAG in Ring 0 with lexicographic tie-breaking, transitive Merkle invalidation, and predecessor-failure gating.
- **Unified projection (`hook.env`)**: every projected binding in `hook.env` (`"literal"`, `"~/…"`, `{ tool = "NAME" [, path = "…"] }`, and statically checked `{ dest = "~/…" | "/…" }`) lowers into the exact same Ring 0 `InputAtom` domain, guaranteeing rollback safety without the workspace and automatic invalidation without repeating paths.
- **One canonical single-layer Merkle framing (`gripsack-hook-v2`)** with retained per-atom summaries `(kind, key, atom_sha256)` (never variable values) in `generations/N/manifest` and `hooks/NAME`, enabling a proved Lean theorem that **every due hook with a prior receipt has a non-empty, exact list of changed input reasons** for `grip plan`.
- **Full legacy cleanup**: deletes `crates/gripsack-engine/src/deploy/watch.rs`, Ring 1's `home::matches`, `Hook.watch` (`E0102`, no tombstones), `gripsack-hook-watch-v1`, and `stage.rs`'s `serde_json::to_vec` hook tuple hashing.

**Outside this decision:** Turing-complete expressions or string interpolation (`gripsack.toml` remains pure data); reading or passing arbitrary caller environment variables; pre-converge or multi-phase hook execution; hashing live unmanaged bytes in `$HOME`; and project/session-wide tool projection (`#539` and `#687`, which remain in `1.5: authoring comfort` and compose seamlessly with `{ env = "NAME" }` once decided).

## Observable behaviour

```toml
[tools]
bat  = "github:sharkdp/bat"
data = { path = "tools/app-data", bin = [] }

[files]
"~/.config/app/fragments/base.json" = { copy = "configs/app/base.json" }
"~/.config/systemd/user/backup.timer" = "copy"

[env]
EDITOR = "hx"

[hooks]
reload-units = {
  run    = "hooks/reload-units",
  inputs = ["~/.config/systemd/user/backup.*"],
}
merge-settings = {
  run    = "hooks/merge-settings",
  env    = {
    DATA_DIR  = { tool = "data", path = "fragments" },
    BASE_FILE = { dest = "~/.config/app/fragments/base.json" },
  },
  inputs = ["~/.config/app/fragments/**"],
}
editor-config = {
  run    = "hooks/editor-config",
  inputs = [{ env = "EDITOR" }, { tool = "bat" }],
}
verify-app = {
  run    = "hooks/verify-app",
  inputs = [{ hook = "merge-settings" }, { hook = "editor-config" }],
}
```

### Clean-break surface changes from 1.1

| Area | 1.1 (`#608`) / 2026-12-25 baseline (`#795`) | `1.3: generalized hook inputs` |
|---|---|---|
| Hook dependency key | `watch = […]` | `inputs = […]` (`watch` is refused as an unknown key, `E0102`, no tombstones) |
| Supported selectors in `inputs` | Workspace globs (`1.1`); + destination globs & `{ env }` (`#795`) | Destination globs (`~/…`, `/…`), workspace globs (`rel/…`), `{ env = "NAME" }`, `{ tool = "NAME" [, path = "GLOB"] }`, `{ hook = "NAME" }` |
| Projected `hook.env` forms | `"literal"`, `"~/…"`, `{ tool = "NAME" [, path = "GLOB"] }` (host path string hashed; `path:` tool edits missed) | Same + `{ dest = "~/…" \| "/…" }` (checked against resolved `kernel::overlay`); all lower to host-independent `InputAtom`s and hash `path:` tool bytes |
| Execution order & failure handling | Lexicographic name order only; every other due hook runs even when a prerequisite hook fails | Topological order over `{ hook = "NAME" }` edges with lexicographic `HookName` tie-break (`E0133` on cycles); failed predecessor blocks its transitive dependents (exit 3, receipt untouched) while unrelated hooks still run |
| Digest & receipt format | `serde_json` tuple → `gripsack-hook-watch-v1` (`D1`) → `gripsack-hook-inputs-v1`; `hooks/NAME` holds 64 hex chars | Single canonical Merkle root `gripsack-hook-v2` over sorted `gripsack-hook-atom-v2` digests; `hooks/NAME` and `generations/N/manifest` retain `(kind, key, atom_sha256)` summaries |
| `grip plan` hook output | Lists hook name only; cannot explain which input changed | Lists due hooks in scheduled order with exact changed input `(kind, key)` reasons (never variable values) |

### Operator walkthrough

```console
$ echo '{"v":2}' > configs/app/base.json
$ grip plan
Would create a generation for `default`
  install  ~/.config/app/fragments/base.json (copy, from configs/app/base.json)
  run hook merge-settings (env BASE_FILE, destination ~/.config/app/fragments/base.json)
  run hook verify-app (hook merge-settings)

$ grip apply
Applied generation 2
Ran hook merge-settings
Ran hook verify-app

$ grip apply
# settled: no generation, no writes, no hooks run (T7)
```

- **Layer isolation:** Editing `home/.config/systemd/user/backup.timer` when `home.work/` shadows it under `grip apply work` leaves `reload-units`'s overlay destination atom unchanged: no hook runs. Switching `grip apply` ↔ `grip apply work` changes the resolved slot and runs `reload-units`.
- **Whole-directory links (`#612`) and command launchers (`#611`):** `"~/.config/app/**"` matches both a directory deployed as `whole = true` at `~/.config/app` (`**` matches zero components) and leaf-expanded files below it. Watching `~/.local/bin/tsserver` or `{ tool = "server" }` invalidates when a launcher's recipe or interpreter pin changes.
- **Custom command directory (`#610`):** `{ tool = "bat" }` invalidates `editor-config` when `bat` updates regardless of whether `[environments.remote] bin = "/usr/local/bin"` moved command links out of `~/.local/bin`.
- **Drift isolation (`#805`):** Editing a deployed `copy` in `$HOME` reports drift (`E0501`) without changing the generation's slot digest and without triggering repair (`Settle::Drifted`), so no hook runs.
- **Predecessor failure gating:** If `merge-settings` exits non-zero, `hooks/merge-settings` remains unrecorded, `verify-app` is reported as blocked by `merge-settings` (neither executed nor recorded), `reload-units` (independent) still runs if due, and `grip apply` exits 3. The next `grip apply` retries `merge-settings` and then `verify-app`.
- **Offline rollback:** `grip rollback 1` with the workspace checkout moved aside compares `generations/1/manifest`'s retained `Hook` summaries against `hooks/*`, runs due hooks in generation 1's retained topological order using retained scripts in `private/`, and never opens the workspace.

## Proof obligations

All Ring 0 code lives in `gripsack-kernel` (`no_std` + `alloc`, `#![forbid(unsafe_code)]`, Aeneas subset: iterative `while` loops, `checked_*`, `slice::get`, no closures, no `dyn`, byte vectors instead of string types), extracted via Charon + Aeneas and audited in `proofs/Audit.lean` to Lean's three standard axioms.

### 1. Component-wise path globbing in `gripsack_kernel::glob`

```rust
/// Matches `candidate` components against `pattern` components:
/// - a component equal to `b"**"` matches zero or more candidate components;
/// - any other component matches one candidate component via `glob::matches`.
/// Implemented as an iterative single-remembered-`**` pass in O(|pattern| * |candidate|).
pub fn path(pattern: &[Vec<u8>], candidate: &[Vec<u8>]) -> bool;

/// Sound directory-pruning predicate: whether some strict descendant `dir ++ rest`
/// (with `rest` non-empty) can match `pattern`.
pub fn can_enter_below(pattern: &[Vec<u8>], dir: &[Vec<u8>]) -> bool;

/// Whether `pattern` matches `dir` literally component-for-component and continues
/// strictly below `dir` (so traversing through a symlink at `dir` must be refused).
pub fn requires_literal_dir(pattern: &[Vec<u8>], dir: &[Vec<u8>]) -> bool;
```

**Why iterative single-remembered-`**` is exact:** Between consecutive `**` components, a segment $B = (P_1, \dots, P_k)$ consists of unary per-component predicates (`glob::matches(P_r, c)`), so every match of $B$ consumes fixed length $k$. If $B$ matches at index $i$ and also at $j > i$, the remaining suffix `candidate[i + k..]` strictly contains `candidate[j + k..]`; because `** · rest` is suffix-upward-closed, backtracking across an earlier `**` is never needed. This eliminates the $O(2^n)$ worst-case backtracking of Ring 1's recursive `home::components` and keeps the Lean termination measure identical in shape to `glob::matches`.

Lean 4 theorems (`proofs/Kernel/Glob.lean`):
1. **`path_total`**: `glob::path`, `can_enter_below`, and `requires_literal_dir` terminate without panic or overflow on all inputs (`Tauten.Total`).
2. **`path_literal_iff_eq`**: when no component of `pattern` is `b"**"` or contains `b'*'` or `b'?'`, `glob::path(pattern, candidate) == true` iff `pattern == candidate` (`HOOK-4`; full reference-matcher equivalence joins `#510`).
3. **`can_enter_below_sound`**: for all `pattern`, `dir`, and non-empty `rest`, `glob::path(pattern, dir ++ rest) == true` implies `can_enter_below(pattern, dir) == true` (workspace directory pruning never misses a matching leaf).

Mutants (`proofs/mutants.py`):
- compare a literal pattern as a component prefix rather than full length (breaks `path_literal_iff_eq`);
- make `**` consume at least one component instead of zero-or-more (breaks `path_total` / zero-component `DIR/**` matching on `#612` whole-directory slots, calibrated by a zero-component theorem `path_doublestar_zero`);
- return `false` in `can_enter_below` after a single wildcard component when `pattern` ends in `**` (breaks `can_enter_below_sound`).

### 2. Unified Input Selection, Canonicalization, Diffing & DAG Scheduling in `gripsack_kernel::inputs`

```rust
#[repr(u8)]
pub enum InputKind {
    Script = 0,
    Interpreter = 1,
    CommandDir = 2,
    HookEnv = 3,
    Destination = 4,
    Variable = 5,
    Tool = 6,
    Hook = 7,
    WorkspaceFile = 8,
}

pub struct AtomDigest {
    pub kind: InputKind,
    pub key: Vec<u8>,
    pub digest: [u8; 32],
}

pub enum DiffOp {
    Added,
    Removed,
    Modified,
}

pub struct AtomDiff {
    pub kind: InputKind,
    pub key: Vec<u8>,
    pub op: DiffOp,
}

pub struct HookRecord {
    pub digest: [u8; 32],
    pub atoms: Vec<AtomDigest>, // canonical: strictly ascending by (kind, key)
}

pub enum DueReason {
    Repair,
    Unrecorded,
    Changed(Vec<AtomDiff>), // guaranteed non-empty
}

pub enum HookDisposition {
    UpToDate,
    Due(DueReason),
    Blocked { failed_predecessor: u32 },
}

/// Ascending, deduplicated indices `i` of `candidates` matched by some pattern in `patterns`.
/// Used uniformly over resolved `kernel::overlay` destinations, tool tree entries, and workspace listings.
pub fn select_paths(patterns: &[Vec<Vec<u8>>], candidates: &[Vec<Vec<u8>>]) -> Vec<usize>;

/// Sorts atoms by `(kind, key)` and deduplicates equal `(kind, key)` entries (keeping first/equal digest).
pub fn canonicalize(atoms: &[AtomDigest]) -> Vec<AtomDigest>;

/// Exact symmetric difference + modification list over two canonical atom slices.
pub fn diff_atoms(recorded: &[AtomDigest], target: &[AtomDigest]) -> Vec<AtomDiff>;

/// Pure Kahn topological schedule with min-`HookId` (lexicographic `HookName`) tie-breaking.
/// `edges` holds `(predecessor, dependent)` pairs over `0..hook_count`.
/// Returns `Ok(order)` or `Err(unscheduled_cycle_vertices)`.
pub fn schedule_hooks(hook_count: usize, edges: &[(u32, u32)]) -> Result<Vec<u32>, Vec<u32>>;

/// Decides whether a hook is blocked by a failed predecessor, up-to-date, or due (with exact reason).
pub fn decide_due(
    recorded: Option<&HookRecord>,
    target: &HookRecord,
    repair: bool,
    required_predecessors: &[u32],
    failed_in_run: &[u32],
) -> HookDisposition;
```

Lean 4 theorems (`proofs/Kernel/Inputs.lean`):
1. **`select_paths_spec`** (`HOOK-3`): total; $i \in \text{select\_paths}(P, C) \iff i < |C| \land \exists p \in P,\ \text{glob::path}(p, C[i])$; strictly ascending (no duplicates); invariant under permutation or duplication of `patterns`.
2. **`canonicalize_spec`** (`HOOK-5`): total; output is strictly ascending by `(kind, key)`, idempotent, and permutation/duplication-invariant when equal keys carry equal digests.
3. **`diff_atoms_empty_iff_eq`** (`HOOK-6`): total; for canonical slices `a` and `b`, `diff_atoms(a, b).is_empty()` iff `a == b`. Consequently, whenever `recorded` and `target` have distinct canonical atom lists, `Changed(diffs)` is non-empty (`inputs_due_iff_diff_nonempty`).
4. **`schedule_hooks_spec`** (`HOOK-7`, replacing 1.1 digest-freeze `HOOK-7`): total; `Ok(order)` is a permutation of `0..hook_count` respecting every edge `pos(u) < pos(v)`; when `edges` is empty, `order == [0, 1, …, hook_count - 1]` (lexicographic name order); returns `Err` iff `edges` has no valid topological ordering (contains a cycle or out-of-range self-loop).
5. **`decide_due_spec`** (`HOOK-8`): total; returns `Blocked` iff some `p` in `required_predecessors` appears in `failed_in_run` (even when `repair` is true); otherwise returns `Due(Repair)` when `repair` is true, `Due(Unrecorded)` when `recorded` is `None`, `UpToDate` when `recorded.digest == target.digest` and `diff_atoms` is empty, and `Due(Changed(diffs))` with non-empty `diffs` when canonical atoms differ.
6. **`deploy::same` preservation**: unchanged (`DEP-28`); `generation.hooks` (including `digest`, `atoms`, and `after`) participates in `generation.rest()`, so any hook input change produces a new generation when `apply` runs.

Mutants (`proofs/mutants.py`):
- stop `select_paths` after the first match, skip the last candidate, or require `all` patterns instead of `any` (3 mutants, all killed by `select_paths_spec`);
- drop trailing remaining elements of `recorded` in `diff_atoms` (killed by `diff_atoms_empty_iff_eq` on input removal);
- use LIFO / max-index tie-break or accept `order.len() < hook_count` in `schedule_hooks` (2 mutants, killed by `schedule_hooks_spec`);
- check `repair` before `failed_in_run` in `decide_due` (killed by `decide_due_spec`).

**Host assumptions and tested boundaries:** Relies on existing A1–A6 (notably A4 SHA-256 collision resistance for Merkle root faithfulness, A2 durability of `hooks/NAME` unlink before spawn and atomic receipt write after `exit 0`, lowered onto `#826`'s `kernel::fs_plan`). Confined workspace file reading, mid-read inode/length stability checks, SHA-256 byte framing, and `RealSpawn` process execution remain Ring 2/3 responsibilities tested over `MemFs` (including `MemFs::explore` crash cuts) and real-binary `e2e` fixtures.

## Design and boundaries

### Triage: Structured Input Projection (`hook.env`) vs Pure Invalidation (`hook.inputs`)

A generalized hook model must distinguish **what invalidates a hook** from **what bindings are projected into its process environment**, without inventing overlapping keys later or breaking offline rollback:

1. **Every projected binding in `hook.env` is automatically an input (`InputKind::HookEnv`)**:
   - `VAR = "literal"` and `VAR = "~/path"`: projected into the hook's environment (expanding `~/` to `$HOME/path` at launch) and hashed in `InputKind::HookEnv` by tag + relative text (never host `$HOME`).
   - `VAR = { tool = "NAME" [, path = "GLOB"] }`: projected to the store tree path (or workspace directory for `path:` tools) and hashed by `(tool_name, content_tree_sha256, resolved_rel_path)`—eliminating 1.0's host-path string leak and fixing `path:` tool edit blindness.
   - `VAR = { dest = "~/…" | "/…" }` (**new in 1.3**): checked in Ring 1 (`home_plan` / `grip check`) to ensure the exact `Destination` exists in the environment's resolved `kernel::overlay` (`E0132` otherwise), projected to `$HOME/…` or `/…` at launch, and hashed by the destination slot's `(mode, object, exec, private)`. On `grip rollback N` without a workspace, generation `N` has already converged that destination before hooks run, so `$VAR` points to the exact rolled-back file.
2. **Why `hook.inputs` stays pure invalidation (no synthetic `$GRIP_INPUT_*` or `stdin` JSON)**:
   - Hooks that run system tools (`systemctl --user daemon-reload`, `fc-cache`, `dconf`) read standard locations in `$HOME` and expect an clean environment and EOF on `stdin`. Injecting unsolicited JSON on `stdin` or synthetic env arrays would pollute subprocesses; authors who want a path in an environment variable bind it explicitly in `hook.env`.
3. **Why `{ workspace = "REL" }` in `hook.env` and caller `inherit = ["VAR"]` are rejected**:
   - In `hooks.rs`, a hook runs from `$GRIPSACK_HOME/private/<DIGEST>/<script>` with `cwd = $HOME`. Projecting a raw `$WORKSPACE/REL` path into `hook.env` would break on `grip rollback N` when the checkout is moved aside or on another branch. Non-public files that a hook must read across rollbacks belong in a `{ tool = "…" }` tree or a deployed destination, not an unarchived checkout pointer.
   - Passing or hashing caller environment variables (`inherit`, `#607`/`#712`) makes generation digests depend on the invoking shell, leaks secret hashes, and invalidates receipts across terminals and cron runs.
4. **Zero-churn growth into `1.5: authoring comfort` (`#539`, `#687`)**:
   - `#539` (`[env] X = { tool = "NAME", path = "lib" }`) and `#687` (project `.gripsack/tools/NAME` links) are environment/project features, not hook syntax. `InputKind::Variable`'s value framing reserves tag `0x03` (`ToolTree { tree_sha256, rel_path }`), so when `#539` lands in `1.5`, `inputs = [{ env = "LD_LIBRARY_PATH" }]` tracks tool-backed `[env]` variables automatically with zero syntax or kernel change.

### Ring-by-ring ownership

- **Ring 0 (`gripsack-kernel`)**:
  - `glob.rs`: `matches`, `path`, `can_enter_below`, `requires_literal_dir`.
  - `inputs.rs`: `select_paths`, `canonicalize`, `diff_atoms`, `schedule_hooks`, `decide_due`. Sees only byte slices, integer IDs, and `[u8; 32]` digests.
- **Ring 1 (`gripsack-manifest`, zero ports, `MAN-1`)**:
  - `model.rs` & `lower/hooks.rs`: replaces `Hook.watch` with `Hook.inputs: Vec<Spanned<InputSelector>>` (`Workspace`, `Destination`, `Variable`, `Tool`, `Hook`) and adds `HookValue::Destination`. `watch` is refused as `E0102` with help ``the keys of a hook are `run`, `env` and `inputs` ``.
  - Static validation in `read` and `home_plan`:
    - `E0107`: malformed workspace, destination, or tool `path` glob (`~` or `/` alone, trailing `/`, `.` or `..`, empty component, NUL, partial `**`, or workspace glob with literal `.git` prefix).
    - `E0105` / `E0102` / `E0103`: invalid `VarName` (including `PATH`) or `HookName`, unknown table keys, or wrong value types in `inputs` / `env` tables.
    - `E0121`: unknown `tool` in `hook.inputs` or `hook.env`.
    - `E0132` (**new: unbound hook input reference**): `{ env = "NAME" }` never set in any `[env]`, `[environments.*.env]`, or this hook's `env` (checked in `read`); `{ hook = "NAME" }` absent from the resolved environment's active hooks (checked in `home_plan` across every environment during `grip check`); `{ dest = "DEST" }` in `hook.env` absent from the resolved `kernel::overlay` destinations of the environment (checked in `home_plan`).
    - `E0133` (**new: hook dependency cycle**): `home_plan` lowers `{ hook = "NAME" }` edges into `kernel::inputs::schedule_hooks` and reports any cycle (`a -> b -> a`) with primary and secondary spans.
  - `home.rs`: deletes `home::matches` (calling `kernel::glob::path` everywhere for `[home] exclude`, `[files]` `exclude`, `{ tool, path }`, and hook inputs). `wanted(m)` includes `hook_globs: Vec<Glob>` so workspace hook inputs are listed once. `HomePlan.hooks` is emitted in scheduled topological order, carrying selected overlay destination indices (via `inputs::select_paths` over `#826`'s resolved `kernel::overlay` entries), folded `[env]` values, referenced tools (added to `HomePlan.tools` for fetching and GC pinning), workspace globs, and `predecessors`.
- **Ring 2 (`gripsack-engine`)**:
  - **Deletes `crates/gripsack-engine/src/deploy/watch.rs`.**
  - **Single-pass workspace input observation (`deploy/inputs.rs`)**: when any active hook has `InputSelector::Workspace`, traverses reachable workspace directories once using `glob::can_enter_below` and `glob::requires_literal_dir` (never entering `.git`, `$GRIPSACK_HOME`, or directory symlinks; refusing matched symlinks, special files, non-UTF-8 names, or mid-read inode/length changes with `E0509`), caching file SHA-256 digests across hooks that match overlapping files. With no workspace selectors, zero workspace input walk occurs.
  - **Canonical `gripsack-hook-v2` Merkle framing** (replacing `serde_json::to_vec` tuple hashing):
    ```text
    atom_sha = SHA-256("gripsack-hook-atom-v2\0" || u8(kind) || u64le(len(key)) || key || u64le(len(fp)) || fp)
    hook_sha = SHA-256("gripsack-hook-v2\0"      || u64le(n) || (u8(kind) || u64le(len(key)) || key || atom_sha[32]) × n)
    ```
    where `fp` encodes:
    - `Script (0)`, key `""`: `script_tree_sha256[32]`
    - `Interpreter (1)`, key `""`: `0x01 || framed(tool_name) || tool_tree_sha256[32] || framed(rel_path)` for `env NAME`, or `0x02 || framed(program) || opt_framed(arg)` for a machine path
    - `CommandDir (2)`, key `""` (included iff `plan.bin` is non-default): `framed(bin_dest)`
    - `HookEnv (3)`, key `var_name`: `0x01 || framed(lit)` | `0x02 || framed(under_home)` | `0x03 || framed(tool) || tree_or_entry_sha256[32] || framed(rel)` | `0x04 || framed(dest) || slot_fp`
    - `Destination (4)`, key `dest_path`: `slot_fp = framed(mode_word) || slot.object[32] || u8(slot.exec) || u8(slot.private)` (excluding `displaced`)
    - `Variable (5)`, key `var_name`: `0x00` (unset) | `0x01 || framed(lit)` | `0x02 || framed(under_home)` | `0x03` (reserved for `#539`)
    - `Tool (6)`, key `tool_name` (or `tool_name\0glob`): `0x01 || tool_tree_sha256[32]` (for `path:` tools, the confined workspace tree digest!) or `0x02 || u64le(m) || (framed(entry_rel) || entry_sha256[32] || u8(exec)) × m`
    - `Hook (7)`, key `predecessor_name`: `predecessor_hook_sha256[32]`
    - `WorkspaceFile (8)`, key `workspace_rel_path`: `file_bytes_sha256[32]`
  - **Retained generation and receipt records (`deploy/generation.rs`, `deploy/hooks.rs`)**:
    - `generation::Hook` retains `digest`, `atoms: Vec<AtomSummary>`, `after: Vec<String>`, and launch fields (`script`, `program`, `argument`, `machine`, `env`), ordered in scheduled execution order.
    - `hooks/NAME` stores `{ "format": 2, "digest": "<HEX>", "atoms": […] }`, unlinked and parent-synced before hook start and atomically replaced via `kernel::fs_plan` (`commit::replace`) on `exit 0`. (If an old 64-hex-char receipt is encountered on disk, `recorded` parses its digest with empty `atoms`, treating a mismatch as `Changed` on upgrade without failing `E0509`.)
    - `stage::present` and `stage::missing` check `hook.script` and store-backed `hook.program` / `hook.env` digests alongside `generation.slots` so `generations`, `doctor`, and `rollback` agree on hook object availability (`E0508`).
- **Ring 3 (`gripsack-host`)**: untouched.
- **Ring 4 (`gripsack-cli`)**:
  - `plan` (text and `--json`) and `plan --rollback N` render due hooks in scheduled order alongside their `DueReason` (`repair`, `unrecorded`, or `Changed` `(kind, key)` list, never variable values).

## Compatibility and reversibility

Per the owner's 2026-12-27 clean-architecture directive, this RFC intentionally prioritizes a single coherent algebra over 1.1 backward-compatibility shims:

- **Manifest clean break:** `watch` on a hook table is removed and refused as `E0102` (with a help line pointing to `inputs`). Existing 1.1 workspaces using `watch = ["…"]` rename the key to `inputs = ["…"]` with identical workspace-glob semantics.
- **Digest clean break (`HOOK-7` retired):** Every hook moves to the single canonical `gripsack-hook-v2` Merkle digest. On the first `grip apply` after upgrading, existing hooks compute a `v2` digest differing from their 1.0/1.1 64-hex-char receipt in `hooks/NAME`, run once (harmless by the idempotence contract of hooks, D-0038), and write a `format: 2` atom receipt.
- **Retained generations across upgrade:** `Generation` deserializes missing `atoms` / `after` with `#[serde(default)]` so pre-1.3 generations in `$GRIPSACK_HOME/generations/` remain readable by `generations`, `status`, `gc`, `doctor`, and `rollback`.
- **Reversibility:** Every slice is isolated by ring; reverting before release restores `Hook.watch` and `v1` receipts at the cost of one hook rerun.

## Alternatives

1. **Preserve 1.1 `watch` and wrap `D1` inside `gripsack-hook-inputs-v1` ([`2026-12-25-hook-inputs.md`](2026-12-25-hook-inputs.md)).** Avoids a one-time hook rerun and key rename on upgrade, at the permanent cost of three nested hash schemes (`serde_json` tuple + `hook-watch-v1` + `hook-inputs-v1`), keeping `deploy/watch.rs`, keeping host-path string leakage and `path:` tool staleness, lacking `{ tool }` and `{ hook }` selectors, and having no per-input `plan` explanations. Rejected per owner clean-architecture directive.
2. **Add a separate `after = ["HOOK"]` key instead of `{ hook = "NAME" }` in `inputs`.** Introduces a fourth key on hook tables and splits ordering from transitive invalidation (requiring authors to copy-paste predecessor `inputs` into verification hooks). Making `{ hook = "NAME" }` an `InputSelector` gives topological ordering, transitive Merkle invalidation, and failure gating from one declaration.
3. **Keep lexicographic name order (`10-merge`, `20-verify`) without `{ hook = "NAME" }`.** Forces artificial numeric prefixes across layered `[environments.NAME.hooks]` tables, still requires duplicating predecessor `inputs` onto `20-verify`, and runs `20-verify` even after `10-merge` fails. Under `schedule_hooks`, workspaces without `{ hook = "…" }` still get exact lexicographic name order.
4. **General build graph / pre-apply hook phases / live `$HOME` file hashing.** Pre-apply hooks mutate machine state before a generation is admitted; hashing live `$HOME` turns unmanaged user edits (drift) into hook runs and breaks offline rollback.

## Evidence and rollout

Sequenced in Milestone **`1.3: generalized hook inputs` (#64)** immediately after **`1.2: Ring 0 calculi core & proved foundation` (#48 / #826)** and **`#805`** (`deploy::settle`):

1. **Slice 1 — [#812](https://github.com/gripsack-dev/gripsack/issues/812) Spec (`manifest.md`, `deploy.md`, `select.md`, `cli.md`, `decisions.md`, `pending.txt`).** Specify `Hook.inputs`, `Hook.env` `{ dest }`, `E0132` and `E0133`, `glob::path`, `kernel::inputs`, `gripsack-hook-v2` Merkle framing, receipt `format: 2`, failure gating, and `watch` retirement. Gates: `test`.
2. **Slice 2 — [#813](https://github.com/gripsack-dev/gripsack/issues/813) Ring 0 Kernel & Lean Proofs (`glob::path` + `kernel::inputs`).** Implement iterative `glob::path`, `can_enter_below`, `requires_literal_dir` (replacing Ring 1 `home::matches` with differential test coverage) and `gripsack_kernel::inputs` (`select_paths`, `canonicalize`, `diff_atoms`, `schedule_hooks`, `decide_due`); prove all Lean 4 theorems, calibrate all mutants, and commit one fresh `cargo tauten proofs` record for the milestone. Gates: `test`, `proofs`, `e2e`.
3. **Slice 3 — [#814](https://github.com/gripsack-dev/gripsack/issues/814) Unified `inputs` Surface, Overlay Destinations, Tools, Single-Pass Workspace Walk & `watch.rs` Deletion.** Replace `Hook.watch` with `Hook.inputs`, wire `Destination` selectors over `#826`'s `kernel::overlay`, `Tool` selectors (including `path:` tool tree digests and `#610` custom `bin` independence), `HookValue::Destination` (`{ dest }`), single-pass workspace observation, `gripsack-hook-v2` framing, `stage::present`/`missing` hook object checks, and **delete `crates/gripsack-engine/src/deploy/watch.rs`**. Gates: `test`, `e2e`.
4. **Slice 4 — [#815](https://github.com/gripsack-dev/gripsack/issues/815) Manifest `[env]` Variables, `{ hook = "NAME" }` DAG Scheduling/Failure Gating & Per-Input `plan` Reasons.** Wire `{ env = "NAME" }` (`E0132`) and `{ hook = "NAME" }` (`E0132`, `E0133`), topological execution and predecessor-failure blocking in `hooks::run_due`, per-atom receipt persistence in `hooks/NAME`, and per-input due reasons in `grip plan` (text and `--json`, feeding `#793`), plus reference docs (replacing `#816`'s temporary 1.1.5 workaround note) and the complete 3-hook field-report e2e fixture. Gates: `test`, `e2e`.

## Unresolved questions

1. **Key rename confirmation:** This draft renames `watch` → `inputs` (refusing `watch` with `E0102` and a pasteable help line) so the key accurately reflects input-addressed dependencies (`destination`, `workspace`, `env`, `tool`, `hook`) rather than a filesystem daemon. Confirm `inputs` (vs keeping the key spelled `watch` over the same unified algebra).
2. **`{ tool = "NAME", path = "GLOB" }` zero-match policy in `hook.inputs` vs `hook.env`:** In `hook.env`, `{ tool = "NAME", path = "GLOB" }` must resolve to a concrete single path to bind `$VAR` (`E0126`, as in `[files]`). In `hook.inputs`, should `path = "GLOB"` allow matching zero-or-more entries of the tool's tree (like destination and workspace globs in `inputs`), or require at least one match? **Proposed:** zero-or-more in `hook.inputs` (uniform with destination and workspace globs in `inputs`), exact single entry in `hook.env` (uniform with `[files]`).

## Decision log

- **2026-12-27 (Draft filed):** Drafted per owner direction to generalize `#795` (`2026-12-25-hook-inputs.md`) as Priority 2 (`1.3: generalized hook inputs`, Milestone #64) immediately after `1.2: Ring 0 calculi core & proved foundation` (#48 / #826), without 1.1 backward-compatibility constraints and with full deletion of legacy `watch.rs` / multi-layer `D1` digest plumbing.
