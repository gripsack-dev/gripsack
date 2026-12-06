---
rfc: "2026-12-06-batched-home-publication"
title: "Batch durability before publishing a home generation"
status: draft
implementation: not-started
authors:
  - Codex
created: 2026-12-06
updated: 2026-12-06
issue: "https://github.com/gripsack-dev/gripsack/issues/649"
milestone: "Performance: latency after 1.0"
supersedes: []
superseded_by: []
blocked_on: ["Owner decision on the proposed first increment"]
---

# RFC: Batch durability before publishing a home generation

## Summary and motivation

Review the ordering required to batch freshly planned home-file objects. Hold a default filesystem-wide flush: the real apply prototype reduced call counts but increased both median wall times. On the 1.0.0 link workload, admission accounted for 11.6 s out of 25.2 s. Another 3.2 s went into repeated directory syncs inside generation construction and 7.7 s into work receipts. These writes protect different things. Only object publication is proposed for the first increment. [Original breakdown](https://github.com/gripsack-dev/gripsack/issues/469#issuecomment-7460802781) · [Admission](https://github.com/gripsack-dev/gripsack/issues/647) · [Generation links](https://github.com/gripsack-dev/gripsack/issues/646).

## Observable behaviour

An apply may leave complete unreferenced objects after interruption. Concurrent readers can find an individual object as soon as its digest name is installed. A numbered generation must have a durable dependency on every object it references, even when the namespace already contained an object from another publisher. A subsequent apply can retry any prefix and settle on the same manifest. An equal, met manifest bypasses publication entirely and performs zero write barriers under T7.

## Proof obligations

1. `gripsack_kernel::batch::next` takes four observations over one bounded batch. Its extracted Lean theorem `Gripsack.Kernel.Batch.next_spec` specifies all five commands for every combination of observations. Only the appropriate successful barriers and operations may set their observations. The source mutant returns `WriteGeneration` when names or root modes still need a barrier.
2. `models/PublicationBatch.tla` refines the object-publication boundary abstracted by [Lifecycle.Stage](../../models/Lifecycle.tla) in [#502](https://github.com/gripsack-dev/gripsack/issues/502). TLC explores independent early writeback, every publication cut, process kill and power loss. `CompleteOrAbsent` requires live and persistent digest names to have complete payloads. `PublishedBeforeReference` applies to both live and persisted generations. `Recovery` reaches a durable state reachable by sequential admission if crashes stop and progress is fair. Early rename and early reference have separate counterexample configurations.
3. The host must bind each digest to the actual validated tree, preserve privacy across staging and rename, and propagate barrier errors. A2 and the proposed Linux filesystem barrier apply per superblock. A cross-device rename remains an error. The model abstracts the generation subtree as already staged and synced, and starts with fresh objects. Collision, old-prefix root repair, nested paths, returned I/O errors and stale aliases need host/fake-FS tests. The existing lifecycle/GC models, STORE-5, DEP-19 and T1–T7 remain acceptance gates.

## Design and boundaries

Under the existing deployment and shared-store locks, write a bounded group beneath private staging names. Verify bytes and tree identity, and harden descendants. Keep every staging root traversable only by its owner. After a successful payload barrier, publish verified trees with `RENAME_NOREPLACE` into the correct area, retaining the existing collision/present and alias-safe sweep paths. Apply mode 0555 to each published or repaired root. Complete a second barrier covering names, directory metadata and modes. Generation construction is eligible only after every group in the apply has reached its final command. Each crash prefix permits incomplete *temporary* objects, or complete named objects whose root may still require repair. Unverified payloads can never have digest names. Pre-existing objects require the same durability evidence before use. Stop on a failed flush, preserve the current generation, and retry by inspecting actual names and modes.

One Linux `syncfs` on a held directory of the verified staging filesystem is a candidate for each batch barrier. A common-parent `fsync` alone cannot make writes to distinct files, descendant modes or distinct object roots durable. Use bounded groups and allocate private staging names without a quadratic scan through the whole batch. Bound the descriptor budget across the entire apply. A small fixed group can pin its staging roots until rename. An unexpected filesystem identity or error must follow a checked path. The draft does not grant a common barrier across devices. Linux writeback errors and the need to wait for unrelated dirty data belong in host qualification.

The generation follow-up can deduplicate changed link parents after their final entry, with child-before-parent barriers for every created ancestor, then use the existing manifest/session syncs, generation rename and both parent barriers. Prove this separately before removing a call. A per-apply receipt file would change the recovery reader. Work receipts precede temporary use, while capture intents, visible no-replace moves and retained receipts have stronger ordering. A batch of equivalent per-destination pre-intents would need durable unique temporary names and re-observation of foreign edits and collisions at each effect. Keep the present receipt protocol until a refinement and a comparison with the existing recovery outcomes cover those cuts.

## Compatibility and reversibility

The candidate preserves format 1, the identity of every file and symlink object, shared/private separation, old releases' reads, rollback, and the existing `pending` and `current` protocol. A reverted binary can sweep temporary names under the established convention. A new receipt journal or new persistent layout requires another owner decision with backwards-reader and migration details.

## Alternatives

The serial protocol is the control. A targeted per-file/per-directory sequence can group the store parent and generation parents, and avoids a filesystem-wide flush under unrelated write load. Parallel independent syncs still require ordered barriers and add scheduling costs. Compare isolated and busy filesystems. [#650](https://github.com/gripsack-dev/gripsack/issues/650) can omit admission altogether for already available content and combines with batching misses.

## Evidence and rollout

The small TLC configuration has two objects and two crashes. It explored 225 distinct states and met both invariants and the recovery property. Both configurations with intentionally broken orderings reported the specified invariant. The model covers the publication prefix. The owner Buildbot remains the qualification point for an accepted integration.

An isolated Linux syscall prototype published 256 distinct one-file objects under the shared and private roots of fresh directories on the same WSL2/ext4 filesystem as the [1.0.1 deployment baseline](https://github.com/gripsack-dev/gripsack/issues/469#issuecomment-7464547489). Three randomized repetitions per cell used identical names, bytes, tree digests and final modes. The control performs the file, staged-root, destination-parent and published-root fsync for each object. The candidate uses one syncfs before publishing names and a second after changing root modes. Each syscall was timed at the caller. Verification read back all object bytes, digests and modes.

| Area | Serial wall / inside flush (ms) | Batch wall / inside flush (ms) | Flush calls, serial → batch |
|---|---:|---:|---:|
| Shared | 1,847.7 / 1,642.9 | 178.2 / 60.1 | 1,024 → 2 |
| Private | 2,095.8 / 1,836.0 | 138.6 / 21.6 | 1,024 → 2 |

Median wall decreased by 1.670 s shared and 1.957 s private. Time inside barriers decreased by 1.583 s and 1.814 s respectively. These are fresh-object publication measurements. Generation creation, destination recovery, collision handling, crash injection and a controlled competing writer are outside this timing experiment. The different full-apply cost on the loaded host cautions against extrapolating these numbers per file.

A separate localized real-binary experiment replaced the object admission loop only. Two matched debug builds of the 1.0.1 tree ran `--locked --verbose apply` in fresh homes with 54 warm tool trees and 96 unique home files. Three randomized repetitions per build and mode kept generation construction, the deployed destinations and per-destination receipts on their release paths. Both builds recorded actual syscall time at the host adapter. The candidate passed the expected tree digest for each staged object and ran the proved ordering decision in one bounded group. All destinations, generation counts, locks and a settled `plan --check` were verified.

| Mode | First apply wall, control → batch (s) | Inside flushes, control → batch (s) | Flush calls, control → batch | Unchanged wall, control → batch (ms) |
|---|---:|---:|---:|---:|
| link | 3.838 → 13.170 | 3.425 → 12.453 | 881 → 499 | 23.8 → 37.6 |
| copy | 4.377 → 4.587 | 4.032 → 4.315 | 877 → 495 | 28.6 → 24.0 |

Both modes removed 382 flushes from the whole process. The linked wall median increased by 9.332 s (3.571–34.068 s control, 6.200–13.936 s candidate). The copied wall median increased by 0.210 s (3.607–21.690 s control, 2.787–6.765 s candidate). All unchanged runs made zero flushes. The isolated publication win did not produce a measured whole-command improvement on this host. These ranges do not identify the cause. Hold the `syncfs` implementation. Prefer the fresh plan-digest route in [#650](https://github.com/gripsack-dev/gripsack/issues/650) for first acceptance. Compare targeted common-parent barriers under controlled idle and competing-writer loads before proposing an enabled host change.

Two further syscall probes timed the first and second syncfs separately. The linked apply spent 15.164 s and 0.250 s in those calls (22.344 s wall). The copy apply spent 23.585 s and 0.126 s (33.282 s wall). These individual runs establish that the payload barrier itself can stall. No competing writer was controlled or identified.

A future object-batch acceptance also requires MemFs power-loss and I/O-error cuts before and after every newly shared barrier, concurrent readers and existing-object collisions, both storage areas, rollback and `doctor --store`. Run three or more fresh homes per mode against the same binary configuration and filesystem, capture wall and actual syscall times, then check the unchanged fast path. Track generation staging and work receipts independently on the issue.

## Unresolved questions

Choose a batch-size bound from memory/descriptor and busy-filesystem measurements. Confirm the exact ext4/WSL `syncfs` failure and retry contract, including prior writeback errors, before implementing the host port. Decide whether a targeted barrier outperforms filesystem-wide barriers under real background load. Repeat whole-command comparisons on the owner filesystem with controlled load and bounded group sizes. The 96-file comparison currently supplies no evidence for enabling filesystem-wide batching.

## Decision log

2026-12-06 — Draft proposed for owner review.
