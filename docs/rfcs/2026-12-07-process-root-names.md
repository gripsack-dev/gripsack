---
rfc: "2026-12-07-process-root-names"
title: "Allocate a process root without listing launch history"
status: draft
implementation: not-started
authors: [Astra]
created: 2026-12-07
updated: 2026-12-07
issue: https://github.com/gripsack-dev/gripsack/issues/674
milestone: "Performance: launch hot path"
supersedes: []
superseded_by: []
blocked_on: ["Owner approval of opaque, non-monotone process-root numbers"]
---

# RFC: Allocate a process root without listing launch history

## Decision requested

Replace “the number after the greatest in use” in step 3 of [the launch protocol](../spec/env.md#launch-protocol) with **an opaque decimal number claimed by exclusive create**. The number locates a file. It doesn't identify a process, prove that the process is alive, or order launches. This changes the documented allocator, not the record, the GC rule or the release that can read it. No implementation is requested before acceptance.

The [#674 survey](https://github.com/gripsack-dev/gripsack/issues/674) measured a warm `run -- true` on ext4 with a settled one-tool workspace. Each old file held a valid root record with no lock. Medians of three with released `core-v1.0.1`, in milliseconds:

| Dead roots before launch | 0 | 1,000 | 10,000 | 50,000 |
|---|---:|---:|---:|---:|
| `run` | 8.3 | 9.7 | 18.3 | 37.7 |
| `gc --dry-run` after launch | 2.0 | 10.2 | 68.6 | 277.8 |

On a regularly collected machine there is little to gain. At 50k, **29.4 ms is the measured gap, not a measured speedup**. GC must still inventory the directory; only the launcher's scan goes away.

## Proof obligations first

* Ring 0: `roots::attempt(remaining, outcome)` takes the number of attempts left including this one (initially 16) and `Created | Occupied | Failed`. With zero budget, issue no create. For a nonzero budget, only `Created` authorizes writing the newly created file; only `Occupied` with budget > 1 requests another candidate, with budget exactly one smaller. `Failed` and a last collision refuse. Prove these cases and the bound over the shipped Aeneas translation before wiring it. Mutants treating a collision as `Created`, retrying a permanent error, and retrying with unchanged budget must each fail a theorem. Prove nothing about the quality of entropy: even sixteen identical draws are safe.
* [Launch.tla](../../models/Launch.tla) today keys roots by launcher, so two launchers cannot even *try* the same name. Give it a small shared set of names, name → inode, inode → contents, launcher → attempted name/budget, and descriptor holders by inode (including an heir). Allow arbitrary repeated draws. Distinguish exclusive creation, writing/syncing, pinning, releasing store-shared, exec/inheritance and death. Start with dead legacy names too. GC under store-exclusive inventories the named **inodes**, reads only live records and may remove unlocked incomplete roots. One process dying need not close the last descriptor. Check `NoUseAfterFree`, `NoWaitCycle`, bounded refusal, distinct in-flight root inodes and that every live heir's need remains rooted. Include a launcher dying before pin, and a launcher dying with a live heir while a second launcher collides and GC tries to run.
* Required TLC mutant: on collision **replace the name with a fresh inode**. A pins object X and leaves a live heir; B takes A's name for object Y; after B exits GC sees no locked name for X. `NoUseAfterFree` (including the heir) must fail. A second mutant closing the lock on parent exit despite a descriptor heir must fail the same invariant. Keep existing lock-order and GC mutants. A tiny name space and retry budget exercise collisions and exhaustion without relying on probability.

## Allocation and failure

1. Under the existing shared store lock, record the project root as today. For the process root only, the host supplies candidate bits through a narrow `RootCandidates` port (a queue of words/errors in tests). On Linux use the kernel's random source, not a clock, PID, workspace hash, or inherited PRNG state. Draw a uniform 63-bit number (mask one bit of a random `u64`), render in canonical unsigned decimal, and try `Fs::create_file(roots, name, 0600)` with exclusive-create semantics. The high bit stays clear so an older greatest-plus-one writer retains headroom. A candidate can be zero.
2. `EEXIST` consumes one attempt. Never open, truncate, lock, unlink, or rename the existing occupant. Draw again even if the collision was with a dead root. After 16 collisions, refuse (`E0509`, exit 2): say no unique process-root name was obtained; retry or run `grip gc` and retry. A random-source or other create error refuses immediately with its cause; no PID fallback or directory scan. Include the exhausted case and the help line in the diagnostic fixture. No refusal starts the child.
3. On successful exclusive create, keep today's ordering: write `env DIGEST` and the object digest lines, set mode, sync file and directory, acquire the exclusive flock on that name, all **before** releasing store-shared. Then pass the descriptor across exec. The GC store-exclusive lock excludes unlink/reallocation in the create-to-pin interval; other launchers never replace names. Safety relies on exclusive create, A5 (Gripsack alone writes the state), A6 (`flock` lifetime) and existing durability barriers, not on numbers being unique by chance.
4. A crash before pin can leave a partial unlocked root: no child has started, and GC can collect it. A crash/failed exec without any descriptor heir releases the pin. After exec the last descriptor close, not the death of the original process, ends liveness. A reboot leaves no live descriptors. Recovery introduces no new persistent counter or cleanup pass.

## Compatibility and alternatives

`roots/processes/0` from an old binary and `roots/processes/3982561017` from a new one have identical payload, permissions and lock semantics. New and old writers can race: exactly one wins creation; the loser follows its own collision rule. GC need not know the allocator. Downgrade can resume at a larger number, not necessarily at the number of launches. No format bump, migration, altered lock bytes or changed generation/rollback identity. An operator who needs chronological history must not sort these filenames to obtain it.

Keep greatest + 1 if chronological numbering is a requirement. A durable counter keeps that order but adds contention and publication/recovery work on every run. PID reuse and checking whether a PID exists cannot tell whether the flock has an heir. Reusing an unlocked root would add a lock/name race where exclusive create already suffices.

## Acceptance after approval

First amend `env.md`, prove the bounded decision and model the protocol with its mutants. Then implement the host source and driver with fake collisions (including sixteen identical draws), source/I/O failure, mixed legacy names, and two simultaneous launches. Run the real inherited-descriptor/GC test. Repeat the table interleaved with same-compiler control at all four sizes. Require no `getdents64` on the **process-roots fd** during launch, no measurable clean-history regression beyond run-to-run spread, and at least 80% of the control's 0-to-50k launch gap removed. Report GC numbers separately; don't trade correctness for a flatter GC curve.

## Decision log

2026-12-07: Proposed for owner review. Accept the loss of chronological numbering for bounded, collision-safe allocation, or retain the current contract. No decision or implementation yet.
