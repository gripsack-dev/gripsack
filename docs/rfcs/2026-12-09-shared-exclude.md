---
rfc: "2026-12-09-shared-exclude"
title: "One exclude list for every [files] tree"
status: accepted
implementation: not-started
authors: [Claude Fable 5.2]
created: 2026-12-09
updated: 2026-12-29
issue: https://github.com/gripsack-dev/gripsack/issues/713
milestone: "1.6: authoring comfort"
supersedes: []
superseded_by: []
blocked_on: []
---

# RFC: One exclude list for every [files] tree

## Summary and motivation

`[home] exclude` applies to the mirrored trees `home/` and `home.NAME/` only (`crates/gripsack-manifest/src/home.rs::home_files`). A tree named in `[files]` takes only its own `exclude` (`lower/files.rs`). A porter's `{ copy = ".claude/skills/" }` deployed every `.venv` and `__pycache__` in the checkout, about 7,600 files, until `exclude` was repeated on the entry ([#713](https://github.com/gripsack-dev/gripsack/issues/713)).

Decision: `[files]` takes a key `exclude`, a list that every workspace tree named in `[files]` leaves out, in addition to the entry's own. `[home] exclude` keeps its 1.0 meaning exactly. `.gitignore` is not read.

A short RFC and not a decision record, because it adds a manifest key, and the manifest is contract ([rfcs/README.md](README.md)).

## Observable behaviour

```toml
[home]
exclude = [".DS_Store", "*.swp"]            # home/ and home.NAME/, as in 1.0

[files]
exclude = [".venv", "__pycache__", ".DS_Store"]
"~/.claude/skills" = { copy = ".claude/skills/" }
"~/.config/nvim"   = { link = "nvim/", exclude = ["*.bak"] }
```

- The list holds globs with the grammar and the matching of `[home] exclude`: a glob that matches a path or any of its ancestors, relative to the tree's root (`home.rs::excluded`).
- It applies to each `link` and `copy` tree whose source is a workspace directory, in `[files]` and in every `[environments.NAME.files]`. A tree is filtered by the union of the list and its own `exclude`.
- It does not apply to: `home/` trees (they have `[home] exclude`); single-file entries; blocks; `{ link = "dir/", whole = true }` (one link; nothing to filter); `{ tool = … }` entries, linked or copied (a tool's tree is not a checkout; a copied one takes its own `exclude`, [tool copy RFC](2026-12-09-tool-copy.md)).
- `exclude` is not a destination: a destination starts with `~/` or `/` (`Destination`, [manifest.md](../spec/manifest.md)), so the bare key was `E0102` in 1.0 and is free.
- `[environments.NAME.files] exclude` is refused in 1.1 (`E0102`, with help naming `[files] exclude`).
- A 1.0 `grip` refuses the file (`E0102`).
- `grip adopt` leaves out what the list would leave out ([adopt RFC](2026-12-09-adopt-into-home.md)).

## Proof obligations

No ring 0 change. Which files a tree yields is ring 1 (`home_plan`), tested. Claim (ID proposed):

| ID | Statement | Kind | Evidence |
|---|---|---|---|
| `MAN-11` | A `[files]` tree yields the files it yields in 1.0 minus those that `[files] exclude` matches; a manifest without the key yields exactly the 1.0 plan | test | `crates/gripsack-manifest/tests/home.rs::shared_exclude`, including the reader corpus with the key absent |

## Design and boundaries

- **Ring 1 only.** `Manifest` gains the list beside `files`. `lower/files.rs` takes the key out of the table before it reads destinations. `home.rs` passes the concatenated globs to `excluded` for workspace origins (`Origin::Workspace { path, exclude }`).
- No engine, host or CLI change. No new code.

## Compatibility and reversibility

- **Manifest.** Additive. No key that 1.0 accepts changes meaning: this is why the list is not `[home] exclude` widened. A 1.0 file with `[home] exclude` and `[files]` trees deploys the same destinations in 1.1.
- **Lock, state, retained generation, plan JSON.** Unchanged.
- Undo for a user: delete the key; the next plan shows the files as installs.

## Alternatives

- **Widen `[home] exclude` to `[files]` trees.** It removes destinations from files that 1.0 accepted: a behaviour change of an existing key, which the 1.0 RFC forbids.
- **A top-level `exclude`** (the issue's wording). In TOML a top-level key must come before the first table header. Written after `[tools]` it becomes a tool named `exclude`. The error is caught (`E0103`), but the trap is there for every user. A key inside the table it governs has no such position rule.
- **`[defaults] exclude`.** `[defaults]` holds values an entry's own key replaces (`libc`, `glibc`). This list is added to the entry's own, not replaced by it.
- **Read `.gitignore`.** It is git's language: negation, anchoring, nested files, a global file, `info/exclude`. Implementing a part of it is a heuristic; implementing all of it is a second matcher that must track git. A workspace need not be a checkout. Files git ignores are also sometimes exactly what is deployed (a generated config). Not read; the manifest stays the one place that says what deploys.
- **Leave it unchanged.** The same list on every entry.

## Evidence and rollout

1. Spec: `manifest.md` (the key, `MAN-11`); the user guide page that documents `exclude`.
2. Reader and `home_plan`, tests, one `E0102` fixture for the environment form.
3. `e2e/test_trees.py::test_shared_exclude`: the 7,600-file shape in small (a `.venv` and a `__pycache__` in two trees), zero destinations from them.

## Unresolved questions

1. **Key placement.** `[files] exclude` (recommended), top-level `exclude`, or `[defaults] exclude`.
2. **Should the list also apply to `home/`**, making `[home] exclude` redundant for new files? Recommendation: no. Two tables, two lists, no overlap, nothing to explain about precedence.
3. **A per-environment list.** Recommendation: not in 1.1.

## Decision log

2026-12-09: Draft for owner review. Not accepted; no implementation.

2026-12-29: **Accepted** by owner for Milestone `1.6: authoring comfort` with all recommendations: key is `[files] exclude` (`.gitignore` is not read; `[home] exclude` stays separate; no per-environment `[environments.NAME.files] exclude`); applies to all workspace-directory `[files]` trees including `link`, `copy`, and `{ link = "dir/", whole = true }` (#612 shipped in 1.5.0 with per-entry `exclude` filtering), and is respected by `grip adopt`. Uses Ring 0 `kernel::glob::path` (`#813`).
