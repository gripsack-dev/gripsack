---
rfc: "2026-12-03-incremental-preparation-and-reuse"
title: "Make warm preparation incremental without weakening admission"
status: draft
implementation: not-started
authors:
  - ChatGPT
created: 2026-12-03
updated: 2026-12-03
issue: https://github.com/gripsack-dev/gripsack/issues/454
milestone: null
supersedes: []
superseded_by: []
blocked_on:
  - "Owner decision: persistent reuse integrity contract after attributable baseline measurement"
---

# RFC: Make warm preparation incremental without weakening admission

## Summary and motivation

Improve repeated `grip apply` by reusing admitted work at the smallest relevant
scope, while preserving corruption detection, ownership, recovery and live-root
safety. First distinguish actual rebuilding from repeated validation. Then remove
duplicate work within one operation. Add persistent reuse only under an explicit
input, validator and integrity contract.

This draft extends [#454](https://github.com/gripsack-dev/gripsack/issues/454).
The owner's report is that repeated applies can take minutes at work. The
installed version, representative workspace and phase timings remain unmeasured
in this review. Source findings below are pinned to
[c005e52 / 0.63.0](https://github.com/gripsack-dev/gripsack/tree/c005e52ef26642fae8b5289609fffca5291b7ea7).
They identify plausible repeated work, not measured contributions to those minutes.

Gripsack already has a selected dependency closure, per-package identities and a
retained artifact path. This RFC does not introduce a second build graph, restore
BuildKit, require IR11 or depend on the proposed static frontend. Its first
deliverable is a trustworthy baseline and a small contract-preserving improvement.

## Observable behaviour

### Changes should be local to their actual dependencies

| Operation or edit | Intended artifact behavior | Fresh work that can still be required |
|---|---|---|
| Identical second apply | No new solve, download or helper materialization; no new deployment if satisfied. | Required integrity observations, destination drift/ownership checks, recovery, current checks and pending activation handling. |
| One source dotfile changes | Reprepare affected file/profile fragments; reuse independent toolchain artifacts. | Source capture, changed file identity, destination observation and applicable checks. |
| One native package pin changes | Prepare the changed node and genuinely affected dependency consumers. | Admission of the changed closure and platform/validator conditions. |
| One package inside a coherent Pixi/Conda environment changes | The coherent environment's prefix may need materialization; independent environment outputs remain reusable. | The solver-defined environment is one unit, not a bag of safely swappable packages. |
| An unselected output changes | Selected artifact identities stay stable if their semantic dependencies do. | Whole-catalog validation/evaluation may still run; an invalid declaration may still be rejected. |
| A relevant host/probe observation changes | Invalidate affected evaluation/preparation evidence. | Negative observations and earlier fixpoint requests also matter. |
| Retained bytes change unexpectedly | Detect/refuse or repair according to the existing contract. | A matching directory name, mtime or cache record does not establish integrity. |

Reports distinguish `reused artifact`, `revalidating`, `materializing` and a
specific invalidation reason. An output should not announce materialization
before deciding whether its retained prefix is reusable. Wall time covers the
entire invocation, including capture/evaluation and lock waits. Machine-readable
reports use the existing reporting interface rather than a second trace format.

An illustrative explanation is “environment reused; checking retained payload;
one deployed file changed.” It is not “everything rebuilt” when the helper did
not run, or “no work” when expensive admission did run. Exact wording is deferred
to implementation.

## Proof obligations

Instrumentation that only observes existing execution may precede optimization
proofs. An optimization that changes admission, identity, invalidation, evidence
reuse or protocol ordering must first have a specified pure production Rust
decision and Lean proof over its Aeneas translation. No hand-mirrored cache model,
`sorry`, axiom assuming cache correctness or passing benchmark constitutes that
proof. Register claims/mutants in the existing foundation audit.

### Proposed claim surface

The named new functions below are design names, not existing shipped functions.
Their final locations must be fixed before implementation. Existing code anchors
identify where the effectful caller would consume the proved decision.

| Decision | Required theorem and hypotheses | Violating mutant | Production boundary |
|---|---|---|---|
| `admit_reuse` over artifact, input, validator and freshness facts | A hit yields the same admitted semantic result as full admission when complete input observations and the established integrity mechanism satisfy their premises. Key equality alone is insufficient. | Ignore validator, dependency, prefix context or evidence freshness. | Proposed dependency-free kernel decision, called by `workspace::prepare` / `conda::materialize_with_inputs`. |
| `project_inputs` / existing graph projection and closure | Selected closure contains every relevant production/runtime/validation edge; unrelated valid changes do not alter a node's semantic identity. | Drop one reference kind or include the whole workspace digest in every node. | Current `workspace::selection::Selection::admit` and `gripsack-ir::workspace_model::graph::references`; any extracted new decision must replace the production logic, not mirror it. |
| Scoped evidence admission | Evidence is reusable only for the exact admitted object/input/context and within a live stability scope. | Reuse by pathname alone, mix two prefixes or let evidence outlive its lease/snapshot. | Proposed kernel compatibility check plus small host capability driver. |
| Persistent record publication | A reader sees either a complete compatible record bound to its payload/inputs or a miss/refusal; interrupted publication cannot authorize partial evidence. | Publish index before payload/record durability, omit content identity or accept truncated metadata. | Reuse the existing publication protocol where applicable; extend production sans-IO transitions only if needed. |
| Evaluation-result admission | Reuse agrees with full evaluation under a complete deterministic observable-input contract, including all probe rounds and negative observations. | Omit an earlier-round probe, a missing-file observation, evaluator version or unbound time/randomness. | Existing `commands::eval` / `probe` host path; proposed pure compatibility decision only after the evaluator contract is complete. |
| Profile-fragment reuse | Reused desired-state preparation agrees with fresh preparation, while live ownership/recovery/check decisions are still evaluated. | Treat unchanged desired bytes as permission to skip drift or a pending activation record. | `workspace::profile_preparation` / `apply`; reuse existing ownership and apply kernels. |
| Root handoff | Reused objects stay reachable across lookup, preparation, launch/publication and GC; unknown outcomes retain roots. | Drop a provisional root before a durable selection/lease replaces it. | Existing lifecycle session, workspace roots, retention and publication protocols. |

Canonical semantic encoding must preserve distinctions that affect execution.
Cryptographic digest comparisons rely on the registered hash-security assumption;
do not claim an unbounded hash function is mathematically injective. Diagnostic
spans and receipt presentation may be excluded only when they do not change
meaning or admission policy. Validator compatibility needs an explicit relation
or invalidation, coordinated with [#419](https://github.com/gripsack-dev/gripsack/issues/419).

### Integrity is an earned premise

User-owned store bytes can be changed despite a content-derived pathname or
read-only permissions. A lifecycle lock coordinates cooperating Gripsack
operations; it does not by itself stop arbitrary user processes modifying those
bytes. An open file descriptor alone also does not establish immutability.

For each reused observation, name the mechanism that establishes the exact bytes
and their stability for the claimed scope: an admitted captured snapshot, an
existing registered storage premise, or a new reviewed integrity mechanism. A
mutable source cannot be hardlinked into a capture and then assumed immutable.
Concurrent replacement/modification requires the existing refusal/retry behavior
or a separately reviewed contract. Any unavoidable host assumption must be
registered and tested, rather than hidden in a theorem hypothesis that simply
asserts the desired result.

If apply continues to promise detection of arbitrary payload corruption on every
invocation, persistent metadata cannot justify skipping every content read.
Retain one coherent verification pass and cache expected inventories/derived
metadata first. A faster assurance mode or stronger immutable-storage mechanism
would be a separate owner decision, not an implicit performance optimization.

Filesystem/hash/parser/process behavior, actual validator implementation outside
the kernel, and timing measurements remain tested/assumed host boundaries. This
RFC does not claim a proof of the whole package ecosystem or operating system.

## Design and boundaries

### Existing work to preserve and measure

The current [selection](https://github.com/gripsack-dev/gripsack/blob/c005e52ef26642fae8b5289609fffca5291b7ea7/crates/gripsack-exec/src/workspace/selection.rs)
computes a transitive selected closure from the shared reference projection.
[Package identity](https://github.com/gripsack-dev/gripsack/blob/c005e52ef26642fae8b5289609fffca5291b7ea7/crates/gripsack-ir/src/workspace_model/identity.rs)
includes provider/pin semantics and runtime dependency identities. These are
foundations to refine, not reasons to replace the graph.

The retained Conda path in
[`conda.rs`, `materialize_with_inputs`](https://github.com/gripsack-dev/gripsack/blob/c005e52ef26642fae8b5289609fffca5291b7ea7/crates/gripsack-exec/src/workspace/conda.rs#L586-L664)
finds an existing prefix, validates retained archives, admits/decompresses their
contents and validates the installed result before returning. The helper call is
below that warm return. Revalidation can therefore be substantial without a
reinstall. [Archive admission](https://github.com/gripsack-dev/gripsack/blob/c005e52ef26642fae8b5289609fffca5291b7ea7/crates/gripsack-exec/src/workspace/conda/archive.rs)
and [installed validation](https://github.com/gripsack-dev/gripsack/blob/c005e52ef26642fae8b5289609fffca5291b7ea7/crates/gripsack-exec/src/workspace/conda/validate.rs)
are the first measured candidates, not an assumed complete diagnosis.

Other source candidates include repeated command inspection/hashing between
`workspace::prepare` and `artifact`, staging in `profile_preparation`, and fresh
source capture plus probe evaluation in `commands::eval`. The current apply timer
starts after evaluation/validation, so it does not represent full process wall
time. #454 contains the detailed pinned call sites and initial measurement matrix.

### A concrete owner corpus

The [dotfiles TOML migration comparison](https://github.com/tknawara/dotfiles/pull/2)
provides a real configuration corpus, independently of its authoring format.
At [dotfiles 8319bd8](https://github.com/tknawara/dotfiles/tree/8319bd8576aeecf94bb0a87216f3c055d2625261),
the personal profile depends on `cpp-toolchain` through the `clangd-gcc15` hook's
`CPP_GXX` artifact, even though its compiler commands are kept off personal PATH.
Changing that hook or its preparation policy would be a behavior change; do not
omit this dependency as a performance shortcut.

The existing lock lists 15 Conda package occurrences for `cli-conda`, 42 for
`cpp-toolchain` and 100 for Python: 157 occurrences across 137 distinct archive
SHA-256 values. It is therefore a useful fixture for measuring coherent-prefix
validation and shared-archive admission. These are source/lock counts, not
measured time or evidence that the helper runs on every warm apply. No live
apply, acquisition or hook was executed during the migration comparison.

[#463](https://github.com/gripsack-dev/gripsack/issues/463) tracks eventual Deno
retirement after static authoring is implemented and proved. Removing evaluation
can simplify that phase, but does not make the remaining archive/prefix work
disappear or replace this issue's phase/counter measurements.

### Keep identities separate

| Identity/evidence | What it binds | What it must not accidentally mean |
|---|---|---|
| Authored-input identity | Captured logical bytes, declared facts, selected authoring/evaluator semantics and admitted input closure. | “All files in the repository affect every package.” |
| Artifact semantic identity | Existing provider semantics, frozen pin, target/layout, relevant dependencies and relocation/materialization context. | “Receipt formatting changed, therefore rebuild the toolchain.” |
| Validation evidence identity | Exact admitted artifact/inputs, validator semantics, observation scope and integrity/freshness conditions. | “Same artifact key, therefore previous admission is valid forever.” |
| Desired profile-fragment identity | Selected files, wrappers, environment exposure and applicable preparation inputs. | “Same desired state, therefore live destinations are safe.” |
| Deployment/launch selection identity | Current transaction or project/launch context and required roots. | “Same numeric generation or Git revision, therefore the same operation committed.” |

This table is a separation of responsibilities, not five mandatory databases or
new wire formats. Use existing receipt/identity structures where their meaning
already fits. Do not couple a diagnostic change to artifact invalidation or make
validator upgrades silently accept old evidence.

### Stage A: reuse within one operation

Instrument first, then carry admitted data through the call graph rather than
recomputing it:

1. Share a verified archive/inventory within the established stable input scope,
   including two selected outputs that use the same archive. Avoid duplicate
   compressed-byte hashing and decompression where the scope permits it.
2. Pass admitted command observations to receipt/publication construction instead
   of hashing the same executable again for the same claim.
3. Compute canonical installed-tree identity during the coherent installed-file
   validation pass if ordering and mode/ownership semantics can be preserved.
4. Reuse already prepared profile fragments within the invocation when their
   complete inputs match.

The host owns scoped handles/captured bytes; the kernel decides compatibility.
Do not add a global pathname/mtime memo. A proof of compatibility plus a tested
scope/lifetime driver must replace the duplicate production work. If a complete
single-pass transformation is harder to prove than its benefit warrants, keep
the extra pass and record its measured cost.

### Stage B: persistent derived evidence

After baseline and Stage A, consider caching original-archive inventories,
relocation expectations and prepared fragments. The retained record includes
all input identities, validator/interpretation version, relevant target/prefix
context and the evidence type. Its reader strictly admits the record and its
bindings. Incompatible or missing records cause a miss, not a fallback that
ignores validation. Corrupt record/payload handling follows an explicit policy.

Publish records atomically through existing durable storage machinery where
possible. Records and payloads need a clear root/GC relationship, and temporary
publication debris cannot grant admission. Do not mark an untrusted cache index
as authoritative merely because it was written by a previous invocation.

Expected inventories can avoid repeated archive expansion while a fresh coherent
installed-payload check remains. This is useful even if every invocation still
reads the deployed payload. Any mechanism that skips those reads needs the
separate integrity decision above.

### Stage C: evaluation and capture reuse

The Deno module cache is not an evaluated-IR result cache. Source capture and
probe fixpoint work currently repeat on ordinary evaluation. A reusable result
must bind the full observable contract: captured content/metadata, imports,
SDK/evaluator semantics, injected facts, all relevant probes including absence,
and earlier rounds that determined which later probes were requested.

Audit time, randomness, temporary paths, allowed metadata and module resolution.
Normalize/prohibit unbound observations or mark the evaluation noncacheable.
Sandboxing limits effects; it does not itself prove determinism. Refresh the
observations needed to decide cache validity, and refuse an incomplete probe
transcript. A final list of probes alone needs a completeness argument.

The static frontend may make a future input contract smaller, but does not remove
the need to capture referenced files, validate retained objects or inspect live
destinations. Existing TypeScript users must receive independent warm-path fixes.

### Live checks and lock scope

Recover pending durable state, inspect required destination ownership/drift and
honor pending activation/check policy even on a desired-state hit. Arbitrary
checks/hooks can observe mutable host state and cannot be cached merely from a
configuration digest. A post-flip hook failure still does not roll back a
committed generation automatically.

Coordinate lock-wait/critical-section work with
[#432](https://github.com/gripsack-dev/gripsack/issues/432). Moving preparation
outside a lifecycle lock requires roots/capabilities that preserve GC and
publication safety; a shorter lock section is not automatically correct.
Supervised launch and exported-shell lifetime remain in
[the preparation RFC](2026-12-03-preparation-and-external-tools.md).

## Compatibility and reversibility

Observational instrumentation and within-operation reuse should not change
artifact keys, lockfile contents, user-visible deployment semantics or evidence
formats unless a separately identified defect requires it. Persistent caches
are derived data: miss/recompute must remain a supported fallback, with no need
to delete the user's store or lockfile to upgrade.

Version compatibility is explicit. A new validator either proves compatibility
with old evidence or invalidates it; it does not reinterpret old success by
matching a schema number alone. Do not delete retained source archives or helper
objects until the independent retention contract proves they are unnecessary.

No frontend migration, history deletion or blanket store reset is a prerequisite
for performance work. Run/shell startup (#434), managed launcher overhead (#402),
lock contention (#432) and receipt identity (#419) retain distinct closure
criteria even when they share implementation improvements.

## Alternatives

- **Keep full repeated validation.** Simplest assurance story, but avoidable
  duplicate passes remain a user cost. Measurements might show another phase is
  dominant; then fix that phase first.
- **Reuse solely by content-addressed pathname or mtime.** Fast but insufficient
  under the current user-owned-store threat model; not an accepted integrity
  mechanism.
- **Introduce a general incremental engine or BuildKit.** Adds a new ownership
  and proof surface without first establishing that existing closure/identity is
  deficient. Reconsider only with measured unmet requirements, outside this RFC.
- **Replace TypeScript first.** May reduce capture/evaluation work, but does not
  address repeated archive expansion and installed-prefix validation.
- **Offer an explicit weaker verification mode.** Potentially useful, but changes
  the user guarantee. Requires a separate reviewed contract and cannot be the
  hidden default outcome of this optimization.

## Evidence and rollout

### Measurement contract

Use a representative redacted fixture and, if available privately, the owner's
actual workspace. Record binary revision, selected outputs, filesystem/storage
location, archive/package/file counts and warm/cold conditions. Measure full
process wall time; repeat warm cases enough to show variation. Do not clear the
warm store between the edit scenarios or present a cold-versus-warm comparison
as an optimization result.

Add causal spans/counters for capture files/bytes, runtime admission, evaluation
rounds, IR admission, lock wait, archive hashes/bytes, decompression/spool bytes,
prefix scans, command hashes, helper invocations, profile staging/checks,
publication and destination settlement. Do not record private contents/secrets.
Source/probe/validation identity changes should have explanatory miss reasons.

### Minimum qualification matrix

| Case | Performance evidence | Correctness evidence |
|---|---|---|
| Identical warm apply | Full wall time and phase counters; actual helper/solve/download counts. | No new generation when satisfied; required live checks still run. |
| One dotfile edit beside a large toolchain | Changed profile work versus unchanged archive/prefix work. | Independent package identities stable; drift preserved. |
| One selected pin change | Only affected preparation/materialization counts. | Complete relevant dependency closure; coherent environment boundaries. |
| Unselected edit / shared archive | Selected work and duplicate admission counts. | Whole-catalog admission and exact shared-input bindings preserved. |
| Changed/negative probe, evaluator or validator upgrade | Miss reason and attributable recomputation. | No stale result admitted; incompatible evidence rejected. |
| Tampered bytes / swapped cache record | Refusal or repair behavior, not a latency target. | No path/mtime-only admission or false success. |
| Interrupted record publication / concurrent GC | Progress/refusal and recovery, not a latency target. | No partial record authority, missing live root or recovery regression. |

First implement instrumentation; then prove and integrate one measured duplicate
work removal. Publish attributable before/after results on the same fixture/host.
Only then choose persistent evidence scope, integrity policy and any concrete
latency budget. The owner should be able to see why remaining validation cost
exists. This RFC provides no invented millisecond target.

Production changes require focused real-binary regressions, the existing proof
gate on the exact changed source, relevant compose gates and protected-main
qualification. This documentation draft has not run those runtime gates and does
not claim to have benchmarked the owner's setup.

## Unresolved questions

- Which measured phase dominates the owner's minutes, on which version/storage?
- Which currently repeated observations have a reusable stable scope already?
- Can one installed-tree traversal discharge both validation and identity without
  expanding the trusted host boundary?
- What validator compatibility relation belongs in #419?
- Which integrity mechanism, if any, justifies skipping payload reads between
  invocations under the desired user guarantee?
- Is bounded TypeScript evaluation deterministic under all allowed observations,
  or should some configurations remain noncacheable?
- What post-baseline latency budget is useful for the owner's actual workspace?

## Decision log

- 2026-12-03: Draft created for existing issue #454. Measurement is still needed;
  no optimization, persistent cache policy or new proof is claimed as delivered.
  This work is independent of the broader product/frontend decisions.
