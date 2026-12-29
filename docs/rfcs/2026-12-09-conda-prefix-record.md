---
rfc: "2026-12-09-conda-prefix-record"
title: "A Conda prefix records its own tree, and doctor checks it"
status: accepted
implementation: complete
authors: [Claude Fable 5.2]
created: 2026-12-09
updated: 2026-12-29
issue: https://github.com/gripsack-dev/gripsack/issues/709
milestone: "1.7: status, explanations and machine output"
supersedes: []
superseded_by: []
blocked_on: []
---

# RFC: A Conda prefix records its own tree, and doctor checks it

## Summary and motivation

`grip doctor --store` previously hashed every shared object except assembled Conda prefixes, reporting "N Conda prefix(es) not hashed: a prefix has no recorded tree" (`crates/gripsack-cli/src/commands/doctor.rs`; D-0086). [store.md](../spec/store.md) stated the gap: "a file the prefix itself holds (a relocated script, `conda-meta/`) has no recorded tree to compare with in 1.0". A prefix is named by its inputs (`gripsack-conda-prefix-v1\0` and the sorted archive digests), not by its content, so its name proves nothing about its bytes. A consumer that writes into a prefix (pip into a Conda Python, a tool that edits its own `etc/`) was not found.

Decision: record the prefix's sealed tree digest (computed excluding the record file itself) in `conda-meta/gripsack-tree` inside the prefix before publication, check it in `doctor --store`, and rebuild a differing prefix with `doctor --repair` via the verified atomic exchange (`repair::classify`, `STORE-15`).

## Observable behaviour

- A prefix built by 1.7+ holds `conda-meta/gripsack-tree` and is hashed by `doctor --store` like any other object. Equal: counted as verified (`N Conda prefix(es) verified`). Different (or unreadable/malformed record): `E0601`, with a prefix-specific help line (`run \`grip doctor --repair\` to assemble it again from its packages`).
- A prefix built before 1.7 has no `conda-meta/gripsack-tree`. It is counted on the summary line (`N Conda prefix(es) built before 1.7 have no record and were not hashed`), never failed, and never blessed from what stands on disk. It gets a record when next assembled.
- `doctor --repair` reassembles a differing recorded prefix from its packages and exchanges it in place through `repair::classify` (`STORE-15`) and `fs_plan::repair_exchange_plan` (`STORE-16`). Non-deployed corrupt prefixes (such as project-only prefixes) are retired and swept unless leased by a live process root (`STORE-22`). Unrecorded pre-1.7 prefixes are not rebuilt by default.
- `grip status`, `plan` and `apply` do not hash prefixes.
- No command line change. No new diagnostic code: `E0601` gains a prefix cause.

## Proof obligations

No Ring 0 function changes. The repair decision is `repair::classify`, proved in Lean (`Gripsack.Kernel.Repair`, `STORE-15`, `STORE-22`): a candidate replaces a deployed prefix only when its sealed tree digest equals the recorded expected digest.

Claims in [store.md](../spec/store.md):

| ID | Statement | Kind | Evidence |
|---|---|---|---|
| `STORE-24` | A Conda prefix published by this version holds `conda-meta/gripsack-tree`, and its digest equals the sealed tree digest with that one path excluded | test | `crates/gripsack-engine/tests/doctor.rs::published_prefix_is_recorded` |
| `STORE-25` | `doctor --store` reports `E0601` for a recorded Conda prefix whose tree differs (a changed byte, an added file, or a changed mode) and reports nothing for an untouched one | test | `crates/gripsack-engine/tests/doctor.rs::finds_every_prefix_change`; `e2e/test_store_repair.py::test_prefix_written_to` |
| `STORE-26` | An unrecorded legacy Conda prefix is counted, never failed, and never recorded from what stands | test | `crates/gripsack-engine/tests/doctor.rs::old_prefix_is_not_blessed` |
| `STORE-27` | After `doctor --repair` a differing Conda prefix has its recorded digest, and every destination that resolves into it still resolves | test | `e2e/test_store_repair.py::test_prefix_repaired_in_place` |

## Design and boundaries

- **The record.** One file in the prefix, `conda-meta/gripsack-tree`: one line, the hex SHA-256 tree digest followed by `\n`. It sits beside `conda-meta/gripsack-packages` (`fetch/conda/prefix.rs::RECORD`) and is not listed inside `gripsack-packages`. The digest is computed over the staged prefix tree excluding `conda-meta/gripsack-tree` (`store::tree::digest_excluding`) after `validate_links` succeeds and before `seal_prefix`.
- **Why inside.** The digest is specific to this machine and state directory because relocated files embed `$GRIPSACK_HOME/store/NAME`. Keeping it inside the prefix ensures `gc` deletes it with the prefix and it cannot go stale across rebuilds.
- **Durability.** `conda-meta/gripsack-tree` is written into the staged tree before `seal_prefix`, with no alias provenance (`Arrival::Unknown`), so it receives `0444` and `sync_file` before the pre-rename directory syncs and publication barrier (`D-0099`, `STORE-14`).
- **Verification.** `store::verify::packages` reads both `conda-meta/gripsack-packages` and optional `conda-meta/gripsack-tree`. When `gripsack-tree` is absent, the prefix is counted in `checkup.prefixes` (unrecorded). When present, `store::verify::hash` computes `tree::digest_excluding(..., b"conda-meta/gripsack-tree")` and compares against the parsed digest, emitting `Finding::CorruptPrefix` (`E0601`) on mismatch or malformed record.
- **Repair.** `fetch::conda::prefix::stage_candidate` and `fetch::conda::tool::rebuild_prefix` assemble and seal a fresh candidate prefix without checking `object::present` or publishing; `object::seal_prefix` carries the computed tree digest on `Sealed<D>`. `verify::repair` retires non-deployed corrupt objects (including any corrupt shared Package objects) before building candidates for deployed objects, then verifies `candidate.digest() == expected` through `gripsack_kernel::repair::classify` and exchanges `store/<prefix_digest>` atomically via `RepairGuard::replace_named` (`fs_plan::repair_exchange_plan`).

## Resolved owner decisions (2026-12-29)

1. **`doctor --repair` and unrecorded pre-1.7 prefixes:** Do not rebuild unrecorded prefixes by default; report their count.
2. **Diagnostic code:** Reuse `E0601` (`Code::CorruptObject`) with a prefix-specific message and help line.
3. **`conda-meta/gripsack-packages`:** Do not list `gripsack-tree` inside `gripsack-packages`.

## Decision log

- 2026-12-09: Draft for owner review.
- 2026-12-29: Accepted by the owner with all three recommendations; scheduled and implemented in Milestone 1.7 (`#709`, claims `STORE-24`–`STORE-27`).
