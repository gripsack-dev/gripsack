---
rfc: "2026-12-31-monoidal-layers-and-spec-lock"
title: "Monoidal Layer Algebra, Acyclic DAG extends, Masking, Uniform EnvExpr, and Spec-Addressed Lock"
status: accepted
implementation: in-progress
authors:
  - tarek
created: 2026-12-31
updated: 2026-12-31
issue: https://github.com/gripsack-dev/gripsack/issues/941
milestone: "2.0-M2: Monoidal Layer Algebra & Spec-Addressed Lock"
supersedes: []
superseded_by: []
blocked_on: []
---

# RFC: Monoidal Layer Algebra, Acyclic DAG `extends`, Masking, Uniform `EnvExpr`, and Spec-Addressed Lock

- **Tracking issues:** [#941](https://github.com/gripsack-dev/gripsack/issues/941) (`M2.1`), [#942](https://github.com/gripsack-dev/gripsack/issues/942) (`M2.2`), [#943](https://github.com/gripsack-dev/gripsack/issues/943) (`M2.3`), [#944](https://github.com/gripsack-dev/gripsack/issues/944) (`M2.4`)
- **Companion RFCs:** [Master Model & Completeness Basis](2026-12-31-model-and-completeness-basis.md), [Generalized File Lenses](2026-12-31-generalized-file-lenses.md), [Observation, Execution & Leases](2026-12-31-observation-execution-and-leases.md)
- **Axioms realized:** **A1** (Monoidal Layer Closure & Pure Evaluation), **A2** (Pin Monotonicity & Transport Invariance), **A3** (Purity & Host ABI Coupling)

## Summary and motivation

Auditing Gripsack 1.7.4 against first principles exposed four structural cracks in intent composition and pinning:

1. **Non-monoidal layers:** `extends` is capped at depth 1 (`E0127`) and layers are add-only ("nothing is removed", D-0016), forcing users to split shared base layers whenever one machine needs a specialization (`laptop-docked` extending `laptop`, #515) or wants to retract an inherited tool, file, hook, or variable.
2. **Fragmented value grammars:** `PATH` is banned in `[env]` (`E0123`), no other environment variable (`MANPATH`, `PKG_CONFIG_PATH`, `LD_LIBRARY_PATH`, `PYTHONPATH`) can extend the caller's value, `{ tool, path }` is spelled differently across `[env]`/`[files]`/`[hooks]` vs `bin` launchers, and `{ symlink = "..." }` rejects `~/` targets (`E0106`, #932).
3. **Tool-name-keyed lock (`E0120`):** Keying `gripsack.lock` by bare `ToolName` forces global uniqueness of tool names across the entire file, forbidding `[environments.py311]` and `[environments.py312]` (or overriding machine layers) from binding two versions of `python` or `gcc` in one workspace. Re-resolving also drops unknown sibling `[tool.<platform>]` subtables (#824), checks host libraries against the locking machine even for other environments (#516), and omits publisher trust grades (#494).
4. **Conflated `path:` purity:** `path:` tools are unhashed live symlinks into the workspace rather than store snapshots, silently breaking rollback exactness whenever a local tool file is edited (#935).

This RFC replaces all four ad-hoc rules with two clean algebraic structures: the **Layer Override Monoid $(\mathcal{L}, \triangleright, \mathbf{0})$** and the **Spec-Addressed Lock $\Lambda : (\Pi \times \Sigma) \rightharpoonup \mathsf{Pin}$**, plus an explicit split between hermetic `path:` and live `editable:`.

## Observable behaviour

### 1. Acyclic DAG `extends` and `Patch<T>` masking (`M2.1`, #941)

```toml
[tools]
rg = "github:BurntSushi/ripgrep@14"
docker-cli = "github:docker/cli@27"

[environments.work]
extends = ["linux-base"]

[environments.laptop]
extends = ["work", "wsl"]

[environments.laptop-minimal]
extends = ["laptop"]
[environments.laptop-minimal.tools]
docker-cli = { remove = true }      # Patch::Mask tombstone
[environments.laptop-minimal.env]
HTTPS_PROXY = { remove = true }     # clears inherited var
```

- `extends` accepts any finite acyclic DAG. Linearization is deterministic: `default` first, every extended environment before any environment that extends it, first occurrence kept, matching 1.7's flat order at depth 1.
- `E0127` narrows strictly to self-reference, duplicate direct entry, and cycles (reporting the cycle path).
- Any key in `tools`, `env`, `files`, `hooks`/`units`, or `mirrors` may be masked with `{ remove = true }`. A later layer that re-declares the key (`Patch::Put`) revives it cleanly.

### 2. Uniform `EnvExpr` and value grammar (`M2.2`, #942)

```toml
[env]
MANPATH = { prepend = [{ tool = "ripgrep", path = "doc" }, { home = ".local/share/man" }] }
PKG_CONFIG_PATH = { append = [{ tool = "openssl-dev", path = "lib/pkgconfig" }] }
PATH = { append = [{ home = "bin" }] }
LEGACY_FLAG = { unset = true }

[files]
"~/.local/bin/editor-helper" = { symlink = "~/workspace/tools/helper" }
```

- One atom grammar (`Literal`, `{ tool = "NAME" [, path = "REL_OR_GLOB"] }`, `{ home = "REL" }` / `"~/..."`, `{ caller = true }`, `{ dest = "~/..." }`) and one `EnvExpr` algebra (`Set`, `Prepend`, `Append`, `Unset`) apply across `[env]`, `[files]`, `[hooks]`/`[units]`, `bin` launchers, and external symlinks.
- Existing 1.7 `gripsack.toml` string and list forms keep identical semantics.

### 3. Spec-Addressed Lock v2 `(Platform, SpecDigest)` & trust grades (`M2.3`, #943)

```toml
# gripsack.toml — valid in 2.0 (E0120 removed across environments)
[environments.py311.tools]
python = "conda:python@3.11"

[environments.py312.tools]
python = "conda:python@3.12"
```

```toml
# gripsack.lock (version = 2)
version = 2

[[pin]]
spec = "8f4b2c91a03e71d4"
names = ["python"]
source = "conda:python@3.11"
trust_grade = "upstream_digest"

[pin.linux-x86_64]
tree = "..."
bin = { python3 = "bin/python3" }
glibc = "2.28"
# Unknown sibling platforms such as [pin.linux-aarch64] are preserved byte-for-byte.
```

- Two environments (or an overriding layer) can declare the same `ToolName` with different specs. Each unique `(Platform, SpecDigest)` gets one `[[pin]]` entry.
- `trust_grade` is recorded explicitly on every pin: `"attested"` (verified publisher checksum/SLSA/cosign attestation), `"upstream_digest"` (verified against GitHub API release asset digest), or `"mirror_tofu"` (downloaded and hashed on first lock without independent upstream digest).
- `runtime_contract` records ABI requirements (`glibc`, `host_libraries`) and optional declarative tool env exports (consumed by `M5.1`).
- Host library checks (`E0223`) during `grip lock` apply only to tools reachable by the locking environment when cross-locking for other machines via `[defaults] glibc` / `[environments.NAME] glibc`.

### 4. Hermetic `path:` vs Live `editable:` (`M2.4`, #944)

```toml
[tools]
my-scripts = { path = "tools/scripts", bin = ["deploy"] }       # Purity::Hermetic (hashed into store/)
dev-tool   = { editable = "tools/dev-cli", bin = ["dev-cli"] }  # Purity::LiveEditable (live workspace mount)
```

- `path:` hashes its workspace tree into `store/DIGEST`, records `tree` in the lock and generation, and rolls back byte-for-byte across generations.
- `editable:` mounts the live workspace directory directly without a store copy and explicitly reports `purity: "live_editable"` in `grip env --jsonl`, `grip status`, and `grip diff`.

## Proof obligations

All decision logic lives in `crates/gripsack-kernel` (`no_std`, zero dependencies, Aeneas subset) and is proved in Lean 4 + calibrated by `Tauten.Calibrate` in `proofs/Audit.lean`:

| Module | Function | Lean Theorems | Calibrating Mutant |
|---|---|---|---|
| `gripsack-kernel::layer_dag` | `linearize` | `layer_dag_deterministic`, `layer_dag_topological`, `layer_dag_unique`, `layer_dag_depth1_compat`, `layer_dag_rejects_cycles` | Reversing parent order or dropping cycle check breaks `layer_dag_topological` / `layer_dag_rejects_cycles` |
| `gripsack-kernel::overlay` | `resolve_overlay`, `resolve_overlay_sorted` | `overlay_monoid_assoc`, `overlay_monoid_id`, `overlay_mask_clears_prior`, `overlay_reput_after_mask`, `overlay_order_independent`, `overlay_prefix_free` | Ignoring `Mask` tombstone breaks `overlay_mask_clears_prior` |
| `gripsack-kernel::env_expr` | `compose_env` | `env_expr_assoc`, `env_expr_unset_clears`, `env_expr_prepend_order` | Swapping prepend/append order breaks `env_expr_assoc` |
| `gripsack-kernel::lock` | `plan` (keyed by `(PlatformId, SpecDigest)`) | `plan_keyed_by_spec_covers`, `plan_complete_monotone`, `plan_update_moves_named_specs`, `plan_preserves_other_platforms` | Moving an unchanged `(Platform, SpecDigest)` under `Complete` breaks `plan_complete_monotone` |

Host assumptions remain A1–A6 (`docs/spec/architecture.md`). Publisher attestation cryptographic verification and TOML/lock parsing remain tested + fuzzed in Rings 1–3.

## Design and boundaries

- **Ring 0 (`gripsack-kernel`):** `layer_dag.rs`, upgraded `overlay.rs`, `env_expr.rs`, upgraded `lock.rs`. Zero I/O, zero dependencies.
- **Ring 1 (`gripsack-manifest`):** unified `ValueAtom` / `EnvExpr` AST in `model.rs` and `lower/`, DAG-based `layers.rs`, Lock v2 codec in `lock/` with clean read-only v1 upgrade path, `Source::Path` (hermetic) vs `Source::Editable` (live).
- **Ring 2 (`gripsack-engine`):** `lock/driver.rs` drives `(Platform, SpecDigest)` resolution and `trust_grade` verification; `env/prepare/` publishes `path:` into `store/` and restricts live-tree mounting to `editable:`.
- **Retire / Delete in same milestone PRs:**
  - `M2.1`: Delete depth-1 `extends` restriction in `layers.rs::order` & `lower/`; delete add-only assumption in `overlay.rs` (evolve in place, no `overlay_v2.rs`).
  - `M2.2`: Delete duplicate `EnvValue`/`HookValue`/`LaunchArg` lowerers; delete `~/` ban on `ExternalTarget` and `VarName` hard ban on `PATH`.
  - `M2.3`: Delete global `DeclarationCode::DuplicateTool` (`E0120`) check, `layers::declaring`, bare `NameId`-keyed `lock::plan`, and single-platform `LockedTool` lossy writer.
  - `M2.4`: Delete unhashed live-symlink path for `Source::Path`; narrow `EnvDigest::with_trees` strictly to `Source::Editable`.

## Compatibility and reversibility

- **Manifests:** 100% backward-compatible for valid 1.7.4 `gripsack.toml` files (except `path:` tools now snapshot hermetically by default; users relying on live edits switch to `editable = "REL"`).
- **Lockfiles:** `grip lock` / `grip update` upgrades `version = 1` locks deterministically to `version = 2` preserving all pinned digests; `grip check` / `--locked` reports a clear upgrade diagnostic on v1 locks once v2 is active.
- **Reversibility:** `gripsack.toml` and `gripsack.lock` live in Git; `version = 2` fails cleanly with `E0201` on 1.x binaries without mutating anything.

## Alternatives

1. **Keep `ToolName`-keyed lock and force users to rename tools (`python311`, `python312`):** Rejected — leaks lock indexing implementation details into user manifests and breaks polymorphic environment layers.
2. **Keep `path:` unhashed and only document the rollback caveat:** Rejected — silently violates rollback exactness for local tools; splitting `path:` vs `editable:` makes purity explicit in types and observations.

## Evidence and rollout

- Delivered sequentially in `2.0-M2` via [#941](https://github.com/gripsack-dev/gripsack/issues/941) → [#942](https://github.com/gripsack-dev/gripsack/issues/942) & [#943](https://github.com/gripsack-dev/gripsack/issues/943) → [#944](https://github.com/gripsack-dev/gripsack/issues/944).
- Closes basis tasks `G01`–`G08` in `docs/basis/tasks.toml` (`tests/basis.rs`).

## Unresolved questions

None. All design choices are settled for `2.0-M2`.

## Decision log

- **2026-12-31 (Accepted):** Owner accepted $\mathcal{M}_{\text{grip}}$ Layer Override Monoid, uniform `EnvExpr`, Spec-Addressed Lock v2, and `path:` / `editable:` split as part of the Gripsack 2.0 first-principles redesign.
