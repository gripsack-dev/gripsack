---
rfc: "2026-12-28-runtime-performance"
title: "End-to-end grip runtime performance, batched barriers, O(N log N) Ring 0 calculi, and allocator evaluation"
status: accepted
implementation: complete
authors:
  - tknawara
  - gemini-4-carbon
  - gemini-4-neon
created: 2026-12-28
updated: 2026-12-29
issue: "https://github.com/gripsack-dev/gripsack/issues/859"
milestone: "1.4: runtime performance & batched barriers"
supersedes: []
superseded_by: []
blocked_on: []
---

# RFC: End-to-end grip runtime performance, batched barriers, O(N log N) Ring 0 calculi, and allocator evaluation

## Summary and motivation

An end-to-end performance audit across all six Gripsack crates and `tools/conda-helper` identified five systemic bottlenecks that inflate user-facing `grip` CLI latency (`run`, `shell`, `apply`, `gc`, `lock`, `update`, `sync`, `status`) and CI/release verification times—none of which require weakening Rings 0–4 purity, capability security, or Lean crash-safety proofs:

1. **Warm `grip run` / `shell` startup overhead (~15–40 ms before `execve`):** Unconditional `/usr/bin/getconf GNU_LIBC_VERSION` subprocess spawns even when no tool sets `platform.glibc`; two physical disk `fsync`s (`sync_file` + `sync_dir`) plus unbounded `read_dir` sorting on ephemeral `roots/processes/ID` files whose validity depends only on an active kernel `flock`; eager home generation manifest parsing for unused download mirrors; and 3–5× redundant `gripsack.toml`/`gripsack.lock`/`generations/N/manifest` loads in `apply`/`status`.
2. **Wasted multi-GiB I/O, double parsing, and heap churn:** `lock::raw::split` re-parses every statement of `gripsack.lock` a second time through `DeTable::parse_recoverable` and discards the AST; Conda prefix sealing SHA-256 hashes multi-GiB hard-linked prefixes and immediately discards the digest (`..`); `lock/infer.rs` loads entire 100+ MiB executables into RAM twice to read 4–68 KiB ELF headers; `PinnedHelper` re-hashes and copies the ~20 MiB `gripsack-conda` binary into a fresh `memfd` on every request; `gripsack-conda` deletes Rattler's repodata cache (`tempfile::tempdir()`) after every single-tool solve and calls `sync_all()` on disposable staging downloads; and `RealFs::read_chunks` heap-allocates and zeroes a 64 KiB `Vec<u8>` on every file read/hash.
3. **`fsync` / `sync_dir` barrier amplification (`2N` in `apply`, `3K` in `gc`):** `admit_planned` publishes each dotfile as its own 1-entry tree with two unbatched serial `fsync`s (defeating `#770`'s `sync_files` batching) and 4× redundant SHA-256 hashing; `gc::collect` executes `3K` serial `sync_dir` barriers to retire and delete `K` items.
4. **Multi-pass archive & Conda prefix materialization with zero directory-FD caching:** Archives undergo 8–10 passes (unhashed network spool, re-read SHA-256, uncompressed `.tar` disk spool, 2 `tar::admit` scans, 3 `tar::materialize` scans, disk re-read `tree::digest`, `harden` walk), while `unpack/paths.rs` and `conda/prefix.rs` re-open every ancestor directory from root on every file (~480k syscalls for a 30k-file prefix), and `prepare`/`conda::package` serialize decompression/unpacking/hashing on the coordinator thread.
5. **Quadratic ($O(N^2)$) Ring 0 calculi, musl allocator contention (`#811`), and CI/verification rebuild waste:** `kernel::overlay::resolve_overlay` performs $O(N^2)$ deep-clone reallocations; `kernel::retention::unreferenced` and `deploy::worklist`/`converge::turns` do nested linear scans over sorted inputs; static musl binaries default to musl `mallocng` (`#811`); and `proofs/.lake/build`, `Dockerfile` `touch crates`, and serial TLC invocations slow down development and release qualification.

## Observable behaviour

- **Zero change to CLI commands, exit codes, lockfile/manifest formats, store layout, or crash-safety guarantees.**
- Warm `grip run` drops from ~15–40 ms to ~1–2 ms; `grip apply` and `grip gc` cut serial `fsync` barriers by 5×–15×; repeat/multi-tool Conda solves speed up 5×–30×; and archive/prefix materialization cuts syscalls and I/O by 3×–8×.
- Any persistent caches introduced (`$GRIPSACK_HOME/cache/conda-repodata`, mode `0700`) hold strictly untrusted advisory data; all downloads and packages remain verified by SHA-256 against the lockfile (`STORE-1`, `STORE-8`).

## Proof and verification obligations

1. **Process root `fsync` removal (`#864`):** `models/Launch.tla` and `e2e/test_store_repair.py` verify that `STORE_LOCK` shared + exclusive `flock` + inherited FD across `execve` remain sufficient on a live kernel, while power loss terminates all processes and releases all `flock`s so post-reboot `gc` unconditionally reaps `roots/processes/`.
2. **Batched `fs_plan` compilers (`#860`):** `publish_beside_batch_plan` and `sweep_retire_batch_plan` live in Ring 0 (`crates/gripsack-kernel/src/fs_plan.rs`), are proved barrier-valid in `proofs/Kernel/FsPlan.lean` (`FSP-1`–`FSP-3`), calibrated in `proofs/Audit.lean` (`TautenMachine.Calibrate`), and exhaustively crash-tested via `MemFs::explore`.
3. **$O(N \log N)$ Ring 0 calculi (`#863`):** Grouped/sorted `kernel::overlay`, `kernel::retention`, and two-pointer `deploy::worklist`/`converge::turns` are proved equivalent to their specifications in `proofs/Kernel/` with 0 calibration failures.
4. **Allocator benchmarks (`#811`):** Release musl builds of `grip` and `gripsack-conda` are empirically measured across musl `malloc`, `mimalloc`, and `jemalloc` (short commands `grip --version` / warm `grip run` / no-op `plan`, large cached `plan`/`apply`, large archive unpack, Conda solve, peak RSS, binary size, and reproducible-build byte-identity). An alternate allocator is adopted only where common workloads get measurably faster without regressing short commands or reproducibility.

## Phased rollout (Milestone `1.4: runtime performance & batched barriers`, `#65`)

Scheduled immediately after Milestone `1.2` (Ring 0 calculi core) and Milestone `1.3` (generalized hook inputs):

1. **Phase P1 (`#864`):** Warm `grip run` fast-path (lazy `glibc` + ELF `VERDEF` reader, no `fsync` on `roots/processes/` + slot reuse, lazy `machine_mirrors`, single `open_dir` in `workspace::follow`), single-parse `apply`/`status`, `lock::raw::split` byte scanner, `RealFs::read_chunks` stack buffer + `FsRead::read_at` (`pread`) for ELF headers, discard wasted `tree::digest` in Conda `seal_prefix`, `OnceLock<HelperSpawn>` in `PinnedHelper`, persistent `$GRIPSACK_HOME/cache/conda-repodata` + drop temp download `sync_all()`, TLS root dedup.
2. **Phase P2 (`#860`):** `Fs::sync_dirs` + `fs_plan` batch compilers (`publish_beside_batch_plan`, `sweep_retire_batch_plan`) collapsing `2N`/`3K` serial `fsync`s in `apply` and `gc`; tee-hashing downloads & extracted files; 1-pass `tar::admit` + in-memory `links::Graph`; dir-FD caching in `unpack::Root` & `conda::prefix::lay`; parallel unpack/seal workers in `prepare`, `lock/driver`, and `conda::package`.
3. **Phase P3 (`#863`):** $O(N \log N)$ / $O(N)$ Ring 0 calculi (`overlay`, `retention`, `deploy`/`converge`) with Lean equivalence theorems, persistent multi-request `gripsack-conda` session, and `#697` same-mount prefix link admission review.
4. **Allocator evaluation (`#811`):** Measure musl `malloc` vs `mimalloc` vs `jemalloc` on musl release builds of `grip` and `gripsack-conda`; adopt where justified by measured data.
5. **Phase P4 (`#865`):** Dev, CI & release verification loop speedups (`proofs/.lake/build` caching, removing redundant `touch crates` thrashing in `Dockerfile`, parallel TLC runs in `scripts/check_models.sh`).

## Decision log

- **2026-12-28 (Accepted by owner):** Owner accepted the runtime performance audit, phased roadmap (`#859`, `#864`, `#860`, `#863`, `#865`), and `#811` allocator evaluation, prioritized immediately after `1.2` (calculi rings) and `1.3` (generalized hook inputs).
- **2026-12-29 (Completed):** All five phases landed (`#864` PR #870, `#865` PR #871, `#860` PR #872, `#863` PR #873, `#811` allocator evaluation). Measured static musl release builds (`rust:alpine`, Rust 1.98.0) of musl `mallocng`, `mimalloc 0.1.52`, and `tikv-jemallocator 0.6.1`: `mimalloc` embedded `__DATE__`/`__TIME__` breaking byte-identical reproducibility and inflated peak RSS 2.5×–3.0×; `tikv-jemallocator` was byte-identical across clean builds, faster on every command (-3.4% to -13.1%, zero regressions; 2,230-file no-op `apply` down from ~12 s in `#716` to 70 ms), and lowered short-command RSS by 14–22% (+418 KiB binary size), so `tikv-jemallocator` was adopted on `cfg(target_env = "musl")` in `gripsack` and `tools/conda-helper`.
