---
rfc: "2026-12-05-hook-watch"
title: "Rerun a home hook when its workspace inputs change"
status: superseded
implementation: complete
authors: [OpenAI Codex]
created: 2026-12-05
updated: 2026-12-27
issue: https://github.com/gripsack-dev/gripsack/issues/608
milestone: "1.1: authoring comfort"
supersedes: []
superseded_by:
  - "2026-12-27-generalized-hook-inputs"
blocked_on: []
---

# RFC: Rerun a home hook when its workspace inputs change

## Proof obligations first

| Decision | Obligation and counterexample |
|---|---|
| `gripsack_kernel::deploy::same(from, to)` | The staged hook digest is part of the generation's `rest`. Over the Aeneas translation, equality requires equal slots **and rest**. A mutant ignoring `rest` must fail on identical destinations and a changed hook. No new kernel scheduler or IO in `same`. |
| Due → run → receipt (engine) | `plan --check` and `apply` must compare the same expected digest with `hooks/NAME`. A plain successful reapply creates no generation, runs no hook and writes no receipt (T7). Kill between receipt removal and successful exit: the next apply retries. Mutants that hash only filenames or skip retry on an unchanged watch set must fail the binary witness. |
| Observation (host) | Hashing and directory traversal are not proved by Lean. Exercise different enumeration orders, edits during reading, overlap, no matches, unreadable inputs and symlink escape. Do not claim a transactional snapshot of a live checkout, or prove the script's effects. |

## Contract

A hook that merges a file into an application's live settings can be up to date by [1.0's hook rules](../spec/deploy.md#hooks) even after its input changed. The author identifies the inputs, not an interval or an unconditional rerun:

```toml
[hooks]
merge-settings = { run = "scripts/merge", watch = ["inputs/settings.json", "inputs/fragments/**"] }
```

1. `watch` is optional on the table form of a home hook, including a named environment's hook. Layer replacement replaces the whole hook, not a union of watch lists. Omitted and `[]` mean the exact 1.0 identity. Ring 3 rejects non-string members, empty patterns, absolute/`~/` paths, NUL, empty, `.` or `..` components, at the offending span. Use the existing byte glob grammar (`*` and `?` within a component, `**` across components), relative to the workspace root, **not** the hook script, cwd, a merged `home.NAME/`, or the live destination.
2. Match regular workspace files, including dotfiles. Directories are containers, not matches. Never enter `.git` directories, a nested Gripsack state directory or a directory symlink; reject a literal prefix that would require such traversal. A matched symlink or special leaf is an error, not a request to read its referent. Non-UTF-8 matched paths, unreadable inputs or directories needed by the traversal are errors, not partial answers. Zero matches is a valid empty set: creating the first match and deleting the last both count. Do not walk the workspace at all for an absent or empty watch; start at the literal directory prefixes otherwise.
3. Union matches, deduplicate by workspace-relative path, sort by unsigned UTF-8 path bytes. For a nonempty pattern list, hash the domain `gripsack-hook-watch-v1` followed by NUL, the 32 raw bytes of the existing hook digest, then for each file its path length (u64 little-endian), path bytes and SHA-256 of file bytes (32 raw bytes). Hash bytes as read through the confined filesystem capability, never by mtime. An edit, rename, addition or deletion changes identity; permission-only changes, unchanged bytes after a touch, order/duplication of patterns, and spelling changes selecting the same set do not. No watched names, data or digests enter the lock or a shared object. Store only the resulting hook digest where 1.0 already stores it.
4. Preview computes without writing; stage recomputes rather than trusting preview. Open without following links; a detected disappearance, substitution or change during a read refuses this observation before commit. Concurrent edits after observation belong to a subsequent apply. The hook still runs after converge, with normal failure handling. `watch` is invalidation, **not** input injection, a filesystem monitor or a reproducibility promise about a script that opens a mutable file. Rollback and recovery use the selected retained hook digest/script, without opening the checkout to re-expand globs. The next apply compares the checkout anew.

## Compatibility, alternatives and acceptance

No change to lock, stable link, plan JSON or receipt layout. Existing `plan.hooks` lists the due hook and `plan.nothing` becomes false; an unchanged successful apply reports no work. Removing the last nonempty watch list returns to the old identity, so normally runs once. A 1.0 manifest reader rejects `watch`; 1.1 reads retained old hooks unchanged. Do not introduce `always`, which would defeat T7, or hash the whole checkout, which would run the hook on unrelated edits.

After owner acceptance, require a scratch-home binary fixture: apply twice, edit an unrelated file (still clean), edit the matched JSON (plan exits 1, hook runs exactly once), rename/add/remove a fragment, touch without changing bytes, fail once and retry. Roll back with the input directory moved aside. Check hook results, generations, receipt writes and `plan --json`, not merely exit zero. Compare disabled-feature output with 1.0. Record the proof/mutant and the tested host boundary in the living specs in the implementation PR.

## Decision log

2026-12-05: Proposed for owner review ([format notice](https://github.com/gripsack-dev/gripsack/issues/608#issuecomment-7445436467)). Not accepted; no change to the [1.0 product decision](2026-12-04-gripsack-0-7.md).

2026-12-06: **Accepted by the owner** for 1.1, as written. Requested repeatedly by the rc.1 and 1.0.0 porters; #608 is their top workaround. Implementation tracked in #608.

2026-12-09: **Implemented** for 1.1 (#608), as written. As built: `deploy/watch.rs` computes the digest inside `stage::planned`, so `plan` and `apply` each observe; `kernel::deploy::same` is proved to compare the rest (`DEP-28`, mutant `same-ignores-rest`); the binary fixture is `DEP-29`. The refusals are `E0509`, the code of an unreadable source, and a bad glob is `E0107`, so no new code. A change detected during a read is the opened inode or its length differing from a fresh `lstat` after the read. Not claimed: a snapshot of a live checkout, or any proof of the walk, which is tested on `MemFs` (`crates/gripsack-engine/tests/watch.rs`) and through the binary.
