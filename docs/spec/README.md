# Gripsack specifications

A **spec** is the current contract of one component: what it takes, what it returns, which states it can be in, what always holds, and how each of those is checked. It describes `HEAD`. It is edited in the same pull request as the code it describes.

| Document | Says | Changes when |
|---|---|---|
| [RFC](../rfcs/README.md) | A product decision and why: schema, lock, commands, state, deployment model. Dated; the owner accepts it | A new decision replaces it |
| **Spec** (this directory) | How a component is built so the decision holds: interface, states, claims, errors | The component changes |
| [Decision log](decisions.md) | One short record per design choice inside a component, with the alternatives rejected | Append only |

An RFC is not edited to follow the code, and a spec has no history section. Git has the history; the decision log has the reasons.

Status: adopted on 2026-12-04 with the 1.0 rewrite (#470). The specs describe what `main` does. Whether the commands are complete is said in [model.md](model.md) and nowhere else.

## Documents

| Spec | Component |
|---|---|
| [architecture.md](architecture.md) | Crates, rings, effects, errors, locks, tests, the coverage map and the checks that enforce them |
| [select.md](select.md) | Choosing a release asset, the archive root and the commands (inference) |
| [manifest.md](manifest.md) | Reading `gripsack.toml` into the typed model |
| [lock.md](lock.md) | `gripsack.lock`, and `lock`, `update`, `--locked` as decisions |
| [store.md](store.md) | Fetching, verifying and storing objects; Conda prefixes |
| [deploy.md](deploy.md) | Generations, the per-destination decision and stage, commit, converge |
| [patch.md](patch.md) | Some keys of a JSON, TOML or INI file whose other keys are a program's |
| [env.md](env.md) | Environments, `run`, `shell`, activation |
| [machines.md](machines.md) | One home workspace on several machines: layers, `home.NAME/`, which environment is applied |
| [gc.md](gc.md) | Retention and collection |
| [authoring.md](authoring.md) | In-place workspace editing (`add`, `remove`, `adopt`, `release`) |
| [cli.md](cli.md) | Commands, diagnostics and exit statuses |
| [model.md](model.md) | The axioms, and the tables and tasks from which a script tells that the commands are whole |
| [world-charter.md](world-charter.md) | **Draft, not accepted.** The entities, outside actors, commands and proposed objectives, for the owner to correct; no component spec and no claims |

## Shape of a spec

Every component spec has these sections, in this order. A section that does not apply says "None" in one line.

1. **Purpose.** Two or three sentences.
2. **Code.** The modules that implement it. Every module belongs to exactly one spec.
3. **Interface.** The types and functions other components may use, as Rust signatures.
4. **State and transitions.** For a stateful component: the states, a transition table with every (state, event) pair, and where the state lives.
5. **Claims.** A table of what always holds. Each row has an ID, a statement, a kind and the evidence.
6. **Errors.** The refusals, with their diagnostic codes ([cli.md](cli.md)).
7. **Design.** The patterns used and the decision records that chose them.

Budget: a spec is under 200 lines. A longer one describes a component that should be split or simplified.

## Claims

A claim is one sentence that is either true of the code or a bug. Its ID is stable: `SEL-3`, `LOCK-1`. The deployment theorems keep the names the RFC gave them, `T1` to `T7`, and host assumptions are `A1` to `A6`.

| Kind | Meaning | Evidence column holds |
|---|---|---|
| `lean` | Proved in Lean over the Aeneas translation of the shipped function | The theorem's full name. It is in `claims` and covered by `calibrationSpecs` / `modelCalibrationSpecs` in `proofs/Audit.lean` (`Tauten.Calibrate`) |
| `tlc` | An invariant checked by TLC over every interleaving of a small model | `models/FILE.tla:Invariant`, listed in that model's `.cfg` |
| `type` | A violation does not compile | The type or signature that makes it so |
| `test` | Checked on examples: unit, property, corpus, fault injection or end to end | The test's path and name |
| `assume` | Not checked. A named assumption about the host | Where the host relies on it |

A claim has one kind: its strongest evidence, named first. Weaker evidence may follow it after a semicolon. To strengthen a claim, change its kind and its evidence in the same pull request; [architecture.md](architecture.md) keeps the map of which properties are which colour.

**Markers.** Code, tests, Lean and TLA+ cite a claim with the word `claim:` and the ID, in a comment on the item that implements or checks it:

```rust
/// claim: SEL-2
pub fn select(names: &[Vec<u8>], request: &Request) -> Pick { … }
```

```lean
/-- claim: SEL-2 -/
theorem select_one_is_least …
```

## Drift is a failed check

`scripts/check_spec.py` runs in the `test` gate. It fails when:

| # | Condition | Checked |
|---|---|---|
| 1 | Two claims share an ID, a claim has no kind, more than one kind or no evidence, or a claim row stands outside a claims table | yes |
| 2 | A `lean` claim names a theorem that is not declared under `proofs/`, is not in the `claims` list of `proofs/Audit.lean`, or has no `calibrationSpec` in `proofs/Audit.lean` covering a theorem it reaches | yes |
| 3 | A theorem in `claims` is cited by no claim, or a `calibrationSpec` in `proofs/Audit.lean` covers no theorem that a cited claim reaches | yes |
| 4 | A `tlc` claim names a model that does not exist or an invariant that its `.cfg` does not check | yes |
| 5 | A `test` claim names a test that does not exist or whose file does not carry the claim's marker | yes |
| 6 | A `claim:` marker anywhere in the repository names an ID no spec defines | yes |
| 7 | A Rust file under `crates/` does not start with `//! Spec: docs/spec/NAME.md`, names a spec that does not exist or does not list it under **Code**, or a spec lists a path that does not exist | yes |
| 8 | A diagnostic code exists in `gripsack-manifest::diag::Code` and not in the table of [cli.md](cli.md), or the reverse, or a code has no fixture | yes |
| 9 | A sort of [model.md](model.md) has no maker or no taker, a memory lacks a command that creates, reads, updates or deletes it, or a command named there is not in the table of [cli.md](cli.md) | yes |
| 10 | The help of a diagnostic's fixture tells the user to change `$GRIPSACK_HOME` by hand, and no decision record exempts the code | yes |
| 11 | A shipped tool of `docs/basis/tools.toml` is no command or names no claim or test, a planned one names no issue, or a command is not in the basis | yes |

A theorem *reaches* the theorems its statement and proof name, resolved in its namespaces, and, when the proof uses the `step` tactic, every `@[step]` theorem of its file and of the files that file imports; then transitively. That over-approximates what the proof term uses and needs no Lean; the `proofs` gate runs `Tauten.Calibrate` in `Audit.lean` and checks that well-typed perturbations break every calibrated theorem. A theorem is *cited* when a claim's evidence names it, the weaker evidence included.

The script also keeps the corpora of `tests/corpus/assets/` and `tests/corpus/trees/` append-only (`SEL-9`): each `sealed.txt` holds a digest over the first rows of `expected.tsv` and the lists they name, one line per addition. A row or a list that changes under a seal fails the check, and so does a row no seal covers. To add releases, append the rows and then the line `python3 scripts/check_spec.py --seal` prints.

**How the script reads a spec.** Claims are the rows of tables headed `| ID | Statement | Kind | Evidence |`. The evidence it checks is the code spans before the first semicolon: full theorem names starting with `Gripsack.`, `models/FILE.tla:Invariant`, and `PATH::NAME` from the repository root (`PATH` alone for a fuzz target). What follows a semicolon is weaker evidence and is not checked. The **Code** list is the first paragraph under `## Code`: a crate is named as `` `gripsack-engine`: `` and the spans after it that end in `.rs` or `/` are paths under that crate's `src/`; a span that starts with `crates/`, `models/`, `proofs/`, `fuzz/`, `e2e/`, `scripts/` or `tools/` is a path from the root.

**Pending.** While 2.0 is in progress, a claim whose evidence does not exist yet, a **Code** path whose file does not, a code of the table in [cli.md](cli.md) that is no `Code` yet, and a hole that rule 9 or 10 finds, is listed in [`pending.txt`](pending.txt) as `KEY #issue`, with the open issue that delivers it. The script fails on an entry whose evidence, path or code exists or whose hole is filled and on an entry that names nothing, so the file only shrinks. An entry whose issue is closed fails too when the script is given the closed issues (`--issues FILE`): the `test` image is offline and does not, so `python3 scripts/local_ci.py test` lists them with `gh` on the host and runs the script again, and says it skipped the rule when `gh` cannot answer. The file is empty before 2.0.0 is released.

The script has a `--self-check` mode that plants one violation of each checked row in a scratch tree and requires each to be reported, as `scripts/check_architecture.py` does. `scripts/test_check_spec.py` runs the same cases as unit tests.

## Changing a component

1. **Spec.** Change the interface, the transition table or the claims here first. A new decision gets a record in [decisions.md](decisions.md). A change to a contract the RFC fixes (schema, lock, state, commands, the decision table, T1 to T7) needs the owner and an RFC amendment, not a spec edit.
2. **Proof.** For decision logic: write the pure function in `gripsack-kernel`, translate it (`sh proofs/refresh.sh`), prove the claims, and add them to `claims` and `calibrationSpecs` in `Audit.lean`. Nothing calls the function yet.
3. **Code.** Wire it in. Effects go through a port ([architecture.md](architecture.md)). Tests carry the claim markers.
4. **Gates.** `test` (includes `cargo-tauten check`, `check_architecture.py`, `check_spec.py`), `proofs` (`cargo-tauten proofs`), `model`, `e2e`.

A pull request that changes behaviour and no spec is incomplete. A pull request that changes only a spec is a proposal and says so.
