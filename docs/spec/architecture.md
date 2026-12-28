# Architecture of Gripsack 1.0

The product is fixed by the [1.0 RFC](../rfcs/2026-12-04-gripsack-0-7.md). This document fixes how it is built. One rule drives it: **every decision is a pure function over data, and every effect is a small command that something else interprets.** Decisions can then be proved; effects can be faked, cut and replayed.

## Crates

Six crates. Dependencies point down the table only, except that `gripsack-cli` never depends on `gripsack-host` ([D-0022](decisions.md)).

| Crate | Ring | Tauten tier, layer | Holds | Workspace crates it may depend on |
|---|---|---|---|---|
| `gripsack-kernel` | 0 | `kernel`, `kernel` | Decisions and plans in the Aeneas subset: asset selection, archive root, commands, version choice, lock plan, the layer fold, the mirror rewrite, per-destination decision, converge machine, block splice, retention, numbering, transaction identity | None. `no_std` + `alloc` |
| `gripsack-manifest` | 1 | `core`, `model` | `gripsack.toml` reader and typed model, `gripsack.lock` codec, `resolve`, the home plan, diagnostics as data. No capability parameters at all | kernel |
| `gripsack-engine` | 2 | `core`, `engine` | Ports (traits for effects) with in-memory fakes; the drivers for lock, fetch, store, deploy, environments, gc, doctor; archive and ELF readers; the pure side of the Conda helper protocol | manifest, kernel |
| `gripsack-host` | 3 | `edge`, `host` | The real adapters for the ports: the `*at` filesystem with `renameat2`, HTTP over rustls, process spawn and `exec`, `flock`, the Conda helper process | engine, kernel |
| `gripsack-cli` | 4 | `core`, `cli` | clap types, one function per command, rendering, exit codes, diagnostics. Effects arrive as ports; no I/O of its own | manifest, engine, kernel |
| `gripsack` | – | `edge`, `main` | `grip`: `main`, building the adapters and handing them to the commands | all |

`tools/conda-helper` stays a separately locked binary (Rattler). It depends on no crate of this table: it compiles the engine's `fetch/conda/protocol.rs` as a module, so the frames have one definition and its pinned bytes change only with the helper and that file. `fuzz/` (`gripsack-fuzz`) is `edge` and may depend on the manifest crate, the engine and the host (D-0041).

### Third-party dependencies

Each crate's list is closed and exact ([D-0023](decisions.md)). A crate's row is its `allowed-deps` in `[package.metadata.tauten]`, name for name. `cargo tauten check` fails a normal or build dependency the list does not name (TAU-T003; `[target.*]` sections count, and a renamed dependency is matched by its package). `scripts/check_architecture.py` reads this table and fails when a crate's `allowed-deps` is not its row, and when a name under **In use** or **Carried** is one the crate no longer declares. A name under **Planned** may be declared or not.

| Crate | In use | Planned | Carried: the issue that removes it, then the names |
|---|---|---|---|
| `gripsack-kernel` | — | — | — |
| `gripsack-manifest` | `toml`, `sha2` | — | — |
| `gripsack-engine` | `sha2`, `tar`, `zip`, `flate2`, `xz2`, `bzip2`, `zstd`, `crc32fast`, `hex`, `url`, `thiserror`, `serde`, `serde_json` | — | — |
| `gripsack-host` | `rustix`, `libc`, `ureq`, `rustls`, `rustls-native-certs`, `webpki-roots`, `url`, `httpdate`, `parking_lot`, `sha2`, `tempfile`, `thiserror` | — | — |
| `gripsack-cli` | `clap`, `owo-colors`, `annotate-snippets` | — | — |
| `gripsack` | `clap` | — | — |
| `gripsack-fuzz` | `libfuzzer-sys`, `tempfile` | — | — |

- **Dev-dependencies:** `tempfile` and `libc`, in any crate but the kernel, which has none, and `tar` and `flate2`, with which the binary's diagnostics fixtures build archives. Tauten does not see dev-dependencies; the script checks them.
- **Engine, in use:** the decoders, of which `bzip2` and `zstd` also open the two forms of a Conda archive; `crc32fast` checks zip entries; `hex` prints digests; `url` finds the last path segment of a download's URL (`fetch/download.rs`); `thiserror` derives the one error enum per module; `serde` and `serde_json` are the frames of the helper protocol and a Conda package's `info/paths.json` and `info/link.json`, and nothing else (the manifest and the lock are lowered by hand, D-0004).
- **Host, in use:** `rustls-native-certs` and `webpki-roots` are the trust roots; `url` and `httpdate` parse what HTTP returns; `parking_lot` is the timed mutex of the per-host cooldown table; `sha2` hashes a body while it streams; `tempfile` is the unlinked file behind `Spool` (`net/spool.rs`, `TempSpool`).
- **CLI, in use:** `clap` reads the command line; `owo-colors` colours the words of a status line; `annotate-snippets` lays a diagnostic out as rustc does (`render.rs`, #474).
- rustls only: no crate, and no resolved graph of the helper, may contain `openssl`, `openssl-sys` or `native-tls`.

## Code

The modules whose contract is this document. `gripsack-kernel`: `lib.rs`, `convenience.rs` (`Debug`, `Display`, `FromStr`, `Ord`, `Hash` and iteration for kernel types; outside the Charon start set, so never translated and never under proof). `gripsack-engine`: `lib.rs`, `port/mod.rs` (`FsRead`, `Fs`, `Name`, `Boundary`), `port/errno.rs`, `port/mem/` (`MemFs`, the crash explorer), `port/conformance.rs`, `port/spool.rs` (`Spool`, `MemSpool`), `port/net.rs`, `port/spawn.rs`, `port/locks.rs`, `port/host.rs`, `port/clock.rs`. `gripsack-host`: `lib.rs`, `clock.rs` (`MonotonicClock`), `host.rs` (`host_facts`), `locks.rs` (`FlockLocks`), `budget.rs` (`OperationBudget`: monotone elapsed-time admission, shared by `net` and `proc`).

What each boundary buys, since a crate must earn its place:

- **kernel / manifest.** The kernel is the only crate translated to Lean, so it takes no dependency and no string type.
- **manifest / engine.** The manifest crate has no port in scope, so reading and resolving a file cannot touch the world. `grip check` is offline by construction.
- **engine / host.** The engine cannot name `std::fs`, `std::net`, `std::process` or the clock (TAU-A001). Every effect it has is a port method, so every driver runs against the fakes with faults injected.
- **host / cli.** Only `main` builds the adapters. Commands live in a core-tier crate that cannot name `gripsack-host`, so Tauten checks the boundary by tier as well as by import.

Gone: `gripsack-ir` (now `gripsack-manifest`), `gripsack-config` (folded into the reader), `gripsack-exec`, `gripsack-fetch`, `gripsack-conda` (folded into the engine), `gripsack-trace` (run logs, if kept, are a module of the CLI).

## Rings and what each guarantees

| Ring | Code | How it is checked | Colour |
|---|---|---|---|
| 0 | Kernel decisions | Lean theorems over the shipped Rust, for all inputs; mutants calibrate each theorem | proved |
| 0 × world | Kernel machines run against a model of the host with crashes, user edits and other processes | TLC over small instances in 1.0.0; Lean (`Tauten.Machine`) from 1.4.0 | checked, then proved |
| 1 | Pure model code | Property tests, corpora, fuzzing of the readers. No effects exist to test | tested, effect-free by type |
| 2 | Drivers over ports | Each driver is an interpreter of kernel commands. Run against the in-memory filesystem, cut at every step under kill and power loss | tested with faults |
| 3 | Adapters | One conformance suite runs against the fake and the real adapter. What it cannot show is a named assumption | assumed |
| 4 | CLI | End-to-end tests, help snapshots, documented examples | tested |

The goal is to move the boundary of "proved" outward. A decision found in ring 2 or above is a defect in the design: move it into the kernel and prove it.

## Pure core, thin interpreters

A driver never decides. It gathers observations, calls a kernel function, and performs the commands that come back.

```text
observe (ports) ──► facts ──► kernel decision ──► commands ──► interpret (ports) ──► results ──► kernel …
```

| Flow | Observations in | Kernel function | Commands out |
|---|---|---|---|
| Choose an asset | Asset names of a release | `select::select` | One index, or a refusal with candidates |
| Choose a version | Tags with pre-release flags | `version::choose` | One index |
| Read a tree | Entry paths and kinds | `tree::strip`, `tree::commands` | Strip count, command entries |
| Complete or update a lock | Names and spec digests from manifest and lock | `lock::plan` | Keep, resolve, move or drop per tool |
| Stage | Live object per destination | `deploy::decide` | Admit or refuse the apply |
| Converge | Live object, result of each step | `converge::step` | Observe, create, exchange, withdraw, keep, restore, splice, sync, finish |
| Compose an environment | The keys each layer claims: variables, hooks, home files, `[files]` entries, download mirrors | `layer::winners` | The one layer that supplies each key |
| Fetch | A locked URL with its digest, and the machine's mirror rules | `mirror::route` | The URL to ask and the digest to check, which is the lock's |
| Send a token | The URL about to be requested, and the prefixes the adapter has a token for | `mirror::bearer` | The token's index, or none |
| Lock for a stated glibc | The glibc stated for a tool and the one its ELF files need | `version::admits` | Fits, or refuse |
| Land a copy | The permission bits of the file it replaces, if any, and the entry's executable and private bit | `deploy::landing`, `deploy::written` | The bits the copy gets |
| Collect | Generations, manifests, roots, store inventory | `retention::plan` | Generations to prune, digests to delete |

**Ports** live in `gripsack_engine::port`. They are the only way the engine reaches the world, and each driver's signature lists the ports it may use:

| Port | Methods (abridged) | Given to |
|---|---|---|
| `FsRead` | `open_dir`, `read`, `read_link`, `metadata`, `read_dir`; one name relative to a held directory, never a path | everything |
| `Fs: FsRead` | `create_file`, `write`, `set_mode`, `set_dir_mode`, `symlink`, `hard_link`, `rename`, `rename_noreplace`, `exchange`, `unlink`, `sync_file`, `sync_files`, `sync_dir` | lock (to write), sync, apply, rollback, gc |
| `Net` | Shareable across workers; completed bodies can move to the coordinator. `get(url, token, limits) -> Body`, and `get_bytes`, the same request asking for the resource's bytes (`Accept: application/octet-stream`), which is how a GitHub API serves an asset; bounded in bytes and time, HTTPS only. The body is whole when `get` returns and can be read and sought. `tokens()`: the URL prefixes the adapter holds a token for, never a token; `token` is an index into them. `credentials()`: the name of the variable each of those tokens came from and what `GH_HOST` holds (unset, not a host name, or the host), which is what a refused request says about its token (`NET-6`); names only, so the engine still cannot hold a token ([store.md](store.md), Credentials) | lock, update, sync |
| `Spawn` | `run(launch) -> Status`: bounded, with the output captured. `exec(launch) -> !`. A `Launch` is the program, its arguments, its variables and its directory. For `run` they are the whole environment and nothing is inherited; `exec` is the user's own command, which keeps the environment of the process with the launch's variables set over it ([env.md](env.md)) | run, shell, hooks, the Conda helper, `git` when locking or fetching a `git:` tool |
| `Locks` | `shared(name)`, `exclusive(name)`: wait, then a guard that releases when dropped. `held(name)`: whether anyone holds it; never waits. `pass_on(guard)`: the lock stays with the program this process `exec`s and with its heirs, until the last of them exits | see Locks below |
| `Host` | A snapshot taken once: `HOME`, `SHELL`, `PATH`, `XDG_*`, `GRIPSACK_*`, glibc version, system library directories; separately, the [hook launch allowlist](deploy.md#hooks), not available as machine settings | resolve, launch |
| `Clock` | Shareable across workers. `now()` for deadlines and optional elapsed-time reports: time since an origin the adapter fixes, never a date | fetch, CLI timings |
| `Spool` | `create() -> File`: scratch space that can be read, written and sought, and has no name | unpack, for decoder output whose size is not known beforehand |

`Boundary` is not a port. It is the one vocabulary of filesystem effects (`Write`, `FileSync`, `DirSync`, `FilePublish`, …) in `port/mod.rs`: `MemFs` records a trace in it and cuts at each. The real adapter has no fault controls (#571): crashes are explored on `MemFs`.

What the code has today:

- `FsRead` and `Fs` have `root`, `open_file`, `create_dir`, `remove_dir` and `remove_tree` besides the methods above. `open_dir` needs the directory to be searchable or readable: one that is only searchable is held for lookups by name, and `read_dir` on it is `EACCES` (`MemFs` refuses the same for a directory without its read bit). `exchange` needs both names to exist (`NotFound` otherwise) and removes nothing: the caller still holds what was displaced.
- `Fs::hard_link` is `linkat` of a file to a new name: the same bytes under another name, which a reader cannot tell from a copy ([D-0024](decisions.md)). Only the Conda prefix uses it, to share a Package object's files (`fetch/conda/prefix.rs`), and copies when it fails; an archive's hard-link entry is still unpacked as a copy. Its effect is `Boundary::Link`, which `MemFs` stages like any new entry.
- `Host` includes whether the process's effective UID is zero (not an environment variable). `Host` is a value, not a trait: `host_facts()` fills it once in `main` and a test writes one down. A variable the table does not name is not in it. The glibc version is the one fact that costs a process (`getconf GNU_LIBC_VERSION`, with `ldd --version` as a fallback; bounded system programs from `/usr/bin` or `/bin`, never the caller's `PATH`), so `host_facts()` hands over the question (`Host::deferred`): it is asked when `Host::glibc` is first called, once, and the answer then belongs to the snapshot. Only `resolve` for a launch and the host check of a tool being locked call it, so `check`, `init`, `self-update` and a lock that already answers start no process.
- A lock's name is a `Name`, and `FlockLocks` is one directory of lock files: `locks/` for the three locks below, and `roots/processes/` for the process roots, whose files are their own locks. `MemLocks` stands for every process of a test, so a request that would wait fails there with `WouldBlock`.
- `Spawn::exec` returns `io::Result<Infallible>`: only the reason it could not. `MemSpawn` is a table of programs, each a function from the launch to its status; a program not in the table does not exist.
- `git` runs through `Spawn` (`lock/git.rs`, over the pure `fetch/git.rs`), with `PATH` and `HOME` from `Host`, the proxy and certificate variables from `NetSettings`, and no other variable of the caller. The Conda helper runs through `Spawn` too (`fetch/conda/helper.rs`), with the proxy and certificate variables and nothing else, not even `PATH` and `HOME`. Its `Spawn` is a capability of its own, `HelperProcess`, beside the one for `git` and hooks: the host's `proc/conda.rs` (`PinnedHelper` over `HelperSpawn`), which starts only the helper whose bytes hash to the release's pin. Which path that is, the store's copy or `GRIPSACK_CONDA_HELPER`, the engine finds (`fetch/conda/locate.rs`); a debug build is given the variable's helper to run unpinned ([store.md](store.md)).
- `Net` fails with a closed `NetError`: not `https`, a status, too large, out of time, or anything else. `RealNet` spools the body to an unlinked temporary file, follows redirects itself and adds a token's header only while `bearer` gives the caller's index for the URL of that hop; `MemNet` answers canned URLs, holds prefixes and records every request and which ones carried a token. `bearer` and `sent` are the kernel's `mirror.rs`, proved (`NET-1`); the engine's `fetch/bearer.rs` only hands them the adapter's prefixes.
- For a status response, `NetError` carries the name of the variable used on the answering hop and its GitHub API host if applicable. It carries neither the header nor a redirect URL, which may contain signed query parameters.
- `NetSettings` is a value like `Host`, in `port/net.rs`: the proxy and certificate variables of [store.md](store.md) and no other, so no token. The host's `NetEnv` reads the environment once and gives `RealNet` the tokens and the engine the settings.
- `self-update` is `update.rs` of the engine over `Net`, `Fs`, `Spawn`, `Clock` and `Locks` ([cli.md](cli.md)): the release through `Net`, so the proxy, the certificates and a token reach it as they reach every request; the new binary written beside the installed one, asked its version and renamed over it. It is a command of `gripsack-cli` like the others; the binary builds its adapters into `Caps`: the clock, the locks of a directory (the lock is a file in the installation's directory), the running binary's path and a `Spawn` bounded for a `--version` probe.
- Filesystem errors are `io::Error` with the platform errno. `MemFs` produces them through `port/errno.rs`, a local table, because the engine may not depend on `rustix` or `libc`.
- `MemFs` cuts a protocol after every effect (`explore`: kill, and every subset of the pending updates under power loss) and lands another process's write before a chosen operation (`inject`), which is how a test places an edit between a check and an exchange. A power-loss witness names each lost update, so the two sides of a rename or an exchange across directories are told apart.
- `MemFs` refuses what Linux refuses a user who is not root: adding or removing an entry in a directory whose owner may not write it, and moving such a directory to another parent. A protocol that only root could run fails in the crash explorer and not first on a host. `Fs::set_dir_mode` is `fchmod` on a pinned directory, durable after `sync_dir` of it (D-0051).

What a signature leaves out is a guarantee: `plan`, `status`, `gc --dry-run` and the `--locked` path take `FsRead` and cannot write; apply takes no `Net` after sync; the lock and generation writers take no `Clock`. An optional progress observer times work and returns only its original result; neither its clock nor its readings are available to the writers.

## What is proved, checked, tested, assumed

**Translated to Lean (all of `gripsack-kernel`).** The proof harness is kept as it is: `proofs/extract.sh` (Charon then Aeneas), the committed `proofs/Extracted/` with the drift check, `proofs/Audit.lean` (required claims; axioms limited to Lean's three), `proofs/mutants.py`, the pinned image. Kernel code follows the recorded Aeneas shape: no derives in decision modules, equality as explicit `same` functions, owned values, `while` loops, no closures, no nested borrows, bytes instead of `str`.

| Kernel module | Decides | From 0.63 | Spec |
|---|---|---|---|
| `select`, `glob`, `tree` | Asset, archive root, commands | new | [select.md](select.md) |
| `version`, `lock` | Version choice; whether a tool fits the stated glibc; which pins move | new | [lock.md](lock.md) |
| `deploy`, `converge` | What may be written at a destination, and with which permission bits; the converge sequence | new; replaces `ownership`, `apply`, `rollback`, `recover`, `journal*`, `activation`, `directory`, `selection`, `update_survey` | [deploy.md](deploy.md) |
| `block` | Managed-block splice | kept with its proofs (K5) | [deploy.md](deploy.md) |
| `retention` | Generations to prune, digests to delete | kept with its proofs (K4); restated over one inventory by #507 | [gc.md](gc.md) |
| `layer` | Which layer of an environment supplies each variable, hook and file | new | [machines.md](machines.md) |
| `mirror` | Which URL a download is requested from; the expected digest passes through unchanged; which request carries a token | new | [store.md](store.md) |
| `generation`, `publication` | Numbering: the next number is above the floor and the floor never lowers | kept (K6) | [deploy.md](deploy.md) |
| `selection`, `ids` | Transaction identity: `TransactionId` and `SelectionIdentity` with byte-exact `same`, and `fresh` (a flip binds a transaction that differs from the one it replaces); the interned `DestId`, `Digest`, `CmdId` | kept (K6); the 0.63 commit classifier is not | [deploy.md](deploy.md) |

**Model-checked (TLC, `models/`, gate `model`).** `Launch.tla`: locks, process roots and gc under every interleaving. `Splice.tla`: one block destination against a writer and a kill (D-0048). `PublicationBatch.tla`: publication batch barriers until `proofs/Model/FsSemantics.lean` lands (`#843`). The deployment lifecycle theorems (`T1`–`T4`, `T7`, `DEP-14`, `DEP-19`, `DEP-43`) are proved directly in Lean 4 under `proofs/Model/` (`#490`), retiring `Lifecycle.tla`. The old `specs/` directory is not carried.

**Host assumptions, all of them.** A1 to A5 are the RFC's; A6 is added for the concurrent-launch protocol.

| | Assumption | Relied on by |
|---|---|---|
| A1 | `rename`, `renameat2(NOREPLACE)` and `renameat2(EXCHANGE)` are atomic within one filesystem; where a filesystem lacks one of the two flags (`EINVAL`, WSL drvfs) only deployment's `Exchange` and `Create` have a fallback ([deploy.md](deploy.md), "Order"), and an exclusive `linkat` or `symlinkat` is atomic | `Fs::rename`, `rename_noreplace`, `exchange`, `hard_link`, `symlink` |
| A2 | Data is durable after `fsync` of the file and of its directory | `Fs::sync_file`, `sync_files`, `sync_dir` |
| A3 | One lifecycle writer at a time | `Locks::exclusive(Lifecycle)` |
| A4 | SHA-256 has no collisions | every digest comparison |
| A5 | Only Gripsack writes under the state directory | store, generations, roots |
| A6 | `flock` excludes as documented, and the kernel releases a lock when the last process holding its descriptor exits | store lock, process roots |

### Conda prefix mount capability (D-0099; production: not admitted)

**Conditional host assumption.** Given an already durably sealed source inode and a successful `linkat`, on local ext4 `data=ordered` with journal and write barriers enabled and the underlying storage honoring flushes, successful destination-directory `fsync` makes the binding and associated link accounting durable consistently. The source content and final access mode need no second inode barrier. File sync is not a substitute for directory sync, or directory sync for new file data. No Lean theorem, timings or successful Linux syscall proves this power-loss assumption. WSL's ext4 VHD additionally relies on the host flush path. DrvFS is not ext4. A1/A2 still apply to full sealing and publication.

**Current admission rule: return `NotAdmitted` for every input.** Only the fake/test adapter can exercise `Admitted`. No path prefix, kernel version, mount string, environment override or benchmark may select it in a shipped binary. The host observes mount identity, the kernel decides the barrier plan, and the engine interprets it over the ports. No reading `/proc` in the kernel or engine.

**Review contract for a future nonconstant rule ([#697](https://github.com/gripsack-dev/gripsack/issues/697)).** Start with the directory FD of the new stage and the held Package source, in the same mount namespace; do not select the longest string prefix of a pathname. Match mount ID from FD-bound Linux metadata to exactly one `/proc/self/mountinfo` record. Parse mount ID, parent ID, major:minor, escaped root and mountpoint, per-mount options, optional fields, separator `-`, filesystem type, mount source and superblock options. `st_dev` alone identifies neither bind mounts nor mount instance. Confirm identity remains valid throughout the work, including directories actually traversed; a path-based precheck cannot rule out a substituted or nested mount. Require positive evidence of local ext4, ordered data and enabled barriers with no conflicting options. `rw` does not mean ordered; absence of `nobarrier` in mountinfo is **not** positive barrier evidence. A root `/` does not rule out a bind of an entire filesystem. Until the independent review establishes how each of these facts can be witnessed, uncertainty means no admission, even on an apparently ordinary ext4 VHD.

Fixture expectations for the shipping adapter: captured WSL VHD ext4 (including omitted default options), DrvFS/9p, overlay, XFS, btrfs, same-device binds, nested/changed mount IDs, malformed/unknown options and unavailable metadata all yield `NotAdmitted`. Distinguish a captured observation from a synthetic mutation; fixtures alone cannot certify replay after power loss. Enabling even a positive candidate requires a **separate** PR after review.

### Coverage map

One row per thing a user relies on. "0.63" is what the proofs covered before the rewrite.

| Property | 0.63 | 1.0.0 | Later |
|---|---|---|---|
| The asset choice is deterministic, sound, and refuses when ambiguous ([SEL](select.md)) | hand-written per package | **proved** + 245-release corpus | |
| Archive root and commands ([TREE](select.md)) | hand-written | **proved** | |
| Version choice; which pins a command may move ([LOCK](lock.md)) | proved survey accounting only | **proved** | |
| `--locked` and `--check` never write or fetch | tested | by type | |
| The lock reproduces the same trees | tested | tested (digest check on every fetch; second-machine e2e) | |
| Globs (`asset`, `path`, `exclude`) | — | tested against a reference | proved equal to the spec |
| Reading `gripsack.toml` | — (TypeScript) | tested, fuzzed, effect-free by type | |
| What may be written at a destination ([DEP](deploy.md)) | proved (K1) | **proved** (decision table, carry, work list) | |
| A file is its name, kind, bytes and two permission bits, executable and private: a copy never gains a read or a write bit, a `chmod` of either is an edit, other bits are no difference, and what was displaced returns with all its bits (D-0030, D-0037) | tested in the host; `FileMode.tla` | **proved** (`landing`, `written`, the two bits in `decide`, removal before install, `Model.restored_exact`); conformance on real filesystems | |
| Nothing of the user's is lost; old or new; recovery (T1, T2, T3) | proved for the undo journal's machines, storage level open | **proved** (`proofs/Model/` over `Tauten.Machine`, `#490`); crash cuts at every step | |
| Atomic switch, idempotent apply (T4, T7) | — | **proved** (`proofs/Model/`, `#490`); e2e & engine tests | |
| Bytes outside a managed block (T6) | proved (K5) | **proved** (kept) | |
| gc deletes nothing live, for one process (T5) | proved relative to a root inventory | **proved** including displaced files and all root kinds | |
| gc against concurrent `run`, `shell`, `sync` | tested | checked by TLC (`Launch.tla`) | |
| No command clash in an environment; the host can run a tool; which workspace a command uses | — | tested | proved as kernel functions |
| A later layer adds or replaces and never removes; no destination is given twice ([MACH](machines.md)) | — | **proved** | |
| A download mirror changes where bytes come from and never which digest they must have ([MIR](store.md)) | — | **proved** (rewrite and digest); tested end to end | |
| A token reaches only its own API ([NET](store.md)) | tested in the adapter | **proved** (the prefix choice); tested end to end; the engine cannot hold one, by type | |
| A lock made for a stated glibc is the same on every machine ([LOCK](lock.md)) | — | **proved** (`admits`); tested | |
| Generation numbers are never reused | proved (K6) | **proved** (kept) | |
| Store objects match their digest; unpacking stays inside its directory ([STORE](store.md)) | tested | tested, fuzzed; escape impossible by capability | |
| The filesystem does what the model says | assumed, conformance-tested | assumed (A1 to A6), conformance-tested | |

## Errors and diagnostics

- **Kernel:** refusals are values of closed enums, never errors.
- **manifest, engine:** one error enum per module, no strings, no `anyhow`. Anything a user will see is converted to a `Diagnostic` at the place that still holds the span.
- **`Diagnostic`** (`gripsack_manifest::diag`): a stable `Code`, a severity, a message, a primary `Span` (a byte range in a source file), secondary labels, notes and at most one help. Line and column are computed when rendering. The registry of codes and the renderer are in [cli.md](cli.md).
- A driver returns `Result<T, Report>`; a `Report` is a non-empty list of diagnostics. The CLI renders it and maps it to an exit status in one place.
- Internal invariant failures are `E09xx` and say "this is a bug in grip". No `unwrap`, `expect`, `panic!` or indexing outside tests (TAU-P001 to P004).

## Locks and concurrency

All locks are `flock` on files under `$GRIPSACK_HOME/locks/`, always taken in this order:

| # | Lock | Shared | Exclusive |
|---|---|---|---|
| 1 | `workspace-HASH` | — | Completing or updating one `gripsack.lock` |
| 2 | `lifecycle` | `plan`, `status`, `generations`, `doctor` | `apply`, `rollback`, recovery, `gc`, `doctor --repair` |
| 3 | `store` | lock while resolving tools, `sync`, and `run`/`shell` until the process root is written; `doctor` | The delete phase of `gc`; verification, re-admission and exchange or removal by `doctor --repair` |

- A **process root** is a file `roots/processes/ID` listing the digests in use, held under `flock` by the launched process itself: the descriptor is inherited across `exec`. A root is live exactly while its lock is held, so a dead supervisor cannot pin objects and a live child cannot lose them (#436).
- Publishing into the store needs no lock: objects are immutable and arrive by `rename_noreplace`, so two writers of one digest race harmlessly.
- The lock coordinator owns publication and diagnostics. Its bounded asset workers may share `Fs`, held directory handles, `Net` and `Spool` to fill distinct unpublished staging trees under a shared store lock. File and spool handles are local to the worker. No async runtime.
- `Launch.tla` checks: no object is deleted while a live root or a holder of the shared store lock names it; no deadlock.

## Tests

| Layer | Used for | Where |
|---|---|---|
| Enumeration | Finite decisions: the whole input space of `decide`, literally against the RFC table | `gripsack-kernel/tests` |
| Property | Round trips, order independence, differential tests against a reference | `gripsack-manifest`, `gripsack-engine` |
| Corpus | 27 owner tools and 217 sampled packages for selection; archive listings; the RFC's example files. Expected results are append-only | `tests/corpus/` |
| Fault | Every driver against `MemFs`, cut after each effect under kill and power loss; injected `Net` and `Fs` errors | `gripsack-engine/tests` |
| Conformance | One suite, run against `MemFs` and the real adapter on ext4 and tmpfs | `gripsack-host/tests` |
| Fuzz | Readers of untrusted bytes: TOML lowering, lock, archives, ELF. Only on the owner's request | `fuzz/` |
| End to end | The real binary with a fake release server: the RFC's dotfiles from an empty home, documented examples, help snapshots | `e2e/` |
| Model | TLC on `models/*.tla` | gate `model` |
| Proof | Extraction drift, Lean build, axiom audit, mutants | gate `proofs` |

## Checks that keep this true

| Mechanism | Enforces | Where |
|---|---|---|
| `cargo tauten check` (Tauten 0.10.1; the release archive and its binary are pinned by SHA-256 in the test image, Rust 1.98.0) | Tiers and layers (TAU-T001, T002, T004); no dependency outside a crate's `allowed-deps` (T003); no ambient authority in `kernel` and `core` (A001), and the project's bans there (A000, below); no `unwrap`, panics, indexing or unchecked arithmetic (P, N); no wildcard arm over a workspace enum (M001); typed errors (E002); no `unsafe` outside `edge` (U001); no stubs (S001); kernel purity and attributes (K001 to K003); every exception is an `#[expect]` with a reason and none in the kernel (X) | gate `test` |
| No Tauten baseline outside the kept kernel modules | New code starts clean and stays clean | `tauten-baseline.json` holds four entries, all TAU-X001 in `block.rs`: its file-level clippy allowance, which is the Aeneas spelling its proofs are stated over. It only shrinks (TAU-R001). The arithmetic and indexing of the kept, proved modules join it when the kernel comes under the whole profile (next row) |
| Which crates the whole profile holds for | Code that is not clean yet gets no baseline | Today: `gripsack-manifest`, `gripsack-cli`, `gripsack`. `gripsack-kernel`, `gripsack-engine`, `gripsack-host` and `gripsack-fuzz` are held to the rules Tauten decides without clippy (closed dependency lists, layers, the attribute rules) until their findings are fixed or decided (#498 lists them by module, with the issue that owns each). So the authority rules and the project's bans do not yet run on the engine, nor the purity lints on the kernel. The kernel's findings are mostly arithmetic and indexing in proved modules. From Tauten 0.8.0 a proof earns credit (tauten-dev/tauten#118, #546): `proofs/claims.toml`, generated from the axiom audit, the translation and the mutants (`scripts/proof_claims.py`), claims each kernel function with a theorem total over it and a mutant that edits it, and `cargo tauten proofs` records them in `proofs/claims.json`; while that record is fresh the claimed functions' TAU-N001/P003 sites are subsumed. The rest need a total theorem, a mutant or checked code before the kernel moves. A crate moves when it is clean; the end state is one `cargo tauten check` over the workspace. While the gate names crates, Tauten does not run TAU-T001, T002 and H001: the declared tiers and the inward edges are `check_architecture.py`'s meanwhile |
| `scripts/tauten_planted.py` | The Tauten gate is live: `tests/tauten-planted/`, a workspace with this one's layers and tiers, plants one violation each of TAU-A001 (`std::fs::read` in a core crate), P001 (`unwrap`), M001 (a wildcard arm over a kernel enum), T004 (the model layer depending on the engine layer) and U001 (`unsafe` in a core crate); the pinned `cargo tauten check` must report exactly those and exit 1 (#498) | gate `test` |
| New kernel code is written checked | `checked_*` and `get` instead of `+` and indexing, so a new kernel function needs no baseline entry. The spike of #498 (2026-12-05, not committed): `spike_pair_sum(xs: &[u64], i: usize) -> Option<u64>`, two `slice::get` and two `checked_add`, translates with the pinned Charon and Aeneas (to `core.slice.Slice.get`, `Usize.checked_add` and `U64.checked_add`, all in Aeneas's library; the definition elaborates in the `proofs` image), and Tauten 0.8.0 reports nothing for it, TAU-N001 and P003 included. So the fallback of #498, a baseline entry per proved function, is not needed for new code; the kernel's existing N001/P003 sites earn credit through the proof claims instead (#546) | review; the `proofs` gate translates what is written |
| `scripts/check_architecture.py` | What Tauten does not: the six crates and their inward edges crate by crate (dev- and build-dependencies too), that each crate declares the tier and layer of the table above and an `allowed-deps` equal to its row of "Third-party dependencies", that a name **In use** or **Carried** is still declared, the dev-dependencies, rustls only, and that no file of `gripsack-cli` names `gripsack-host`, `std::fs`, `std::net`, `std::env` or `std::process` (but `ExitCode`). `--self-check` plants a violation of each rule | gate `test` |
| `scripts/check_spec.py` | Spec, claim, proof, model, test and code references agree ([README](README.md)) | gate `test` |
| `proofs/gate.sh` | Translation drift, proofs, axioms, mutants | gate `proofs` |
| Module header `//! Spec: docs/spec/NAME.md` | Whoever opens a file is one line from its contract | `check_spec.py` row 7 |
| `overflow-checks = true` in the release profile | An overflow stops the program instead of wrapping (TAU-H001) | `Cargo.toml` |

```toml
# Cargo.toml (workspace)
[workspace.metadata.tauten]
layers = ["kernel", "model", "engine", "host", "cli", "main"]
[profile.release]
overflow-checks = true

# The project's bans, for the kernel and core tiers (TAU-A000).
[[workspace.metadata.tauten.ban]]
path = "tar::Archive::unpack"
tiers = ["kernel", "core"]
reason = "…"

# crates/gripsack-manifest/Cargo.toml
[package.metadata.tauten]
tier = "core"
layer = "model"
allowed-deps = ["toml", "sha2"]
```

**Project bans.** Tauten's own list (TAU-A001) bans the calls that reach the filesystem, the network, the environment, a process, the clock and randomness, `ureq`'s entry points among them. The workspace adds, for `kernel` and `core`:

| Banned | Kind | Why |
|---|---|---|
| `std::fs::File`, `std::fs::OpenOptions`, `std::fs::ReadDir`, `std::fs::DirEntry` | type | The filesystem is `FsRead` and `Fs` |
| `std::net::TcpStream`, `std::net::TcpListener`, `std::net::UdpSocket` | type | The network is `Net` |
| `std::process::Command`, `std::process::Child` | type | A process is `Spawn` |
| `std::time::Instant`, `std::time::SystemTime` | type | Time is `Clock`, and never a date |
| `tar::Archive::unpack`, `tar::Entry::unpack`, `tar::Entry::unpack_in`, `zip::ZipArchive::extract`, `extract_with_options`, `extract_unwrapped_root_dir`, the stream reader's `extract` | method | They write below a path of their own; unpacking is `fetch/unpack`, confined to a held directory ([store.md](store.md), `STORE-3`) |

A ban whose path no longer resolves is itself a finding, so an upgrade of `tar` or `zip` that renames one fails the gate instead of dropping the ban.

Landed in Tauten 0.7.0 and adopted (#498): project bans (tauten-dev/tauten#114), closed dependency lists in every tier (tauten-dev/tauten#115) and `ureq` in the network list (tauten-dev/tauten#119). Rejected upstream: authority confined to declared modules of an edge crate (tauten-dev/tauten#116), which is why the commands are a core-tier crate ([D-0022](decisions.md)). Landed in Tauten 0.8.0 and adopted (#546): proof credit from an existing gate (tauten-dev/tauten#118; `proofs/claims.toml`, `proofs/claims.json`) and partial runs that judge only the baseline entries they visit (tauten-dev/tauten#120). Still open, with the local rule that stands in: runs and quiet progress for extracted machines (tauten-dev/tauten#117; needed in 1.4.0).

Tauten is used as a checker and for one Lean module (`Tauten.Machine`). Gripsack does not depend on Tauten's runtime crates. Its own benchmark found no reduction in defects from the profile; it is adopted here for what it does establish mechanically, which is that the pure crates are pure.
