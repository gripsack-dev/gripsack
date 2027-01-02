# AGENTS.md — working agreements for gripsack

Your tools, environments and dotfiles in one TOML file. Gripsack reads
`gripsack.toml`, pins every input in `gripsack.lock`, runs commands in named
environments (`grip run`, `grip shell`) and deploys a home workspace as
generations in a hash-addressed store, with rollback. Since the 1.0 rewrite
([#497](https://github.com/gripsack-dev/gripsack/issues/497)), `main` holds
six crates and only what earns its place. `grip` implements `init`, `check`,
`lock`, `update`, `sync`, `run`, `shell`, `plan`, `apply`, `rollback`,
`generations`, `status`, `gc`, `doctor`, `self-update`, `add`, `remove`,
`adopt`, `release`, `env` and `hook`; `docs/spec/cli.md` has the table. 2.0 is planned in
[#958](https://github.com/gripsack-dev/gripsack/issues/958): `docs/spec/model.md`
says what a complete Gripsack is and `docs/spec/pending.txt` what it lacks.

Every decision is a pure function over data and every effect is a small command
that something else interprets. Decisions live in the kernel and are proved;
drivers interpret commands over ports; adapters implement the ports. Read
`docs/spec/architecture.md` first, then the spec of the component you touch.

## Build & test — docker first

Run the gates in containers, not on the host. The host has no toolchain
contract; the image does. Images build with BuildKit.

```
python3 scripts/local_ci.py test          # compose test (fmt, clippy, Rust tests, cargo-tauten check, architecture and spec checks) + Python script tests
docker compose run --build --rm model     # TLC: models/*.tla pass, each models/mutants/*.cfg is rejected
docker compose run --build --rm e2e       # offline flow tests: the real binary and a fake release host
docker compose run --build --rm audit     # cargo audit, core + helper locks
python3 scripts/local_ci.py proofs        # extraction drift, Lean 4 build, axiom audit and in-Lean Tauten.Calibrate
python3 scripts/release.py prepare        # release assets → ./dist/
python3 scripts/release.py verify         # artifact checks: static binary, SBOM, versions, checksums, installer
python3 scripts/check_architecture.py     # the six crates, their rings, dev-dependencies and tauten.v2.toml
python3 scripts/check_spec.py             # specs, claims, proofs, Audit.lean calibrations, codes, tests and module headers agree; --issues FILE: closed issues
```

The local Buildbot runs the required gates declared in [`.ci/pilot.json`](.ci/pilot.json)
via `scripts/local_ci.py` (see Workflow): `test`, `e2e`, `audit`, `proofs`,
`model`, `package` and `smoke`. Optional and only when asked: `fuzz`,
`scripts/check_reproducible.sh`. Never dispatch fuzz without an owner request.

`--build` after every source change or the image runs stale code. Host
`cargo test` / `pytest e2e` are fine for fast iteration; always finish
with the compose gates. `./dist/` and `target/` may contain root-owned
files (container mounts) — delete via docker or `sudo`.

Scope is Linux/WSL x86_64 only (`PLATFORM-LINUX-X64-2026-10-09`).
Other architectures, macOS and native Windows are out of scope until an
explicit owner decision.

The `model` gate runs TLC on a private copy inside the image
(`scripts/check_models.sh`). Run by hand, TLC writes `states/` and `*_TTrace_*`
next to the model: commit models and cfgs, never run debris. A counterexample
is kept as a cfg under `models/mutants/` that must FAIL, with the property it
breaks on its `\* expect:` line, not as a committed trace.

## Storage hygiene — standing owner authorization

`STORAGE-HYGIENE-2026-10-30`: when capacity blocks work, reclaim inactive
rebuildable caches or relocate cold artifacts to the verified Seagate archive
without asking again. Delete non-rebuildable copies only after independently
verifying a complete retained copy. Preserve active work, source/uncommitted
changes, published releases, backups, checkpoints and unbacked failure evidence.
Record paths, hashes, retained locations and measured space recovery.

Docker execution does not determine where its files live. On the current
workstation, Docker-managed storage is on **B:**, Ubuntu's VHDX is on **C:**,
and the Seagate cold archive is **D:** (`/mnt/d/CI-Archive`). A bind mount of
`~/workspace/.../target` writes into Ubuntu on C:, even when Cargo runs in Docker.
Prefer a Docker-managed named target/cache volume for development iteration;
ordinary image-build layers already use Docker storage. Host editor checks can
also create Ubuntu caches. Verify volume identity and capacity, not drive letters
alone, before relocation. Never move live controller state onto an unchecked
filesystem or change an admission floor without an explicit owner decision.

`STORAGE-FAST-96-2026-10-31` is that explicit temporary exception: the owner
selected a 96-GiB physical B: reserve for the current drive until the 4-TB
replacement. The system-volume 128-GiB and state-volume 64-GiB floors remain;
no qualification gate is waived. Restore B:'s 128-GiB reserve when commissioning
the replacement drive and recording its new storage identity.

Follow [the storage flow](docs/operations/storage.md).
No blanket Docker/volume pruning, deletion of unmatched evidence, or unannounced
WSL shutdown. Preserve in-use editor libraries rather than killing the editor.
Guest free space and Windows VHDX space are different measurements.
Start and stop Docker Desktop as the normal owning account. Elevation is only
for the specific disk/ACL maintenance step; do not launch Docker from that
elevated shell afterward. A successful compaction is not proof of usable WSL
permissions or preserved engine identity: verify both and run a retained image.


## Gripsack 1.0: spec, then proof, then code

1.0 is a rewrite ([RFC](docs/rfcs/2026-12-04-gripsack-0-7.md), #470). Its design lives in [`docs/spec/`](docs/spec/README.md): one current contract per component, [the architecture](docs/spec/architecture.md) and a [decision log](docs/spec/decisions.md). Where an older section of this file disagrees with a spec, the spec wins.

**Before you change a file,** read the spec named on its first line (`//! Spec: docs/spec/NAME.md`).

**To change a component:**

1. **Spec.** Edit the interface, transition table or claims in `docs/spec/`. A new design choice gets a record in `decisions.md`. A change to a contract the RFC fixes needs the owner.
2. **Proof.** New decision logic is a pure function in `gripsack-kernel`. Translate it (`sh proofs/refresh.sh`), prove its claims in Lean, and add them to `claims` and `calibrationSpecs` in `proofs/Audit.lean` so `Tauten.Calibrate` calibrates every theorem. Nothing calls it yet.
3. **Code.** Wire it in and add the tests the claims name, each with its `claim: ID` marker.

**Rules that the gates enforce.** Fix the code, never the check:

- A decision lives in `gripsack-kernel`. A driver in `gripsack-engine` observes, calls the kernel and performs the commands it returns; it has no `if` about what should happen.
- `gripsack-kernel`, `gripsack-manifest` and `gripsack-engine` never name `std::fs`, `std::net`, `std::process`, `std::env` or a clock. Effects go through a port in `gripsack_engine::port`, passed as a parameter. A function gets only the ports it needs.
- No `unwrap`, `expect`, `panic!`, indexing, unchecked arithmetic, wildcard arm over our own enums, `todo!` or `dbg!` outside tests. No `#[allow]`: an exception is `#[expect(lint, reason = "…")]`, and the kernel has none.
- Never add a Tauten baseline or weaken `tauten.v2.toml` effect/dependency budgets, widen a dependency allowlist, weaken or delete a claim, close a theorem with `sorry`, or regenerate an expected file to make a check pass. If a rule is wrong, change the spec in its own pull request and say why.
- When the rule cannot decide, refuse with a diagnostic that says what to write. Do not add a heuristic.
- Every user-visible failure is a `Diagnostic` with a code from [`docs/spec/cli.md`](docs/spec/cli.md), a fixture and a help line. A new `Code` needs a directory under `crates/gripsack/tests/fixtures/diagnostics/`, or `every_code` fails.
- A command prints nothing: it writes to the `Output` it is given (`line` for a result, `say` for what it was asked to say, `progress` for the rest) and returns `Result<Outcome, Report>`.

**Gates:** `test` (includes `cargo-tauten check`, `scripts/check_architecture.py`, `scripts/check_spec.py`), `proofs` (`cargo-tauten proofs`), `model`, `e2e`.

**Tauten** is 2.11.0 (`v2.11.0`), pinned by immutable GHCR image digests in `Dockerfile` (`ghcr.io/tauten-dev/tauten-cli:v2.11.0`) and `proofs/Dockerfile` (`ghcr.io/tauten-dev/tauten-lean:v2.11.0`, with prebuilt `/opt/tauten-machine`) (#498, #804, #853, #856, #906, #910, D-0124). Its configuration lives in `tauten.v2.toml` (zero baseline debt; no `[package.metadata.tauten]` or `tauten-baseline.json`): `gripsack-kernel`, `gripsack-manifest`, `gripsack-engine` (and all intra-crate `engine_*` sub-components) and `gripsack-cli` are locked to `effects = []` (compiler-backed MIR/HIR proof of zero ambient `fs`/`net`/`process`/`env`/`clock`/`unsafe`/`ffi` effects via Lean-proved `tauten-analyzer-kernel`), inward `allowed_deps` + `require_component_coverage = true` enforce the ring DAG and the layers inside `gripsack_engine`, without a ratchet (`TAU-M002`, `TAU-M003`, D-0119), `[startup]` enforces `#[tauten::startup]` capability minting, forbids every raw ambient call outside it (`strict_ambient = true`, no ratchet) and bans production test mocks (`TAU-S050`, `TAU-S051`), `[persisted]` locks on-disk state/manifest shapes and the Conda helper protocol in `tauten-persisted.lock` (`TAU-P001`) and refuses a serde boundary that is neither locked nor listed in `exempt_types` (`TAU-P002`), `[protocol]` enforces source-annotated `#[tauten::must_finish]` linear obligations (`TAU-R006`), denies dropped `JoinHandle`s (`TAU-A020`) and panicking `extern "C"` exports (`TAU-U003`), and `[structure]` enforces cognitive-complexity, nesting, SLOC, ADT-surface, and zero-panic budgets (`TAU-C001..C004`, `TAU-U004`) without a ratchet. The gate is shown live by `scripts/tauten_planted.py` (in the `test` stage): `tests/tauten-planted/` plants violations of `TAU-E001` (direct & transitive), `TAU-M002`, `TAU-M004`, `TAU-M005`, `TAU-A020` and `TAU-U003`, and `cargo-tauten check` must report exactly those (#498, #853).

**What to reach for** (Tauten's trigger table, `cargo tauten init --agent-guide`, as it applies here):

| When you write | Use | Enforced by |
|---|---|---|
| I/O, a clock, the environment or a process in Rings 0–2 and 4 | A port of `gripsack_engine::port`, passed as a parameter | `TAU-E001` |
| The same in `gripsack-host` | The narrow part of `gripsack_host::authority::Authority` the adapter was handed (`Files`, `Root`, `ReadRoot` for who only reads, `Clocks`, `Environment`, `Processes`, over `tauten::cap`). Only `main` calls `Authority::acquire`; a closure captures the part it uses, never the whole | `TAU-S050`, `TAU-E001` |
| A type written to disk or sent to another program | `#[tauten::persisted]`, then `cargo tauten persisted --record` | `TAU-P001`, `TAU-P002` |
| A type that only reads another project's format | An entry in `[persisted].exempt_types`, with the reason | `TAU-P002` |
| A bounded number or string at a boundary | `#[tauten::refined(expr, serde)]` | the compiler |
| A handle or transaction that must be closed | `#[tauten::must_finish]` | `TAU-R006` |
| A decision | A pure function in `gripsack-kernel`, proved in Lean; elsewhere `#[tauten::pure]` | gate `proofs`, `TAU-E001` |

Logic of `gripsack-host` that needs no effect goes in a module of the component `host_pure` (D-0122). `cargo tauten advise --markdown` lists what is left to improve. Its `ADV-PURE-LEAN` is a heuristic: mark `#[tauten::pure]` only on a function that takes no port, and never in `gripsack-kernel`, which takes no dependency and is proved in Lean. A capability, check or proof tool that another project would write the same way belongs in Tauten: open an issue there and use it once it ships, with no wrapper or exemption here (D-0123). No rule is ratcheted (D-0119, D-0120): split what exceeds a limit, and do not add a ratchet or an exemption.

**Proof runs.** A change to `crates/gripsack-kernel` or `proofs/` runs `python3 scripts/local_ci.py proofs` (which runs `cargo-tauten proofs` inside `ghcr.io/tauten-dev/tauten-lean:v2.11.0`): Charon/Aeneas extraction drift check, `lake build` against prebuilt `/opt/tauten-machine`, axiom audit, and single-session in-Lean `Tauten.Calibrate` (`runCalibrationMulti`) directly inside `proofs/Audit.lean` (no Python `mutants.py` or committed `claims.json`).


## Where things are

Six crates, one per ring plus the binary (authority-free code lives in pure components; the binary holds `main` and wiring). Dependencies point down the table only;
`cargo-tauten check` (in the `test` gate, configured by `tauten.v2.toml`) proves
via MIR/HIR fixed-point analysis that pure components (`gripsack-kernel`,
`gripsack-manifest`, `gripsack-engine`, `gripsack-cli`) perform zero ambient
effects and that every component obeys its inward `allowed_deps`.
`scripts/check_architecture.py` (same gate) checks the inward
edges of the Cargo manifests, the dev-dependencies, that `tauten.v2.toml` keeps
its locks and a closed `external_deps` for every component, rustls-only
enforcement, and that `gripsack-cli` names neither the host nor ambient authority.

| Path | Ring | Contents |
|---|---|---|
| `crates/gripsack-kernel` | 0 | Pure decisions in the Aeneas subset, `no_std`, no dependencies, proved in Lean under `proofs/`. Carried: `block` (K5), `generation`, `publication` (numbering and floor), `ids` (K6) and `retention` (K4). Consolidated 1.2 calculi: `overlay` (unified layer/file/command/part resolution, `#840`), `fs_plan` (barrier-checked filesystem plans & compilers, `#843`), `env_admit` & `discover` (`#511`), `repair` (unified live-root-aware classification, `#790`), `patch` (some keys of a file, `#948`), `release` (`#949`), `select`, `glob`, `tree`, `mirror`, `lock`, `version`, `deploy`, `converge`, `admission`, `capture`, `cooldown`, `prefix`, `script_notice` |
| `crates/gripsack-manifest` | 1 | The `gripsack.toml` reader and typed model, the `gripsack.lock` codec, `resolve`, the home plan, diagnostics as data. No capability parameters. Built: the reader (`read`, `syntax`, `lower/`, `model`, `names`, `spec`, `layers`), `diag` and the lock codec (`lock/`: model, reader, writer, the text of each block kept as written, staleness by name and spec digest) and `resolve` (the join of file, lock, environment and host facts: `E0215`, `E0220`, `E0401`, `E0402`); the home plan is a skeleton |
| `crates/gripsack-engine` | 2 | `port/` (`FsRead`, `Fs`, `Net`, `Spawn`, `Locks`, `LockDirs`, `Host`, `Clock`, `Spool`, each with its in-memory fake; `MemFs` and the crash explorer; one conformance suite per port), `fetch/` (the fetch driver: verified download, hardened unpacking through the port, seal and publish; which request carries a token, ELF facts, `mirrors.rs`: which mirror rule routes a request, `github.rs`: release lists, `checkout.rs`: running `git` through `Spawn`, and `fetch/conda/`: the helper protocol 5 (`solve`, `download`), the helper through `Spawn`, the lock's package records, verified archives into Package objects, the scripts that are not run; `locate.rs`: where the helper is (`GRIPSACK_CONDA_HELPER`, else the pinned release asset fetched into the store); `relocate.rs`: rewriting the build prefix; `prefix.rs`: a prefix from its packages by hard link; `tool.rs`: one `conda:` tool from its solve to its prefix), `store/` (the tree digest, staging, sealing and publishing by rename under the two roots `store/` and `private/`, the modes and the `format` of the state directory; `launcher.rs`: command launchers), `lock/` (`driver`: complete or update a lock over the kernel's plan, and `--locked` and `lock --check` over `FsRead` alone; `infer`: strip, commands and ELF facts of an unpacked tree; a `conda:` tool is solved by `fetch/conda/tool.rs`, `W0308` included), `workspace` (discovery through `FsRead`, `init`, reading the two files), `state` (where `$GRIPSACK_HOME` is, the directory opened, and what its root files say), `session` (`env.sh` and `env.fish`), `env/` (`prepare`: fetch, the checkout of a `git:` tool, the prefix of a `conda:` tool, the links of a `path:` tool and `envs/DIGEST`; `roots`: process roots whose lock outlives `grip`, and project roots; `launch`: the plan and `exec`; `sync` and `run` in the order of `models/Launch.tla`), `deploy/` (stage, commit, converge, recover; `overview`: what `generations` and `status` show, through `FsRead`; the machine's mirrors), `update` (`grip self-update`: the newest release, the verified download, and the binary replaced by rename), `gc/` (`inventory`: the roots, manifests and objects, and `envs/` as a second inventory; `sweep`: rename into `staging/`, then remove; `collect`, `preview` and `apply`'s `prune` over `kernel::retention::plan`; `verify`: `grip doctor`, its checks through `FsRead` and `--repair`). Never names an adapter |
| `crates/gripsack-host` | 3 | `authority` (what `main` takes from the system, once: the root, the clocks, the environment and the right to start programs) and the adapters: `fs/` (`RealFs` over the `*at` syscalls), `net/` (bounded HTTPS over rustls with the proxy, the trust roots and the tokens, `RealNet`, `TempSpool`), `proc/` (bounded spawn, `RealSpawn`, and `HelperSpawn`, which starts the pinned Conda helper from a sealed image with a closed environment; `PinnedHelper`, the binary's helper capability), `locks` (`FlockLocks`), `host` (`host_facts`), `clock`, `budget` (the elapsed-time budget `net` and `proc` share) |
| `crates/gripsack-cli` | 4 | Core tier, never the host: `cli.rs` (clap types), `commands/` (one per command, each `fn(args, caps, out) -> Result<Outcome, Report>`, effects through port traits; `commands/lock.rs` is `lock` and `update`, `commands/env.rs` is `sync`, `run` and `shell`, `commands/deploy/` is `plan`, `apply`, `rollback` and `release`, `commands/self_update.rs` is `self-update` over the engine's `update`; `commands/state/` is `generations` and `status`; `commands/doctor.rs` is `doctor`), `output.rs` (`Output`: the only place a command writes, with what is a result, a statement and progress), `render.rs` (a diagnostic as text over `annotate-snippets`, and as JSON), `exit.rs` (`Outcome`, `status`) |
| `crates/gripsack` | wiring | `grip`: `main.rs` builds the adapters (`RealFs` from `/`, the `Host` snapshot, the current directory, `RealNet`, `RealSpawn`, the `FlockLocks` of `locks/` and of `roots/processes/`) and builds the `Output` over the two streams and wires them into `gripsack-cli`, with the clock, the locks of a directory, the running binary's path and a `--version`-bounded `RealSpawn` for `self-update`. `tests/`: `help.rs` and `snapshots/help/` (`CLI-1`), `diagnostics.rs` and `fixtures/diagnostics/CODE-what/` (`CLI-2`: a workspace, its `args`, `expected.stderr` and `expected.json` for every `Code`; `BLESS=1` rewrites them), `exit.rs` (`CLI-4`), `basis.rs` (`BASIS-1`, `BASIS-2`) |
| `tools/conda-helper` | — | The separately locked, pinned Rattler helper (it solves and downloads, protocol 5; no Gripsack crate, it compiles the engine's `fetch/conda/protocol.rs`), its offline test against a local channel and its release packaging |
| `fuzz/` | — | The fuzz targets: `archive`, `lock`, `manifest` |
| `models/` | — | TLA+ models for TLC (D-0014): `Launch.tla` (locks, process roots, gc, live-root repair `#790`) and `Splice.tla` (one block destination under concurrent edits), each with the cfg that must pass and `mutants/*.cfg` that must be rejected (`Lifecycle.tla` and `PublicationBatch.tla` retired by `proofs/Model/`, `#490`, `#843`, `#842`). `relational/`: the Alloy 6 model of a switch, its ledger, the lock and `gc`, run by hand with `calibrate.py`; no gate runs it (#950) |
| `proofs/` | — | Lean project (`ghcr.io/tauten-dev/tauten-lean:v2.11.0` with prebuilt `/opt/tauten-machine`): `Extracted/` (Charon + Aeneas translation, one Lean module per kernel module, written by `cargo-tauten proofs extract`, committed), `Kernel/` proofs, `Model/` closed deployment proofs over `Tauten.Machine` (`T1`–`T4`, `T7`, `DEP-14`, `DEP-19`, `DEP-43`, `FSP-2`, `FSP-3`, `#490`, `#843`), `Audit.lean` (required claims, axiom audit, single-session in-Lean `Tauten.Calibrate` `runCalibrationMulti` over `calibrationSpecs` and `modelCalibrationSpecs`), `gate.sh` (invoked by `cargo-tauten proofs`), `refresh.sh` |
| `tests/tauten-planted/` | — | A workspace of planted Tauten violations, one per rule the `test` gate stands on, with its own `Cargo.lock`; never a member of the real workspace |
| `tests/corpus/` | — | Recorded inputs and results for inference: `assets/` (245 releases, the result for each) and `trees/` (27 archive listings, strip and commands). Append-only, each sealed by its `sealed.txt`, checked by `check_spec.py` (`SEL-9`) |
| `e2e/` | — | pytest flow tests against the real binary (`test_cli`, `test_check`, `test_discovery`, `test_init`, `test_env`, `test_machines`, `test_documented_examples` (`CLI-6`), `test_trees`, `test_roots`, `test_modes`, `test_links`, `test_plan_check`, `test_credentials`, `test_proxy`, `test_mirrors`, `test_self_update`, `test_installer`, `test_displaced` (`status` and `doctor` over a real home)) with a fake release host; `envs.py` is a workspace with a hand-written lock and a loopback HTTPS host for its tools; `github.py` is GitHub, another GitHub, a file host, a git host, a Conda channel and a download mirror of them behind a `CONNECT` proxy that re-signs TLS |
| `scripts/` | — | `local_ci.py`, `release.py`, `check_architecture.py`, `check_spec.py` (specs against claims, proofs, `Audit.lean` calibration specs, models, tests, module headers and the diagnostic codes, and the append-only corpus; planned evidence is listed in `docs/spec/pending.txt`, and `local_ci.py test` checks its issues are open), `test_command_table.py` (the help snapshots against the command table of cli.md), `tauten_planted.py` (the planted v2.0 violations `cargo-tauten check` must report, #498, #853), `check_pins.py`, `check_models.sh` (the `model` gate), fuzz and reproducibility drivers |
| `docs/rfcs/` | — | Dated design contracts and the [RFC registry](docs/rfcs/README.md). New work starts in [GitHub issues](https://github.com/gripsack-dev/gripsack/issues) |
| `docs/spec/` | — | Living component specs (PR #496); `model.md` is the sort graph, the memory ledger and the axioms, and `check_spec.py` fails on a hole that `pending.txt` does not list |
| `docs/basis/` | — | `tools.toml` (what each command takes and gives) and `tasks.toml` (`G01` to `G28`, `W01` to `W13`), checked by `crates/gripsack/tests/basis.rs`. A pull request that ships a planned tool sets it to `shipped` with its evidence and raises `SHIPPED` |
| `docs/operations/` | — | Workstation operator runbooks (storage) |

## Contracts to read before changing behavior

- The 1.0 RFC (PR #491) fixes the product: schema, lock, commands, state and
  the deployment model. `docs/spec/` (PR #496) fixes how it is built; a change
  to a contract the RFC fixes needs the owner and an RFC amendment.
- [RFC registry](docs/rfcs/README.md) — earlier contracts and their status.

## Hard rules

- **rustls only, never openssl** — the musl static binary is the north
  star; openssl breaks it.
- **Kernel code** (`gripsack-kernel`): no IO, no floats, no `dyn`, no
  dependencies, `no_std`. Change it together with its Lean proofs; the
  `proofs` gate checks the committed translation has not drifted.
- **The engine never names an adapter.** Every effect is a port method, so
  every driver runs against the in-memory fakes with faults injected. A
  decision found above ring 0 is a defect in the design: move it into the
  kernel and prove it.
- **One proof language for decisions and models.** Every Ring 0 decision and
  crash-semantics theorem is proved in Lean 4 over the shipped Rust (no TLAPS,
  Verus, or hand-mirrored Rust shadow models); outside Ring 0, TLC checks
  cross-process OS lock protocols (`models/`) and surgical `#[cfg(kani)]`
  harnesses check bounded bit-precise safety of Ring 1–3 parsers and
  capability/FFI boundaries (RFC `2026-12-27-verification-boundaries`, #825).
  Never close a theorem with `sorry` or an axiom that assumes the claim; the
  axiom audit rejects it.
- **The survival rule.** An artifact stays only if it is a machine-checked
  proof, a test guarding user-visible behaviour, or a counterexample finder
  that caught a real bug. No committed logs, receipts, evidence indexes,
  waiver IDs or checkers of checkers.
- **The release rule.** A release is the required gates green on the exact
  source. Nothing hand-assembled.
- A failing hook is reported and never undoes a generation.

## The project flow

Gripsack follows the flow of the tauten repository, from "why build it" to
proved code and back. The method and its skills live there, under `skills/`:
`project-flow`, `world-charter`, `objective-check`, `rust-architecture` and
`second-opinion` (on `main`; not in a release yet). `skills/project-flow` says
which step a piece of work is at: read it before new work. A bug fix or a
refactor that keeps behaviour goes straight to spec, proof, code above.

- **Brief:** none written. The nearest are the 1.0 RFC and
  [`docs/spec/model.md`](docs/spec/model.md).
- **Inventory:** none kept. The charter cites the code at the commit it names.
- **Charter:** [`docs/spec/world-charter.md`](docs/spec/world-charter.md),
  accepted by the owner on 2027-01-01 (D-0137). It is older than the flow's
  template and is re-cut to it at its first amendment, not before.

An agent never records a proposal as the owner's answer.
An agent never accepts an RFC.
An agent never removes a feature on its own.

## Workflow

- Follow [CONTRIBUTING.md](CONTRIBUTING.md) and [GOVERNANCE.md](GOVERNANCE.md):
  use an issue for work and a dated [RFC](docs/rfcs/README.md) for design.
  Only the owner accepts or rejects proposals. Keep the issue, RFC and registry
  in sync; name the tracking issue in implementation PRs.

- **Merging — standing owner authorization (`MERGE-2026-12-11`).** Agents may
  merge their own PRs into `main` without asking, once the change's gates pass
  (`local_ci.py test`, and for a change under `proofs/` or the kernel,
  `local_ci.py proofs`). Git keeps every state, so a
  bad merge is reverted, not feared. `main` requires no status check. The
  merge authorization does not extend to accepting RFCs, weakening
  `tauten.v2.toml` budgets, or weakening claims, which stay the owner's.
- Qualify a release candidate on the owner's local Buildbot
  (`cd ~/workspace/ci-infra && python3 -m ci_infra qualify <clean checkout>`,
  see `~/workspace/SHARED-BUILDBOT-CI-PLAN.md` §15); `python3
  scripts/release.py status <candidate_id>` posts its status. `ci-infra` and
  the shared plan serve several projects — don't edit them from here.
- Hosted workflows (`audit`, `upstream-watch`, `fuzz`) are diagnostics or
  maintenance and never gate anything.
- Releases: `python3 scripts/release.py publish <candidate_id> --notes N.md
  [--yes]` uploads the qualified bytes (never rebuilt) as immutable
  `core-vX.Y.Z` matching the `gripsack` crate version (a pre-release such as `1.0.0-rc.1` is published from `origin/release/X.Y.Z` as a GitHub pre-release that is never latest, D-0063). Unsigned,
  GitHub-asset-only; no npm/crates.io. See `.agents/skills/gripsack-release`.
- The website lives in `gripsack-dev/gripsack-dev.github.io` — edit there,
  not here. Build static pages locally from a selected core commit and
  publish with the site's `website/publish.py`.
