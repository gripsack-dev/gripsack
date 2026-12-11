---
rfc: "2026-12-11-apply-barriers"
title: "Fewer barriers in a changed apply: look up before staging, sync each directory once, seal before naming"
status: accepted
implementation: complete
authors:
  - Fable (draft)
  - Claude Opus 5.5
created: 2026-12-11
updated: 2026-12-11
issue: "https://github.com/gripsack-dev/gripsack/issues/649"
milestone: "Performance: latency after 1.0"
supersedes: []
superseded_by: []
blocked_on: []
---

# RFC: Fewer barriers in a changed apply: look up before staging, sync each directory once, seal before naming

> Replaces three unmerged drafts: `2026-12-06-admission-before-staging` (#654), `2026-12-06-batched-home-publication` (#653) and steps 1 and 2 of `2026-12-07-sparse-apply` (#685). None of them is on main, so `supersedes` is empty; those PRs are closed in favour of this one. Passages marked **Unsure** were not established by reading.

## Summary and motivation

A first apply of 2,182 home files and 54 commands makes 15,470 `fsync` calls and spends 21.2 of its 25.2 seconds inside them; an unchanged apply makes none ([1.0.0 baseline](https://github.com/gripsack-dev/gripsack/issues/469#issuecomment-7460802781)). In the field the same shape took 259 s of deploy for about 2,236 destinations ([porter, 1.0.1](https://github.com/gripsack-dev/gripsack/issues/469#issuecomment-7465296142)). The code on main at 1.1.0 still makes every one of those calls.

Decide three things, each separately acceptable:

1. **Look up before staging.** A home object the store already holds in the required area is reused without being staged or sealed again.
2. **Sync each directory of an unpublished generation once**, after its last entry, children before parents.
3. **Seal a home object's root before it gets its name**, and let one sync of `store/` and one of `private/` per apply make all the new names durable.

Together they take the admission of a missing object from four sync calls to two and the generation's links from one call each to one per directory. They add no filesystem-wide flush, no metadata index, no new on-disk format, and they change nothing about `pending`, `current`, converge or recovery.

Outside this RFC: the per-destination work receipts (their own draft, `2026-12-11-converge-work-slots`); shared link directories for sparse edits in very large homes (#685 steps 3 and 4, deferred); tool and Conda objects, which keep today's protocol.

An issue is not enough because step 3 changes the publication protocol of store.md and adds a kernel ordering decision, and steps 1 and 3 were each proposed before in a different form.

## Observable behaviour

Nothing a workspace author types or reads changes. `grip apply --verbose` shows the same phases with smaller `deploy admit` and `deploy generation` times.

In the state directory:

- **Before:** while a home object is admitted, a directory `private/.staged-N` exists, then `store/DIGEST` or `private/DIGEST` appears with a root its owner can write, and a moment later the root is `0555`.
- **After:** the directory is `.staged-N` in the root the object belongs to (`store/` for a link's object). When `DIGEST` appears its root is already `0555`.
- After a crash, `.staged-N` entries are removed by the next recovery or `gc`, as now. Every 1.x release sweeps `.staged-` names in both roots (`object.rs` `left`, present in 1.0.0).
- Editing one file among 2,000 and applying stages and seals one object, not 2,000.
- An apply of an equal manifest still writes nothing (T7).

## Proof obligations

Claim IDs are provisional (`STORE-20` onward, `DEP-42` onward; `STORE-19` and `DEP-41` were taken by #769 and step 2).

**Step 1.** `gripsack_kernel::admission::decide(wanted: &Key, found: &Lookup) -> Admit`, where `Key` is the area and the tree digest, `Lookup` is `Miss` or `Held(Key)` and `Admit` is `Reuse` or `Stage`. Theorem `Gripsack.Kernel.Admission.decide_spec`, total: `decide w f = Reuse ↔ f = Held w`. Mutants: compare the digest and not the area; compare the area and not the digest. Each has a pair of inputs as witness. This is #654's function without its `Indexed` case.

**Step 2.** Done in #772 (D-0105, `DEP-41`), not by interpreting `prefix::plan` over the finished tree as first drafted: that defers every update of the generation to one seal, and the crash explorer's exhaustive power-loss enumeration then grows as two to that number (the deploy crash suite went from under a minute to over ten). The build syncs each directory once as it leaves it, children before parents, the root last, which is the same set of barriers in an order that keeps few updates pending. Tested: each directory of a nested generation synced exactly once, in that order, and every power loss while one is written.

**Step 3.** `gripsack_kernel::admission::plan(batch) -> Steps`. For each object in order: `Seal(i)` then `Name(i)` on a miss, `Close(i)` on a hit. Then `Barrier(area)` for each area the batch touches. Then `WriteGeneration`. Theorem `Gripsack.Kernel.Admission.plan_spec`, total, by induction on the batch: the result is exactly that sequence; `WriteGeneration` occurs once and last; each `Name(i)` is immediately preceded by `Seal(i)`; each touched area has its `Barrier` after the last `Name` or `Close` in that area. Mutants: `WriteGeneration` before a barrier (carried from #653); `Name` before `Seal`; a barrier before the last name of its area; no barrier for an area that has only hits.

**Model.** `models/PublicationBatch.tla`, taken from #653 and rewritten to this order, refining the part of `Lifecycle.Stage` before a generation exists. Some objects start as named by another publisher, with a name that is not durable and a root that is open. Properties: `CompleteOrAbsent` (a digest name, live or on disk, has a durable complete payload and a closed root), `PublishedBeforeReference` (a generation, live or on disk, implies every object's name is on disk), `Recovery` (when crashes stop, a state the serial protocol reaches is reached and kept). Mutant configurations that must be rejected: `rename_unsealed` and `early_generation` from #653, and new `stale_barrier` and `hit_unsynced`. `Lifecycle.tla` and its 17 mutants are unchanged and must still pass.

**Assumed or tested, not proved.** A1, A2, A3, A5 as in architecture.md. The digest is of the bytes the planner read, once (A4). `sync_dir` persists a directory's entries and its own mode (A2, port conformance). A directory its owner may not write can be renamed within its parent (port conformance; `MemFs` already models it). The interpreter stops at the first failed step: tested by fault injection at every `Seal`, `Name` and `Barrier`.

## Design and boundaries

Ring 0 gains `admission`. Ring 2 (`deploy/stage.rs`, `store/object.rs`) observes, calls it and performs its steps through `Fs`. No port changes. `gripsack-host` is untouched.

### Step 1: look up before staging

`stage::planned` already reads each source once and computes its one-entry tree digest (the reuse #670 added for link slots). Carry that digest with the captured body into the admission loop. Under the lifecycle lock and the shared store lock, look for `AREA/DIGEST` with a no-follow `metadata` call in the area `deploy::area` gives. On `Held`, call `present`, which closes a root an interrupted publish left open. On `Miss`, stage the captured bytes, never a reopened path, and compare the sealed digest with the carried one as now. A name that is not a directory, or any I/O error, is an error.

A hit is trusted as the current code trusts the winner when its rename finds `AlreadyExists`: by name, without re-hashing. `doctor --store` is unchanged and remains the integrity check.

### Step 2: one sync per generation directory

Done (#772). See Proof obligations.

### Step 3: seal before naming, one barrier per area

For a home object only (`stage::put`); `fetch`, parts, packages, prefixes, `Keep` and repair are not changed. What a take-over stores at stage (`stage::take`) goes through the same `put` and is part of the same batch.

1. Stage beside the root the object will live in: `stage_beside(home, area)`, where today it is always `private/`.
2. Write the entry. Set the file's mode and `sync_file` (unchanged).
3. Set the root to `0555` and `sync_dir` it. One call now covers the root's entry and its mode.
4. `rename_noreplace(AREA/.staged-N, AREA/DIGEST)`. The parent does not change, so the owner needs no write permission on the directory being moved. No sync here.
5. On `AlreadyExists`: reset the staged root to `0700`, remove it, and call `present` on the winner (today's path, plus the reset).
6. After the last object: `sync_dir(store/)` and `sync_dir(private/)`. These two calls are in `stage_observed` today.
7. Only then allocate the number and write the generation.

What each cut leaves:

| Cut | On disk | Next command |
|---|---|---|
| Before a rename | `.staged-N`, complete or not, root `0700` or `0555` | Sweep removes it |
| After a rename, before the area barrier | `DIGEST` or `.staged-N`, never both (one directory, one update). `DIGEST`, if kept, is complete and closed, because steps 2 and 3 were synced before step 4 was issued | A kept object is a hit; a lost one is a miss |
| After the barrier, before the generation is renamed | Complete, durable, unreferenced objects | `gc` may collect them; an apply reuses them |
| Later | As today | As today |

A reader may see `DIGEST` before its name is durable, as today. D-0049 (the root is sealed after it has its name) stays the rule for everything that arrives from `staging/`, where the parent does change.

**Unsure:** whether any supported filesystem refuses step 4 for a read-only directory. The permission check is the VFS's on Linux and I observed the rename succeed as an ordinary user on 6.18; NFS is the case I would test. If one refuses, this RFC should make it an error with a code rather than fall back silently, and the owner may prefer the fallback.

## Compatibility and reversibility

State `format` stays `1`. Object names, tree digests, the manifest, `gripsack.lock`, `pending` and `current` are unchanged. A store written by this design is read by every 1.x release: the objects are the same bytes under the same names with the same modes. A `.staged-N` under `store/` after a crash is swept by every 1.x release. Add an old-reader case (D-0103) that leaves one and runs 1.0.4's `gc` and `apply`.

Each step reverts by reverting its driver change; nothing on disk has to be migrated either way. The kernel functions and theorems can stay unused or be removed with their claims in a spec PR.

## Alternatives

- **Leave it.** Correct, and 7 sync calls per home file on a first apply.
- **A filesystem-wide flush (#653).** Two `syncfs` calls per batch took 256 objects from 1,848 to 178 ms in isolation, and the real linked first apply from 3.84 to 13.17 s; single probes saw one `syncfs` take 15.2 and 23.6 s ([#649](https://github.com/gripsack-dev/gripsack/issues/649#issuecomment-7464619033)). It couples an apply to every other writer on the filesystem. Evidence that would reopen it: a whole-command win on links, copies, sparse and unchanged applies under a controlled competing writer.
- **A metadata index (#650's first option).** Saves reading sources, not staging them. #685 measured no planning gain on tiny files. It adds a filesystem honesty assumption. Evidence that would reopen it: a workload where reading sources dominates after step 1.
- **One object per directory.** A sparse edit reseals every sibling (#654: 2,000 leaves rematerialized for one change), and privacy, displaced files and drift are per leaf. Users who want one object for a tree get it explicitly with whole-directory links (#612).
- **Keep the root sync after naming and only share the parent barrier.** Three calls per object instead of two, no change to where objects are staged. A reasonable smaller step if staging link objects beside `store/` is not wanted.
- **Admit through the four fetch workers.** Changes no barrier and may overlap them. Unmeasured; can follow as an experiment and does not conflict.

## Evidence and rollout

Measured today, all on WSL2 ext4:

| Fact | Source |
|---|---|
| 15,470 sync calls, 21.2 s inside them, first linked apply; admission 11.6 s for 2,182 objects; link-parent syncs 3.2 s over 2,236 calls | [1.0.0 baseline](https://github.com/gripsack-dev/gripsack/issues/469#issuecomment-7460802781) |
| Inside admission: 2,182 file and 6,546 directory syncs; the `store/` sync and the root sync are 2,182 calls and about 3.0 s each | [#647](https://github.com/gripsack-dev/gripsack/issues/647#issuecomment-7460837027) |
| Lookup prototype, one change in 2,000: 3,998 fewer calls; copies 8.04 to 0.65 s, links 10.80 to 6.52 s (debug builds) | [#650](https://github.com/gripsack-dev/gripsack/issues/650#issuecomment-7464710892) |
| Lookup prototype, release builds: 2,000 links 11.52 to 4.39 s; 20,000 links admit 59.9 to 0.21 s | [#685](https://github.com/gripsack-dev/gripsack/pull/685) |
| One sync per directory, generation only: 2,000 links in 945 ms | #685, generation experiment (a separate Python writer, not the CLI) |

Not measured: step 3 in any form, and any two steps together. The projection for the fixture is 15,470 calls falling to about 8,900 with all three steps (2,236 fewer from step 2, 4,364 from step 3), read from the code.

**The open control for step 1.** #685's prototype took 104.6 s against the release's 67.5 s on a cold 2,000-link apply, under a load of 4.7 to 18. The index prototype, doing the same durable work, took 27.4 s in the same table, and #654 found identical flush counts at 96 files. The control has to be re-run before step 1 ships: same commit with and without the change, same pinned build; first, equal sync counts over the whole command and exactly one more `newfstatat` per object; then wall time over seven or more paired rounds on a host running nothing else, passing at a median ratio of 1.10 or less, which is #685's bound.

Rollout, each a PR that names #649 (or #650, #646):

1. A sync-count test harness on the `MemFs` trace, with today's counts as its first expectations.
2. Step 2: spec (deploy.md "Durability", decisions.md), driver, crash test under power loss with nested and empty directories, counts updated. No kernel change.
3. Step 1: spec, `admission::decide` with its theorem and mutants, driver, the tests #654 lists, the control above.
4. Step 3: spec (store.md protocol and claims, decisions.md), `admission::plan` with its theorem and mutants and the model, then the driver with `store_crash.rs` and `store_race.rs` extended and the old-reader case.

Finish line: the count tests show 2 sync calls per missing linked home object and one per generation directory; a sparse edit admits one object; an unchanged apply makes none; `STORE-5`, `DEP-19` and T1 to T7 pass unchanged on the owner's Buildbot.

## Resolved questions

- **Which steps.** All three. Step 2 is done; step 1 ships after its control; step 3 follows step 1.
- **Link objects staged beside `store/`.** Yes: the bytes become public on the next step of the protocol anyway, and staging beside the object's own root removes the cross-directory rename whose two names a power loss can keep (#769, fixed separately in the sweep).
- **A refused same-directory rename of a `0555` root.** An error with its own code, not a silent fallback; observed working on Linux 6.18. NFS is to be tested before step 3 ships.
- **The `prefix` module's name.** Unchanged: step 2 does not use it.

## Decision log

- 2026-12-11: Drafted by Fable from the performance triage of #469 (#646, #647, #649, #650; PRs #653, #654, #685).
- 2026-12-11: Step 2 implemented differently from the draft and merged (#772, D-0105); see Proof obligations.
- 2026-12-11: Accepted by Claude Opus 5.5 under the owner's direction in session ("this is our project and we are the main users so no need to ask for permissions from anyone"). Step 1 is accepted on the condition that its cold first-apply control passes as stated under Evidence; step 3 as written, with a refused rename an error.
- 2026-12-11: Step 1 merged (#775): cold first apply unchanged (paired ratio 1.000 over 7 rounds), one edit among 2,000 links 5.80 to 0.94 s.
- 2026-12-11: Step 3 implemented without `admission::plan`: the per-object choice is `admission::decide` (`STORE-20`), the batch order is `models/PublicationBatch.tla` (`STORE-21`, D-0106). The `stale_barrier` mutant is not separate: a barrier is a snapshot of the names, so one taken before the last name is `early_generation`.
- 2026-12-11: Step 3 merged (#776): cold first apply 20.37 s to 17.12 s on 2,000 links (paired ratio 0.873, three rounds). All three steps are in; implementation complete. The remaining receipt barriers are RFC 2026-12-11-converge-work-slots (#777).
