---
rfc: "2026-12-03-minimal-deployment-state"
title: "Keep necessary deployment evidence and make history a separate policy"
status: draft
implementation: not-started
authors:
  - ChatGPT
created: 2026-12-03
updated: 2026-12-03
issue: "https://github.com/gripsack-dev/gripsack/issues/457"
milestone: null
supersedes: []
superseded_by: []
blocked_on:
  - "Owner choice: current-only, current plus previous, or bounded optional history"
  - "Owner choice: the supported undo operation and treatment of existing retained history"
---

# RFC: Keep necessary deployment evidence and make history a separate policy

## Summary and motivation

Gripsack should retain the evidence required to manage a personal environment
safely, while making any history beyond that evidence an explicit product
choice. A Git repository already provides history for authored configuration.
It does not record which version was actually deployed, whether a destination
has since changed, or which writes completed before an interrupted apply.

This draft separates three responsibilities:

1. **Desired configuration:** authored files and dependency pins, normally kept
   in Git.
2. **Installed state and unfinished work:** the current ownership receipt,
   transaction identity and journal, retained inputs, and live-consumer roots.
3. **Optional history:** additional completed deployment states kept for exact
   local undo or inspection.

The first two responsibilities remain necessary under Gripsack's current
ownership, crash-recovery and collection guarantees. The third can be reduced.
The alternatives are current-only, current plus one previous successful state,
and a bounded history. **This draft selects none of those policies.** It records
their consequences and the proof obligations that precede implementation.

The owner requested this investigation on 2026-12-03 while questioning the scope
of a smaller personal and project environment manager. The broader direction is
tracked in [#455](https://github.com/gripsack-dev/gripsack/issues/455) and
[the environment/deployment RFC](2026-12-03-environments-and-owned-deployment.md).
Authorizing this draft does not authorize deleting existing history or changing
the rollback contract.

The inspected source is core 0.63.0 at
[`c005e52ef26642fae8b5289609fffca5291b7ea7`](https://github.com/gripsack-dev/gripsack/commit/c005e52ef26642fae8b5289609fffca5291b7ea7).
At that revision:

- Current deployment entries record canonical destinations, ownership modes,
  identities distinguished as managed writes or nonauthoritative observed drift,
  actual file modes and pre-takeover state. These are installation evidence,
  not source history [S1].
- The write-ahead journal covers destination mutations before the current-state
  selection commits. Cleanup requires the committed transaction identity [S2].
- `keep_generations` already exists and reaches the proved pruning decision
  through `grip gc` [S3]. The problem is not the complete absence of a retention
  policy. The older report in [#438](https://github.com/gripsack-dev/gripsack/issues/438)
  remains useful evidence about discoverability and repair, but its assertion
  that no GC policy exists must not be repeated as a current source fact.
- Project `run` and `shell` replace a root for the selected worktree/environment;
  an older running process keeps its own lease. This path does not require
  publishing a personal-profile generation [S4].
- A retained directory transition or migration may require predecessor
  generations even outside the optional history window [S5].

This RFC does not redesign package realization, remove the transaction kernel,
choose a new frontend, or promise that reducing history fixes slow apply.
Repeated preparation and admission are tracked independently in
[#454](https://github.com/gripsack-dev/gripsack/issues/454) and
[the reuse RFC](2026-12-03-incremental-preparation-and-reuse.md).

## Observable behaviour

The following are proposed behavioural examples, not reports of completed
implementation or new CLI syntax. Existing commands retain their current
meaning until a policy is accepted and implemented.

### A. A second apply changes nothing

A personal profile manages two files and a tool environment. A second apply
observes the same admitted inputs, destinations and required mutable checks.
It keeps the same installed state and does not rotate the previous-state slot
or create an optional history entry. Avoiding history churn does not authorize
skipping drift observations, pending recovery or required checks.

### B. Git restores an older declaration

The user checks out an older configuration commit, including its lock, then
runs `grip plan` and `grip apply`. Gripsack compares that desired configuration
against its actual installed-state receipt and current destination observations.
The result is a new deployment, or a satisfied apply if the states already
agree. The Git commit is useful provenance; it is not overwrite authority.

If the old declaration requires an unavailable artifact or an incompatible host
fact, the operation can refuse. Git does not by itself guarantee exact
reconstruction of an earlier realized environment. Current-only history would
make this the normal way to request an older configuration; it must not be
advertised as exact local rollback.

### C. A destination has been edited outside Gripsack

Gripsack last wrote bytes A to a tracked copy. The user edits the destination
to B, while the Git checkout requests C. When Gripsack preserves that drift,
the current representation may record B's observed identity with
`preserved_drift = true`; that entry grants no write authority. Compaction or
pruning must preserve this distinction and cannot silently turn B into an
authorized managed write. The receipt need not retain A in the same hash field.
Existing drift-preservation/refusal behaviour remains in force.

### D. Apply is interrupted after its first file write

An apply intends to update two files. It writes the first and then crashes
before committing its new selection. The journal remains sufficient to classify
the transaction and reconcile recognized intermediate writes. A later foreign
edit is preserved according to the existing recovery rules. Optional history
settings do not erase this unfinished-work evidence.

### E. A project switches toolchains while an older shell runs

Project environment `dev` first uses toolchain A. The next invocation uses B
and replaces that worktree/environment's project root. The already running
shell retains A through its own process lease. Collection can reclaim A only
when all actual roots have been discharged. No personal home-profile history
entry is needed for either invocation [S4].

### F. The selected history policy cannot discard every old record

The chosen policy keeps only current. Its receipt still names a migration
predecessor, an owned pre-takeover backup, or an enabled consumer's closure.
Gripsack reports why those objects remain instead of deleting them to satisfy
a nominal count. The current source already tests a chain of three migration
generations surviving `keep_generations = 1` [S5].

### G. The user requests exact undo

Under current-only, an old non-required completed state may no longer exist;
the operation must report that exact undo is unavailable and explain the
Git-and-apply route. Under current-plus-previous, the retained target and its
payload closure support the specifically defined one-step undo operation.
Under bounded history, only retained and admitted targets are available.
All variants still observe ownership/drift and use the transaction protocol.

The selection of the previous slot after an explicit undo is an owner-visible
decision: an undo/redo toggle and a strictly older successful-state chain are
different interfaces. This draft does not silently choose either.

### H. Generated external configuration is restored

Restoring an earlier `compose.yaml` or systemd unit restores managed file
configuration. It does not reverse database changes, erase effects of a task
that already ran, or prove that an external manager stopped a process. Any
explicit manager reconciliation follows its own admitted operation and reported
outcome. Unknown consumers retain their required roots.

## Proof obligations

These obligations precede the design and effect integration. The implementation
sequence is: specify the claim and boundary; implement or refactor the smallest
pure **production Rust** decision; extract it with Aeneas; prove the claim in
Lean; then connect it to host effects and exercise the real persisted-state
journey. No independently handwritten model, test-only decision engine, assumed
conclusion or vacuous theorem substitutes for a proof of the shipped decision.

Existing ownership, journal, selection, retention and GC decisions remain the
starting point. Reuse their claims when their semantics do not change. Proposed
new function names below identify responsibilities to place during design;
they do not claim that those functions already exist.

| Obligation | Production decision and inputs/outputs | Required property and a meaningful mutant |
|---|---|---|
| Preserve ownership authority | Existing `ownership::decide_unit` and `apply::decide_apply`; if receipt compaction is introduced, its pure mapping from admitted old entries to new entries | Compaction preserves canonical destination, mode, recorded identity and its managed-write versus nonauthoritative-drift meaning, and surviving origin. A mutant that turns preserved drift into an owned last write must break the preservation claim. An ordinary owned-update witness must still be admitted, so refusing everything cannot satisfy the specification. |
| Bound only optional history | Existing `retention::plan_prune`, `gc::fate`, and `gc::gc_step`; any new history selector takes explicit current/previous selections and admitted required references | Current is never retired; every history target retained by the selected policy survives; required predecessor closure wins over the optional limit. Mutants that prune current, choose a numerically adjacent record instead of the specified previous selection, or ignore a required predecessor must break the appropriate claim. |
| Preserve complete root meaning | Existing `retention::rooted`/`plan_delete`; any new pure receipt/root summary consumes the actual admitted state fields | Every surviving package/runtime root, origin blob, migration predecessor and live-consumer root reaches the collection decision. Prove a new summary's traversal/composition if that summary changes; merely assuming an already complete root list is not this proof. Omit a runtime dependency or takeover prior in a mutant. |
| Retire only after durable replacement | Existing journal/selection/publication protocol; a new compaction protocol only if changing the wire representation requires it | The new self-contained receipt and its roots become durable and selected before an old required receipt becomes collectible. Interrupted migration preserves sufficient old or new recovery evidence. Move retirement ahead of the durable acknowledgement in a mutant. |
| Preserve exact transaction classification | Existing `selection::classify`, `journal_run` and recovery machines | Simplification retains a fresh transaction identity and the distinctions between committed, uncommitted and ambiguous outcomes. Replacing exact selection identity with a generation number, or cleaning the journal before commit acknowledgement, must violate the relevant claim. |
| Preserve live project consumers | Existing project/process root handoff, with any changed pure lease/selection decision extracted before integration | Replacing a project's selected closure cannot remove an older active invocation's roots; publication and root acquisition have no collectable gap. Mutants that release the prior process root on project selection change or treat unknown cleanup as success must break the invariant. |
| Keep satisfied applies unchanged | Existing `apply::commit_facts`/`apply_step` and publication decisions | A satisfied apply creates neither a new installed-state selection nor a new optional history entry. A changed required state remains capable of progressing. Mutants that rotate history on a no-op or omit a required changed-state transition must fail. |
| State undo limits truthfully | Existing rollback admission plus any changed target-selection decision | Undo is admitted only for an available, valid retained target with the necessary closure and ownership evidence. A Git commit or absent receipt cannot stand in for that target. Mutants that admit a missing target or drop a target dependency must fail. |

Applicable existing claims include `decide_unit_drift_never_written`,
`decide_unit_unrecorded_refused`, `Apply.apply_vacuous_untouched`,
`JournalRun.mutate_after_durable_intent`, `JournalRun.unit_accepted_only_landed`,
the `classify_*_iff` claims, `Gc.gc_remove_unreferenced`,
`Gc.gc_retained_closed`, and `Gc.gc_remove_after_retirement` [S6]. They prove
their stated decisions/protocols, not a future adapter merely because it calls
the same module.

Every implementation PR must identify claims preserved, changed or retired and
why. Add new headline claims to the existing required-claim and axiom audit;
retain the extraction-drift gate and calibrate each genuinely new claim with its
targeted source mutant. Do not remove an existing claim just to make a smaller
representation pass. Retiring exact historical undo, if accepted, does not
retire ownership or crash recovery.

### Host assumptions and input checks

The proof boundary must identify separately:

- Admitted receipt versions, path/canonical-destination rules, finite collection
  bounds, unique identities and validated predecessor ordering at ring 3.
- The existing capability-relative storage, durable-write/rename, journal and
  process-lifecycle assumptions at ring 2. Their current scope is not enlarged
  by calling a receipt immutable.
- Actual encoding/decoding, root inventory, filesystem mutation, interpreter
  execution and systemd/Compose outcomes, which remain host-tested unless their
  concrete pure portions are deliberately brought into extraction.
- Integrity of user-owned store bytes: a content-derived name or read-only mode
  does not establish that the bytes cannot change. History pruning must not
  weaken the admission policy defined by the reuse work.

Required host witnesses include crashes before/after receipt publication and
selection, repeated recovery, corrupt/missing predecessor records, edited
destinations, original file modes, old running shells, interrupted root handoff,
and manager outcomes whose completion is unknown. Tests establish those concrete
boundary behaviours; they are not labelled proofs of the kernel.

## Design and boundaries

### Necessary evidence and optional history

The logical state is intentionally smaller than an open-ended history product:

| Category | Retained purpose | Retirement condition |
|---|---|---|
| Current deployed-state receipt | Actual ownership, recorded identities/modes with their managed-write or nonauthoritative-drift meaning, environment contributions, surviving intents and transitive package/input closure | A replacement receipt has committed through the existing protocol; retained obligations have moved or ended. |
| Journal and exact selection identity | Classify and reconcile an interrupted operation | The existing commit/recovery protocol authorizes cleanup. A history limit never authorizes it. |
| Original takeover state | Restore the object that existed before the current ownership epoch | Existing supported restore/forget semantics discharge it; ordinary apply/history pruning does not. |
| Project and running-process roots | Keep each selected environment and live invocation valid | Its selection is replaced/removed or process completion is established, under the shared lifecycle protection. |
| External-consumer roots | Keep an enabled unit or other admitted external consumer's closure alive | Its consumer responsibility has been explicitly discharged, including uncertain or running old invocations. |
| Directory/migration predecessors | Preserve exact supported reversal, retirement and recovery obligations | A proved compaction/discharge or the existing lifecycle establishes that no surviving obligation references them. |
| Optional completed history | Exact undo and history inspection beyond current obligations | The chosen policy permits retirement and all required-root checks succeed. |

This is a responsibility map, not a request for seven new stores or abstractions.
Prefer current receipt fields, the existing journal and existing root records.
A smaller user-facing model can continue using an immutable manifest and
transaction-bound selection internally. Renaming `generations/` or replacing
it with a database is not a goal.

GC sees the union of required roots and whatever optional history the selected
policy retains. Deriving that union must be complete; a nominal count of stored
manifest directories is not the deletion authority. Existing `gc::fate`
already keeps an older manifest when a retained newer one requires it [S5].

### History policies for owner choice

| Policy | Product behaviour | Cost and limitation |
|---|---|---|
| Current-only | Keep actual installed-state evidence and required roots; completed states with no remaining obligation can be collected. Git-and-apply requests older desired configurations. | Smallest history surface. Exact undo after collection is unavailable; unavailable artifacts or changed host facts can prevent recreating an older configuration. |
| Current plus previous | Add one explicitly defined previous successful selection and its closure for one-step undo. No arbitrary history browser is required. | Retains older tools/configuration bytes and a precise previous-selection/undo policy. A large changed toolchain can be significant disk use. Required older roots can still exceed two records. |
| Bounded optional history | Retain a configured number or a specifically defined selection set in addition to required roots. | Greatest inspection/undo flexibility and more policy/UI. Existing `keep_generations` offers a starting point, but its oldest-prefix/current-protection semantics must be documented faithfully. |

No new retention configuration name is proposed before this choice. Existing
explicit `keep_generations` settings must not silently acquire a different
meaning. In current source an absent limit causes no history pruning, and
current protection can retain an extra generation when current is outside the
newest retained prefix [S3]. A different default or exact previous-slot policy
is an observable change requiring its own migration explanation.

Do not add pinned-history collections, a history browser, named snapshots or a
second version-control layer unless the accepted policy demonstrates a need.
Conversely, hiding an existing `generations` command does not remove its storage
responsibilities.

### Personal and project scope

A personal profile changes owned destinations outside the source checkout, so
it needs installed-state evidence even if every source file is committed.
Multiple repositories claiming the same destination still require canonical
ownership arbitration; splitting state by repository cannot permit overlapping
writers accidentally.

A project environment normally selects tools and runs a process without
deploying home files. Its existing identity is `(worktree, environment name)`;
replacing that selection releases its former project closure only while active
process leases continue protecting it [S4]. Keep that path independent from
home-profile history. Project commands do not publish personal generations just
to share a package store. A project action that explicitly deploys owned files
still uses the deployment protocol for those effects.

Git may record the desired lock and configuration; the actual admitted source
content and observation envelope remain the inputs to realization. Do not
require clean Git state, fabricate a commit for an apply, or use a Git SHA as a
substitute for captured bytes.

### Existing ownership boundaries

Ring 0 owns pure ownership, selection, retention and GC decisions. Ring 1 owns
the sans-IO ordering for publication/recovery. `gripsack-host::store` owns
wire admission and durable effects under the registered storage assumptions.
`gripsack-exec` supplies complete concrete package, profile and consumer roots.
The CLI exposes the accepted history policy and truthful diagnostics. Dependencies
continue inward.

Reuse the current format if selecting a smaller policy does not require changing
it. A self-contained compact receipt is justified only when required predecessor
chains measurably obstruct the chosen experience and the compact representation
can preserve their meaning. Compaction is not a prerequisite for merely bounding
optional history; preserving a required predecessor with an explanation is a
correct initial result.

### External effects

The accepted simplifications in [#324](https://github.com/gripsack-dev/gripsack/issues/324)
and [#450](https://github.com/gripsack-dev/gripsack/issues/450) delegate runtime
work to Compose/systemd. They do not make external consumers invisible to store
retention. Generated files that point to exact store executables must keep those
closures alive until the relevant deployment/consumer lifetime ends.

File undo makes no promise to restore external container/database/process state.
If Gripsack invokes a manager, the operation must be explicit and its outcome
recorded to the extent required for safe reconciliation. If the accepted product
only emits files, the manager's activation remains the user's responsibility,
and the documented root/lifetime contract must match that boundary. Do not keep
a complete service/job controller merely to call generated files reversible.

## Compatibility and reversibility

### Existing stores

The draft changes no reader, writer or default. An implementation must first
admit the current selection, pending journal/activation work, all required
predecessors, origin blobs, and live roots using the existing readers. Unknown
or malformed required state is a refusal to collect, not evidence of absence.

Introducing a smaller history default must not silently delete an upgraded
user's retained history. Specify the transition, show what is optional and what
is required, and apply the accepted cleanup policy through ordinary GC. Automatic
cleanup is a separate owner decision; do not place an unmeasured full-store
collection on the interactive apply path.

If compaction changes persisted data, retain old readers as required by the
supported upgrade policy and use this order:

1. Admit the exact old state and bind all required roots under the lifecycle
   session; reconcile or refuse outstanding work according to its contract.
2. Construct the replacement from that admitted state. Preserve each recorded
   identity's managed-write or nonauthoritative-drift meaning, original takeover
   state, destination/mode identities, required transition information and
   surviving activation/consumer references.
3. Publish and durably select the replacement through the proved protocol.
4. Retire old optional history only after the kernel admits it as unnecessary.
   Interrupted cleanup remains recoverable and repeatable.

Changing a directory-transition record to point at nothing, or retaining only
the newest numeric generation, is not compaction. The existing predecessor
obligation must be represented completely or formally discharged. The previous
state also remains needed during an in-flight transaction even when completed
history is configured current-only.

### Undo and compatibility scope

Undoing a policy change can restore broader retention for future operations.
It cannot recreate collected old artifacts, pre-takeover data or exact realized
states merely by increasing a limit. Migration notes must make that irreversible
consequence clear before optional history is retired.

No schema/SDK change is assumed by this RFC. If acceptance changes an authored
contract, update schema, Rust admission and TypeScript emission together under
the existing IR policy. A local-state format or policy change still requires
versioned readers and upgrade fixtures even when the authored IR stays the same.

The accepted architecture, ownership-lineage, deploy-journal, path-centric
transaction, workspace-only and verified-foundation RFCs remain authoritative.
On acceptance, amend only the specifically changed history/undo sections and
link that decision in both directions. This draft does not supersede any of
those complete records.

## Alternatives

### Keep current behaviour and improve discoverability

Document `keep_generations`, expose why objects are retained, and fix the repair
and stale-root problems independently. This has the lowest migration cost and
may be sufficient. Evidence that users rarely use historic rollback and still
pay substantial retained-artifact costs supports a smaller default; evidence
that exact multi-step rollback is frequently used supports bounded history.

### Let Git replace all local deployment state

This cannot preserve the current ownership and recovery contract. A source
commit does not identify the last managed write at a destination, the original
takeover object, a partly committed write sequence or a running consumer's
libraries. It is a possible different product only if those behaviours are
deliberately removed, rather than silently weakened.

### Support only direct symlinks into a mutable checkout

This would reduce captured output and copy/template/block responsibilities.
Changes in the checkout could become immediately visible, and Git would cover
more of the user experience. It would also change immutability, isolation,
ownership, multi-file transaction and rollback semantics. A simple link manager
could legitimately choose that contract; this RFC does not treat it as an
implementation detail of existing guarantees.

### Keep immutable current plus an unconditional previous record

This is a reasonable small undo product, but it is not free or automatically
the user's choice. It retains old dependency closures and requires precise
semantics after undo, partial-profile apply and a satisfied apply. It remains
one of the explicit options above.

### Rewrite persisted state into a new database

A database could change indexing and atomic-update mechanics, but does not
remove ownership, root-completeness or crash-recovery obligations. There is no
measured justification for that rewrite here. Use the existing proved protocol
and wire format unless the selected policy demonstrates a concrete obstruction.

## Evidence and rollout

[#457](https://github.com/gripsack-dev/gripsack/issues/457) tracks this design and
its owner decisions. [#438](https://github.com/gripsack-dev/gripsack/issues/438)
retains the concrete generation/repair report; reconcile its proposed outcome
with the chosen policy rather than closing it because this draft exists.
Project/process-root cleanup remains related to
[#436](https://github.com/gripsack-dev/gripsack/issues/436), and cache/performance
work remains in [#454](https://github.com/gripsack-dev/gripsack/issues/454).

1. **Decide and measure.** Inventory current required versus optional roots in
   representative personal and project fixtures. Record their storage cost and
   the practical need for exact undo. Agree the policy and compatibility text.
   This is diagnosis/design, not authority to collect the user's live store.
2. **Specify and prove.** Map every changed decision to the obligation table.
   Reuse existing kernel claims; implement/extract/prove only genuinely new
   policy or compaction decisions before integrating their effects. Retain
   progress witnesses and targeted failing mutants.
3. **Integrate the smallest change.** Prefer a documented default/UI policy over
   a new store format. Preserve live and predecessor roots. Add compaction only
   if a separately specified requirement makes it necessary.
4. **Exercise real boundaries.** Run released-state upgrade fixtures for each
   supported policy, edited destinations, original file modes, missing/corrupt
   records, migration chains, repeated recovery, process lifetime and interrupted
   collection. Include a retained external-consumer case if that capability is
   still supported.
5. **Qualify and document.** Run the required gates on the exact implementation
   source. Update affected RFC sections, user docs, migration notes and the
   guarantee boundary. Report optional history retained, required exceptions
   and any unsupported undo operation clearly.

The finish line is a small, understood installed-state contract with a selected
history policy, proved collection/migration decisions and demonstrated upgrade
behaviour. It is not an arbitrary record-count target. No benchmark, proof run,
runtime fixture or migration has been executed for this draft; its evidence is
source inspection at the pinned revision.

## Unresolved questions

| Owner decision | Consequence |
|---|---|
| Current-only, current plus previous, or bounded optional history? | Determines the user-facing undo contract and which completed states are optional roots. |
| If previous is kept, what follows an explicit undo? | Undo/redo toggle, previous successful apply and strictly older history are different policies; define selection by meaning, not adjacent number. |
| Preserve the existing default for upgraded users, or offer an explicit migration? | Controls when existing optional history may become collectible. No silent deletion on upgrade. |
| Explicit GC or automatic cleanup after a defined safe point? | Affects responsiveness, observability and when optional old artifacts disappear. Automatic cleanup must not extend apply unpredictably. |
| Which takeover/restore and exact undo operations remain in the smaller product? | Original priors and target closures can be retired only when their corresponding accepted obligations end. |
| Is any required predecessor chain a measured obstacle? | Determines whether proved compaction is needed at all; the initial policy may retain such chains with a reason. |

## Decision log

- **2026-12-03:** Owner requested RFCs/issues exploring a smaller environment
  manager, including whether Git-tracked dotfiles remove the need for
  generations. This draft separates source history from installed-state
  evidence and records alternatives. No history policy, destructive migration,
  replacement wire format or reduction in ownership/recovery guarantees is
  accepted by this document. Proof obligations precede implementation.

## Pinned source references

- **S1 — Installed ownership and retained deployment state:**
  [`generations.rs:37–85`](https://github.com/gripsack-dev/gripsack/blob/c005e52ef26642fae8b5289609fffca5291b7ea7/crates/gripsack-host/src/store/generations.rs#L37-L85)
  and [`134–184`](https://github.com/gripsack-dev/gripsack/blob/c005e52ef26642fae8b5289609fffca5291b7ea7/crates/gripsack-host/src/store/generations.rs#L134-L184).
- **S2 — Transaction evidence and commit authority:**
  [`journal/mod.rs:1–23`](https://github.com/gripsack-dev/gripsack/blob/c005e52ef26642fae8b5289609fffca5291b7ea7/crates/gripsack-host/src/store/journal/mod.rs#L1-L23),
  [`journal/marker.rs:87–135`](https://github.com/gripsack-dev/gripsack/blob/c005e52ef26642fae8b5289609fffca5291b7ea7/crates/gripsack-host/src/store/journal/marker.rs#L87-L135),
  [`generations/current.rs:90–124`](https://github.com/gripsack-dev/gripsack/blob/c005e52ef26642fae8b5289609fffca5291b7ea7/crates/gripsack-host/src/store/generations/current.rs#L90-L124).
- **S3 — Existing bounded-history input and semantics:**
  [`commands/gc.rs:88–116`](https://github.com/gripsack-dev/gripsack/blob/c005e52ef26642fae8b5289609fffca5291b7ea7/crates/gripsack/src/commands/gc.rs#L88-L116),
  [`retention.rs:70–92`](https://github.com/gripsack-dev/gripsack/blob/c005e52ef26642fae8b5289609fffca5291b7ea7/crates/gripsack-kernel/src/retention.rs#L70-L92).
- **S4 — Independent project selections and live invocations:**
  [`consumer/mod.rs:116–145`](https://github.com/gripsack-dev/gripsack/blob/c005e52ef26642fae8b5289609fffca5291b7ea7/crates/gripsack-exec/src/workspace/consumer/mod.rs#L116-L145),
  [`roots.rs:317–371`](https://github.com/gripsack-dev/gripsack/blob/c005e52ef26642fae8b5289609fffca5291b7ea7/crates/gripsack-exec/src/workspace/roots.rs#L317-L371).
- **S5 — Required predecessors and root inventory:**
  [`gc.rs:170–218`](https://github.com/gripsack-dev/gripsack/blob/c005e52ef26642fae8b5289609fffca5291b7ea7/crates/gripsack-exec/src/gc.rs#L170-L218),
  [`gc::fate`](https://github.com/gripsack-dev/gripsack/blob/c005e52ef26642fae8b5289609fffca5291b7ea7/crates/gripsack-kernel/src/gc.rs#L197-L205),
  [`migration_recovery_roots_close_transitively_outside_the_keep_window`](https://github.com/gripsack-dev/gripsack/blob/c005e52ef26642fae8b5289609fffca5291b7ea7/crates/gripsack-exec/src/gc/directory_roots.rs#L118-L138).
- **S6 — Existing required claims and audit boundary:**
  [`proofs/Audit.lean`](https://github.com/gripsack-dev/gripsack/blob/c005e52ef26642fae8b5289609fffca5291b7ea7/proofs/Audit.lean),
  [`proofs/Kernel/Retention.lean`](https://github.com/gripsack-dev/gripsack/blob/c005e52ef26642fae8b5289609fffca5291b7ea7/proofs/Kernel/Retention.lean),
  [`proofs/Kernel/Gc.lean`](https://github.com/gripsack-dev/gripsack/blob/c005e52ef26642fae8b5289609fffca5291b7ea7/proofs/Kernel/Gc.lean).
- **S7 — External activation outcomes are not configuration rollback:**
  [`activation.rs:1–6,30–32`](https://github.com/gripsack-dev/gripsack/blob/c005e52ef26642fae8b5289609fffca5291b7ea7/crates/gripsack-host/src/store/activation.rs#L1-L32).
