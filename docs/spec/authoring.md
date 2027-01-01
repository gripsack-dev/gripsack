# Authoring (`add`, `remove`, `adopt` and `release`)

## Purpose

Authoring commands edit the workspace and nothing else. `grip add` and `grip remove` edit `gripsack.toml` in place by splicing whole lines at spans the reader already produces, complete `gripsack.lock` in memory, verify every affected `{ tool, path }` reference, and only then write the two files. `grip adopt PATH` takes home files into the workspace, so the next `grip apply` finds no drift; it never touches `$HOME` or `$GRIPSACK_HOME`. `grip release PATH` is its inverse: the path stays in the home as a plain file and leaves the workspace ([below](#release)).

## Code

`gripsack-kernel`: `adopt.rs`. `gripsack-manifest`: `edit/add.rs`, `edit/document.rs`, `edit/emit.rs`, `edit/equal.rs`, `edit/files.rs`, `edit/header.rs`, `edit/mod.rs`, `edit/references.rs`, `edit/release.rs`, `edit/remove.rs`, `edit/repin.rs`, `edit/scan.rs`, `edit/spec.rs`, `edit/splice.rs`, `edit/tables.rs`, `edit/verify.rs`. `gripsack-engine`: `author/mod.rs`, `author/paths.rs`, `author/release.rs`, `author/adopt.rs` and `author/adopt/` (`discover`, `observe`, `part`, `plan`, `write`). `gripsack-cli`: `commands/author.rs`.

## Interface

```rust
// gripsack-manifest::edit
pub struct ParsedSpec { pub name: ToolName, pub short: String, pub tool: Tool }
pub struct AddEdit {
    pub text: String,
    pub changed: bool,
    pub created_env: bool,
    pub repinned: Vec<ToolName>,
}
pub struct RemoveEdit { pub text: String, pub removed: Vec<ToolName> }

pub fn parse_spec(raw: &str, explicit_name: Option<&str>) -> Result<ParsedSpec, Diagnostic>;
pub fn add_tools(
    file: FileId,
    text: &str,
    env: Option<&EnvName>,
    specs: &[ParsedSpec],
) -> Result<AddEdit, Report>;
pub fn remove_tools(
    file: FileId,
    text: &str,
    names: &[&str],
    hook_first_lines: &BTreeMap<RelPath, Vec<u8>>,
    tool_commands: &BTreeMap<ToolName, Vec<String>>,
) -> Result<RemoveEdit, Report>;
pub fn add_file_rules(
    file: FileId,
    text: &str,
    env: Option<&EnvName>,
    entries: &[(Destination, FileValue)],          // "copy", "seed", "block" or { patch = "PATH" }
) -> Result<FileEdit, Report>;
pub fn parse_key(raw: &str) -> Result<KeyPath, Diagnostic>;
pub fn release_paths(                              // the workspace without the destinations `covers` names
    file: FileId,
    text: &str,
    lock: &Lock,
    env: Option<&EnvName>,
    listing: &WorkspaceListing,
    covers: &dyn Fn(&Destination) -> bool,
) -> Result<ReleaseEdit, Report>;

// gripsack-kernel::adopt
pub enum Want { Link, Copy, Seed, Block, Patch }
pub enum Source { Absent, Same, Other }
pub enum Why { Missing, NotAFile, Private, SourceDiffers, NotWorkspace, NoPart }
pub enum Adopt { Nothing, CopyIn, Overwrite, Refuse(Why) }
pub fn decide(
    planned: Option<Mode>,
    current: Option<&Entry>,
    live: &Live,
    source: Source,
    want: Want,
) -> Adopt;

// gripsack-engine::author
pub struct AddOutcome {
    pub resolved: Vec<driver::Line>,
    pub created_env: bool,
    pub repinned: Vec<ToolName>,
    pub warnings: Vec<Diagnostic>,
}
pub struct RemoveOutcome { pub removed: Vec<ToolName> }

pub fn add<F: Fs, N: Net, S: Spawn, P: Spool, L: Locks>(
    ws: &Workspace<F::Dir>,
    start: &Path,
    env: Option<&EnvName>,
    specs: &[ParsedSpec],
    caps: &LockCaps<'_, F, N, S, P, L>,
    sources: &mut Sources,
) -> Result<AddOutcome, Report>;

pub fn remove<F: Fs, N: Net, S: Spawn, P: Spool, L: Locks>(
    ws: &Workspace<F::Dir>,
    start: &Path,
    names: &[String],
    caps: &LockCaps<'_, F, N, S, P, L>,
    sources: &mut Sources,
) -> Result<RemoveOutcome, Report>;
```

## State and transitions

`gripsack-manifest::edit` is pure. `gripsack-engine::author` acquires the workspace lock (`workspace-HASH` under `$GRIPSACK_HOME/locks/`) exclusively, reads `gripsack.toml` and `gripsack.lock`, applies the edit in memory, completes the lock under `Request::Complete`, verifies every `{ tool = "NAME", path = "…" }` reference of added or re-pinned tools against the newly locked trees, and only then publishes `gripsack.toml` (`gripsack.toml.tmp`, sync, rename, sync dir) followed by `gripsack.lock` (`gripsack.lock.tmp`, sync, rename, sync dir).

A crash between the two renames leaves the new `gripsack.toml` with the previous `gripsack.lock`, which `grip lock` (or the next command) completes without losing edits.

### Adopt

Without a flag, a path the workspace has keeps its mode and a new one is linked. `--copy`, `--seed`, `--block` and `--patch KEYS` ask for a mode, and for a path the workspace does not have write the entry too.

| Path | What goes into the workspace | Where |
|---|---|---|
| Link, copy or seed | The file | Its source: `home/P`, `home.ENV/P` or the file its entry names |
| `block` | The lines between the markers, with `\n` ends and a last one: what a splice reads | The entry's file |
| `patch` | The values the file has for the keys of the patch and for `KEYS`, changed in place | The entry's file; for a new entry `files/P` or `files.ENV/P`, in the format its name says |

- A block needs its markers: the workspace cannot know which lines are meant. Without them the help says what to write.
- Keys written in `gripsack.toml` itself are changed there by hand.
- What was adopted is new content, so the next `grip apply` records a generation. It writes nothing at the path and asks for nothing, and after it `grip plan --check` exits 0.

### Release

`grip release PATH...` lets go of every destination at or below `PATH`, in the environment of the current generation. The home changes as [deploy.md](deploy.md#release) says. In the workspace:

1. `prepare` finds, before anything is written, what gives each path. The plan is computed, the first layer that gives one is taken away, and that is repeated until none does.
2. An entry goes with its lines, in each layer that has one. A file it names stays: other entries may use it.
3. A file under `home/` that is deployed because it is there goes itself, only when the destination shows its content (for a block, its lines). Otherwise `E0709` says how to keep either.
4. The home switches, then `gripsack.toml` is written, then the files go.

Cut short between the home and the workspace, the path is a plain file that is still declared. The same command again finishes it. The workspace lock and the lifecycle lock are held from before the first step to the last.

## Claims

| ID | Statement | Kind | Evidence |
|---|---|---|---|
| `EDIT-1` | `add_tools` returns a text that `read` accepts whose model is the old model plus or re-pinned with each tool; `remove_tools` returns a text whose model is the old model minus each tool | test | `crates/gripsack-manifest/tests/edit.rs::model_round_trip` |
| `EDIT-2` | Outside one inserted, updated or removed run of whole lines the bytes of `gripsack.toml` are unchanged, comments and alignment included | test | `crates/gripsack-manifest/tests/edit.rs::only_the_line`; `fuzz/src/manifest.rs` |
| `EDIT-3` | `remove_tools(add_tools(text))` is byte-identical to `text` when the target table existed | test | `crates/gripsack-manifest/tests/edit.rs::add_then_remove` |
| `EDIT-4` | A refused `add` or `remove` leaves `gripsack.toml` and `gripsack.lock` byte-identical, for every refusal and at every kill cut | test | `crates/gripsack-engine/tests/author.rs::refusal_writes_nothing`, `e2e/test_add.py::test_refused_changes_nothing` |
| `ADOPT-1` | If `adopt::decide` returns `CopyIn` or `Overwrite`, then for the entry the adopted file yields, `deploy::decide` returns `Nothing` or `Install` (never `Drift` or `Displace`) | lean | `Gripsack.Kernel.Adopt.no_drift`, `Gripsack.Kernel.Adopt.decide_spec` |
| `ADOPT-2` | `Overwrite` only when `source` is `Other` and the path is deployed in the mode it is planned in: for a link or a copy, by a `Link` or `Copy` entry with an unmet `Node` there; for a block or a patch, by an entry of that mode; for a seed, planned as one. `CopyIn` only when `source` is `Absent` | lean | `Gripsack.Kernel.Adopt.overwrite_and_copy_in_guard` |
| `ADOPT-3` | `adopt::decide` returns `Refuse` for `Live::Absent`, `Live::Other`, `Live::Stable` without a planned entry, a whole file asked for as a part, and a part asked for as a whole file | lean | `Gripsack.Kernel.Adopt.refuses_non_regular` |
| `ADOPT-4` | A killed `grip adopt` leaves each workspace file whole or absent and never modifies `$HOME` or `$GRIPSACK_HOME`; the same command again finishes it | test | `crates/gripsack-engine/tests/author.rs::adopt_table_and_kill_cuts`, `crates/gripsack-engine/tests/author.rs::an_adopt_cut_short_is_finished_by_the_next` |
| `ADOPT-6` | With the real binary, an edited block goes back into its source, edited keys into their file, and a new file is adopted as a seed or by some of its keys; the next `grip apply` needs no consent and writes nothing at the path, and `grip plan --check` then exits 0. A key is read as TOML reads one | test | `e2e/test_release.py::test_an_edited_block_goes_back_into_its_source`, `e2e/test_release.py::test_edited_keys_go_back_into_their_file`, `e2e/test_release.py::test_a_file_is_adopted_in_the_mode_asked_for`, `crates/gripsack-manifest/tests/release.rs::a_key_is_written_as_the_file_writes_it` |
| `EDIT-5` | `release_paths` removes the lines of the entries that give the path and no other byte, in every layer of the environment; it names the files that have to go and refuses one file of a tree and a form it does not edit. No file of the workspace goes that has content the home does not show | test | `crates/gripsack-manifest/tests/release.rs::an_entry_goes_with_its_lines_and_nothing_else`, `crates/gripsack-manifest/tests/release.rs::every_layer_that_gives_the_path_lets_it_go`, `crates/gripsack-manifest/tests/release.rs::what_no_line_says_is_refused`, `e2e/test_release.py::test_a_released_path_is_as_it_was_and_nobody_elses`, `e2e/test_release.py::test_a_release_says_nothing_of_other_paths_and_loses_no_source` |
| `ADOPT-5` | With the real binary, `grip adopt` leaves `$HOME` and `$GRIPSACK_HOME` byte-identical, and the subsequent `grip apply` installs without `--take-over` | test | `e2e/test_adopt.py::test_adopt_directory_and_apply_without_takeover`, `e2e/test_adopt.py::test_adopt_refusals_and_private_copy` |

## Errors

- `E0702` (`InvalidToolSpec`): malformed SPEC, `--name` given with multiple SPECs, `url:` without `--name`, or derived name not a valid `ToolName`.
- `E0703` (`AlreadyDeclared`): tool name already declared in the target table with a different source, declared alike in another layer (it needs no second declaration, or `extends`), or repeated in one `grip add` invocation. Another layer that declares the name for another version or source is no obstacle.
- `E0704` (`UnknownToolToRemove`): `grip remove` names a tool `gripsack.toml` does not declare, with did-you-mean help. A name several layers declare is removed from all of them.
- `E0705` (`ToolStillReferenced`): `grip remove` names a tool still referenced by `[files]`, `[env]`, `[hooks]` (`env`, `inputs`, or `#!/usr/bin/env NAME`), or a remaining tool's launcher.
- `E0706` (`UneditableTable`): target table is written as an inline table, dotted key, duplicate header, or other form `grip` does not edit; help shows the exact line to write by hand.
- `E0707` (`AdoptRefused`): `grip adopt` refuses a path outside `~`, missing, symlink/directory/special file, private (`0600`/`0700`) without `--copy`, a command, a `{ tool }`, whole-directory or external-link destination, a mode other than the one the path is managed in, a block without its markers, or keys the file does not have; help states what to write or run instead.
- `E0708` (`AdoptConflict`): the workspace already holds a different file at `home/P` (or `home.ENV/P`) for an unplanned or unapplied path; nothing is overwritten.
- `E0709` (`ReleaseRefused`): `grip release` names a path that is not managed, a command, a link to a directory, one file of a tree an entry names, or a path whose file under `home/` has other content; nothing is changed.
- `E0126` (`FilesSource`): a `{ tool = "NAME", path = "…" }` reference in `[files]`, `[env]`, or `[hooks]` fails to match exactly one entry of the newly locked tool tree (`#800`).
- `E0220` (`LockNotSettled`): `--locked` refuses `grip add` and `grip remove` before editing.

## Design

- **No second TOML parser.** `edit/` splices byte ranges over the spans `syntax::parse` already produces and verifies every edited output through `gripsack_manifest::read` before returning it (`EDIT-1`), keeping `gripsack-manifest`'s closed dependency list (`toml`, `sha2`).
- **In-place re-pin (`#800`).** Re-running `grip add` for a tool already declared in the same target table with the same source updates its version in place (string or table `version`) and checks every `{ tool, path }` reference against the newly locked tree before writing either file.
- **Keep empty headers.** `remove_tools` deletes only the tool's entry lines (or `[tools.NAME]` sub-table from its header to the line before the next header) and leaves empty table headers intact, preserving `EDIT-3`.
