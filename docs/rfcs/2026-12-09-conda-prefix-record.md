---
rfc: "2026-12-09-conda-prefix-record"
title: "A Conda prefix records its own tree, and doctor checks it"
status: draft
implementation: not-started
authors: [Claude Fable 5.2]
created: 2026-12-09
updated: 2026-12-09
issue: https://github.com/gripsack-dev/gripsack/issues/709
milestone: "1.1: authoring comfort"
supersedes: []
superseded_by: []
blocked_on: ["Owner acceptance: the record lives inside the prefix; a 1.0 prefix stays unrecorded until rebuilt", "#575 lands first (same files)"]
---

# RFC: A Conda prefix records its own tree, and doctor checks it

## Summary and motivation

`grip doctor --store` hashes every shared object except assembled Conda prefixes. It says so: "N Conda prefix(es) not hashed: a prefix has no recorded tree" (`crates/gripsack-cli/src/commands/doctor.rs`; D-0086). [store.md](../spec/store.md) states the gap: "a file the prefix itself holds (a relocated script, `conda-meta/`) has no recorded tree to compare with in 1.0". A prefix is named by its inputs (`gripsack-conda-prefix-v1\0` and the sorted archive digests), not by its content, so its name proves nothing about its bytes. A consumer that writes into a prefix (pip into a Conda Python, a tool that edits its own `etc/`) is not found.

The digest exists and is thrown away. The prefix is sealed before it is published and `Sealed<D>` holds the tree's digest; `publish_prefix` drops it (`crates/gripsack-engine/src/store/object.rs`: `let Sealed { staged, .. } = sealed;`).

Decision: keep that digest in the prefix, check it in `doctor --store`, and rebuild a prefix that fails the check with `doctor --repair`, by the exchange 1.0.4 already has for trees (D-0101).

## Observable behaviour

```console
$ grip doctor --store
    Verified 412 objects, 3 Conda prefixes
error[E0601]: Conda prefix 5d1c…e2 differs from what was assembled
  = note: lib/python3.13/site-packages/requests/ is not part of it (and 212 more paths)
  = help: run `grip doctor --repair` to assemble it again from its packages
```

- A prefix built by 1.1 is hashed like any other object. Equal: counted as verified. Different: `E0601`, with the first differing path and a count.
- A prefix built by 1.0 has no record. It is counted on the line 1.0 prints today, reworded: "N Conda prefix(es) built before 1.1 have no record and were not hashed". Exit status as today. It gets a record when it is next assembled.
- `doctor --repair` assembles a differing prefix again from its Package objects and exchanges it in place (the D-0101 rule: `repair::decide(expected, candidate)`, `STORE-15`). The package archives must be in the store or reachable; `--offline` with a missing archive refuses with the code fetching uses today.
- `grip status`, `plan` and `apply` do not hash prefixes. There is no cheap detector and none is guessed: modification times prove nothing.
- No command line change. No new code: `E0601` gains a cause.

## Proof obligations

No ring 0 function changes. The repair decision is `repair::decide`, proved (`Gripsack.Kernel.Repair`, `STORE-15`): the candidate replaces the standing tree only when its digest is the expected one. Its mutants stay. What is new is where `expected` comes from for a prefix, which is engine code and is tested.

New claims for [store.md](../spec/store.md) (IDs proposed):

| ID | Statement | Kind | Evidence |
|---|---|---|---|
| `STORE-17` | A prefix published by this version holds `conda-meta/gripsack-tree`, and its digest is that of the sealed tree with that one path left out | test | `crates/gripsack-engine/tests/doctor.rs::published_prefix_is_recorded` |
| `STORE-18` | `doctor --store` reports a recorded prefix whose tree differs (a changed byte, an added file, a changed mode) and reports nothing for an untouched one | test | `crates/gripsack-engine/tests/doctor.rs::finds_every_change`; `e2e/test_store_repair.py::test_prefix_written_to` |
| `STORE-19` | A prefix without a record is counted, never failed and never recorded from what stands | test | `crates/gripsack-engine/tests/doctor.rs::old_prefix_is_not_blessed` |
| `STORE-20` | After `doctor --repair` a differing prefix has its recorded digest, and every destination that resolves into it still resolves | test | `e2e/test_store_repair.py::test_prefix_repaired_in_place` |

A mutant that records the digest of the tree as found (instead of as sealed) must fail `STORE-19`.

## Design and boundaries

- **The record.** One file in the prefix, `conda-meta/gripsack-tree`: one line, the hex SHA-256 tree digest. It sits beside `conda-meta/gripsack-packages` (`fetch/conda/prefix.rs::RECORD`), which 1.0 already writes. The digest is taken over the tree without that path, so the file can hold it. It is written into the staged tree after sealing and before publication.
- **Why inside.** The digest is specific to this machine and this state directory: a prefix embeds `$GRIPSACK_HOME/store/NAME` in relocated files. So it is local state and never a lock field. Inside the prefix it is deleted with the prefix by any version's `gc`, and it cannot go stale when a 1.0 binary collects and rebuilds the prefix (the rebuild has no record, which is `STORE-19`).
- **Engine.** `store/object.rs::publish_prefix` keeps `sealed.digest()` and writes the record. `store/verify.rs::hash` stops skipping `checkup.prefixes` when a record is present: it lists the tree, drops the record path and compares. The filter is on the listing, before the kernel's tree digest (`TREE-*` unchanged).
- **Durability.** [RFC prefix durability](https://github.com/gripsack-dev/gripsack/pull/692) (D-0099) syncs the staged tree before the publication barrier. The record is written before that sync, so it is covered by the same barrier. If #692's production path is still off, nothing changes for it.
- **Repair.** `store/repair.rs` treats a recorded prefix as it treats a tree: build the candidate in staging, seal, `repair::decide`, exchange. Building needs the fetch port; `doctor --repair` already holds it for trees.
- **1.0.5.** [#575](https://github.com/gripsack-dev/gripsack/issues/575) removes the `Kept::Deployed` exception from `doctor --repair` in the same files. It lands first.

## Compatibility and reversibility

- **Store.** A 1.1 prefix has one more file. A 1.0 binary reads it as a file of the prefix: 1.0 never hashes prefixes and `verify.rs::packages` reads only `conda-meta/gripsack-packages`. Evidence owed before acceptance: run 1.0.4 `doctor --store`, `gc` and `run` on a state directory holding a 1.1 prefix.
- **Lock, manifest, retained generation, plan JSON.** Unchanged.
- **Conda itself.** `conda-meta/*.json` is what conda tools read there; a file that is not JSON is not a package record. Evidence owed: `conda list -p PREFIX` and `mamba list` on a recorded prefix.
- Undo: a later version may stop writing the record; prefixes that have it stay valid.

## Alternatives

- **A side file under a new state directory** (`prefixes/NAME`). Allowed by the 1.0 compatibility table. It outlives the prefix when 1.0 `gc` deletes it, and then describes a rebuild it never saw.
- **Record the tree as it stands for 1.0 prefixes.** It would certify whatever was written into them. `STORE-19` forbids it.
- **Rebuild every unrecorded prefix at upgrade.** Minutes of work nobody asked for. `doctor --repair` could offer it; see the questions.
- **Per-package verification only** (what 1.0 does through `gripsack-packages`). It cannot see added files or files the prefix itself owns.
- **Leave it unchanged.** `doctor --store` keeps reporting a store it did not check.

## Evidence and rollout

1. Spec: `store.md` (the record, `STORE-17` to `STORE-20`, the reworded count), `cli.md` (`E0601` cause), `decisions.md` (D-0086 amended).
2. Engine: record at publication; verify; tests over `MemFs`.
3. Repair of a prefix; e2e with a real Conda Python: `pip install` into the prefix, `doctor --store` fails, `--repair` restores, the environment still runs.
4. The two compatibility runs above, recorded in the RFC's decision log.

Cost to measure and state in the PR: hashing a 1.2 GB scientific prefix adds to `doctor --store` only.

## Unresolved questions

1. **Does `doctor --repair` rebuild unrecorded 1.0 prefixes so that they gain a record?** Recommendation: no by default; say how many there are. A flag can be added later.
2. **`E0601` or a new code for a prefix.** Recommendation: `E0601`; the cause is the same and the help differs.
3. **Should the record also be listed in `gripsack-packages`?** Recommendation: no; that file has one line form and 1.0 ignores other lines only by accident of parsing.

## Decision log

2026-12-09: Draft for owner review. Not accepted; no implementation.
