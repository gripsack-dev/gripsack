---
rfc: "2026-12-03-environments-and-owned-deployment"
title: "Focus Gripsack on environments and owned home deployment"
status: draft
implementation: not-started
authors:
  - ChatGPT
created: 2026-12-03
updated: 2026-12-03
issue: https://github.com/gripsack-dev/gripsack/issues/455
milestone: null
supersedes: []
superseded_by: []
blocked_on:
  - "Owner decision: adopt the reduced environment/home model and reconcile the accepted front-door contracts"
---

# RFC: Focus Gripsack on environments and owned home deployment

## Summary and motivation

Make Gripsack a small, verified assembler of personal and project environments,
with optional owned deployment into the user's home. Organize authoring around
three concepts: **tool sources, environments, and home deployment**. Concentrate
the core on admitted inputs, retained artifacts, precise change explanation,
ownership and recovery. Delegate ecosystem resolution, project command recipes,
service lifecycle and calendar scheduling to tools that already own them.

This is a direction RFC, tracked in [#455](https://github.com/gripsack-dev/gripsack/issues/455).
It proposes a smaller product contract; it does not implement a frontend,
select a history default, accept full task-DAG removal, or supersede an accepted
RFC. The owner requested detailed alternatives and proof obligations before new
behavior. Publication or merging of this draft does not constitute acceptance.

The review baseline is [c005e52 / 0.63.0](https://github.com/gripsack-dev/gripsack/tree/c005e52ef26642fae8b5289609fffca5291b7ea7).
The current system already selects dependency closures and reuses retained
package identities. The immediate daily-use problem is repeated expensive work
on warm paths, not an absent dependency graph. [#454](https://github.com/gripsack-dev/gripsack/issues/454)
and the [incremental preparation RFC](2026-12-03-incremental-preparation-and-reuse.md)
must proceed independently of any authoring redesign. No measured latency
improvement is claimed by this document.

The proposed reduction is in owned semantics, not merely command count. A short
manifest that silently resolves packages, starts services and overwrites files
would be harder to understand than today's explicit system. Each user operation
needs a bounded effect contract and an explanation of what remains external.

## Observable behaviour

### A project environment

A project names a frozen source, such as a selected environment in a Pixi lock,
and a Gripsack environment using it. Preparation admits that declared source
closure and retains its realized objects. Running a command uses the selected
environment with an explicit launch lifetime. It does not require a home profile,
copy dotfiles, expose global commands or create home rollback history.

The author should not write package receipts, integrity hashes, resolved archive
layout or internal engine IDs by hand. Source resolution records the required
inferred facts in the lock. This retains the intention of
[#320](https://github.com/gripsack-dev/gripsack/issues/320); it does not silently
replace that issue's accepted TypeScript/IR11 migration contract.

### A personal environment

The same environment may be referenced by an optional home deployment. The user
explicitly chooses which commands become visible and which files Gripsack owns.
The candidate examples in the [frontend RFC](2026-12-03-static-frontend-candidates.md)
show a retained Pixi environment, one exposed command and a tracked-copy dotfile.
Source paths are captured inputs; destinations are capabilities relative to a
declared home base. Neither is a shell expression.

An edited source dotfile changes the affected deployed file and its desired
profile identity. It does not change an unrelated toolchain's package identity.
Before deployment Gripsack still inspects the live destination and current
ownership evidence. A user edit at the destination produces a drift explanation
and the applicable explicit resolution; it is not silently overwritten because
the source is Git tracked. [#325](https://github.com/gripsack-dev/gripsack/issues/325)
owns that drift/recovery interface.

### A mixed workflow

Home and project configurations may share retained package objects when their
semantic inputs and admission context permit it. Gripsack keeps their deployment
capabilities separate. Opening a second Git worktree gives it its own project
selection and launch context. A home apply cannot silently replace an externally
owned project prefix, and requesting project launch does not request home-write
actions from Gripsack's planner. A launched user program still has its ordinary
host effects; this separation is not a new process sandbox.

Command recipes may stay in a Justfile, Makefile or ecosystem task facility.
Gripsack can supply a prepared environment and launch an argv. A project already
well served by its own manager may require no Gripsack manifest; adding an adapter
is justified by a concrete missing ownership, retention or composition benefit.

### Explanations are part of the contract

Plans and execution reports distinguish at least these outcomes:

| Outcome | What the user learns |
|---|---|
| Retained artifact reused | Its semantic identity is unchanged; report remaining integrity checks separately. |
| Input changed | Name the changed dependency, lock field, captured input or relevant host observation. |
| Evidence incompatible | Explain the validator/context change without pretending the artifact was necessarily rebuilt. |
| Destination drift | Show expected ownership/last-write evidence and the observed difference, without exposing secrets. |
| Preparation needed | Name the explicit operation that can fetch or prepare the missing environment. |
| External owner | Name the manager and the effects/guarantees that remain outside Gripsack. |
| Recovery required | Explain pending durable state and the safe continuation/refusal. |

These are proposed semantic categories, not a committed CLI string or new error
code allocation. Existing machine-readable output work in
[#327](https://github.com/gripsack-dev/gripsack/issues/327) remains the integration
point; do not create a second reporting protocol.

## Proof obligations

**Obligations and contract come first.** If a slice introduces new admission,
identity, ownership, retention or protocol decisions, implement the smallest pure
production Rust function, extract it through Aeneas and prove the Lean properties
before wiring it into host effects. Register claims in the existing audit and
add mutants that actually violate the claimed property. Reuse existing proved
decisions wherever possible. No handwritten parallel model, assumed conclusion,
`sorry`, example corpus or generated report substitutes for those proofs.

The following are proposed obligations, not claims that new entry points or
proofs already exist:

| Decision and production boundary | Required property | Useful violating mutant | Assumption/test boundary |
|---|---|---|---|
| Shared static normalization/lowering, proposed pure kernel functions called by `gripsack-ir` | Equivalent admitted intent lowers to equivalent selected environment/home intent; frontend metadata grants no capabilities. | Drop an ownership field, default a mode inconsistently, or use a source map as a path capability. | Syntax parsers, provenance extraction and file capture. |
| Selected closure, currently `workspace::selection::Selection::admit` using `gripsack-ir::workspace_model::graph::references` | The actual production projection covers every relevant reference; under the admitted finite graph, `Selection.required` contains every reachable required dependency and no unrelated output. Changes outside that closure preserve its semantic identities. | Omit an edge class in the production projection, skip a reachable node, or bind every package to the whole repository digest. | Byte/lock admission and the registered digest-security assumption. A theorem over an assumed-complete supplied graph alone does not discharge the projection obligation. |
| Ownership and deployment decisions in `gripsack-kernel::ownership`, `apply` and `directory` | One admitted destination owner; collisions/refusals occur before unauthorized effects; drift policy is preserved. | Accept two canonical destinations as distinct, or treat absence of a Git change as write authority. | Capability-relative filesystem behavior and fresh observations. |
| Native/external mode admission and effect selection, proposed pure kernel decision | A mutable external environment cannot satisfy a retained-native claim; the prepared-launch planner cannot acquire update or home-write capabilities. | Reinterpret an external receipt as native or grant a prepare capability to launch. | External manager correctness and process behavior; the user's launched argv remains ordinary host execution. |
| Existing `selection::classify`, retention and publication protocols plus any migration extension | Required evidence stays reachable; exact transaction identity, journal recovery and authority survive a surface change. | Release a live root early, discard predecessor authority, or classify by generation number alone. | Durable publication, process/manager observation and storage assumptions. |

Do not confuse `gripsack-kernel::selection`, which proves lifecycle commit
classification, with `workspace::selection`, which computes the dependency
closure. Moving or extending the latter requires its own production proof
boundary; a similarly named existing theorem is not evidence for it.

For pure deletion, documentation, diagnostics or observational timing without a
new decision, name the surviving claims/gates rather than invent a new formal
framework. The [verified foundation](2026-11-08-verified-foundation.md), including
remaining storage proof work, continues to govern implementation.

## Design and boundaries

### Small shared model

**Tool source:** an admitted way to obtain tools/data, with an explicit native or
external ownership mode. A retained native source binds complete frozen inputs
and provider semantics. A coherent Conda/Pixi environment remains one admitted
environment closure; it must not be decomposed into independently interchangeable
packages that break its solver/runtime assumptions.

**Environment:** a named composition of compatible tools, declared values and
command visibility. Composition is a pure selection/admission question before
effects. Command collisions require a specific explicit choice or refusal, never
an accidental map insertion order. Some environment combinations may be rejected.

**Home deployment:** optional desired files and command exposure with ownership,
checks and activation semantics. It references environments without taking
ownership of arbitrary project data. Existing current selection, receipt and
journal mechanisms remain implementation foundations even if generation numbers
leave the ordinary authoring vocabulary.

These are user concepts, not a proposal for three new crates or a second runtime
graph. Lower the chosen authoring format through one admitted model into the
existing execution architecture. Keep dependency direction inward and ring 0 free
of I/O, third-party dependencies, floats and dynamic dispatch.

### Capability allocation

| Area | Proposed direction | Existing issue / companion design |
|---|---|---|
| Native frozen sources, coherent Conda/Pixi admission, retained objects | Keep and simplify their user declaration. | #320; dated scope amendment in #323; #405 remains an explicit activation boundary. |
| Personal file ownership, drift, recovery, finite checks/hooks | Keep; improve explanation and explicit resolution. | #325, #312, #315; minimal-state RFC. |
| Static authoring | Compare TOML, strict JSON and bounded CUE compilation against simplified TS; select after evidence. | #456, #459–#461; frontend RFC. |
| Warm reuse | Improve the existing graph/preparation path; no frontend prerequisite. | #454, #419, #434, #432; incremental RFC. |
| Shell integration and project launch | Reuse project roots and leases; solve exported-shell lifetime before claiming GC safety. | #326, #402; preparation RFC. |
| Services | Generate Compose artifacts with explicit lifecycle and ownership. | Accepted #324; preparation RFC. |
| Scheduling | Emit systemd units and retain the exact execution closure. | Accepted #450; preparation RFC. |
| General task dependency graph | Evaluate delegation; keep finite invocation/check primitives. Full retirement is undecided. | #458; do not enlarge #450's accepted scope by implication. |
| Application-specific lint packs/watch | Remove the product-owned integration as already scoped. | Accepted #451. |
| External fetch-plugin host | Remove outgoing authoring/host machinery as scoped; preserve necessary native readers/transports. | Accepted #452. |
| Portable OCI publishing/sharing | Remove outgoing surface as scoped; preserve retained imported data and required readers. | Accepted #453. |
| Optional deployment history | Compare policies; preserve mandatory current/recovery/live evidence. | #457, #438; minimal-state RFC. |
| Runtime BuildKit/source recipes | Remain retired. | Historical BuildKit RFC is superseded/removed; maintainer container gates are unaffected. |

The retained Pixi direction follows the dated 2026-12-03 amendment in
[#323](https://github.com/gripsack-dev/gripsack/issues/323), rather than repeating
the older front-door prose that proposed removing all Pixi lock import. Before
acceptance, the owner should record that section-level reconciliation in the
governing accepted document. Do not mark an entire historical RFC superseded for
this one amendment.

### Effects and state

The [preparation RFC](2026-12-03-preparation-and-external-tools.md) separates lock
updates, explicit preparation, prepared launch, shell export and home activation.
The [minimal-state RFC](2026-12-03-minimal-deployment-state.md) separates optional
rollback history from mandatory machine evidence. The
[frontend RFC](2026-12-03-static-frontend-candidates.md) defines what static inputs
can express. Their contracts must agree before any combined implementation.

No arbitrary external executable is automatically a safe provider. A narrow
adapter needs declared input/output authority, bounded effects and clear failure
behavior. Where that adds more ownership complexity than value, document an
ordinary external invocation instead of growing a plugin interface.

## Compatibility and reversibility

Existing TypeScript workspaces continue to work while representative
configurations are compared against the candidate model. A migration report
distinguishes exact equivalents, explicit choices and unsupported features.
Advanced probes, templates, tasks or dynamic composition are not silently erased.
Host-conditional behavior remains coordinated with
[#328](https://github.com/gripsack-dev/gripsack/issues/328).

Any production IR change must update schema, Rust admission and TypeScript
emission in the same implementation PR and follow the accepted version policy.
The illustrative schema accompanying this RFC series is outside `schema/ir/` and
is not an IR version or compatibility promise.

Removing authoring does not remove historical readers while current selections,
jobs, journals or retained imports depend on them. Migrations must inventory
these references and fail with an actionable explanation when safe conversion is
not possible. Do not automatically delete history, external environments,
Compose volumes or user-edited generated files during upgrade.

Reverting a frontend choice is relatively cheap before production writes; a
store/receipt cutover is not. Stage and review the latter separately, with the
ability to read old evidence through recovery and explicit downgrade limits.

## Alternatives

1. **Simplify the existing TypeScript SDK only.** This has the lowest migration
   cost and preserves current flexibility. It is the control alternative for
   static authoring and may be the right outcome if finite data becomes an
   awkward custom language.
2. **Provide a Rust-authored configuration SDK.** This can reuse familiar types
   for Rust users, but compiling author programs and bounding their observations
   would introduce another toolchain/evaluation contract. A Rust implementation
   of a static parser is a separate, much smaller decision.
3. **Become a broad personal/project orchestrator.** This retains task/service
   ownership and adds more integrated features. It conflicts with the goal of a
   smaller proof and lifecycle surface unless a specific user need outweighs the
   cost.
4. **Delegate everything, including home ownership.** This leaves a thin command
   launcher. It may be sufficient for some projects, but abandons the explicit
   ownership/recovery guarantees that justify Gripsack for personal deployment.
5. **Keep today's product and fix performance first.** This is independently
   valuable and remains the immediate work sequence. Measurements may reduce the
   need for a new frontend, but do not by themselves settle product scope.

## Evidence and rollout

Implement independent, reviewable slices after their applicable acceptance:

1. Measure and remove confirmed duplicate warm-path work in #454. Explain actual
   materialization versus revalidation. This does not wait for this RFC.
2. Inventory real personal/project configurations and preserved retained-state
   readers. Link accepted cuts to their migration tests.
3. Compare static fixtures and bounded candidate prototypes through #456 and
   #459–#461. Record unsupported use cases instead of silently broadening syntax.
4. Record owner decisions on the model, primary authoring candidate, external
   ownership boundary, task-DAG scope and history policy. Update only the accepted
   sections being amended.
5. Prove new pure decisions/protocols, then integrate small host adapters and
   migrations. Exercise affected real-binary flows and crash/tamper/GC cases.
6. Qualify the exact changed source through the repository's required gates and
   owner Buildbot before protected-main merge/release as applicable.

The design is successful if an ordinary user can identify the owner and effects
of each operation, project-only use needs no home machinery, small changes keep
unrelated artifact identities stable, and removed subsystems leave no unsafe
retained-state gaps. No release date or universal latency budget is assigned.

## Unresolved questions

- Does the owner adopt this reduced user model, and which accepted front-door
  sections are amended?
- Which real configurations define the minimum required expressiveness?
- Is the first supported path native retained environments only, with external
  integration documented until a concrete adapter earns its cost?
- Should the general task DAG be retired, reduced or retained? Which current
  callers need a finite command/check primitive?
- Which frontend and history policy win the companion comparisons?
- Which effect distinctions deserve separate CLI verbs versus explicit flags?

These decisions gate implementation; their absence does not block #454's
measurement and contract-preserving duplicate-work fixes.

## Decision log

- 2026-12-03: Drafted following the owner's request for detailed RFCs, candidate
  issues and proof-first foundations. No new design acceptance, runtime change,
  milestone or supersession is recorded.

## Source anchors

Current behavior was inspected at c005e52, including
[workspace selection](https://github.com/gripsack-dev/gripsack/blob/c005e52ef26642fae8b5289609fffca5291b7ea7/crates/gripsack-exec/src/workspace/selection.rs),
[identity](https://github.com/gripsack-dev/gripsack/blob/c005e52ef26642fae8b5289609fffca5291b7ea7/crates/gripsack-ir/src/workspace_model/identity.rs),
[project consumer](https://github.com/gripsack-dev/gripsack/blob/c005e52ef26642fae8b5289609fffca5291b7ea7/crates/gripsack-exec/src/workspace/consumer/mod.rs),
[apply](https://github.com/gripsack-dev/gripsack/blob/c005e52ef26642fae8b5289609fffca5291b7ea7/crates/gripsack-exec/src/apply/mod.rs),
and [selection proof](https://github.com/gripsack-dev/gripsack/blob/c005e52ef26642fae8b5289609fffca5291b7ea7/proofs/Kernel/Selection.lean).
The companion RFCs carry more specific source and primary-tool references.
