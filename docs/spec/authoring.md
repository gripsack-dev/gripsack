# Authoring (`add`, `remove`, and `adopt`)

## Purpose

Authoring commands edit the workspace and nothing else. `grip add` and `grip remove` edit `gripsack.toml` in place by splicing whole lines at spans the reader already produces, complete `gripsack.lock` in memory, verify every affected `{ tool, path }` reference, and only then write the two files. `grip adopt PATH` copies regular home files into `home/` (or `home.ENV/`), optionally adding `"~/P" = "copy"` under `[files]` for `--copy`, so the next `grip apply` installs without drift and without touching `$HOME` or `$GRIPSACK_HOME`.

## Code

`gripsack-kernel`: `adopt.rs`. `gripsack-manifest`: `edit/add.rs`, `edit/emit.rs`, `edit/equal.rs`, `edit/files.rs`, `edit/header.rs`, `edit/mod.rs`, `edit/references.rs`, `edit/remove.rs`, `edit/repin.rs`, `edit/scan.rs`, `edit/spec.rs`, `edit/splice.rs`, `edit/tables.rs`, `edit/verify.rs`. `gripsack-engine`: `author/mod.rs`, `author/adopt.rs` and `author/adopt/` (`paths`, `discover`, `observe`, `plan`, `write`). `gripsack-cli`: `commands/author.rs`.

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
    entries: &[(Destination, &str)],
) -> Result<FileEdit, Report>;

// gripsack-kernel::adopt
pub enum Want { Link, Copy }
pub enum Source { Absent, Same, Other }
pub enum Why { Missing, NotAFile, Private, SourceDiffers, NotWorkspace }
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

## Claims

| ID | Statement | Kind | Evidence |
|---|---|---|---|
| `EDIT-1` | `add_tools` returns a text that `read` accepts whose model is the old model plus or re-pinned with each tool; `remove_tools` returns a text whose model is the old model minus each tool | test | `crates/gripsack-manifest/tests/edit.rs::model_round_trip` |
| `EDIT-2` | Outside one inserted, updated or removed run of whole lines the bytes of `gripsack.toml` are unchanged, comments and alignment included | test | `crates/gripsack-manifest/tests/edit.rs::only_the_line`; `fuzz/src/manifest.rs` |
| `EDIT-3` | `remove_tools(add_tools(text))` is byte-identical to `text` when the target table existed | test | `crates/gripsack-manifest/tests/edit.rs::add_then_remove` |
| `EDIT-4` | A refused `add` or `remove` leaves `gripsack.toml` and `gripsack.lock` byte-identical, for every refusal and at every kill cut | test | `crates/gripsack-engine/tests/author.rs::refusal_writes_nothing`, `e2e/test_add.py::test_refused_changes_nothing` |
| `ADOPT-1` | If `adopt::decide` returns `CopyIn` or `Overwrite`, then for the entry the adopted file yields, `deploy::decide` returns `Nothing` or `Install` (never `Drift` or `Displace`) | lean | `Gripsack.Kernel.Adopt.no_drift`, `Gripsack.Kernel.Adopt.decide_spec` |
| `ADOPT-2` | `Overwrite` only when `current` is a `Link` or `Copy` entry, `live` is an unmet `Node`, and `source` is `Other`; `CopyIn` only when `source` is `Absent` | lean | `Gripsack.Kernel.Adopt.overwrite_and_copy_in_guard` |
| `ADOPT-3` | `adopt::decide` returns `Refuse` for `Live::Absent`, `Live::Other`, `Live::Stable` without a planned entry, `Mode::Block`, and `Live::Span` | lean | `Gripsack.Kernel.Adopt.refuses_non_regular` |
| `ADOPT-4` | A killed `grip adopt` leaves each workspace file whole or absent and never modifies `$HOME` or `$GRIPSACK_HOME` | test | `crates/gripsack-engine/tests/author.rs::adopt_table_and_kill_cuts` |
| `ADOPT-5` | With the real binary, `grip adopt` leaves `$HOME` and `$GRIPSACK_HOME` byte-identical, and the subsequent `grip apply` installs without `--take-over` | test | `e2e/test_adopt.py::test_adopt_directory_and_apply_without_takeover`, `e2e/test_adopt.py::test_adopt_refusals_and_private_copy` |

## Errors

- `E0702` (`InvalidToolSpec`): malformed SPEC, `--name` given with multiple SPECs, `url:` without `--name`, or derived name not a valid `ToolName`.
- `E0703` (`AlreadyDeclared`): tool name already declared in the target table with a different source, declared alike in another layer (it needs no second declaration, or `extends`), or repeated in one `grip add` invocation. Another layer that declares the name for another version or source is no obstacle.
- `E0704` (`UnknownToolToRemove`): `grip remove` names a tool `gripsack.toml` does not declare, with did-you-mean help. A name several layers declare is removed from all of them.
- `E0705` (`ToolStillReferenced`): `grip remove` names a tool still referenced by `[files]`, `[env]`, `[hooks]` (`env`, `inputs`, or `#!/usr/bin/env NAME`), or a remaining tool's launcher.
- `E0706` (`UneditableTable`): target table is written as an inline table, dotted key, duplicate header, or other form `grip` does not edit; help shows the exact line to write by hand.
- `E0707` (`AdoptRefused`): `grip adopt` refuses a path outside `~`, missing, symlink/directory/special file, private (`0600`/`0700`) without `--copy`, or a `block`/command/`{ tool }`/external-link destination; help states what to write or run instead.
- `E0708` (`AdoptConflict`): the workspace already holds a different file at `home/P` (or `home.ENV/P`) for an unplanned or unapplied path; nothing is overwritten.
- `E0126` (`FilesSource`): a `{ tool = "NAME", path = "…" }` reference in `[files]`, `[env]`, or `[hooks]` fails to match exactly one entry of the newly locked tool tree (`#800`).
- `E0220` (`LockNotSettled`): `--locked` refuses `grip add` and `grip remove` before editing.

## Design

- **No second TOML parser.** `edit/` splices byte ranges over the spans `syntax::parse` already produces and verifies every edited output through `gripsack_manifest::read` before returning it (`EDIT-1`), keeping `gripsack-manifest`'s closed dependency list (`toml`, `sha2`).
- **In-place re-pin (`#800`).** Re-running `grip add` for a tool already declared in the same target table with the same source updates its version in place (string or table `version`) and checks every `{ tool, path }` reference against the newly locked tree before writing either file.
- **Keep empty headers.** `remove_tools` deletes only the tool's entry lines (or `[tools.NAME]` sub-table from its header to the line before the next header) and leaves empty table headers intact, preserving `EDIT-3`.
