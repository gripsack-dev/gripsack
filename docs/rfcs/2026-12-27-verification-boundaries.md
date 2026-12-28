---
rfc: "2026-12-27-verification-boundaries"
title: "Verification boundary architecture across Rings 0–4: Lean 4, TLA+, surgical Kani, fuzzing, and Tauten"
status: accepted
implementation: complete
authors:
  - tknawara
  - gemini-4-carbon
created: 2026-12-27
updated: 2026-12-28
issue: "https://github.com/gripsack-dev/gripsack/issues/825"
milestone: "1.2: Ring 0 calculi core & proved foundation"
supersedes: []
superseded_by: []
blocked_on: []
---

# RFC: Verification boundary architecture across Rings 0–4: Lean 4, TLA+, surgical Kani, fuzzing, and Tauten

## Summary and motivation

With [RFC `2026-12-27-ring0-calculi`](2026-12-27-ring0-calculi.md) (`#826`), Gripsack consolidates all branching decisions and filesystem barrier plans into Ring 0 (`gripsack-kernel`: `overlay`, `fs_plan`, `deploy` + `converge`, and orthogonal domain algebras) proved in Lean 4 over the shipped Rust via Charon + Aeneas, while Rings 1–4 become thin syntax/lowering, port-interpreter, OS-adapter, and CLI layers.

To make the entire six-crate stack airtight without verification bloat or overlapping proof maintenance, every verification tool must own **one exact boundary** where its mathematical model matches the real failure mode—and nowhere else. Today, three gaps remain at the seams outside Ring 0:

1. **Untrusted binary-byte parsers in Ring 2 lack bit-precise symbolic verification and dedicated fuzz targets.** `fuzz/` currently exercises `archive`, `lock`, and `manifest`. Two Ring 2 byte manipulators over untrusted package inputs have neither libFuzzer targets nor bounded bit-precise verification:
   - `crates/gripsack-engine/src/fetch/elf/` (~1,180 LoC of custom ELF32/ELF64 header, `PT_LOAD` virtual-address-to-offset mapping, `PT_DYNAMIC`, and `DT_VERNEED` `GLIBC_` parsing).
   - `crates/gripsack-engine/src/fetch/conda/relocate.rs` (296 LoC of in-place binary C-string prefix replacement and NUL-padding where changing a single non-string offset corrupts an executable).
2. **Ring 1/2 → Ring 0 precondition builders and Ring 3 `unsafe` / capability boundaries rely on unit tests alone.** Ring 0 theorems assume canonical inputs (e.g., strictly ascending IDs, valid slot bounds) constructed in Ring 1/2, while Ring 3 holds capability boundary types (`port::Name` path-traversal rejection) and `unsafe` FFI memory layouts (`gripsack-host::proc::exec_payload::ExecPayload` self-referential `execve` pointer vectors).
3. **Concurrency and crash boundaries need a crisp, non-overlapping division between Lean 4 (`Tauten.Machine` + `FsSemantics.lean`), TLA+ (`models/`), `MemFs::explore`, Kani, and Loom**—including an honest engineering verdict on why **Loom** does *not* earn a place today and what exact architectural change would trigger it.

This RFC defines the end-to-end **Rings 0–4 Verification Boundary Architecture** for Milestone `1.2: Ring 0 calculi core & proved foundation`.

## Observable behaviour

**Zero change to user-facing CLI commands, flags, exit codes, or formats.**

All changes live in verification gates, harnesses, and architectural enforcement:
- `fuzz/` gains `elf` and `relocate` targets alongside `archive`, `lock`, and `manifest`.
- Subject to owner acceptance below, surgical `#[cfg(kani)]` harnesses verify Ring 2 binary parsers (`fetch/elf`, `conda/relocate`), Ring 1/2 → Ring 0 canonicalization adapters, `port::Name`, and Ring 3 `ExecPayload` vector-budget layout invariants—executed offline inside the digest-pinned Tauten 0.11.0 toolchain image (`#804`), with **zero runtime dependencies**.
- `models/Lifecycle.tla` and `models/PublicationBatch.tla` retire once `#490` (`Tauten.Machine`) and `#843` (`FsSemantics.lean`) land, leaving TLC scoped cleanly to cross-process OS protocols (`Launch.tla`, including `#790` `Repair`, plus `Splice.tla` until T6 witness-identity lands in Lean).
- `cargo tauten check` and `cargo tauten proofs` hold the **full** profile across all six crates and `fuzz/` with zero `tauten-baseline.json` entries (`#546`).

## Verification and boundary obligations

### Master verification matrix across Rings 0–4

| Boundary / Ring | Failure modes to rule out | Primary mathematical / mechanical tool | Calibration / Secondary check |
|---|---|---|---|
| **Ring 0 (`gripsack-kernel`)**<br>Pure calculi (`overlay`, `fs_plan`, `deploy`, `converge`) & domain algebras | Logic bugs, edge-case refusals, arithmetic overflow, slice OOB, order-dependence, state-machine invariant violations | **Lean 4** over Charon + Aeneas extraction (`proofs/Kernel/`), unbounded for *all* inputs; axioms $\subseteq$ `{propext, Classical.choice, Quot.sound}` (`proofs/Audit.lean`) | **100% mutant kill calibration** (`proofs/mutants.py`) + **Tauten proof credit** (`proofs/claims.json`, `#546`) |
| **Ring 0 × Single-Writer World**<br>Crash, power-loss writeback subsets, and concurrent user `$HOME` edits | Data loss of user edits/displaced files (T1–T3), unsealed or partial objects exposed under published roots, premature temp deletion | **Lean 4 machine & FS models**: `Tauten.Machine` (`#490`, T1–T7, retiring `Lifecycle.tla`) + `proofs/Model/FsSemantics.lean` (`#843`, retiring `PublicationBatch.tla`) | **`MemFs::explore` + `MemFs::inject`** exhaustive cut-and-power-loss trace replay (`DEP-8`) against `engine::fs_exec` |
| **Cross-Process × OS Kernel World**<br>Concurrent `run`, `shell`, `sync`, `apply`, `gc`, `doctor --repair` | Use-after-free of a live process's tool tree (`ENV-4`, `#790` `STORE-22`), lock-order deadlock across `workspace < lifecycle < store`, witness race in 2-exchange block splice | **TLA+ / TLC (`models/Launch.tla`, `models/Splice.tla`)** modeling multi-process Linux `flock` inheritance across `exec`/exit (A6) and concurrent writer kills | **Negative mutant cfgs** (`models/mutants/*.cfg`, e.g. `repair_ignores_root.cfg`) + barrier-synchronized Linux inherited-FD `e2e` tests |
| **Ring 1 (`gripsack-manifest`)**<br>TOML/lock codecs, ID interning, lowering to `kernel::overlay` | Effect leakage, malformed-input panics, non-canonical ID sorting violating Ring 0 preconditions, span/diagnostic drift | **Tauten `core` tier** (`MAN-1` zero-port purity by type, zero `unwrap`/indexing/overflow) + **libFuzzer** (`fuzz_targets/manifest.rs`, `lock.rs`) | **Surgical Kani** on canonicalizer/sorting preconditions + `every_code` diagnostic snapshot fixtures (`CLI-2`) |
| **Ring 2 (`gripsack-engine`)**<br>Untrusted byte parsers (`unpack`, `elf`, `relocate`) & `engine::fs_exec` | Integer/offset overflow, OOB slice reads, binary relocation offset corruption, symlink/path escape (`STORE-3`), divergent `MemFs` vs `RealFs` trees | **Surgical Kani** (`fetch/elf`, `conda/relocate`, `port::Name`) + **Differential libFuzzer** (`archive`, `elf`, `relocate`: `MemFs` vs `RealFs` + independent containment audit) | **Tauten `core` tier** (`TAU-A000`/`A001` project bans on `std::fs` and `tar`/`zip::unpack`) + `MemFs` fault-injection suites |
| **Ring 3 (`gripsack-host`)**<br>Capability `*at` FS, `rustls` HTTPS, `flock`, `memfd` + `execve` `unsafe` FFI | Symlink/FIFO escape, `0711` search-only dir mishandling, token leakage on HTTP redirect, `ExecPayload` pointer/NUL/budget UB, leaked FDs across `exec` | **Shared OS Conformance Suite** (`port/conformance.rs` on `MemFs` + `RealFs` over `ext4` and `tmpfs`) + **Surgical Kani** (`ExecPayload` `VectorBudget` & `OperationBudget`) + native `seccomp`/`close_range`/`memfd` tests | **Tauten `edge` tier** (`#546`: `rustls`-only check, zero unapproved deps, zero `unwrap`/unchecked panics) |
| **Ring 4 (`gripsack-cli`) & Wiring (`gripsack`)** | Ambient I/O bypassing `Output` or ports (`CLI-3`), command-table/help drift (`CLI-1`), exit-status mismatch (`CLI-4`), broken documented examples (`CLI-6`) | **Tauten `core` tier** (`gripsack-cli` forbidden from naming `gripsack-host` or ambient authority) + `check_architecture.py` + `check_spec.py` | Offline `e2e/` flow suite against fake TLS/proxy/release/Conda hosts + `test_command_table.py` + `test_documented_examples.py` |

### Specific Kani harness obligations (Ring 1–3 boundaries)

Each Kani harness is pure `#[cfg(kani)]` code verifying shipped production functions with CBMC bit-precise symbolic inputs—no shadow reimplementation:

1. **`fetch::elf` bounded bit-precise safety (`crates/gripsack-engine/src/fetch/elf/`):**
   - **`kani_elf_classify_no_panic`**: For a symbolic byte buffer `[u8; N]` wrapped in `io::Cursor`, `elf::classify`, `elf::kind`, and `elf::facts` never panic, overflow integer offsets (including 32-bit/64-bit `e_phoff + index * e_phentsize` and `PT_LOAD` `vaddr` translation), or slice out of bounds; every malformed input returns `Err(LayoutError::*)`.
   - **`kani_elf_origin_paths_confined`**: For bounded symbolic `OsString` entries, `elf::origin_paths(..., allow_absolute: false)` succeeds only when every `:`-delimited segment starts with `$ORIGIN` or `${ORIGIN}` and contains no `;` or unexpanded `$`.
2. **`fetch::conda::relocate` offset-preservation & length soundness (`crates/gripsack-engine/src/fetch/conda/relocate.rs`):**
   - **`kani_relocate_binary_preserves_offsets`**: For symbolic `bytes: Vec<u8>` (bounded), `placeholder` (non-empty), and `prefix`:
     - `rewrite(&bytes, &Placeholder { placeholder, mode: Mode::Binary }, &prefix)` never panics.
     - If `bytes` contains `placeholder` and `prefix.len() > placeholder.len()`, it returns `Err(RelocateError::TooLong { .. })`.
     - Whenever it returns `Ok(out)`, `out.len() == bytes.len()`, and for every index `i` outside a NUL-delimited window starting at a `placeholder` match, `out[i] == bytes[i]` (exact binary section/symbol offset preservation).
3. **Capability & FFI boundary invariants (`port::Name`, Ring 1/2 canonicalizer, Ring 3 `ExecPayload`):**
   - **`kani_port_name_rejects_traversal`**: For any symbolic `[u8; N]`, `port::Name::new` returns `Ok` iff the slice is non-empty, neither `"."` nor `".."`, and contains neither `b'/'` nor `b'\0'`.
   - **`kani_canonical_slots_strictly_ascending`**: Ring 1/2's slot/ID canonicalizer feeding Ring 0 (`retention`, `deploy`, `overlay`) establishes `gripsack_kernel::ids::strictly_ascending == true` for every symbolic input slice.
   - **`kani_exec_payload_vector_budget`**: In `gripsack-host::proc::exec_payload`, `VectorBudget::admit` and `ExecPayload::new` never overflow `usize`, reject any interior NUL byte in `program`/`arguments`/`environment`, enforce total byte + pointer footprint $\le$ `EXEC_VECTOR_BYTES`, and terminate both pointer arrays with `std::ptr::null()` (mechanically discharging the safety precondition of `libc::execve`).
   - **`kani_operation_budget_monotone`**: In `gripsack-host::budget::OperationBudget`, for arbitrary symbolic `(allowance, elapsed_1, elapsed_2, wait)`, remaining time never increases even if a clock rewinds, and once `None`/`false` is returned, every subsequent observation returns `None`/`false`.

### Specific libFuzzer obligations (`fuzz/`)

Extend `fuzz/` with two deterministic targets (run under owner request per `AGENTS.md`, seeded from real x86_64 ELF binaries, scripts, Mach-O headers, and Conda `paths.json` / binary prefix fixtures in `fuzz/seeds.py`):
- **`fuzz/fuzz_targets/elf.rs`**: Exercises `elf::classify`, `elf::kind`, `elf::facts`, `elf::glibc_need`, and `elf::origin_paths` on arbitrary fuzzer input bytes.
- **`fuzz/fuzz_targets/relocate.rs`**: Splits fuzzer input into `(mode, placeholder, prefix, payload)` and checks `relocate::from_paths_json`, `relocate::from_has_prefix`, and `relocate::rewrite` against the length- and non-match-offset preservation oracle.

## Honest assessment of Loom: why it is rejected today and exact trigger criteria

We audited every thread, lock, atomic, and `unsafe` block across all six workspace crates:

1. **Zero async runtime and zero lock-free algorithms in production.** `AtomicBool` and `AtomicUsize` appear *only* inside `#[cfg(test)]` modules (`host/tests/net.rs`, `net/http/port.rs` tests, `port/host.rs` test counter). Production crates contain **zero** `std::sync::atomic` operations and no async executor.
2. **All intra-process parallelism is structured, disjoint `std::thread::scope` fork-join.**
   - `gripsack-engine`: `fetch/workers.rs` (`WINDOW = 4`), `lock/driver.rs`, `lock/github.rs`, and `env/prepare/prefetch.rs` spawn scoped workers that fetch/unpack into distinct temporary staging trees and return values joined **in deterministic input order** by the single coordinator thread.
   - `gripsack-host`: `fs/real.rs` (`SYNC_WORKERS = 8`) runs `fsync` across disjoint open descriptors inside `std::thread::scope`.
3. **Only one production mutex exists (`parking_lot::Mutex` in `RealNet`).** It guards the per-host HTTP cooldown state—a single leaf lock with no nested lock acquisition (deadlock-impossible) whose merge rule (`kernel::cooldown::replace`) is already proved in Lean 4.
4. **`unsafe impl Send + Sync for ExecPayload` (`gripsack-host/src/proc/exec_payload.rs`) is an aliasing/immutability invariant, not a schedule race.** `ExecPayload` builds immutable `CString` buffers and null-terminated `*const c_char` arrays once before `fork`/`execve` and never mutates them. Loom explores thread interleavings over `loom::sync` primitives; it cannot verify raw pointer stability or `execve` memory layouts (which Kani + Miri address directly).
5. **Gripsack's real concurrency hazards are cross-process OS `flock` descriptors, atomic VFS renames, and power-loss writebacks.** Loom requires invasive `#[cfg(loom)]` type replacement (`loom::sync::Mutex`, `loom::thread`) across production modules while remaining completely blind to separate OS processes, inherited `flock` file descriptors across `execve`, `renameat2`, and disk writeback reordering. Those exact hazards are what **TLC (`models/Launch.tla`, `Splice.tla`)**, **`MemFs::explore`**, **`store_race.rs`**, and **barrier-synchronized Linux e2e tests (`#436`, `#790`)** already verify without polluting production types.

**Verdict:** Do **not** add Loom or `#[cfg(loom)]` shims.

**Exact trigger criteria for reconsidering Loom (requires a future RFC):**
Loom will be introduced if and only if Gripsack ever adds:
1. A lock-free or wait-free shared-memory data structure using `std::sync::atomic` (`Ordering::Acquire`/`Release`/`AcqRel`/`SeqCst` CAS loops);
2. Multi-lock shared-memory coordination across worker threads where lock-ordering or condition-variable wakeups (`Condvar`) could deadlock or miss notifications; or
3. A custom `unsafe` concurrency primitive (`Send`/`Sync` over shared mutable interior state).

## Design and `AGENTS.md` governance boundary

### Preserving "One proof language" for Ring 0 while adopting surgical Kani for Rings 1–3

`AGENTS.md` states under **Hard rules**:
> **One proof language.** Don't add TLAPS proofs or hand-mirrored Rust "model" explorers. Never close a theorem with `sorry` or an axiom that assumes the claim; the axiom audit rejects it.

That rule prevents splitting decision/protocol theorems across competing deductive provers (e.g., Lean 4 + Verus + TLAPS) or maintaining unverified hand-mirrored Rust shadow models. Under this RFC:
- **Lean 4 remains the sole deductive proof language** for all Ring 0 decisions (`gripsack-kernel`) and single-writer crash/power-loss models (`proofs/Model/`). No Ring 0 property is ever proved in Kani instead of Lean 4.
- **Kani is used strictly as a zero-dependency bounded bit-precise checker on Ring 1–3 production functions** (`std` I/O streams, ELF/binary byte parsers, capability `Name`, `ExecPayload` FFI layout) that lie outside `no_std` Charon/Aeneas extraction.
- **Toolchain synergy (`#804`):** Upstream Tauten 0.11.0 (`ghcr.io/tauten-dev/tauten`) already packages Kani alongside Lean/Charon/Aeneas, TLC 1.7.4, and `cargo-tauten` in one digest-pinned container image—so surgical Kani harnesses add **zero extra container images and zero Cargo dependencies**.

Because adding Kani harnesses refines the wording of the "One proof language" bullet in `AGENTS.md`, **explicit owner sign-off is required before landing the Kani slice** (the `fuzz/` targets `elf` and `relocate` require no rule amendment and can land immediately). Proposed one-sentence clarification to `AGENTS.md`:

> **One proof language for decisions and models.** Every Ring 0 decision and crash-semantics theorem is proved in Lean 4 over the shipped Rust (no TLAPS, Verus, or hand-mirrored Rust shadow models); outside Ring 0, TLC checks cross-process OS lock protocols (`models/`) and surgical `#[cfg(kani)]` harnesses check bounded bit-precise safety of Ring 1–3 parsers and capability/FFI boundaries.

## Compatibility and reversibility

- **Zero runtime or artifact impact:** `#[cfg(kani)]` blocks and `fuzz/fuzz_targets/{elf,relocate}.rs` are compiled out of release builds; the static `x86_64-unknown-linux-musl` binary and its embedded SBOM are unchanged bit-for-bit.
- **Reversibility:** Removing or adjusting any Kani harness or fuzz target touches zero production types or signatures (unlike Loom, which requires invasive type aliases).

## Alternatives

1. **libFuzzer only (`elf` + `relocate` fuzz targets, no Kani).** Cheap and zero-governance change, and catches shallow crashes, **but** random mutation rarely hits exact 64-bit `e_phoff * e_phentsize` boundary overflows or proves for *all* inputs within bounds that `relocate::rewrite` never shifts a non-placeholder byte offset by 1. Keeping both deterministic Kani harnesses (for bounded universal guarantees) and libFuzzer (for large corpus exploration) covers both regimes.
2. **Move `fetch/elf` and `conda/relocate` into Ring 0 (`gripsack-kernel`) and prove them in Lean 4 via Aeneas.** Considered and rejected for 1.2: `elf` operates over streaming `Read + Seek` windows (`OsString`, 4 KiB/64 KiB section seeks) rather than pure decision algebra, and moving 1,500 LoC of binary format decoders into `gripsack-kernel` would bloat Ring 0 and slow mutant calibration without simplifying any product decision.
3. **Adopt Loom for `gripsack-engine` and `gripsack-host`.** Rejected for the concrete technical reasons audited above.

## Evidence and rollout (Milestone `1.2`, Phase 5)

Sequenced in Milestone **`1.2: Ring 0 calculi core & proved foundation`** (`#48`) immediately after the Phase 4 workspace deep clean (`#842`), paired with `#546` and `#804`:

1. **Step 1 — Fuzz targets (`fuzz_targets/elf.rs`, `fuzz_targets/relocate.rs`) + seeds (`fuzz/seeds.py`).** Smoke-tested in deterministic corpus-replay mode during `test`; full fuzz campaigns stay owner-dispatched only (`AGENTS.md`).
2. **Step 2 — Surgical `#[cfg(kani)]` harnesses** (upon owner sign-off on this RFC): `fetch/elf`, `conda/relocate`, `port::Name`, Ring 1/2 slot canonicalizer, Ring 3 `ExecPayload` & `OperationBudget`, wired into `local_ci.py` using the pinned Tauten 0.11.0 toolchain image (`#804`).
3. **Step 3 — Full Tauten workspace profile (`#546`).** Enable full `cargo tauten check` across all six crates (`gripsack-kernel`, `gripsack-manifest`, `gripsack-engine`, `gripsack-host`, `gripsack-cli`, `gripsack`) and `gripsack-fuzz` with zero `tauten-baseline.json` entries and `cargo tauten proofs --check-record` enforced.

## Decision log

- **2026-12-27 (Draft filed):** Drafted for `#825` in Milestone `1.2: Ring 0 calculi core & proved foundation` (`#48`) to tie Lean 4 (`Aeneas` + `Tauten.Machine` + `FsSemantics.lean`), TLC (`Launch.tla`), surgical Kani, Loom evaluation, `MemFs::explore`, libFuzzer, OS conformance, and Tauten into one non-overlapping verification architecture across Rings 0–4.
- **2026-12-27 (Accepted by owner):** Owner accepted the Rings 0–4 verification boundary matrix, surgical `#[cfg(kani)]` harnesses on Ring 1–3 parsers and capability/FFI boundaries, Loom rejection with trigger criteria, and the narrow `AGENTS.md` clarification keeping Lean 4 sole for Ring 0 decisions and crash semantics.
- **2026-12-28 (Implemented):** Added `fuzz/fuzz_targets/{elf,relocate}.rs`, `fuzz/src/{elf,relocate}.rs`, deterministic ELF/Conda seeds in `fuzz/seeds.py`, and all 7 zero-dependency `#[cfg(kani)]` harnesses (`fetch::elf`, `conda::relocate`, `port::Name`, `gc::inventory::canonical_numbers`, `proc::exec_payload::ExecPayload`, `budget::OperationBudget`). Tauten workspace enforcement upgraded directly to `v2.0.3` (`#853`, `#856`, `tauten.v2.toml` with zero baseline debt).
