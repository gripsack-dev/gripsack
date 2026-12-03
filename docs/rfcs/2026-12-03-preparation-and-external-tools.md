---
rfc: "2026-12-03-preparation-and-external-tools"
title: "Separate preparation from launch and external tool ownership"
status: draft
implementation: not-started
authors:
  - ChatGPT
created: 2026-12-03
updated: 2026-12-03
issue: https://github.com/gripsack-dev/gripsack/issues/458
milestone: null
supersedes: []
superseded_by: []
blocked_on:
  - "Owner decision: prepared-launch defaults and compatibility for existing run/apply commands"
  - "Owner decision: retain the finite task DAG or retire it in favor of external runners"
  - "https://github.com/gripsack-dev/gripsack/issues/326"
  - "https://github.com/gripsack-dev/gripsack/issues/448"
---

# RFC: Separate preparation from launch and external tool ownership

## Summary and motivation

Prepare an environment once, then use it through an explicit launch contract.
Preparation may acquire missing native inputs or ask a named external manager to
synchronize its own environment. Prepared launch does neither. It admits the
selected prepared environment, acquires the required lifetime protection, and
starts the requested command. A missing or stale preparation produces an
actionable diagnostic instead of an implicit solve, lockfile edit, or install.

This proposal supports the [environment and deployment direction](2026-12-03-environments-and-owned-deployment.md)
and [incremental preparation work](2026-12-03-incremental-preparation-and-reuse.md).
It does not add a second dependency graph or cache engine. Selected closure and
semantic package identities already exist; the incremental RFC owns their reuse
and evidence policy. This RFC specifies effects, environment ownership, launch
binding, and the lifetime of the objects exposed to consumers.

The distinction matters because current [run/shell](../../crates/gripsack/src/commands/run.rs)
evaluates and realizes before launch. The current
[consumer](../../crates/gripsack-exec/src/workspace/consumer/mod.rs) already keeps
project selections separate from personal profile generations and holds a
lifecycle session across realization and root registration. This is the
foundation to extend, not a missing subsystem to recreate.

This is a **draft**, not authorization to implement the new semantics. It makes
no release commitment and does not supersede a whole earlier RFC.

### Decisions already made and decisions still proposed

| Scope | Status respected by this RFC |
|---|---|
| Generated Compose configuration instead of the custom Engine lifecycle | Accepted outcome in [#324](https://github.com/gripsack-dev/gripsack/issues/324); implementation and migration remain. |
| Generated systemd units with a smaller retained execution boundary | Accepted outcome in [#450](https://github.com/gripsack-dev/gripsack/issues/450). That issue explicitly keeps ordinary finite tasks. |
| Native package acquisition, Conda, and narrow frozen Pixi interoperability | Preserved by the dated 2026-12-03 scope in [#323](https://github.com/gripsack-dev/gripsack/issues/323), amending the historical broader cut list in [front door, step 5](2026-11-09-front-door.md#step-5-cut-the-second-products-cut-m-total). |
| Strict separation of preparation and prepared launch; optional external environment adapters | Proposed here. |
| Retirement of the general task DAG | A further owner decision proposed here; not implied by #324, #450, or their labels. |
| Native shell export lifetime and host-program identity on replay | Open decisions in [#326](https://github.com/gripsack-dev/gripsack/issues/326), [#402](https://github.com/gripsack-dev/gripsack/issues/402), and [#448](https://github.com/gripsack-dev/gripsack/issues/448). |

BuildKit workers, source recipes, and image production do not return. External
tools may have their own build behavior, but invoking them does not make that
behavior a Gripsack native build backend. Maintainer Docker/BuildKit compilation
and qualification remain outside this user-runtime proposal.

## Proof obligations

**Obligations and contract first; pure production decisions and Lean proofs
second; effectful integration and migration third.** New behavior must not be
wired into execution before its new ring 0/ring 1 decisions are proved over the
Aeneas translation of the shipped Rust. A handwritten model, successful
examples, an assumed conclusion, or `sorry` cannot discharge these obligations.

The names below identify proposed production entry points and theorem families;
they are not claims that these functions or proofs already exist. Keep the
smallest decisions in the kernel and reuse existing claims where their premises
actually match. In particular, existing
[retention decisions](../../crates/gripsack-kernel/src/retention.rs),
[GC protocol](../../crates/gripsack-kernel/src/gc.rs), and
[publication decisions](../../crates/gripsack-kernel/src/publication.rs) remain
the owners of their established invariants.

| Decision or protocol | Inputs and result | Required theorem over its production translation | Calibration mutant |
|---|---|---|---|
| `preparation::permit_effect` | Operation mode, ownership mode, requested Gripsack effect → permit/refuse | A prepared launch/export cannot obtain resolver, lock-update, native-materialization, or external-sync authority. A planning mode cannot obtain workload-start or deployment authority. | Grant synchronize permission to prepared launch, or make a read-only plan authorize a workload start. |
| `preparation::admit_launch` | Selected closure identity, prepared record, command binding, relevant host facts, required evidence capabilities → admitted launch/refusal | Admission implies equality of the required selected identities and sufficient current evidence. It cannot reuse a receipt for a different interpreter, environment, worktree selection, or authority class. | Omit lock/manifest, interpreter, capability, or context comparison. |
| `preparation::admit_owner` | Declared owner, prefix identity, preparation record kind → native/external/refusal | An externally owned mutable prefix cannot satisfy a native immutable-output claim. Conflicting owners of one writable environment within the admitted declarations are rejected. | Treat an external readiness observation as a native receipt, or allow both owners for one prefix. |
| Selected-closure boundary | Admitted manifest, selected output, dependency relation → required closure | Launch authority and native retention cover every required reachable dependency, including executable/interpreter/library contributions. Unselected outputs cannot grant preparation/launch authority. Reuse the incremental RFC's production decision and theorem; do not duplicate its traversal. | Drop a transitive interpreter dependency, or include an unselected preparation action. |
| `preparation::handoff_step` | Durable root state, pending launch/exposure, admitted process/manager observation → next state and permitted action | Every authorized exposure has a previously established root; replacement establishes the new root before retiring the old one; unknown completion cannot authorize release. A root change is scoped to its owner/context. | Spawn before root durability, retire the old root before the new one is durable, or treat timeout as completion. |
| Generated-artifact migration decision | Admitted previous ownership, generated bytes, manager observations, retained readers/roots → actions | Migration acts only on owned resources, preserves required readers and roots, and does not authorize container-volume deletion or file deletion after ownership is lost. | Adopt a foreign unit/project, drop an uncertain invocation root, or delete a volume during ordinary teardown. |

Add new claims to the existing required-claim and axiom audit, with mutants that
break their stated property. Keep translation drift checking and the proof gate
green on the exact changed source. Admission also needs a positive, well-formed
case that must succeed; refusing every request cannot satisfy the specification.
Deleting an obsolete adapter does not require
inventing a theorem; it does require identifying which existing behavior and
claims remain, move, or end.

### Host assumptions and limits of the claims

The kernel proves which actions Gripsack authorizes from admitted observations.
It does not prove an ecosystem CLI, a package's activation script, systemd,
Compose, the OS, or an arbitrary launched command.

The host contract must state and test filesystem durability/rename ordering,
exclusive lifecycle coordination, bounded record decoding, executable selection,
process-handle ownership, prefix/path alias detection, and the meaning of
completion observations. Declared ownership does not prevent an unrelated
external program from modifying a mutable prefix. Digest
equality relies on the registered hash assumption. Warm reuse relies on the
integrity and mutation assumptions selected by the incremental RFC; a
content-addressed pathname alone does not establish unmodified bytes.

An external manager's documented flags are a versioned host assumption verified
by integration tests. Gripsack's effect restriction applies to its own
preparation machinery. A user-requested command can still write its checkout,
use the network, or invoke a package manager itself. Prepared launch is not a
new process sandbox or a promise that the user's program has no side effects.

## Observable behavior and effect contract

Command spellings are illustrative until the owner settles the CLI. The modes
below are the contract even if several are exposed through one command. A
compatibility command that deliberately combines prepare and launch must name
that mode and carry its broader authority; it cannot advertise prepared-launch
semantics.

The matrix concerns package preparation, project workloads, and deployment.
Existing sandboxed frontend evaluation and explicitly admitted probe semantics
keep their own capabilities; restricting workload startup does not prohibit the
provisioned evaluator process or silently remove host-fact admission.

| Operation | Resolution and lock mutation | Environment/store effects | User command or manager effects | Personal deployment |
|---|---|---|---|---|
| Inspect/plan | Read admitted inputs; report unresolved requirements. No resolution or lock writes. | Bounded reads and permitted existing evidence lookup. | No user commands, external activation, service starts, or shell hooks. | None. |
| Update | Explicitly resolve and update the lock owned by the selected manager. | Only acquisition/metadata effects required by that update; no implicit environment synchronization. | A specified external lock action is allowed only in external mode. | None. |
| Native prepare | Consume frozen admitted lock inputs; do not re-solve or edit locks. | Acquire missing inputs, realize the selected native closure, perform required admission, publish preparation evidence and durable roots. | Required existing native validation/materialization effects only; no project task, service start, or profile activation hook. | None. |
| External prepare | Validate the external manifest/lock using the chosen manager's strict mode; refuse a stale lock. | Explicitly permit that manager's synchronization of its own prefix and caches. | External installation/activation/build effects are disclosed and governed by the external mode. | None. |
| Prepared launch | No resolve, lock write, install, implicit repair, or synchronization. | Admit the current prepared record; register a process lease and any bounded launch projection. | Start exactly the requested admitted command. External activation, when selected, is an explicit external effect. | None. |
| Native shell export | No resolve, install, sync, or activation-script execution. | Read an admitted environment and establish its accepted exposure lifetime before emitting paths. | Export data only; refuse until a supported lifetime policy is available. | None. |
| Deploy prepared profile | No dependency solve or external synchronization. | Reuse prepared native dependencies and perform required pre-write validation. | Existing declared checks/hooks retain their exact authorization and failure semantics; generating unit/Compose files does not start their workloads. | Existing ownership, journal, publication, activation, and recovery protocol. |
| Explicit audit/repair | Audit does not resolve or update locks; a separately authorized repair uses frozen inputs. | Audit payload/receipt integrity; repair only under its existing ownership contract. | No opportunistic project command or external synchronization. | No incidental profile activation. |

Diagnostic examples:

    environment dev is not prepared for this selection
    next: grip prepare dev

    prepared environment dev uses an older pixi.lock
    next: review the lock change, then grip prepare dev

    external environment .venv is missing
    next: run the declared uv preparation action

    native shell export has no supported lifetime protection
    next: grip shell --prepared dev

Messages must name the failed binding or missing capability rather than calling
every failure a cache miss. Preserve existing public exit conventions; the
implementation RFC/CLI change must specify any new stable diagnostic codes.
Prepared launch must never fix these failures by silently calling update.

### Worked native project and personal flows

Illustrative new prepared-mode spellings:

    # The environment declaration belongs to the dotfiles repository:
    grip prepare cpp --repo ~/dotfiles
    # Commands operate on a separate live project:
    grip run --prepared --repo ~/dotfiles --env cpp --cwd ~/workspace/cpp/leetcode -- c++ --version
    grip shell --prepared cpp --repo ~/dotfiles --cwd ~/workspace/cpp/leetcode

The selected native closure becomes rooted preparation once. Each command or
supervised shell obtains its own lifetime protection. Preparing a different
toolchain for another worktree can share unchanged native objects, but cannot
replace the first worktree's selection or release an older running shell.

For a home profile, the conceptual sequence is `prepare personal`, inspect its
deployment plan, then `apply --prepared personal`. Preparation does not write
home destinations; deployment does not synchronize a project-owned `.venv`.
An ordinary dotfile edit invalidates the relevant desired deployment fragment,
not an independent project environment. The incremental RFC specifies which
admission evidence remains reusable and which live drift checks still run.

## Design and boundaries

### Two environment ownership modes

| Property | Retained native environment | Externally owned environment |
|---|---|---|
| Prefix writer | Gripsack's admitted native materializer. Published outputs obey the native mutation contract. | One named ecosystem manager, such as Pixi or uv. The prefix remains mutable. |
| Dependency authority | Frozen admitted source/lock records and the selected native closure. | The ecosystem manifest and its own lockfile. |
| Prepared record | Versioned native identity/evidence satisfying the selected reuse policy. | Versioned observation of a successful external preparation, input identities, manager identity, and prefix location. |
| Meaning of launch | Launch from admitted retained outputs under required host assumptions. | Use the manager-owned environment as currently present, without implicit synchronization. |
| Rollback | Preserve the supported native generation/deployment semantics. | Restoring Gripsack configuration does not restore external prefix contents, caches, databases, or process state. |
| GC ownership | Gripsack owns its objects and retains every referenced native root. | The external manager owns its prefix/cache cleanup; any Gripsack objects it references still require explicit roots. |

A native receipt and an external observation must be different admitted types,
not one record with an advisory label. A successful external preparation and an
unchanged lockfile do not prove that nobody later changed the prefix. The
external launch diagnostic/status must preserve that distinction. Basic
existence and binding checks are useful, but must not be presented as a complete
installed-tree audit.

There is one writer for each environment and one owner for each lockfile.
An imported frozen Pixi lock is an input to native preparation, not a second
mutable `.pixi/envs` directory managed by Gripsack. An external Pixi environment
continues to use Pixi's own lock and prefix. Do not make a second resolver graph
by translating every ecosystem dependency into Gripsack-owned mutable state.
Hashing an external lock as an input reference is permitted; duplicating its
resolution authority is not.

Do not automatically fall back from native mode to external mode after
admission refuses a package. That would silently widen effects and weaken the
meaning of the prepared output.

### Preparation and launch identities

Keep three identities distinct:

1. **Native object identity:** existing semantic per-node package/output keys
   and their transitive dependencies, owned by the incremental RFC.
2. **Prepared selection identity:** ownership mode, selected environment and
   closure, relevant manifest/lock inputs, environment/command contributions,
   preparation policy/schema version, and relevant platform/host requirements.
3. **Launch binding:** the prepared identity plus selected executable,
   interpreter, fixed arguments, requested argv, effective working directory,
   environment overlay policy, and the capabilities this invocation receives.

The preparation record is not keyed by arbitrary later command arguments.
Arguments belong to each launch request and are passed as exact argv, including
empty and spaced values. A new invocation does not require rematerializing an
unchanged environment. The live working directory and external host programs
remain explicit dynamic inputs; a prepared environment does not make arbitrary
project command results deterministic or cacheable.

Context separates identity from storage deduplication. Two worktrees may share
immutable native objects while retaining different selected-environment roots.
Use the existing canonical repository/worktree identity as the baseline, with
the selected environment and any cross-repository reference bound separately.
Never identify a worktree solely by remote URL or branch name. Moving or deleting
a checkout requires explicit root reconciliation; it must not silently retarget
another worktree's selection.

The environment's owner repository and the launched command's working directory
are distinct. The existing use case in
[#326](https://github.com/gripsack-dev/gripsack/issues/326#issuecomment-7245700918)
selects a C++ environment from a dotfiles repository for commands in a separate
project. Preserve the caller's cwd unless the user explicitly selects another.
Any marker that requests an environment from another repository must identify
that authority; entering a directory is not authorization to update its lock or
prepare it.

### Root handoff and process launch

Reuse the existing held lifecycle session,
[project/output roots](../../crates/gripsack-exec/src/workspace/roots.rs),
and [common process invocation](../../crates/gripsack-host/src/process/invocation.rs).
Do not introduce a separate preparation database with independent GC rules.
The [minimal-state RFC](2026-12-03-minimal-deployment-state.md) owns the distinction
between mandatory current-state evidence/roots and optional deployment history.

The protocol must establish these orders:

1. Admit the selected closure and relevant evidence while its inputs are protected.
2. Finish preparation and establish a durable selection/output root before
   exposing its prepared record as usable.
3. Under the lifecycle session, admit a launch and durably register its process
   root before releasing the session and starting the process.
4. Keep an older process root when a new selection replaces the project root.
5. Release an invocation root only from the admitted terminal/reconciliation
   path. A timeout, lost supervisor, or uncertain cleanup keeps its roots.

This sequence describes authorization ordering, not proof of physical process
termination. Existing project, enabled-unit, deployment, or other process roots
may keep the same objects after one invocation root is released.

### Narrow external invocation

An adapter is a finite contract, not a plugin marketplace: supported manager
version/capabilities, selected project and prefix, explicit update/prepare/launch
argv, environment inheritance policy, declared external effects, and bounded
results/diagnostics. Select the manager executable deliberately. A host-resolved
manager is a host assumption; an executable retained by Gripsack also needs its
native roots. Never put credentials in IR, reusable preparation identity
payloads, or logs; existing launch adapters own credential handoff.

The manager owns its tasks and dependency syntax. Gripsack can run `just test`,
`make test`, or a selected ecosystem task inside an environment without parsing
the recipe graph and reproducing it in IR. Exact argv invocation remains useful
even if the general Gripsack task DAG retires.

Primary documentation checked on 2026-12-03 establishes the following distinctions:

| Tool operation | Relevant behavior | Adapter consequence |
|---|---|---|
| `uv run` | Locks and synchronizes by default. `--no-sync` avoids synchronization and implies frozen lock behavior. | A prepared project launch may use the tested no-sync mode; it cannot rely on the default. |
| `uv sync --locked` | Refuses an outdated lock instead of updating it while synchronizing. | Suitable candidate for an explicit external prepare action, subject to selected version and installation effects. |
| `pixi run --locked` | Checks manifest/lock compatibility, then may install. | Strict lock handling alone does not make launch preparation-free. |
| `pixi run --as-is` | Combines no-install and frozen modes. No-install alone may still update the lock; frozen alone may still install. | Candidate for launching an already externally prepared environment; freshness must be checked separately. |
| `pixi shell-hook` / direnv `layout pixi` | Activation can run activation scripts; the documented direnv layout installs when needed. | This is external activation, not the native data-only export contract. |

See [uv locking/syncing][uv-sync], [uv run CLI][uv-cli],
[Pixi run][pixi-run], [Pixi locks][pixi-lock], and
[Pixi/direnv integration][pixi-direnv]. These are behavioral assumptions to test
against a supported executable version, not proofs derived from flag names.
Offline flags constrain the manager's networking; they do not sandbox the
command the user subsequently runs.

Illustrative Python adapter subprocess actions, with a selected locally
available Python and uv executable. These are actions the explicit modes may
invoke; running a tool manually does not create a Gripsack preparation record:

    # Explicit project update, owned by uv:
    uv lock
    # Explicit preparation; the adapter records the selected inputs:
    uv sync --locked
    # Prepared external launch, after Gripsack's binding checks:
    uv run --no-sync --offline -- python -c 'print("ready")'

The adapter must test and refuse missing-runtime cases without allowing an
automatic download/install fallback. A direct invocation of an already selected
environment executable is an alternative when it avoids unnecessary manager
behavior. Neither path proves that a mutable `.venv` still matches its lock.

For Pixi, explicit `pixi install --locked` preparation followed by
`pixi run --as-is --executable -- python -V` illustrates direct command execution.
Omit executable-only mode only when the user intentionally selects a Pixi task;
Pixi then owns that task's graph. Gripsack does not mirror it.

### Frozen native interoperability and activation limits

Keep the existing narrow `pixi.fromLock` and native Conda path under #323.
Frozen native preparation continues through the admitted original
archives/wheels, pinned helper, receipt, and native consumer boundaries. An
external environment adapter is an alternative for a different ownership/effect
choice, not a replacement silently imposed on existing native imports.

[#405](https://github.com/gripsack-dev/gripsack/issues/405) is partly implemented:
the deterministic export-only activation subset shipped in 0.59. Remaining
post-link/pre-unlink or out-of-subset script execution has an unresolved authority
decision. This RFC does not authorize arbitrary publisher scripts, silently skip
them, or claim that an external manager is hermetic. A refusal should identify
the offending package/script and offer an explicit external-mode tradeoff where
supported. Recipe-source files mistaken for executable hooks are a separate
admission bug, not justification to broaden execution authority.

### Interpreter identity

Retain exact interpreter selection in plans and launch bindings.
[#322](https://github.com/gripsack-dev/gripsack/issues/322) is not wholly pending:
the `sh` authoring API shipped in core 0.63 through #444, lowering to an IR10
`/bin/sh -e -u -c` invocation. IR11 command/source-map work and broader syntax
coverage remain. Existing pinned interpreter authoring also remains available.

Do not resolve [#448](https://github.com/gripsack-dev/gripsack/issues/448) by
silently weakening retained host-program identity from bytes to a pathname.
A distribution update can invalidate the current host-interpreter binding.
Report that mismatch and require the policy's explicit preparation/review action
until the owner accepts a different host-program contract. Native retained
interpreter identity and host-path identity are separate claims.

## Shell export and direnv

Deliver supervised prepared shells first. They can reuse the existing process
lease contract; shell startup files and interactive commands remain normal host
execution, not sandboxed evaluation.

Native direct export needs a separate lifetime contract before it ships.
The short-lived `grip env` subprocess cannot keep objects alive merely by
printing PATH entries. A parent shell, a background process, and a nested shell
may continue using the old environment after that subprocess exits, after
directory leave, or after the selection changes.

The acceptable options to decide in #326/#402 are:

| Option | Consequence |
|---|---|
| Supervised shell/session with lifetime handles | Reuse established process roots and test descendant behavior under the stated process assumptions. Recommended initial supported path. |
| Explicit durable activation pins | Establish the pin before emitting environment bytes; retain old identities across refresh. Conservative pins can remain until safe reconciliation. Cleanup UX and the evidence permitting release need owner acceptance. |
| Raw paths with PID checks, TTL, or release-on-directory-leave | Insufficient as a safety argument. These observations do not establish that descendants stopped using the closure. Do not implement them as automatic proof of releasability. |

This draft does **not** pick a reclaim policy for persistent activation pins.
If the supported lifetime mechanism cannot protect a requested export, refuse
before emitting a usable native path and offer the supervised shell. Wrappers
alone do not solve this if environment variables or child commands can expose
raw store paths outside the wrapper.

The export contract must preserve unset versus empty variables and restore the
previous environment on leave. Serialize supported shells deliberately and
test quoting and hostile values; do not interpolate untrusted strings into
executable shell text. Start with Linux/WSL x86_64 and the actually qualified
shells; this RFC does not expand platform support.

Direnv is an optional consumer of the accepted export interface. Let it handle
directory entry/exit and its own authorization. A cross-repository environment
reference must retain both the source selection identity and the activating
worktree/context identity. Refresh establishes the new native protection before
retiring any old protection. No shell prompt runs update, native prepare, or an
external sync through the native adapter. An explicitly selected external Pixi
activation is labeled as such and follows its different effects and lifetime.

## Tasks, systemd, and Compose

### General task DAG: a new decision

The recommendation is to keep finite argv/check invocation and move general
project recipe graphs to the project's existing runner. The alternatives are:

1. Keep the existing finite task DAG while making its environment preparation
   explicit. This preserves #450's currently accepted scope.
2. Retire only scheduling-specific machinery as already accepted and leave
   general task retirement for a later decision.
3. Retire the general DAG in a separately accepted breaking change, migrate each
   user-visible behavior to an external runner or explicitly remove it, and
   preserve common safe invocation and deployment checks.

Option 3 is proposed, not selected. A minimal named-command convenience can be
retained only if it does not recreate dependencies, readiness, locks, retries,
reports, and scheduling under a different name.

Initial caller inventory at c005e52:

| Existing responsibility/caller | Required disposition before deletion |
|---|---|
| `commands/run/task_cli.rs`, `run_task`, `plan_task` | Preserve until the owner accepts replacement CLI and task behavior. Exact argv launch can survive independently. |
| `consumer/task_graph.rs`, task policies, locks, and reports | Inventory dependencies, prerequisites, postconditions, busy policy, exit behavior, and inspection. Explicitly delegate or retire each; do not lose them by renaming a command. |
| `schedules/capture.rs` → `capture_programs` | Replace only after an exact retained executable/interpreter/environment closure can be generated and rooted. |
| `schedules/dispatch.rs` → `run_captured` | Keep retained revision readers and the ability to admit/finish/reconcile old invocations during migration. |
| Common `Invocation` and native consumer admission | Retain. Their process selection, resource handling, and leases are not task-DAG features. |
| File checks, pre-write syntax checks, and activation hooks | Preserve their current contract. They do not disappear when project recipes move to Just/Make/Pixi. |

### Generated systemd units

Follow #450: generate inspectable user service/timer files that name a retained
executable or small launcher, exact environment, cwd, and explicit calendar,
overlap, timeout, and failure policy. Systemd owns timer firing, supervision,
status, and logs. Gripsack owns generated-file lifecycle and any referenced
store closure. No workspace re-evaluation or package synchronization occurs
on each timer trigger.

Worked flow: prepare the job's native environment; generate and plan its unit
bytes; deploy the files with profile ownership; explicitly request manager
registration/activation; retain the enabled unit's closure; acquire an
invocation root for each admitted launch. On replacement, preserve the old
revision's roots while old invocations or manager outcomes remain uncertain.
Systemd does not make those objects GC-safe by knowing the pathname.

Use the common retained launcher where a per-invocation process lease is needed,
not a second scheduling dispatcher or ledger. A direct executable unit can
instead retain its complete unit root until the chosen manager/consumer
protocol establishes that all uses have ended. That variant must discharge the
same handoff obligation before it replaces the existing machinery.

Specify the external semantics rather than inventing exactly-once execution:
systemd documents that a timer firing while its service is active does not
spawn another instance, and `Persistent=` affects missed calendar activations.
Use [the timer reference][systemd-timer] and real-manager tests for the chosen
policy. Manager unavailability is an explicit failure/reconciliation state,
not a reason to create a Gripsack daemon.

### Generated Compose projects

Follow #324: generate digest-pinned image references, loopback published ports,
explicit environment/secret references, and stable project/file identity.
Deploying or rolling back the Compose file does not start, stop, or
transactionally roll back containers or databases. Explicit up/down invokes
Compose; it owns runtime lifecycle and readiness.

Worked flow: deploy a generated `compose.yaml`; explicitly invoke its selected
project with `up --no-build --wait` and a stated pull policy; inspect results;
later request down without volume removal. A running old configuration remains
an external observation, not evidence that configuration rollback reversed it.
Any native bind-mounted or invoked Gripsack payload keeps its own explicit
roots; a generated file alone is insufficient.

Before deleting the current Engine adapter, inventory owned resources, verify
handoff or deliberate shutdown, and retain readers and cleanup authority for
remaining records. Test historical service-name churn and record bounds.
Do not adopt foreign projects or remove volumes incidentally. See
[Compose up][compose-up] and [down][compose-down]; named persistent storage and
explicit removal policy are part of the adapter contract.

## Compatibility, migration, and reversibility

The proposed prepared modes are new behavior, not a claim about core 0.63.
Existing commands that realize on demand must either remain explicitly named
compatibility modes or change through an accepted CLI migration. Settle the
default in the owner decision; do not silently make launch synchronize an
external prefix to preserve an old convenience.

Version the new prepared records and owner modes. A breaking authoring contract
updates schema, Rust admission, and the TypeScript emitter together. The
[static frontend candidate](2026-12-03-static-frontend-candidates.md) must lower
to the same admitted ownership/effect meanings; this RFC does not select a
frontend or introduce a second runtime representation.

Retiring authoring never deletes the readers, roots, receipts, and recovery
paths needed by existing generations, imported native objects, registered units,
or active/uncertain consumers. Unsupported new writes and required historical
reads are different capabilities. Keep migration records bounded and
write/read-compatible through the handoff. Remove old executable entry points
only after they can no longer be invoked by retained state, or retain a narrow
versioned compatibility entry point until that state is explicitly retired.

Do not automatically rewrite Justfiles, Makefiles, external lockfiles, or service
state during migration. Offer explicit mappings/refusals for unsupported task
semantics. Config rollback never promises reversal of an external command's
effects. Existing post-activation hook failure remains degraded/recoverable
according to its contract, with no automatic rollback.

The external-adapter choice is reversible because the project keeps its native
manifest, lockfile, and manager. Moving between external and native modes is
an explicit fresh preparation and ownership transition, never adoption of a
mutable prefix as immutable solely by changing its label.

## Evidence and rollout

This document is design work only. It runs no implementation gates and claims
no feature completion. Implement in independently safe steps after acceptance:

1. Extract and prove operation/effect, owner-mode, launch-binding, and handoff
   decisions. Reuse the selected-closure and evidence rules from #454.
2. Add native prepare/prepared-launch using existing realization, admission,
   roots, and process invocation. Preserve old-command compatibility until its
   migration decision is accepted.
3. Qualify one concrete external manager needed by the owner's workflow before
   adding another. Do not implement an adapter catalogue.
4. Deliver supervised prepared shells. Gate native direct export on the
   accepted lifetime/reclamation contract in #326/#402.
5. Implement accepted systemd/Compose simplifications with retained-state
   migration. A general task-DAG cut requires its further owner decision first.

| Observable claim | Meaningful validation |
|---|---|
| Prepared native launch does not re-prepare | Real binary fixture with preparation complete, network unavailable, resolver/materializer instrumented to fail if called, then several commands and changed command arguments. Check no lock/store materialization writes; bounded launch roots/projections remain allowed. |
| Freshness and capabilities are explicit | Change a selected lock, interpreter, relevant host fact, or required evidence capability. Launch refuses before subprocess start; an unrelated output edit follows #454's scoped reuse contract. |
| External launch does not silently sync | Test the supported uv/Pixi version with stale/missing inputs and a missing prefix; observe lock/prefix/network behavior and require the declared refusal. Distinguish successful as-is execution from proof of external-prefix integrity. |
| No publication-to-launch GC gap | Inject interruptions before/after root durability and selection replacement; interleave GC with an old live process. Unknown outcomes retain both required closures. |
| Worktrees remain independent | Prepare two worktrees and a cross-repository environment reference; refresh/delete one selection without changing the other's authority or live roots. Preserve caller cwd. |
| Shell lifetime is honest | Exercise nested/background consumers, directory leave, refresh, shell loss, and unsupported export. No TTL/PID shortcut permits early GC. |
| Native activation policy is preserved | Accepted deterministic activation exports still work; an out-of-subset script refuses or requires explicit external-mode selection. No silent script skipping. |
| Generated files and external lifecycle stay separate | Plan/deploy cause no workload startup; escaping and ownership cases use real emitted bytes. Run systemd/Compose integration cases for old live revisions, unavailable manager, rollback, foreign resources, and retained data volumes. |
| Retired state remains recoverable | Read representative old root/job/service records, including bounded-reader edge cases, through migration and cleanup. Deleting a parser before its last retained consumer must fail qualification. |

Measure warm launch and no-change preparation separately from cold installation.
Report preparation/admission/process-launch time and reused versus revalidated
work. Do not advertise a latency number until a representative owner workload
establishes it; performance acceptance is tracked in #454/#402, not by a second
benchmark framework here.

## Alternatives and unresolved owner decisions

Leaving run/shell as prepare-and-run is simplest for first use but permits
unpredictable preparation work at launch. Explicit prepared mode can coexist
with a clearly identified convenience mode; choose the default on observed
daily workflows.

Delegating every environment is smaller, but would discard the accepted native
frozen-import and retention contract. Keeping every environment native retains
stronger internal admission at the cost of owning ecosystem behavior and
refusals. The two-mode boundary permits a deliberate choice without claiming
that both modes provide identical guarantees.

Before acceptance, decide:

- Which existing CLI defaults change, and which explicitly combined operations
  remain for first-time convenience?
- Is the general finite task DAG retained, or is option 3's separately scoped
  retirement accepted? Which user task behaviors must migrate?
- Which one external manager/workflow merits the initial adapter, and what
  versions and effects are supported?
- What lifetime and release evidence make direct native shell export safe?
  Are conservative durable pins acceptable before automatic reclamation?
- How should host-path program identity behave after a distribution update
  (#448), without changing native retained identity?

The remaining #405 script-authority decision is not settled by accepting an
external mode. Native script execution requires its own accepted design.

## Decision log

- 2026-12-03 — Drafted under #458 at source c005e52. Records the accepted #324
  and #450 outcomes and the dated #323 native-interoperability amendment without
  claiming those implementations shipped. Prepared mode, external adapters,
  general task retirement, and direct shell-export policy remain proposals.

## Primary references

- [Current consumer and project/process roots](../../crates/gripsack-exec/src/workspace/consumer/mod.rs)
  and [root lifecycle](../../crates/gripsack-exec/src/workspace/roots.rs).
- [Retained environment projection](../../crates/gripsack-exec/src/workspace/consumer/launcher/profile.rs)
  and [process invocation](../../crates/gripsack-host/src/process/invocation.rs).
- [Verified foundation](2026-11-08-verified-foundation.md),
  [current native workspace contract](2026-10-27-workspace-only-product.md),
  and [pre-flip syntax validation](2026-12-02-shell-body-syntax-check.md).
- External references below were checked on 2026-12-03. Pin adapter support
  independently of these moving documentation URLs.

[uv-sync]: https://docs.astral.sh/uv/concepts/projects/sync/
[uv-cli]: https://docs.astral.sh/uv/reference/cli/#uv-run
[pixi-run]: https://pixi.prefix.dev/latest/reference/cli/pixi/run/
[pixi-lock]: https://pixi.prefix.dev/latest/workspace/lockfile/
[pixi-direnv]: https://pixi.prefix.dev/latest/integration/third_party/direnv/
[systemd-timer]: https://www.freedesktop.org/software/systemd/man/latest/systemd.timer.html
[compose-up]: https://docs.docker.com/reference/cli/docker/compose/up/
[compose-down]: https://docs.docker.com/reference/cli/docker/compose/down/
