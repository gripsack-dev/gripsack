# World charter: entities, actors, verbs and objectives

> **Accepted by the owner on 1 January 2027, as proposed.** The choices marked "proposed" below are in force. Where this document records evidence against a choice, that choice is expected to be revised when the first checks are run; a revision is proposed to the owner, never made by an agent.

This document says what exists in Gripsack's world, who can change it, what `grip` can do to it, and which properties its commands should have. It follows the method drafted in [tauten#293](https://github.com/tauten-dev/tauten/pull/293) (`docs/method/world-model-objectives.md`), and is part of [#958](https://github.com/gripsack-dev/gripsack/issues/958).

It is not a component spec and defines no claim. The axioms, the sort graph, the memory ledger and the task basis are in [model.md](model.md), and the reasons for them in the [model RFC](../rfcs/2026-12-31-model-and-completeness-basis.md). This document adds the objectives, the parameter of each one, and the evidence each one has today.

Read at `main`, `bdd7cb3f` (after 1.7.4). Line numbers are of that commit. "Test" means that the test exists; none was run for this draft.

## 1. Entities

Choice 1 is whether this table and those of sections 2 and 3 are the right world. Detail is in [model.md](model.md) (substrates, sorts, memories) and the component specs. "Prose only" means that a spec or an accepted RFC names the entity and no code has it.

| Entity | Is | Code type |
|---|---|---|
| Workspace | A directory with `gripsack.toml`, of kind project or home | `Workspace` |
| Manifest | The parsed `gripsack.toml` | `Manifest` |
| Tool declaration | A tool and its source: `github`, `url`, `git`, `conda`, `path` or `editable` | `Tool`, `Source` |
| Environment, or layer | A named set of tools, variables, files and hooks over the default; it may extend others and remove keys | `Environment`, `Removals` |
| Lock, and its pins | `gripsack.lock`: pins by platform, name and spec digest, each with version, digest, commands, ELF facts and a trust grade | `Lock`, `LockedTool`, `Trust` |
| Store object | A byte tree named by its digest, in `store/` or `private/` | `Sha256`, `Area` |
| Conda prefix | A tree assembled from packages, addressed by its inputs, with its own tree record | `Package` |
| Prepared environment, activation | `envs/DIGEST`, with command links and shell files; the shell text `env` and `hook` print | `Activation` |
| Roots of `gc` | For a process (live while its `flock` is held), for a project environment, and for an environment (written by hand, only read by `grip`) | `ProcessRoot`, `RetainedProject` |
| Generation | One deployed home: numbered, immutable | `Generation` |
| Slot, or entry | What a destination must be, with a mode: `link`, `whole`, `copy`, `block`, `patch`, `seed` or `absent` | `Slot`, `Entry`, `Mode` |
| Destination, live file | A path of the home, and what stands there now | `Destination`, `Live` |
| Command link | A link in `~/.local/bin` (or the environment's `bin`) to a tool's executable | `Slot` of mode `link` |
| `current`, `pending` | The generation in force; the phase, Settled or Converging, with what the switch may replace | `Phase`, `Pending` |
| Consent | Which destinations `--take-over` covers, then the exact object that may be replaced | `Consent` |
| Origin and its ledger | What stood at a path before Gripsack managed it; also the directories, seeds and keys Gripsack made | `Origins`, `Held` |
| Displaced record, capture receipt | A file of the user's that was taken out of the home and is kept; the evidence for a directory moved aside | `Record`, `capture::Phase` |
| Hook and its record | A script run when due, and the digest of its last success | `Hook`, `HookRecord` |
| Plan, or preview | What `apply` or `rollback` would do | `Preview` |
| State directory and its locks | `$GRIPSACK_HOME`, its `format`, and the `flock` files for workspace, lifecycle, store and processes | `State`, `Locks` |
| Machine inputs | Mirror rules; API tokens of the caller; host facts (UID, glibc, libraries, variables) | `Rule`, `Credentials`, `Host` |
| Diagnostic | A coded error or warning with a place and help | `Diagnostic`, `Code` |
| Released binary | The `grip` executable that `self-update` replaces | `update::Request` |
| Plan digest | The identity of a reviewed plan | prose only, #951 |
| Patch (unified diff) | A diff of the home or of two generations; not the slot mode `patch` | prose only, #951 |
| Record and location streams | JSON Lines rows; file, line and column for an editor | prose only, #952 |
| Lease, or pin | One kind for everything `gc` has to keep | prose only, #955 |
| Unit, trigger | A reversible `up`/`down` pair; a one-way script | prose only, #956 |

## 2. Outside actors

| Actor | Can change |
|---|---|
| The user, by hand | The manifest, workspace files, the lock, `path:` and `editable:` directories, every live file and the directories above it; also the state directory, which [assumption A5](architecture.md) excludes |
| An application | Live files: its own settings, and the part of a file outside a block or a patch |
| A second `grip` | Everything the first can; `flock` orders them ([locks](architecture.md#locks-and-concurrency)) |
| A kill or power loss | Stops any verb between two effects |
| The network or an upstream | What a request returns, and when; not trusted ([model.md](model.md), Upstream) |
| A process as root or the same user | Store objects, through links from the home (#708); read-only modes do not stop root (`W0515`) |
| A filesystem without a feature | Atomic exchange (`W0511`), permission bits |
| A hook or a launched program | Anything its user may write. Not managed: README.md:122 |

## 3. Verbs as shipped

From the 21 commands of `cli.rs`. "Changes" includes the store, the lock and roots, not only the home. The ports and locks of each are in [cli.md](cli.md).

| Verb | Kind | Emits |
|---|---|---|
| `init` | changes | Text |
| `check` | observes | Diagnostics, JSON |
| `lock`, `update` | changes; observes with `--check`, `update` over the network | The lock; text, JSON |
| `sync` | changes | A prepared environment; text, JSON |
| `run`, `shell` | changes, then starts a program | The program's own streams and status |
| `plan`, `plan --rollback` | observes | A plan: text, JSON |
| `apply` | both | A generation; text, JSON with what drifted |
| `rollback` | changes | The home of an earlier generation; text, JSON |
| `release` (alias `detach`) | changes | A plain file; text |
| `generations` | observes | Generation numbers; text, JSON |
| `status`, `status PATH` | observes | The state of the home, or the owner of a path; text, JSON |
| `gc` | changes; observes with `--dry-run` | Text, JSON |
| `doctor` | observes; changes with `--repair` | Findings; text, JSON |
| `self-update` | changes; observes with `--check` | One line |
| `add`, `remove` | changes | Manifest and lock; text |
| `adopt` | changes | Workspace files and the manifest; text |
| `env`, `hook` | observes | Shell text; JSON from `env` |

**Described in prose, not shipped.** Three commands: `grip diff` (#951), `grip why` (#952), `grip lease list|pin|drop|restore` (#955). Eleven modes of shipped commands: `apply --expect DIGEST`; several layers in `-e` and `apply`; `run`/`shell --with SPEC`; `--pure`; `apply --unit`; `apply --hook`; `--jsonl`; `self-update --json` with mirrors; `doctor --repair` that quarantines generations and roots; `apply empty`; `env --shell bash`. All but the last come from the 2026-12-31 RFCs; the last is from model.md:46.

**Shipped, not in prose.** No command. `GRIPSACK_HOOK=1`, which switches `grip env` to its hook mode (`commands/env.rs:354`), is not in `docs/spec`.

## 4. Objectives

Five are proposed. Each gives its statement for Gripsack, its parameter, the failures it is known to catch, today's evidence, and the form of the planned check. None of the planned checks exists yet.

Tiers: **proof** is Lean over the translated kernel (`Gripsack.Kernel`) or the deployment model (`Gripsack.Model`), under the [host assumptions](architecture.md) A1 to A6. **Binary test** is an example run with the real `grip` (`e2e/`); none generates its inputs, so none is yet the method's "property test on the shipped binary". **Engine test** is the shipped engine over in-memory fakes, crash cuts included; no test kills the real binary during an `apply`. **Bounded** is TLC over a small instance. **Type** means that a violation does not compile.

`models/relational/GripsackModel.als` is under revision and is not counted as evidence here.

The parameters to choose, in one place:

| Choice | Options | Proposed |
|---|---|---|
| 2. Safety: actors | (a) user, application, kill; (b) also a second `grip`, and root or same-user writes into the store; (c) also a hostile upstream | **(b)**. A hostile upstream is out of scope here; [SECURITY.md](../../SECURITY.md) still has it in scope, through `STORE-3`, `STORE-4`, `STORE-8` and `STORE-17` |
| 3. Safety: bad outcomes | (i) a user's byte is lost with no record; (ii) a path is in neither the old nor the new state; (iii) something still referenced is deleted | **all three** |
| 4. Controllability: who recovers, and how | (a) `grip` verbs only; (b) also an editor on the workspace; (c) also shell commands on `$GRIPSACK_HOME` | **(a)**, as model.md:30 says: "every remedy is a command" |
| 5. Controllability: target state | settled; clean (`plan --check` exits 0); the state before the failure | **settled** |
| 6. Controllability: permanent refusals | any of the refusing states | **a digest mismatch** (`E0301`), **foreign or partly deleted state** (`E0502`, `E0514`, exempt by D-0126), **loss of the only copy** (`E0508` on a displaced record) |
| 7. Faithfulness: managed difference | (a) what the decision table calls drift; (b) any byte or bit of a managed destination; (c) (a) plus store objects, the lock, hook records and kept files | **(c)** |
| 8. Faithfulness: visible to whom | `status` alone; any observing verb | **any observing verb, at both levels** |
| 9. Closure: intended compositions | (a) `grip` verbs only, through files and generation numbers; (b) also every JSON consumer that cli.md calls a contract; (c) also named outside tools | **(b)**. Named outside tools are out for now |
| 10. Determinism: declared inputs | (a) manifest, lock, workspace files, the home as observed; (b) also host facts; (c) also caller variables and upstream answers | **(a)** |
| 11. Determinism: hook effects | inside; outside | **outside** |

### 4.1 Safety

**Statement.** Whatever the user, an application, a second `grip`, a kill or a write into the store does, and whenever, no command reaches a bad outcome. A command interrupted halfway, the largest theme of the specs, is this objective with the crash as the actor, and not an objective of its own.

**Known failures.** #921, a rollback deleted a file that stood there before (fixed, D-0125). #945, a second take-over lost the original (fixed, D-0132). #586, an apply removed the user's sibling directory (fixed). #790, repair did not check live process roots (fixed). #708, a program running as root changed store objects through links (closed: it can be detected and repaired, not prevented). Stated limits that remain: the effects of hooks, and build directories after `gc` (gc.md:57).

| Outcome or actor | Evidence today | Tier |
|---|---|---|
| (i) lost byte | `T3`, `DEP-1`, `DEP-4`, `DEP-59`, `DEP-62` | Proof |
| | `DEP-18`; crash cuts in `crates/gripsack-engine/tests/deploy_crash.rs` | Engine test |
| (ii) neither old nor new | `T1`, `T4`. `T1` also allows what an edit put there | Proof; Engine test |
| (iii) deleted while referenced | `T5`, for one process | Proof |
| | `ENV-4`, other processes: `models/Launch.tla`, two launchers and three objects | Bounded |
| Second `grip` in the home | Assumption A3, one lifecycle writer, by `flock` | None beyond the assumption |
| Same-user or root writes into the store | Assumption A5 excludes them. `doctor --store` finds them afterwards (`STORE-25` for prefixes) | None for prevention; Engine and Binary test for detection |

**Planned check.** An invariant with the actors' moves written out: a small relational model in which each actor may step at any point, with a witness run for each attempt that reaches its guard; counterexamples replayed on the binary, including a kill during `apply`.

### 4.2 Controllability

**Statement.** From every state in which `grip` refuses to go on, some `grip` command is enabled and brings the home closer to settled, except for the refusals named as permanent.

**What the evidence says about the choices.** Choice 4: under (a), a malformed block (`E0504`), an unpatchable file (`E0519`) and every manifest error are failures, because their remedy is an editor. model.md:70 forbids only changes under `$GRIPSACK_HOME`, and model.md:42 counts an editor as a maker of the manifest. Choice 5: in the specs "settled" means that no `pending` stands. An unreadable generation or root stops `gc` in a home that is already settled, so #953 is caught only if the target also says that the refused command can run again.

**Known failures.**

| State | Way out today | Issue |
|---|---|---|
| A `block` entry where a symbolic link stands: `pending` is written, then every `apply` and `rollback` stops the same way (`splice.rs:130-134`) | None | #969, open |
| An unreadable generation (`E0602`) or root (`E0603`): `gc` and `doctor --repair` stop | Move it out of the state directory by hand (`gc.rs:39`, `gc.rs:42`) | #927, folded into #953, open |
| A displaced file is listed for ever | Copy it by hand; nothing restores or drops the record. It is a dead end, not a refusal | #928, folded into #955, open |
| A displaced record whose object is gone: `doctor` exits 2 from then on | None: "restore it from a backup" (`doctor.rs:107`) | none found; the bytes are proposed as permanent, the record need not be |
| A user's file or another spelling in the way (`E0518`), a special file (`E0506`) | By hand, or an edit of the manifest (`failure.rs:36`, `failure.rs:54-55`) | none found |
| A directory capture that needs inspection (`E0509`) | By hand (`failure.rs:109`) | stated exception of `T2` |
| A state directory that lost its mode (`E0509`) | `chmod`, printed in full | D-0126: not a remedy by hand |

**Evidence today.** `T2` is a proof, and #969 is open against its sentence. The theorem `recovery_converges` says that the machine halts within a bound, and that *if* `pending` is gone every owned destination fits. A halt may be `End::Failed`, which leaves `pending` (`converge.rs:97-104`), so an effect that fails the same way each time is outside the theorem. `recovery_is_idempotent` is an engine test. `MODEL-3` is a script over the help texts, with four codes pending. For the other refusing states there is none.

**Planned check.** A model of the refusing states in the enabled-and-decreasing form: each state outside the permanent list has an enabled verb that lowers a finite measure. Then one binary test for each state.

### 4.3 Faithfulness

**Statement.** Two levels, stated and checked separately:

- **Flag:** if two worlds differ in a managed aspect, the output of some observing verb differs. This is the conformance question for what ships today.
- **Content:** some observing verb also shows what the difference is. This decides whether an observing verb such as the unshipped `diff` is needed.

**Known failures and gaps.**

| Gap | At the proposed parameter |
|---|---|
| #708: store objects changed while `apply` and `status` said converged | Passes at the flag level, and only through `doctor --store`, the one verb that hashes the store again |
| `status PATH` has no field for drift (`state/owner.rs`) | Passes, because `status` has one. Fails if each verb must be faithful alone |
| Ten of the twelve permission bits are "no difference" (architecture.md:176); an edit to a seed or an unowned key is never drift (`DEP-66`, `DEP-71`) | Outside the parameter, by intent; the bits are a failure under (b) |
| The `drifted` list of `apply --json` leaves out a destination that changed during the write (`deploy/json.rs:28-37`) | Passes: the `E0501` diagnostic names it |
| No verb shows the content of a difference (#951, open) | Fails at the content level |

**Evidence today.** Flag: `test_status_clean_drifted_foreign_and_pending` and `DEP-22` (Binary test), `STORE-25` (Engine and Binary test). These are examples; none compares two worlds. Content: none.

**Planned check.** A two-world property: a small static model in which each observer's output is defined from the JSON it really emits. Then a test that generates one managed difference at a time and requires some observer of the binary to change.

### 4.4 Closure

**Statement.** What a `grip` verb emits for another verb, or for a program that reads its JSON, is accepted by that consumer.

**What the evidence says about the choice.** cli.md uses the word "contract" for `plan --json` alone (cli.md:101); cli.md:135 promises for the other reporting commands that members are only added under a `format`. The owner should say whether (b) means one or all of them. No document names a consumer of the JSON or what it accepts, and a check needs that side too.

**Known failures.** #924, folded into #951 (open): `plan` makes a plan that nothing takes. #789 (fixed): `plan` listed fewer hooks than `apply` ran; this is also the first candidate of section 6. Holes in [pending.txt](pending.txt): no taker for `displaced` (#955) or `plan-digest` (#951), and no maker for `plan-digest` and `patch` (#951), `records` and `location` (#952). The `remedies` strings of `status --json` mix commands and prose (`state/home.rs:26-49`).

**Evidence today.** `MODEL-1` and `BASIS-1` check that hand-written types fit together (tier: a test over data, not over outputs). The pairs `adopt` to `apply` (`ADOPT-5`, `ADOPT-6`), `lock` to a second machine (`LOCK-9`) and `release` to `apply` (`DEP-73`) have tests. JSON shapes have examples in `e2e/test_json.py`.

**Planned check.** Producer within consumer: a table of intended pairs beside the sort graph, and for each pair a test that feeds real outputs of the producer to the consumer.

### 4.5 Idempotence and determinism

**Statement.** Repeating `apply`, `lock`, `sync`, recovery or `gc` with nothing changed in between changes nothing more, and the result depends only on the declared inputs.

**What the evidence says about the choices.** Choice 10: two inputs that the specs use are missing from (a). The state directory: with no name, `apply` takes the environment of the current generation (cli.md:81), and origins and hook records decide what is done. Host facts: `ENV-1` makes `resolve` a function of them. Choice 11: whether a hook *starts* has to stay inside, or #805 is not a failure of this objective. `lock` is covered only when it is settled, since a new pin follows upstream.

**Known failures.** #805 (fixed): one edited copy made every `apply` run every hook. #824 (fixed, `LOCK-30`): re-resolving a pin dropped another platform's tables.

**Evidence today.** `T7`, `DEP-2`, `LOCK-2` (Proof); `DEP-50`, `CLI-7`, `LOCK-9`, `LOCK-17` (Binary test, examples); `LOCK-6`, `LOCK-7`, `LOCK-12` (tests below the binary). No test generates inputs for `apply` on the binary.

**Planned check.** A property test on the shipped binary, not a model: generate a workspace and a home, run the verb twice, and compare the home, the lock and the state directory. In a model where `apply` is written as "the home becomes the target", the property is true by definition.

## 5. Objectives not chosen, and why

- **Coverage (choice 12: leave it out until a class is chosen).** The tasks `G01` to `G28` are a requirement the owner maintains, not a theorem; [basis tests](../basis/tasks.toml) trace them, and 17 of the 28 have a shipped chain. Candidate classes: (a) the 28 tasks and 13 workflows; (b) every state of one destination over the seven modes, and every change from one mode to another; (c) every memory with every operation. #969 is a hole in (b); the four `memory:` lines of pending.txt are holes in (c).
- **Minimality (choice 13: ask it when a verb is added or removed, not as a standing law).** `BASIS-2` already says that without any one command some task cannot be done, over hand-written data. Overlaps to start from: `lock` and `update`; `lock --check`, `check --locked` and the lock line of `status`; `plan --check` and `status`; `status` and `generations`; `sync` and `run`/`shell`; `sync --home` and the first half of `apply`; `run -- $SHELL` and `shell`; `env` and `hook`; `apply`'s pruning and `gc`; `gc` and `doctor --repair`; `init --home` and `apply --yes` in a fresh clone; `release` and a manifest edit with `apply`; `add`/`remove` and an editor with `lock`; `rollback N` and `apply` of an older commit.

## 6. Candidates for the menu

Two concerns have real failures here and fit none of the objectives as the method defines them. They are proposed as new kinds of objective for the owner to admit or not. Both have the round-trip shape and would be property tests on the binary.

- **Preview agrees with action (choice 14).** What a preview says a verb will do is what the verb then does in the same world. Failures: #789, `plan` left out hooks that `apply` ran; #591, `plan` failed on a locked Conda tool (both fixed). Evidence: `CLI-7`, `CLI-16`, `DEP-49` (Binary test, examples).
- **Exact undo (choice 15).** Undoing a verb gives back exactly what stood there before it. Failures: #921, #945 (both fixed). Evidence: `DEP-4`, `DEP-14`, `DEP-59`, `DEP-62` (Proof, with Engine and Binary tests).

## 7. Where prose and code disagree

Each line is a decision for the owner: change the code, or change the prose.

1. Recovery "converges to `met` or Drift" (`T2`, deploy.md:367); a failing splice returns its error and leaves `pending`, each time (`splice.rs:130-134`, #969). Fix the code, or narrow the claim?
2. Help never sends the user into `$GRIPSACK_HOME` (model.md:70); two help texts do (`doctor.rs:69` and `112`, `gc.rs:39` and `42`; pending on #953). Ship the repair, or widen D-0126?
3. "`--locked` and `--check` never write or fetch", by type (architecture.md:171); `update --check` resolves over the network (`lock/driver.rs:204-219`). Narrow the row to `lock --check`, or change `update --check`?
4. "Every recovery ends by running the hooks … that are due" (deploy.md:289); `gc` and `release` recover and run none (`gc.rs:387-403`, `release.rs:42-88`; deploy.md:150 says so for `release`). Run them, or correct the sentence?
5. `--json` "writes no prose to stderr" (cli.md:135); `apply --yes --json` in a fresh clone reaches the `Created` lines, which are always written (`apply.rs:148`, `commands/mod.rs:357-371`, `output.rs:127-130`). Silence them, or state the exception?
6. `grip env --shell bash` (model.md:46); the flag takes `sh` or `fish` (`cli.rs:272-279`). Accept `bash`, or correct the table?
7. Environment roots are written "from 1.2.0 by `env`" (deploy.md:30); `env` cannot write (`ENV-7`, `commands/env.rs:342-344`). Correct the sentence, or wait for #955?
8. "A later layer adds or replaces and never removes" (architecture.md:183); `{ remove = true }` ships (machines.md:39). Correct the coverage map?
9. The observation RFC gives `E0519` to a plan-digest mismatch (its line 52); the code uses 519 for an unpatchable file (`diag/code.rs:533`). Which one gets another number? The file-lenses RFC also says `implementation: not-started`, and its modes ship.
10. A variable name is "not `PATH`" (manifest.md:190); `PATH` may be extended (manifest.md:96, D-0129). Correct the type's row?
11. "No name is reserved" (cli.md:68); a comment speaks of "names reserved for later releases" (`cli.rs:52-53`). Delete the comment?

## 8. Strong statements in the docs today

Statements that section 7 disputes are not repeated here.

| Statement | Where | What backs it | Tier |
|---|---|---|---|
| "`grip plan` shows every change before it happens" | README.md:16 | `CLI-7`, at one moment; nothing binds a later `apply` to the plan (#951) | Binary test |
| A colleague "gets the same bytes, because the lock names them" | README.md:43 | Digest check, `LOCK-9`; not for `editable:` tools (lock.md:85) | Binary test |
| "writes a destination only when it is absent or still holds what Gripsack last put there" | README.md:102 | `DEP-1`, which also admits a file with equal bytes | Proof |
| "nothing moves until you update again" | README.md:106 | `LOCK-2` | Proof |
| "Planning downloads no package" | README.md:116 | The engine's preview takes `FsRead` and no network port; some destinations are marked `unprobed`, not decided | Type |
| "one atomic rename makes the new generation current" | README.md:117 | `T4`, under assumption A1 | Proof |
| Rollback: "Nothing is downloaded or rebuilt" | README.md:118 | The engine's rollback is given no network port; `DEP-14`; refused with `E0508` when an object is gone | Type; Proof |
| The rules for writing, deleting and recovery "are proved in Lean" | README.md:120 | `proofs/`, under A1 to A6 | Proof |
| "Lean theorems over the shipped Rust, for all inputs" | architecture.md:50 | `proofs/`; holds for the kernel. `T1` to `T4` are over a model of the host as well | Proof |
| "never lose a byte the user wrote" | deploy.md:5 | `T3`, which says "nothing *silently* lost" | Proof; Engine test |
| Old or new; recovery converges; atomic switch | deploy.md:366-369 | `T1`, `T2`, `T4`; for `T2` see 4.2 and #969 | Proof; Engine test |
| "a rollback restores exactly or does not start" | deploy.md:199 | `DEP-14` and the check before the switch; a drifted path is left instead | Proof; Engine test |
| `plan`, `status`, `gc --dry-run` and `--locked` "cannot write" | architecture.md:118 | `FsRead` in the engine; the function of the `plan` command itself takes `Fs` (`plan.rs:64`) | Type |
| "gc deletes nothing live, for one process" | architecture.md:180 | `T5`; with other processes `ENV-4` | Proof; Bounded |
| "Generation numbers are never reused" | architecture.md:187 | `DEP-6`, `GC-9` | Proof; Engine test |
| The lock protocol "cannot deadlock" | env.md:116 | `ENV-5`, two launchers and three objects | Bounded |
| "Without any one command of `grip`, some task cannot be done" | model.md:84 | `BASIS-2`, over hand-written data | Test over data |
| Every sort has a maker and a taker, "or is pending" | model.md:80 | `MODEL-1`; six holes of sorts are pending | Test over data |
| "A claim is one sentence that is either true of the code or a bug" | README.md of this directory, line 49 | `check_spec.py` checks that the evidence exists, not that it suffices | Script |
