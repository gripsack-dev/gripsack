# The model and its basis

## Purpose

What Gripsack is, as four things it acts on and seven axioms, and the tables from which a script can tell that the set of commands is whole. Every other spec says that one component is right; this one says that nothing is missing between them. The reasons and the 2.0 roadmap are in the [RFC](../rfcs/2026-12-31-model-and-completeness-basis.md); the algebra is in the wiki ([the model](https://github.com/gripsack-dev/gripsack/wiki/The-model), [in Lean](https://github.com/gripsack-dev/gripsack/wiki/The-model-in-Lean)).

## Code

Checks: `scripts/check_spec.py`. Basis: `crates/gripsack/tests/basis.rs`, over `docs/basis/tools.toml` and `docs/basis/tasks.toml`.

## Interface

**Substrates.** What exists on a workstation whether or not Gripsack runs:

| Substrate | Is | Structure Gripsack puts on it |
|---|---|---|
| Content | Byte trees named by their digest: `store/`, `private/` | A set that only grows, except under `gc`; leases say what stays |
| Process | A command map, variables, a directory and inherited locks, on one host ABI | An environment: layers folded into one value |
| Tree | `$HOME` or a project, which programs and the user write at the same time | A partial lens for each destination: what is managed, and the rest, which is kept |
| Upstream | A relation from requests to artifacts that changes with time and is not trusted | A lock: pins that only `update` moves |

**Axioms.** A1 to A7 are the axioms of the model. They are not the host assumptions of [architecture.md](architecture.md), which use the same letters. An axiom holds today as far as the claims beside it go; the issues say what 2.0 adds.

| Axiom | Says | Holds today by | 2.0 adds |
|---|---|---|---|
| A1 Layers | Layers fold associatively, with an identity; evaluation has no effect | `MACH-1`, `MACH-2`, `MACH-3`, `MACH-14`, `MACH-15`, `OVR-2`, `OVR-7`, `OVR-8`, `ENV-21`, `ENV-22`, `MAN-1` | One value grammar: #942 |
| A2 Pins | Completing the lock moves no pin; a mirror changes no digest | `LOCK-1`, `LOCK-2`, `LOCK-25`, `LOCK-27`, `MIR-3` | — |
| A3 Execution | What a command gets from the host is explicit | `ENV-3`, `ENV-14`, `ENV-15`, `ENV-24` | `--pure`, `--with`, runtime contracts: #954 |
| A4 Lenses | A settled home is what is managed and the rest, and undo gives back what was there | `DEP-2`, `DEP-4`, `DEP-14`, `DEP-59`, `DEP-62` to `DEP-74`, `ADOPT-1`, `ADOPT-6`, `T6` | The square with the model: #950 |
| A5 Conservation | No byte of the user's is lost by a crash or a concurrent writer, and every remedy is a command | `T1`, `T2`, `T3`, `DEP-18`, `MODEL-3` | Quarantine instead of a manual move: #953 |
| A6 Leases | Growth needs shared coordination only; `gc` deletes nothing a lease reaches; what cannot be rebuilt can be created, read, updated and deleted | `T5`, `ENV-4`, `ENV-5`, `MODEL-2` | `grip lease`: #955 |
| A7 Observation | A preview can be handed to the command it previews, and every daily task takes at most three stages | `CLI-7`, `MODEL-1`, `BASIS-1`, `BASIS-2` | `diff`, `--expect`, `--jsonl`, `why`: #951, #952 |

**Reading the tables.** A cell holds commands as code spans, checked against the command table of [cli.md](cli.md) with their options, or one of `outside:shell`, `outside:editor` and `outside:filter` for a program that is not `grip`. A dash is a hole: it is listed in [pending.txt](pending.txt) with the issue that fills it, under the key the check prints. A decision record in a cell says why there is no such command.

### Sort graph

A sort is a kind of value that passes between commands. One that nothing makes cannot be used, and one that nothing takes is a dead end.

| Sort | Is | Makers | Takers |
|---|---|---|---|
| `intent` | `gripsack.toml` and the files beside it | `grip init`, `grip add`, `grip remove`, `grip adopt PATH`, `outside:editor` | `grip check`, `grip lock`, `grip plan`, `grip apply` |
| `lock` | `gripsack.lock` | `grip lock`, `grip update` | `grip sync`, `grip run`, `grip apply` |
| `object` | A tree of the store | `grip sync`, `grip apply` | `grip run`, `grip doctor --store`, `grip gc` |
| `environment` | A prepared environment, `envs/DIGEST` | `grip sync`, `grip run` | `grip run`, `grip shell`, `grip gc` |
| `activation` | Text a shell evaluates | `grip env --shell bash`, `grip hook bash` | `outside:shell` |
| `generation` | One deployed home | `grip apply` | `grip rollback`, `grip plan --rollback`, `grip gc` |
| `live-file` | A file of the home as it is now | `grip apply`, `grip release PATH`, `outside:editor` | `grip adopt PATH`, `grip release PATH`, `grip status` |
| `displaced` | A file of the user's that was taken out of the way | `grip apply --take-over` | — |
| `plan-digest` | The identity of a reviewed plan | — | — |
| `patch` | A unified diff of the home or of two generations | — | `outside:filter` |
| `records` | One JSON object a line, of a locked shape | — | `outside:filter` |
| `location` | A file, line and column an editor opens | — | `outside:editor` |

### Memory ledger

A memory is state that no command can make again from the workspace, the lock and the network. Anything else under `$GRIPSACK_HOME` is a cache.

| Memory | Where | Create | Read | Update | Delete |
|---|---|---|---|---|---|
| `lock` | `gripsack.lock` | `grip lock` | `grip lock --check` | `grip update` | `grip remove` |
| `generations` | `generations/N` | `grip apply` | `grip generations` | D-0126 | `grip gc --keep N` |
| `displaced` | `roots/displaced/`, `private/` | `grip apply --take-over` | `grip status` | D-0126 | — |
| `origins` | `origins`, `private/` | `grip apply` | `grip status PATH` | `grip rollback` | `grip apply` |
| `pins` | `roots/environments/` | — | `grip gc --dry-run` | D-0126 | — |
| `units` | `hooks/NAME` | `grip apply` | `grip plan` | `grip apply` | — |

### Remedies

The help of a diagnostic never tells the user to move, copy, delete or edit something under `$GRIPSACK_HOME`: that is a command `grip` lacks. The two diagnostics that may are those for a state directory Gripsack cannot read at all, and D-0126 names them.

## State and transitions

None.

## Claims

| ID | Statement | Kind | Evidence |
|---|---|---|---|
| `MODEL-1` | Every sort has a maker and a taker, each a command and options of the CLI or a named program outside it, or is pending on an open issue | test | `scripts/test_check_spec.py::the_sort_graph_is_closed` |
| `MODEL-2` | Every memory can be created, read, updated and deleted by a command, or a decision record says why not, or it is pending on an open issue; the five memories are all listed | test | `scripts/test_check_spec.py::every_memory_has_its_commands` |
| `MODEL-3` | No help line of a diagnostic's fixture tells the user to change the state directory by hand, but those D-0126 exempts and those pending on an open issue | test | `scripts/test_check_spec.py::no_remedy_edits_the_state_directory` |
| `BASIS-1` | A task of `docs/basis/tasks.toml` passes exactly when its chain of shipped tools fits end to end within its bound, with no step that scrapes prose, retypes a value or edits the state directory; a search over all tools agrees with every chain, before and after each milestone | test | `crates/gripsack/tests/basis.rs::the_catalogue` |
| `BASIS-2` | Without any one command of `grip`, some task cannot be done | test | `crates/gripsack/tests/basis.rs::no_command_is_redundant` |
| `BASIS-3` | Every shipped tool of the basis is a command and options of the CLI and names the claim or test that shows it; every planned one names an open issue; every command of the CLI is in the basis | test | `scripts/test_check_spec.py::the_basis_is_what_the_cli_has` |

## Errors

None: a violation fails the `test` gate.

## Design

- **The basis is data and a search.** `tools.toml` gives each command a type, from one carrier to another; `tasks.toml` gives each task a start, a goal, a bound and the chain it is meant to take. The test does not trust the chain: it searches the graph. That a shipped tool does what its type says is the claim it names, not something the search shows.
- **How far it goes.** The catalogue has 28 tasks, `G01` to `G28`, of which 1.7.4 passes one, and 13 workflows, `W01` to `W13`, of which it passes all. D-0127 says why the RFC's "13 / 28" is not that number. No other document counts.
