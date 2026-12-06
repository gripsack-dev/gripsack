---
rfc: "2026-12-06-admission-before-staging"
title: "Admit known home objects before staging"
status: draft
implementation: not-started
authors:
  - Codex
created: 2026-12-06
updated: 2026-12-06
issue: "https://github.com/gripsack-dev/gripsack/issues/650"
milestone: "Performance: latency after 1.0"
supersedes: []
superseded_by: []
blocked_on: ["Owner decision on the proposed first increment"]
---

# RFC: Admit known home objects before staging

## Summary and motivation

Choose when a home file enters the store. A changed manifest currently calls `put` for each planned object and notices an existing object at the final rename. Planning already read the source, computed its tree identity and bound the name and executable bit to it. Reuse that identity before staging. Evaluate a metadata index separately if source reads later justify its new assumptions. [Prior seeded-object control](https://github.com/gripsack-dev/gripsack/issues/469#issuecomment-7460646189) · [Admission measurements](https://github.com/gripsack-dev/gripsack/issues/647).

## Observable behaviour

On a changed plan, each object already held in the required shared or private area can reuse its digest name. A missing object goes through the current write, verify, seal and publish path, even when the workspace entry has the same bytes as last time. A same-byte entry under another leaf, another execute bit, a different symlink target or another area is a different lookup. The equal-manifest path keeps its early return.

## Proof obligations

`gripsack_kernel::admission::decide` receives an identity observation and an area-specific presence observation. The extracted `Gripsack.Kernel.Admission.decide_spec` states exactly when to hash, stage, or reuse. A digest computed from the current snapshot, or an indexed observation with equal metadata and no timestamp ambiguity, can select reuse only on a store hit. The `reuse_matches_source` theorem connects that decision to the source and object values under separate source, index and store binding assumptions. A mutant that treats equal metadata from a racy slot as sufficient must break the proof. The shipped adapter in a first increment would supply only a freshly hashed identity.

The store lock must protect observation through generation publication against GC. The comparison concerns the source snapshot observed during planning. A later source edit belongs to the next plan, as with today’s read into memory. Observe the exact area/digest, repair a crash-left writable root with the existing `present` path and retain the directory barriers before a generation references it. An I/O failure is an error, never a miss or a hit. Host assumptions include immutable admitted objects and collision resistance of the existing tree digest. The optional index *additionally* assumes a stable filesystem identity and that matching non-racy metadata binds the same source bytes, kind, link target and relevant mode. These assertions are testable host obligations. The Lean proof cannot establish metadata honesty or hash collision resistance.

## Design and boundaries

1. Use the snapshot of planned bytes or symlink target that created the manifest. Bind the tree digest once, including leaf name, kind and execute bit. Check the matching area under the existing store lock. On a miss, stage those same bytes and compare the sealed digest before a reference is published. On a hit, repair root mode if required. Keep copy/link permissions, displaced objects and generation/recovery ownership in their existing drivers. Never re-open a racy pathname after validating bytes in the planner.
2. A later optional state-directory index belongs under an owner-only, workspace-identified path. Each record would need an exact version, workspace and filesystem identity, source path/name, device, inode, entry kind, relevant mode, size, mtime and ctime with measured filesystem precision, and the previous digest. A matching key authorizes a lookup only when the entry predates the observation boundary by more than the filesystem's resolution. Compare timestamps over the entire uncertainty interval. Same-tick edits, replaced or unreadable entries, changed devices, clock rollback, uncertain precision or a changed mount require reading bytes. Capture stable metadata from the open file before and after reading. Treat symlinks, inode reuse and filesystems lacking a reliable change indicator conservatively. A missing, stale, malformed or moved index falls back to hashing. An implementation that cannot validate the premise must disable metadata reuse there. The index must never be written into the repository.
3. One object per directory would replace per-leaf identity with a tree identity. A change to a single sibling can relink many entries, and public and private destinations can share a directory. Directory roots would need an explicit privacy partition, subpaths in manifests, rollback compatibility, and updates to GC and `doctor --store`. This requires a separately accepted storage design.

## Compatibility and reversibility

Hash-before-staging retains every on-disk byte format and all existing object names. The ordinary doctor reads and verifies object content independently. Existing corrupted objects follow the existing integrity and diagnostic policy. Any cache remains removable and non-authoritative. Directory objects and an index writer require their own compatibility decisions.

## Alternatives

The current write-then-deduplicate path avoids a lookup for new objects and incurs the full staging cost on hits. Hash-before-lookup works on every supported filesystem and saves no source reads. Metadata reuse may reduce warm planning latency, but its benefit is bounded by the measured source-inspection costs. Coarser directory identity can reduce first-admission barriers and amplifies work for a sparse edit. [#649](https://github.com/gripsack-dev/gripsack/issues/649) tackles those barriers while retaining per-file identity.

## Evidence and rollout

A disposable, instrumented debug build of the 1.0.1 tree and a matched build with only the proposed lookup ran three times per cell on the same WSL2/ext4 volume. On each apply, one of 2,000 tiny home files changed to a fresh value and the other 1,999 were known. The CLI, planner, generation, receipts and all destination work ran normally. A host probe timed each actual fsync, and the harness verified all destinations, the lock and generation transitions. The unchanged cases performed zero flushes in both builds.

| Mode | Control wall / fsync (s) | Lookup wall / fsync (s) | Control / lookup fsync calls (median) |
|---|---:|---:|---:|
| Link | 10.796 / 7.998 | 6.521 / 4.820 | 6,089 / 2,086 |
| Copy | 8.040 / 5.810 | 0.651 / 0.169 | 4,085 / 92 |

The median decrease was 4.275 s wall and 3.177 s inside fsync on links, and 7.389 s wall and 5.640 s inside fsync on copies. The candidate linked runs ranged from 5.340 to 45.206 s. Six interleaved changes retained the default five generations. Later runs pruned one generation (five additional fsyncs). Comparing like retention states removes exactly 3,998 calls in either mode, two per known home object. The other linked-generation work still runs. Each mode's clean candidate store passed `doctor --store` and deliberately corrupted content produced E0601. The repository's corruption-and-repair e2e also passed. [Uninstrumented release and descriptor traces](https://github.com/gripsack-dev/gripsack/issues/469#issuecomment-7464547489).

For 96 fresh files plus the same 54 commands, the control and lookup needed identical flush counts (881 linked, 877 copied). Three-run first-apply wall medians were 6.837 → 4.605 s for links and 6.910 → 5.446 s for copies, with no admission hits. Unchanged remained at zero flushes. In 2,000-file debug runs, unchanged wall medians were 197 → 205 ms and 257 → 330 ms respectively. The equal-manifest path returns before the lookup. The variation does not distinguish a warm regression or improvement.

A separate same-filesystem Python experiment measured inspection, hashing and materializing leaves, excluding publication and barriers. Three repetitions used 2,000 regular files under one directory and an on-disk state-directory index with a conservative one-second racy window.

| Strategy | First / unchanged / one changed (ms) | Source reads, one changed | Leaves materialized, one changed |
|---|---:|---:|---:|
| Hash and lookup per leaf | 116.3 / 38.1 / 35.6 | 2,000 | 1 |
| State-directory metadata index | 108.6 / 18.8 / 21.6 | 1 | 1 |
| One directory object | 95.5 / 37.0 / 99.9 | 2,000 | 2,000 |

The index avoided 2,000 source reads on an unchanged, clean snapshot. Its 19.3 ms difference from per-leaf hashing in this experiment is not a measured saving in the current Rust CLI. The coarse representation materialized every sibling on a sparse edit. A mixed private/public tree or larger source files require their own fixture.

The first increment recommends the existing plan digest plus an area-specific lookup. This requires no index writer or additional filesystem timestamp assumption.

Use fresh, unchanged, one-of-2,000 and preseeded states in both deployment modes. Verify generation references, file bytes, modes, symlink targets, missing and private-only objects, a root mode recovered after a crash, concurrent GC exclusion, and the existing `doctor --store` corruption witness. Assert that a race-created object still uses the existing no-replace collision path. Before a metadata feature, add same-size same-tick rewrites, changed execute bits, rename replacement, symlinks, timestamp rollback and unsupported mounts. Owner Buildbot qualifies any accepted integration.

## Unresolved questions

Accept fresh-plan lookup first or require more representative source sizes? A metadata index needs evidence that rereading and hashing, after admission hits are cheap, dominates real warm work. Directory objects need evidence that outweighs their privacy, retention and compatibility costs.

## Decision log

2026-12-06 — Draft proposed for owner review.
