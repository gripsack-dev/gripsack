---
rfc: "2026-12-09-adopt-into-home"
title: "grip adopt copies a home file into the workspace and leaves the apply to you"
status: accepted
implementation: not-started
authors: [Claude Fable 5.2]
created: 2026-12-09
updated: 2026-12-29
issue: https://github.com/gripsack-dev/gripsack/issues/487
milestone: "1.6: authoring comfort"
supersedes: ["2026-08-29-grip-adopt"]
superseded_by: []
blocked_on: []
---

# RFC: grip adopt copies a home file into the workspace and leaves the apply to you

## Summary and motivation

The [1.0 RFC](2026-12-04-gripsack-0-7.md) keeps `adopt`, "simpler: copy `~/X` to `home/X`; identical bytes need no take-over. Returns in 1.1.0", and fixes the row `grip adopt PATH`. Every drift message of 1.0 already names it: `E0501` "shows `adopt` and `--take-over`" ([deploy.md](../spec/deploy.md), Errors). 1.0 answers the command with `E0701` and the help "copy the file into `home/` and run `grip apply --take-over PATH`".

Decision: `grip adopt PATH` writes the workspace and nothing else. It copies what stands at a home path into the workspace so that the next `grip apply` finds the same bytes there and installs without consent. It never writes `$HOME` and never creates a generation. It refuses whenever the next apply would report drift.

The 0.x design ([Reversible adoption](2026-08-29-grip-adopt.md)) generated TypeScript and bound approvals; none of it exists in 1.0. This RFC replaces it.

Two texts disagree and this RFC picks one. #487 says "show the plan for the adopted paths and apply on confirmation (`--yes`)". The RFC's 1.0.4 amendment says "`grip adopt PATH` in 1.1 copies it into `home/` and the next `apply` does the rest". The second holds: `plan` and `apply` stay the only commands that change `$HOME`, and 1.0 has no prompt anywhere (`--yes` is parsed and read by nothing on `main`, `crates/gripsack-cli/src/cli.rs`).

## Observable behaviour

```console
$ grip adopt ~/.config/helix
     Adopted 20 files into home/.config/helix
             20 destinations will be linked, none taken over
   = run `grip apply`
$ grip plan --check; echo $?
1
$ grip apply
     Applied generation 8
```

| The path | What stands there | `adopt` does |
|---|---|---|
| Not a destination of the workspace | A regular file that group or others can read | Copies bytes and executable bit to `home/P`. No manifest line: the default mode is `link` |
| Not a destination | A regular file with no bit for group or others | Refuses (`E0707`): a link resolves into the shared store and is never private (D-0037, D-0060). Help: `grip adopt --copy PATH` |
| Not a destination, `--copy` | A regular file | Copies to `home/P` and adds `"~/P" = "copy"` to `[files]` |
| A `link` or `copy` destination, already met | — | Nothing; says so; exit 0 |
| A `link` or `copy` destination whose live file differs from its workspace source | A regular file | Writes the live bytes over the source file the plan names (`home/P`, `home.NAME/P` or the path of `{ copy = "…" }`): your version becomes the source. The old source bytes are the current generation's object, so they are still in the store |
| A directory | Regular files and directories | Each regular file as above, all validated before the first write |
| A `block` destination | — | Refuses (`E0707`): the block's source is edited by hand. Adopting the whole file as a block would splice the file into itself |
| A command, a `{ tool }` entry, an external link | — | Refuses (`E0707`): the source is not a workspace file |
| Anything | A symlink, a device, a socket, a FIFO; nothing | Refuses (`E0707`). For a symlink with an absolute target the help is the [`{ symlink = "TARGET" }`](2026-12-05-external-symlink.md) line |
| Outside `~` | — | Refuses (`E0707`) with the `[files]` line to write, as #487 says |
| Not a destination | The workspace already has a different `home/P` | Refuses (`E0708`): both files are named; nothing is overwritten |

- `-e ENV` writes under `home.ENV/` and `[environments.ENV.files]` ([machines.md](../spec/machines.md)). Without it the default layer.
- A file that `[home] exclude` (or the shared list of the [exclude RFC](2026-12-09-shared-exclude.md)) leaves out is not copied and is counted on a `Left out` line: it would not deploy.
- Empty directories are not adopted: a directory is never owned.
- Exit status 0, or 2 for a refusal. A refusal writes nothing.
- The guarantee: after `adopt` returns 0, `grip plan` shows `install` or `nothing` with `takes_over: false` for every adopted destination, unless the live file changed in between. Never `drift`.

## Proof obligations

One new ring 0 decision, `gripsack_kernel::adopt::decide`, in the vocabulary `deploy.rs` already has:

```rust
pub enum Want { Link, Copy }
pub enum Source { Absent, Same, Other }                 // the workspace file that would supply the destination, against the live object
pub enum Adopt { Nothing, CopyIn, Overwrite, Refuse(Why) }
pub enum Why { Missing, NotAFile, Private, SourceDiffers, NotWorkspace }
pub fn decide(planned: Option<Mode>, current: Option<&Entry>, live: &Live, source: Source, want: Want) -> Adopt;
```

Lean, over the Aeneas translation (claims for `authoring.md`; IDs proposed):

| ID | Theorem | Mutant that must fail |
|---|---|---|
| `ADOPT-1` | No drift. If `decide` returns `CopyIn` or `Overwrite`, then for the entry `to` that the adopted file yields (the live object, `want`'s mode, `private` false for a link and the live private bit for a copy), `deploy::decide(current, Some(to), live)` is `Nothing` or `Install`: never `Drift`, never `Displace` | Return `CopyIn` for a private node with `Want::Link` |
| `ADOPT-2` | `Overwrite` only when `current` is a `Link` or `Copy` entry, the live object is a `Node` that is not `met`, and `source` is `Other`. `CopyIn` only when `source` is `Absent` | `Overwrite` with `current = None` |
| `ADOPT-3` | `decide` returns `Refuse` for `Live::Absent`, `Live::Other`, `Live::Stable` without a planned entry, a `Block` mode and a `Span` | Treat `Other` (a directory, a device) as a node |

Two more claims are tests: `ADOPT-4`, a killed adoption leaves each workspace file whole or absent; `ADOPT-5`, `adopt` leaves `$HOME` and `$GRIPSACK_HOME` byte-identical.

`ADOPT-1` composes with `DEP-1` (`Gripsack.Kernel.Deploy.decide_writes_only`): the apply after an adoption writes only over an object that is `same`. Tested, not proved: that the engine builds `Live` and `Source` from the real files (the observer of `deploy/observe.rs`, reused), that copies preserve bytes and the executable bit, and that the walk applies the exclude lists. Host assumption: the workspace is written by temporary and `rename_noreplace`, A1.

## Design and boundaries

- **Ring 0:** `adopt.rs`, proved before anything calls it.
- **Ring 1:** `home_plan` is reused unchanged to answer "how does the workspace plan this destination", and again over the listing with the adopted files added, to check `E0106`, `E0128` and `E0129` before the first write. It is pure over a `WorkspaceListing` ([manifest.md](../spec/manifest.md), Sans-IO), so no file needs to exist for the check. The `[files]` line of `--copy` is written by the line editor of the [add and remove RFC](2026-12-09-add-and-remove.md).
- **Ring 2:** `author/adopt.rs` (new). Under the workspace lock and the lifecycle lock held shared: observe each path without following a link (`deploy/observe.rs`), call `adopt::decide`, validate all, then perform: create directories, write each file beside its final name and `rename_noreplace` it; `Overwrite` is write-temporary, sync, rename. Ports: `FsRead` on `$HOME`, `Fs` on the workspace only. It has no port that can write `$HOME` or the state directory.
- **Ring 4:** `commands/author.rs`: `adopt PATH [--copy] [-e ENV]`. It prints the count and one `deploy::preview` summary for the adopted destinations.
- **Codes** (proposed): `E0707` the path cannot be adopted, with the reason and what to write · `E0708` the workspace already holds a different file for it.
- [cli.md](../spec/cli.md): `adopt` leaves the reserved list; the options table gains its row.

## Compatibility and reversibility

No format changes: the workspace files written are ones a user could write, and 1.0 reads them. No lock, state, generation or plan JSON change. To undo an adoption before applying, delete the copied files (`git clean`, `git checkout`). After applying, `grip rollback` returns the destination to what stood there: an install over `same` bytes replaces a file with equal content, so nothing is displaced and nothing is lost.

The legacy RFC is marked `superseded_by` this one when it is accepted; its 0.x implementation is already `removed` in fact and the registry row should say so.

## Alternatives

- **Apply on confirmation** (#487). It adds the first prompt to the product and a second command that writes `$HOME`. One more command typed is the cost of not doing so. If the owner prefers it, `adopt --apply` can be added later without changing this contract.
- **Move instead of copy.** The live file would be gone until an apply: a window in which the application has no configuration.
- **Choose `copy` automatically for a private file.** The mode decides whether edits survive, so it is intent and is never inferred (1.0 RFC, "Default mode").
- **`--block`.** A block is authored. See the table.
- **Adopt symlinks as symlinks.** A relative target would resolve from `store/DIGEST/` once deployed and mean something else.
- **Leave it unchanged.** `E0501` would keep recommending a command that does not exist.

## Evidence and rollout

1. Spec: `authoring.md` (the table above, `ADOPT-1` to `ADOPT-5`), `cli.md`, `deploy.md` (the `E0501` help names a real command).
2. Kernel `adopt.rs`, translation, `proofs/Kernel/Adopt.lean`, `Audit.lean`, three mutants. Nothing calls it.
3. Engine driver over `MemFs`: every row of the table, kill cuts (`ADOPT-4`: a killed adoption leaves each workspace file whole or absent and `$HOME` untouched).
4. CLI and `e2e/test_adopt.py` with the real binary: a directory of 20 files (20 files under `home/`, no manifest change, after apply 20 stable links with the same content); a drifted copy (the workspace file has the edit and `plan --check` exits 0 after apply); a `0600` file refused, then adopted with `--copy`; `ADOPT-5`: `$HOME` and `$GRIPSACK_HOME` are byte-identical before and after `adopt`.

## Unresolved questions

1. **Apply or not.** Recommendation: not (above).
2. **A drifted block.** "Your version becomes the source" could copy the text between the markers back to the block's source. Recommendation: refuse in 1.1; additive later.
3. **One PATH or several.** The 1.0 table says `PATH`. Recommendation: one in 1.1; `PATH…` accepts more later.
4. **`-e ENV`.** Recommendation: include; without it a machine-only file cannot be adopted into its layer.
5. **Does the legacy RFC's registry row change to `removed`?** Recommendation: yes, in the PR that merges this draft.

## Decision log

2026-12-09: Draft for owner review. Not accepted; no implementation.

2026-12-29: **Accepted** by owner for Milestone `1.6: authoring comfort` with all recommendations: never applies automatically; single `PATH` with `--copy` and `-e ENV`; refuses private files without `--copy` (`E0707`) and drifted `block` destinations; respects `[files] exclude` (#713); marks legacy `2026-08-29-grip-adopt.md` `superseded` / `removed` in the registry.
