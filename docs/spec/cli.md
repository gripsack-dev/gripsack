# The CLI and diagnostics

## Purpose

`grip` turns arguments into one request to the engine and turns the answer into text, JSON and an exit status. It decides nothing. Every failure a user sees is a diagnostic with a stable code, a place in a file where there is one, and what to do next.

## Code

`gripsack-cli`: `lib.rs`, `cli.rs` (clap types only), `commands/mod.rs` (one function per command; a command that outgrows it becomes `commands/NAME.rs`), `render.rs` (diagnostics and reports), `exit.rs`. `gripsack`: `main.rs` (builds the adapters, nothing else), `commands/mod.rs`, `commands/self_update.rs` and `commands/self_update/` (carried with its own HTTP stack until its effects are behind ports, #501). `gripsack-engine`: `update.rs`, `workspace.rs` (discovery). `gripsack-manifest`: `diag.rs` (`Code`, `Span`, `Diagnostic`, `Report`, `Sources`).

## Interface

```rust
// gripsack-manifest::diag
#[repr(u16)] pub enum Code { TomlSyntax = 101, UnknownKey = 102, /* … the table below … */ }
pub enum Severity { Error, Warning }
pub struct Span { pub file: FileId, pub start: u32, pub end: u32 }      // bytes
pub struct Diagnostic { pub code: Code, pub message: String, pub primary: Option<Span>,
                        pub labels: Vec<(Span, String)>, pub notes: Vec<String>, pub help: Option<String> }
pub struct Report(Vec<Diagnostic>);                                       // never empty

// gripsack::commands — every command has this shape
pub fn run(args: Args, caps: &Caps, out: &mut Output) -> Result<Outcome, Report>;
// gripsack::exit
pub fn status(result: &Result<Outcome, Report>) -> u8;                    // 0, 1 or 2
```

## Commands

Names, arguments and exit statuses are the RFC's. Each command is a thin call:

| Command | Workspace | Engine entry | Ports beyond `FsRead`, `Host` | Locks |
|---|---|---|---|---|
| `init` | — | `workspace::init` | `Fs` | — |
| `check` | project or home | `workspace::discover`, `manifest::read`, `lock::read`, `resolve`. With `--locked`, a lock that does not answer the file is `E0220` ([lock.md](lock.md)). In a project, each home-only table and `home/` is a note, `W0130` | — | — |
| `lock`, `update` | project or home | `lock::driver::ensure`; `pending` first, so a lock that answers ends there. `lock --check` is `pending` alone and `--locked` is `ensure_locked` | `Fs`, `Net`, `Spawn`; none with `--locked` and with `--check` on `lock` | workspace |
| `sync` | project or home | `lock::driver::ensure` unless `--locked`, `resolve`, `env::sync` | `Fs`, `Net`, `Spawn`, `Clock` | workspace, store shared |
| `run`, `shell` | project or home | `resolve`, `env::run` (`prepare`, `roots::pin`, `launch`) | the same | the same, then the process root |
| `plan` | home | `home_plan`, `deploy::preview` (observes and decides; performs nothing). With `--check`, exits 1 unless `apply` would do nothing | — | lifecycle shared |
| `apply` | home | `recover`, `stage`, `commit`, `converge` | `Fs`, `Net`, `Spawn`, `Clock` | workspace, lifecycle, store shared |
| `rollback` | home | `recover`, `rollback`, `converge` | `Fs`, `Spawn` | lifecycle |
| `generations`, `status` | home | `state::read` | — | lifecycle shared |
| `gc` | — | `gc::collect`; `gc::preview` with `--dry-run` | `Fs` | lifecycle, store |
| `doctor` | — | `store::verify`; with `--repair`, `gc`-style removal of corrupt objects | `Fs` with `--repair` | lifecycle, store |
| `self-update` | — | `update::replace_binary` | `Fs`, `Net`, `Clock` | — |

Reserved in 1.0.0 and answered with `E0701`: `add`, `remove`, `adopt`, `env`, `hook`. A name earlier versions had (`build`, `why-owns`, `store-verify`, `hooks`, `trust`, …) does not exist: clap's unknown-subcommand message is the answer, with no tombstone.

**Workspace discovery** is a pure function of the starting directory's ancestors and `Host`: the nearest `gripsack.toml` at or above `-C DIR` or the current directory; else the home workspace `${XDG_CONFIG_HOME:-~/.config}/gripsack`; `--home` skips the search. `plan`, `apply`, `rollback`, `generations` and `status` always use the home workspace.

- `workspace::discover` observes through `FsRead` from the root of the filesystem and then calls `workspace::choose`, which sees only a list of booleans (does this ancestor hold the file), whether the home workspace holds one and where it is among the ancestors. Links are followed while a directory is reached, so a workspace is known by a path with no link in it: started in `~/.config/gripsack` or in the repository it links to, a command is in the home workspace, and not in a project. `XDG_CONFIG_HOME` counts when it is an absolute path.
- With neither a project nor a home workspace the answer is one `E0404` that says how to create either. A start that is not a directory is `E0404` too, also when a home workspace exists.
- A diagnostic names a file of the workspace by its bare name when the command was started in the workspace, and by its whole path otherwise.
- Every directory from the root to the start has to be searchable, and none has to be readable: discovery reaches each one by name and lists none, and the port opens a directory that cannot be listed for lookups alone (`/home` at `0711`, a state directory of another user).

**`grip init [DIR]`** writes a starter `gripsack.toml` (a `[tools]` table with one commented tool) into DIR, the starting directory by default, which must exist. The file is written under another name and renamed without replacing, so a `gripsack.toml` that exists is never changed: that is `E0405`. **`grip init --home [DIR]`** makes the directory the home workspace: it keeps a `gripsack.toml` that is there (a fresh clone of a dotfiles repository needs nothing else), writes the starter otherwise, creates `home/`, and links `${XDG_CONFIG_HOME:-~/.config}/gripsack` to the directory unless it is that directory. Run again it does nothing. When another home workspace exists it refuses with `E0405` before it writes anything. It writes no environment.

**Environment of `plan` and `apply`:** the name given; `default` for the default; with no name, the environment of the current generation ([machines.md](machines.md)). A bare `--take-over` consents for every drifted destination of the plan, so it is written after the name.

**Who owns a path.** `grip status PATH` says whether a path is a destination of the current generation, and then its mode, the layer that supplies it and what it displaced. Without a path it also lists the records of `roots/displaced/`: each file that converge displaced without a manifest naming it, or could not put back, with its destination and the path `private/DIGEST/NAME` to copy it from (`DEP-22`). It is what `why-owns` was. Its `--json` comes with 1.3.0 (#327); until then a script reads the managed destinations from `grip plan --json`, which lists every destination of the plan with its action, also those with nothing to do.

**`plan --check`** is the read-only question "is this home what the workspace says": it exits 0 when the manifest equals the current generation's, every destination is `met`, no hook is due and no convergence is pending ([deploy.md](deploy.md), T7), and 1 otherwise. Per-destination drift in `status` is 1.3.0 (#325).

**Global options:** `-C DIR`, `--home`, `--locked`, `--yes`; `--json` on `check` and `plan`; `--check` on `lock`, `update`, `plan` and `self-update`.

**Exit status:** 0 success; 1 a `--check` found a difference; 2 anything else. `run` returns the command's own status.

## Rendering

- Text is rendered with `annotate-snippets`, the renderer rustc uses, to stderr; colour when stderr is a terminal and `NO_COLOR` is unset. The shape is fixed: `error[E0211]: message`, ` --> file:line:column`, the source line with the span underlined, `= note:` lines, one `= help:` line.
- `--json` writes one object to stdout: `{"diagnostics":[{"code":"E0211","severity":"error","message":…,"file":…,"start":…,"end":…,"line":…,"column":…,"notes":[…],"help":…}], …}`. Text and JSON come from the same `Diagnostic`.
- Progress lines (`Locking`, `Locked`, `Fetched`) go to stderr and never to a pipe that is not a terminal unless `--verbose`. Until a command writes to its `Output` (#483) they are written to stderr always.
- `lock` and `update` say one line per tool: `Locked NAME VERSION (ASSET)   COMMANDS` for a tool that is new or whose declaration changed, `Updated NAME OLD → NEW` for a pin that moved, `Dropped NAME` for a tool that left the file; a pin an update found where it was says nothing. Under `--check` the words are `Would lock`, `Would update` and `Would drop`. A commit is shown by its first twelve digits.
- A message states what is wrong in terms of the user's file. A help line gives text that can be pasted. No message mentions an internal type.

## Codes

A code keeps its meaning forever; codes are added, never reused or renumbered. `W` codes are warnings.

| Range | Area | Codes |
|---|---|---|
| `E01xx` | `gripsack.toml` | `E0101` TOML syntax or duplicate key · `E0102` unknown key · `E0103` wrong type · `E0104` unknown source or malformed tool string · `E0105` invalid name · `E0106` invalid path or destination · `E0107` invalid glob · `E0108` invalid version requirement · `E0109` key not valid for this source · `E0110` invalid download mirror (not an `https` prefix ending in `/`, or with credentials) · `E0111` invalid `host` (not a bare DNS name, or `github.com`) · `E0120` tool name used twice · `E0121` unknown tool · `E0122` unknown environment in the file · `E0123` `PATH` in `[env]` · `E0124` unsupported `schema` · `E0125` a hook's first line names no interpreter: `env NAME` that is no command or tool of the environment, or a line that is neither `#!/usr/bin/env NAME` nor an absolute path · `E0126` a `[files]` source is missing or its glob does not match exactly one entry · `E0127` invalid `extends` · `E0128` a file under `home/` or `home.NAME/` is hidden by a `[files]` entry · `E0129` one destination lies inside another or is given twice, also when the two spellings differ only in case · `W0130` home-only table in a project · `W0131` a `home.NAME/` directory matches no environment |
| `E02xx` | Lock and inference | `E0201` · `E0202` · `E0211` to `E0215` · `E0220` to `E0224` ([lock.md](lock.md), [select.md](select.md)) |
| `E03xx` | Fetch and integrity | `E0301` to `E0307`, `W0308` ([store.md](store.md)) |
| `E04xx` | Environments and workspaces | `E0401` to `E0404` ([env.md](env.md)) · `E0405` `init` would replace a `gripsack.toml` or a home workspace that exists, or cannot write |
| `E05xx` | Deployment | `E0501` to `E0509`, `W0510` to `W0512`, `E0513` ([deploy.md](deploy.md)) |
| `E06xx` | State, gc, doctor | `E0601` to `E0603` ([store.md](store.md), [gc.md](gc.md)) |
| `E07xx` | Command line | `E0701` reserved command, with the release that brings it |
| `E09xx` | Internal | `E0901` an invariant failed; this is a bug in grip |

## Claims

| ID | Statement | Kind | Evidence |
|---|---|---|---|
| `CLI-1` | `grip --help` and every `grip COMMAND --help` equal the checked-in snapshots, which equal the RFC's command table | test | `crates/gripsack/tests/help.rs::snapshots` |
| `CLI-2` | Every `Code` has a fixture whose rendered text and JSON are checked exactly | test | `crates/gripsack/tests/diagnostics.rs::every_code` |
| `CLI-3` | No file of `gripsack-cli` names `gripsack-host`, `std::fs`, `std::net`, `std::env` or `std::process` (but `ExitCode`); a command touches the world only through `Caps` | test | `scripts/check_architecture.py::commands_do_not_import_host`, which `--self-check` calibrates |
| `CLI-4` | The exit status is 1 only for a `--check` difference and 2 for every `Report` | test | `crates/gripsack/tests/exit.rs::mapping` |
| `CLI-5` | Workspace discovery finds the nearest file from any depth and never leaves the home workspace for home commands | test | `crates/gripsack-engine/tests/discover.rs::table`; `e2e/test_discovery.py` with the real binary |
| `CLI-6` | Every example on the website and in the RFC runs as written | test | `e2e/test_documented_examples.py::all` |
| `CLI-7` | `grip plan --check` exits 0 exactly when an `apply` at that moment would create no generation, write nothing and run no hook, and it writes nothing itself | test | `e2e/test_plan_check.py::agrees_with_apply` |
| `CLI-8` | Discovery lists no directory: a workspace is found below a directory the user may search and not read | test | `crates/gripsack-engine/tests/discover.rs::a_workspace_below_a_directory_that_cannot_be_listed_is_found`; the adapter in `crates/gripsack-host/src/fs/real.rs::a_directory_that_is_searchable_and_not_readable_is_passed_through`; the real binary as another user in `e2e/test_discovery.py::a_workspace_below_a_directory_another_user_cannot_list` |

## Errors

The registry above.

## Design

- **Functional core, imperative shell**: `main` is the only place that holds real authority, and it holds no logic.
- **Errors are values with identity.** A code is an enum variant, so adding a failure without a code, a fixture and a row here does not pass `check_spec.py`.
- **One renderer, one structure** for text and JSON, so they cannot disagree.
