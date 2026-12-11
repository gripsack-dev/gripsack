---
rfc: "2026-12-11-converge-work-slots"
title: "Record a switch's working names once, in its pending record"
status: accepted
implementation: complete
authors:
  - Fable (draft)
  - Claude Opus 5.5
created: 2026-12-11
updated: 2026-12-11
issue: "https://github.com/gripsack-dev/gripsack/issues/777"
milestone: "Performance: latency after 1.0"
supersedes: []
superseded_by: []
blocked_on: []
---

# RFC: Record a switch's working names once, in its pending record

> Drafted by Fable; accepted with the amendments under "Decisions taken" below, which take precedence over the text they amend.

## Summary and motivation

Before converge creates, exchanges, withdraws or splices at a destination, it picks a fresh temporary name beside the destination and saves a receipt for it, `captures/work-HASH`, so that `status` and `doctor` can name the path if a crash leaves it behind. Saving one costs two barriers: the receipt file and the `captures/` directory (`interpret.rs` `working`, `commit::replace`). A first apply does this once per destination.

On the 2,182-file fixture that is 7.7 s of a 25.2 s first linked apply ([1.0.0 baseline](https://github.com/gripsack-dev/gripsack/issues/469#issuecomment-7460802781)) and 4,110 of 14,209 flushes in the traced 1.0.1 run ([1.0.1 baseline](https://github.com/gripsack-dev/gripsack/issues/469#issuecomment-7464547489)). #649 names it as the third cost of a first apply and notes it has no issue of its own.

**Decision proposed.** An apply chooses the working names when it stages and writes them into the `pending` record of its commit. `pending` is already written and synced once, before `current` moves and before converge's first command, so the names are durable before any of them is used, with no barrier added. A receipt file is written only for a name that is still occupied when converge finishes, and for work nobody planned.

Not changed: the directory take-over receipts (`planned`, `retained`) and their one-shot authority; what a temporary may be used for; the rule that a recorded name grants inspection and nothing else; rollback, repair and recovery of a numeric `pending`, which keep today's per-destination receipts.

This needs an RFC because it changes what a recovery record holds.

## Observable behaviour

Nothing changes in a completed apply. `captures/` no longer fills and empties during one.

After an apply is killed mid-converge, `grip status` and `grip doctor` name each leftover working path as they do now, reading the names from `pending` instead of from `captures/work-*`. The next command recovers, leaves those paths alone, and when it finishes writes an ordinary receipt for each that is still there, so the report outlives `pending`.

`pending` of such an apply is the JSON form, with `from`, `to`, empty `captures` and a `slots` list, instead of a bare number.

## Proof obligations

**Kernel.** `gripsack_kernel::converge::slot(planned: bool, vacant: bool) -> Slot`, with `Slot::{Planned, Fresh}`. Theorem `Gripsack.Kernel.Converge.slot_spec`, total: `Planned ↔ planned ∧ vacant`. Mutant: return `Planned` for an occupied name, which is the bug of reusing a path that holds something. `converge::step` is unchanged, so `DEP-7` (`step_clears_after_sync` in particular) stands as proved: retaining receipts happens inside the existing `Sync` command, before `ClearPending`.

**Model.** `models/Lifecycle.tla` gains the set of names recorded at `CommitPending`. New invariant, working title `TemporariesRecorded`: every temporary on disk is named by a durable record, either `pending`'s list or a receipt. Mutants that must be rejected: a temporary created under a name in neither (`slot-unrecorded`); `ClearPending` while an occupied planned name has no receipt (`clear-before-retain`); a planned name used although occupied (`slot-reused`). The 17 existing mutants must still be rejected. **Unsure:** how much of the receipt protocol the model represents today. `Lifecycle-recovery-drops-temporaries.cfg` suggests temporaries are in it; I did not read the model closely enough to say receipts are.

**Tests.** `deploy_crash.rs` already asserts, at every cut, that each temporary present before recovery is reported by both `status` and `doctor` and is unchanged by recovery (`check_slots`, `reports`). Those tests are the acceptance test for this change as they stand; add power-loss cuts between the `pending` sync and the first command, and a recovery that finds a planned name occupied. Add a count test: a first apply writes no file under `captures/`.

**Assumed.** A2 for `pending`, as today. `DEP-19` already requires `pending` to be synced before `current` is renamed.

## Design and boundaries

Ring 2 only, apart from the one kernel function: `deploy/stage.rs` chooses names, `deploy/commit.rs` writes them, `deploy/interpret.rs` uses them, `deploy/retained.rs` reads them for the inventory.

1. **Stage.** For each destination whose decision is not Nothing, choose a name as `retained::fresh` does now: `gripsack-kept-N-NONCE`, not present in the destination's directory at that moment (trivially so when the directory does not exist yet). No write.
2. **Commit.** Write `pending` in its JSON form with `slots: [{destination, name}]`. This is the form #710 already uses to carry switch-scoped admissions (D-0102). It is synced before `current` is renamed, as now.
3. **Converge.** Where `working` runs today: if `pending` has a name for this destination and it is vacant, use it and write nothing. Otherwise take a fresh name and save a `work` receipt, exactly as today. A planned name found occupied is never cleared and never reused.
4. **Sync.** After the public directories are synced, for each planned name that is occupied, save a `work` receipt; sync `captures/` once. Then `ClearPending` as today.
5. **Inventory.** `retained::paths` adds `pending`'s names to what it reads from `captures/`, with the same wording.
6. **Recovery.** A recovering converge reads the same `pending`. A name that the crashed run occupied falls under step 3's "otherwise", then step 4.

Order of durability, which is the point: a planned name is on disk in `pending` before `current` moves, and converge starts after `current` is synced, so no temporary can exist under a planned name that is not recorded. A name that survives the switch is recorded in `captures/` before `pending` is removed.

Rollback and repair write a numeric `pending` and plan nothing; they take the per-destination path. They can be given slots later with the same mechanism.

## Compatibility and reversibility

State `format` stays `1`. The `work` receipt format is unchanged and still written, only less often.

An older 1.x binary that meets a `pending` with `slots`: `Pending` is an untagged enum without `deny_unknown_fields` (`commit.rs`; the capture form is already in 1.0.0), so it should read the record as the capture form with no captures and ignore `slots`. It then recovers with its own per-destination receipts. Its `status` and `doctor` do not read `slots`; they still find a leftover `gripsack-kept-*` name through the directory scan in `retained::beside` and report it as an unverified sibling, a less specific message. I read this from the types and did not run it: it must be an old-reader case (D-0103) before it ships.

One behaviour moves with the JSON form. For a first apply (`from` is 0) cut between the sync of `pending` and the rename of `current`, a numeric `pending` gives `E0509`, while the capture form names its complete target and recovery proceeds to it (`commit::phase`). With slots, every first apply takes the second branch. The target generation is complete and durable before `pending` is written, so this looks like an improvement, but it is a change at a recovery cut and the owner should accept it knowingly.

Undoing the decision is a driver revert. A `pending` with `slots` written by a newer binary is still read by the reverted one.

## Alternatives

- **Leave it:** two barriers per destination.
- **Receipt files as today, one `captures/` sync for the batch.** No change to `pending`; removes one barrier of the two. It needs the same planning step, and leaves one receipt file to sync per destination.
- **One journal file under `captures/`.** Two barriers per apply, but a new receipt variant that 1.1.0's `status` and `doctor` would fail to parse, where `pending` degrades to a vaguer message.
- **No record for working names, rely on the directory scan.** The scan finds only names beside destinations of the current and pending generations and cannot say which destination a path belonged to. It weakens the individual report T2 describes. Rejected.
- **Plan inside the kernel machine** (observe a window of destinations, record, then act). Changes `converge::step` and its theorems for the same saving.

What would change the choice: a measurement showing receipts are a small share once the other barriers are gone, in which case leaving them is the right answer.

## Evidence and rollout

Measured: the two figures in the summary. Projected, from the code: 2 barriers fewer per destination that converge acts on, which is 4,472 on the fixture. Nothing else is known. In particular the sparse and unchanged cases are expected to be unaffected (few or no planned names), which the count tests must confirm.

Steps: tracking issue; spec (deploy.md State, Durability, "Temporaries"; decisions.md); `converge::slot` with theorem and mutant, and the model change; driver and inventory; the old-reader case. Finish line: a first apply writes nothing under `captures/`, the crash tests pass unchanged in what they assert, and `status` after a kill names every leftover path.

## Unresolved questions

- Owner: is `pending` the right home for this, given it was kept minimal on purpose and widened once for #710?
- Owner: accept the changed outcome at the first-apply cut described above?
- Should the names be random, as now, or derived from the generation and destination? Random keeps today's collision rule; derived would let any reader compute them, but a name that exists could then be a leftover or a stranger.
- Should repair of an equal manifest, which also acts on many destinations on a rebuilt machine, plan slots too?

## Decisions taken (amendments)

1. **One nonce, not a list.** `pending` (JSON form) gains `work: "HEX16"`, a random nonce drawn once per switch. The working name of destination `d` is `gripsack-kept-TO-H`, where `H` is the first 16 hex digits of SHA-256 of the nonce, a zero byte and `d`'s path. The format is today's, so an older reader's scan (`retained::beside`) still recognises the name; a reader of `pending` computes every name from the `to` manifest. A 2,000-entry slot list would grow `pending` and its parse for no gain. Random per switch keeps today's collision rule, since an occupied name is never used (step 3).
2. **Every planned name is checked at Sync, not only the names this run used.** A recovering converge does not revisit a destination the crashed run finished, so a temporary the crashed run left under a planned name (the old content of an `Exchange`) would otherwise lose its only record when `pending` is removed. Step 4 therefore looks at the planned name of every destination on the work list.
3. **`pending` is the home for it**: it is already durable before `current` moves and the `work` field is ignored by every 1.x reader (`Pending` is untagged, no `deny_unknown_fields`); an old-reader case checks it.
4. **The first-apply cut**: accepted. With a nonce every apply writes the JSON form, so a first apply cut between the sync of `pending` and the rename of `current` recovers forward to its complete, durable target instead of `E0509`.
5. **Rollback and repair** keep the per-destination receipts for now.

Measured before implementation, on main after #775 and #776: a cold first apply of 200 links makes 854 syncs, 400 of them for `work-*` receipts (47%). The "leave it" condition under Alternatives does not hold.

## Decision log

2026-12-11: Draft for owner review. Not accepted. No prototype, no implementation.
2026-12-11: Accepted by Claude Opus 5.5 under the owner's direction in session ("edit the rfcs ... you have my permission"; "merge into main without blocking yourself"), with the amendments above. Tracking issue #777.
2026-12-11: Implemented (#777). A cold first apply of 200 links: 404 to 204 file syncs, 450 to 249 directory syncs; 2,000 linked files with release binaries, 16.51 s to 9.62 s (paired ratio 0.583, three rounds). As built: the slot decision is `converge::slot` (DEP-42), the model invariant `TemporariesRecorded` (DEP-43), D-0107; a planned name under a directory unreadable at sync is recorded unseen.
