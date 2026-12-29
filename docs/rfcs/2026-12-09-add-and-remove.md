---
rfc: "2026-12-09-add-and-remove"
title: "grip add and grip remove edit the file as you would have typed it"
status: accepted
implementation: not-started
authors: [Claude Fable 5.2]
created: 2026-12-09
updated: 2026-12-29
issue: https://github.com/gripsack-dev/gripsack/issues/486
milestone: "1.6: authoring comfort"
supersedes: []
superseded_by: []
blocked_on: []
---

# RFC: grip add and grip remove edit the file as you would have typed it

## Summary and motivation

The [1.0 RFC](2026-12-04-gripsack-0-7.md) fixes two rows of the command table for 1.1.0: `grip add SPEC… [-e ENV]` and `grip remove NAME…`, "Edit `[tools]` and the lock". 1.0 answers both with `E0701` (`crates/gripsack-cli/src/commands/mod.rs`, `reserved("add", "1.1.0", EDIT)`). The names and arguments are decided. This RFC decides what is not: what a SPEC is, how the tool is named, where the line goes, what is refused, what is printed and which codes say so.

An issue alone is not enough because each of these is a CLI contract that 1.1.0 freezes: a later release may accept more and may not refuse what 1.1.0 accepted ([compatibility table](2026-12-04-gripsack-0-7.md#compatibility-and-reversibility)).

Not decided here: a registry or bare names (`grip add ripgrep`), declined in [#493](https://github.com/gripsack-dev/gripsack/issues/493); flags that write the table form (`--asset`, `--bin`); `--json`, which is 1.3 ([#327](https://github.com/gripsack-dev/gripsack/issues/327)).

## Observable behaviour

Before (1.0.4):

```console
$ grip add github:sharkdp/bat
error[E0701]: `grip add` is reserved and arrives in 1.1.0
  = help: until then, edit `[tools]` in `gripsack.toml` and run `grip lock`
```

After:

```console
$ grip add github:sharkdp/bat conda:python@3.13
       Added bat 0.26.1 (bat-v0.26.1-x86_64-unknown-linux-musl.tar.gz)   bat
       Added python 3.13.1 (conda-forge, 31 packages)   python, python3
$ git diff --stat
 gripsack.lock | 24 ++++++++++++++++++++++++
 gripsack.toml |  2 ++
$ grip remove bat
     Removed bat
```

- **SPEC** is the short form of [manifest.md](../spec/manifest.md): `KIND:LOCATION[@VERSION]`, `KIND` one of `github conda git url path`. One shorthand: a SPEC with no `:` that is exactly `OWNER/REPO[@VERSION]` by the `Owner` and `Repo` grammars means `github:`. The file always gets the explicit `github:` line. Anything else is refused with the grammar (`E0702`).
- **Name.** `--name NAME` (one SPEC only), else derived: `github:` the repository name, `conda:` the package name, `git:` the last path segment without `.git`, `path:` the last component; each in ASCII lower case. The result must be a `ToolName` as it stands. `url:` has no derived name and needs `--name`. No valid name: `E0702` with `--name NAME` in the help line. A name the file already declares, in any environment: `E0703`, with a label at the existing line.
- **Where.** `[tools]`, or `[environments.ENV.tools]` with `-e ENV` (`-e default` is `[tools]`). The line is added after the last entry of that table. A missing table is added at the end of the file after one empty line. When every entry of the table has its `=` in one column and the new name fits, the new line is padded to that column; otherwise it has one space on each side of `=`. No other byte of the file changes.
- **The lock.** After the edit the command completes the lock exactly as `grip lock` does: the request is `Complete`, so the new tool is `Resolve` and every other tool is `Keep` (`LOCK-2`, [lock.md](../spec/lock.md)). The tool's objects are in the store afterwards, as after `grip lock`.
- **All or nothing.** Several SPECs are one edit and one lock completion. If any SPEC is refused, or inference refuses (`E0211` and the rest, unchanged, with the `asset` line to write), neither file changes.
- **`--locked`** refuses with `E0220` and writes nothing: the lock would change.
- **`grip remove NAME…`** deletes the declaration, wherever it is (tool names are unique in the file, `E0120`), and completes the lock, which drops the block (`Dropped`, said as `Removed NAME`). A name that is not declared is `E0704`. A tool that a `[files]` entry, a hook's `env`, a hook's first line (`#!/usr/bin/env NAME`, `HOOK-1`) or, later, a launcher or an `[env]` reference still names is `E0705`, with a label at each such line. Nothing is written.
- **A form the editor does not edit** is refused with `E0706` and the exact line to write by hand: an inline `tools = { … }`, dotted keys (`tools.bat = "…"`), a target table that appears twice through dotted headers. `[tools.NAME]` sub-tables are fine: `add` appends to `[tools]` (adding the header when only sub-tables exist) and `remove` deletes the sub-table from its header to the line before the next header.
- **In the home workspace** the last line says ``run `grip apply` to deploy``. Nothing in `$HOME` and no generation changes.
- Exit status: 0, or 2 for every refusal.

`add` then `remove` of the same name leaves both files byte-identical when the target table existed before. When `add` created the table, the empty header stays.

## Proof obligations

No ring 0 decision changes. Which pins move is `lock::plan` under `Complete`; `LOCK-1` and `LOCK-2` (`Gripsack.Kernel.Lock.plan_covers`, `plan_minimal`, `plan_complete_moves_nothing`) already say that the added tool is resolved, a removed one dropped and nothing else moves. Their mutants stay.

The edit is ring 1 and is tested, not proved, as the reader is (D0 of the 1.0 RFC: "the reader, the lock, inference, discovery and shell activation get no proofs"). New claims for the new spec `authoring.md` (IDs proposed):

| ID | Statement | Kind | Evidence |
|---|---|---|---|
| `EDIT-1` | `add(text, table, name, spec)` returns a text that `read` accepts and whose model is the old model plus that tool; `remove` the old model minus it | test | `crates/gripsack-manifest/tests/edit.rs::model_round_trip`, property over the reader's corpus |
| `EDIT-2` | Outside one inserted or removed run of whole lines the bytes are unchanged, comments and alignment included | test | `crates/gripsack-manifest/tests/edit.rs::only_the_line`; `fuzz/fuzz_targets/manifest.rs` extended |
| `EDIT-3` | `remove(add(text))` is `text` when the target table existed | test | `crates/gripsack-manifest/tests/edit.rs::add_then_remove` |
| `EDIT-4` | A refused `add` or `remove` leaves `gripsack.toml` and `gripsack.lock` byte-identical, for every refusal and at every kill cut | test | `crates/gripsack-engine/tests/author.rs::refusal_writes_nothing`, `e2e/test_add.py::refused_changes_nothing` |

A mutant that re-serialises the document (dropping a comment) must fail `EDIT-2`; one that writes the manifest before the lock is resolved must fail `EDIT-4`.

## Design and boundaries

- **Ring 1, `gripsack-manifest`: `edit.rs`** (new). Pure: `add(text, target, name, spec) -> Result<String, Report>` and `remove(text, name) -> Result<String, Report>` over the spanned tree `syntax.rs` already builds (`toml::de::DeTable::parse`, D-0004). The edit is a splice of whole lines at spans; it never re-serialises. It then calls `read` on its own output and compares models (`EDIT-1`); a mismatch is `E0901` and nothing is written. No new dependency: `gripsack-manifest` keeps `allowed-deps = ["toml", "sha2"]` (`crates/gripsack-manifest/Cargo.toml`).
- **Ring 2, `gripsack-engine`: `lock/driver.rs`** gains an entry that completes the lock for a manifest held in memory. Today `ensure` reads both files itself under the workspace lock. The author driver (`author/mod.rs`, new) takes the workspace lock, reads both files, edits in memory, resolves, and only then writes: `gripsack.toml.tmp`, sync, rename; then `gripsack.lock.tmp`, sync, rename. A crash between the two renames leaves a new manifest and a stale lock, which is a state 1.0 already defines: the next command completes the lock.
- **Ring 4, `gripsack-cli`: `commands/author.rs`** (new): `add`, `remove`. `cli.rs` replaces `Add(Reserved)` and `Remove(Reserved)` with real argument types; the two leave the reserved list of [cli.md](../spec/cli.md) and enter `--help` (`CLI-1`, `scripts/test_command_table.py`).
- **Codes** (next free in `E07xx`; numbers proposed): `E0702` not a tool SPEC, or no name can be derived · `E0703` the name is already declared · `E0704` `remove` of an undeclared tool · `E0705` the tool is still referred to · `E0706` the table is written in a form `grip` does not edit. Each gets a fixture directory under `crates/gripsack/tests/fixtures/diagnostics/` (`CLI-2`). `E0120`, `E0121` and `E0221` keep their meanings and are not reused for command-line causes.
- **Output** follows [cli.md](../spec/cli.md), Rendering: the `Added` and `Removed` lines are what the command was asked to say, so they go to stderr always; `Added` has the shape of `Locked`.

## Compatibility and reversibility

Both files written are files 1.0 reads: `add` writes one short-form line and one ordinary lock block. No manifest key, lock field, state or plan JSON member is added. A 1.0 `grip` in the same workspace keeps working. The commands stop answering `E0701`; `E0701` itself stays for `env` and `hook`.

What becomes contract in 1.1.0: the SPEC grammar and shorthand, the name derivation, the placement rule, the five codes. The derivation may later name more (a `url:` rule) and may not rename what it named. Undoing the feature would mean reserving the names again, which the 1.0 RFC forbids.

## Alternatives

- **`toml_edit`** (what #486 named). It preserves formatting, but it is a second TOML parser whose acceptance can differ from the reader's, and a new entry in a closed dependency list. A line splice at spans the reader already has needs neither, and `EDIT-1` checks the result with the one reader.
- **Flags for the table form** (`--asset GLOB`, `--bin NAME`). Each flag is a second spelling of a manifest key. When inference refuses, the diagnostic already gives the line to write.
- **Edit only, lock later.** Then `add` cannot say what it added, and an ambiguous asset is found by the next command instead of this one.
- **Choose interactively among candidates.** A prompt is a second way to state `asset`, absent from a script. Refuse and show the line.
- **Leave it unchanged.** The 1.0 RFC promised the commands for 1.1.0.

## Evidence and rollout

1. Spec: `docs/spec/authoring.md` (new: purpose, code list, the edit rules, `EDIT-1` to `EDIT-4`), `cli.md` (command rows, options, codes), registry row.
2. `gripsack-manifest::edit` with its tests and fuzz extension. Nothing calls it.
3. The in-memory lock completion and the author driver, over the fakes, with kill cuts.
4. The commands, help snapshots, fixtures for five codes, `e2e/test_add.py`: a commented, hand-aligned file changes by one line; `add` then `remove` is byte-identical; `add -e docs` creates the table; an ambiguous release changes nothing; README example added to `CLI-6`.

Finish line: the owner's dotfiles fixture gains and loses a tool with a one-line diff each way.

## Unresolved questions

1. **Does `-e ENV` create an environment that the file does not have?** #486's acceptance says the table is created. A typo then creates an environment silently. Options: create and say `(new environment)` on the `Added` line; or refuse with `E0402` unless the environment exists. Recommendation: create and say so, as `uv add --group` does; `remove` undoes it.
2. **`url:` without `--name`.** Recommendation: refuse (grammars start narrow, D-0040). A rule can be added later.
3. **The alignment rule.** Recommendation: as written. The alternative is always one space, which breaks the look of an aligned file such as the RFC's dotfiles example.
4. **Does `remove` delete a table header it leaves empty?** Recommendation: no; one rule, and an empty table is valid.

## Decision log

2026-12-09: Draft for owner review. Not accepted; no implementation.

2026-12-29: **Accepted** by owner for Milestone `1.6: authoring comfort` with all recommendations: `-e ENV` creates a missing `[environments.ENV.tools]` table noting `(new environment)`; `url:` requires `--name`; preserve `=` column alignment when aligned; `remove` keeps empty table headers; carries `#800` in-place re-pin of an existing tool name with `{ tool, path }` reference verification (`E0126` with nothing written if broken).
