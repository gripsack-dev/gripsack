---
rfc: "2026-12-05-whole-directory-links"
title: "Deploy a workspace directory as one read-only link"
status: accepted
implementation: not-started
authors: [OpenAI Codex]
created: 2026-12-05
updated: 2026-12-29
issue: https://github.com/gripsack-dev/gripsack/issues/612
milestone: "1.1: authoring comfort"
supersedes: []
superseded_by: []
blocked_on: []
---

# RFC: Deploy a workspace directory as one read-only link

## Proof obligations first

1. Intern **one** destination `D`, not `D/child`. Its kernel mode is `Link`. `deploy::decide(from,to,live)` and `converge::step` over the Aeneas translation must retain DEP-1/2/7 (authorized writes, idempotence, no discard of unknown objects). `capture::step` must retain DEP-27: only an explicitly consented live directory can be moved, once, not by rollback or recovery. A mutant classifying any directory with the desired children as `Stable` must fail; exercise an unrelated file added to a look-alike directory. This is ownership of **a link**, never a new kernel operation that owns a directory recursively.
2. T4: two generations that both serve `D` change trees at the `current` rename without replacing the public link. Test inode and sibling resolution before/after update and rollback. T5: `retention::plan` on the inventories must keep the complete tree digest of current, pending or retained generations and any displaced archive. Calibrate a missing-tree-root mutant against an offline rollback after GC. Lean reasons about digests, not host collection of them.
3. The host must stage the filtered tree beneath a confined directory, publish by its actual bytes and never traverse the destination to lay down descendants. Test path overlap, link replacement during reading, digest mismatch, crash after flip and nonempty directory takeover; Linux no-replace/exchange and directory sync are assumptions, not new theorems. Exercise refusal if these preconditions cannot be met for a capture.

## Contract

```toml
[files]
"~/.config/app/plugin" = { link = "plugins/sample/", whole = true }
```

By default a directory source becomes one public link per leaf: a program that resolves its own filename finds only that leaf in its store object. With `whole = true`, `realpath(plugin/main.py)` and its sibling `data.json` lie together in the same immutable tree even if the checkout changes or disappears.

- Only `{ link = REL, whole = true }` opts in; `false` is ordinary expansion. A single trailing slash on the directory source is accepted in this new form and canonicalizes away. Require a workspace-relative **real directory**, not a source symlink or a tool glob. Reject `whole` on `copy`, `block`, `{ tool }`, implicit/mirror rules or a file. Use the existing `exclude` list relative to this source tree before hashing; this does not merge implicit `home.NAME/` descendants into the object. The final directory may be empty. No per-file exceptions nested under its destination.
- Enumerate under the workspace capability without following symlink ancestors. Use the [store tree identity](../spec/store.md#layout) with paths relative to the source root: regular bytes, executable bits, empty directories and safe internal relative symlinks. Keep internal link text, never copy a referent through it. Reject absolute, escaping or unresolvable/cyclic link chains rather than publishing a link out of the immutable tree; resolve against the **filtered** tree. Reject special nodes, nondisplayable source paths and protected state inputs, without partial publication. Hash ordering and normalization are those of an ordinary shared tree; do not invent an archive format. The complete filtered tree is public read-only store data, not a private copy.
- Fold equal destination keys by the existing layer rules. Once the effective entries are known, reject any whole link that overlaps a differently keyed ancestor or descendant (including an implicit home file, command, another tree, or a case alias). Identify both declarations before stage. The rule owns the root key only. Check `from` versus `to` too: refuse apply **and rollback** before the pointer switch if a whole-link root on one side contains managed destinations on the other. Otherwise running the old children's withdrawals through the new parent would enter the wrong tree. The diagnostic tells the user to transition via a generation with neither overlapping shape; after retiring old leaf slots the remaining real directory is still the user's. An empty directory is not proof of ownership. A transition from whole link to leaves similarly requires withdrawing the link before constructing a real parent.
- Stage and sync a normal shared object for the directory contents. Retain a slot tagged `whole` (kernel mode `Link`); `source` locates its shared object root. Use the path-link identity domain (as for `{ tool = NAME }`), **not a live one-leaf digest**: a coincidentally equal public file is not a directory link. GC/rollback preflight pin and check the actual tree named by `source`, not only this link identity. The public symlink points to the exact served `current/home/P` or `current/root/P` entry; that entry points to the object root. Observe the public path by `lstat`/`readlink`, not by hashing its children. Repair absence; another symlink, file or real directory is foreign, even if it resolves to equal bytes. For explicit directory takeover follow the [private archive and visible aside rules](../spec/deploy.md#what-converge-keeps); never recursively delete or automatically restore a real directory. Carry/restoration of displaced files is unchanged.
- `plan --json` keeps format 1, shows exactly one row with `mode: "link", kind: "tree", source: "plugins/sample", tool: null`. For removal use normal null source/kind. `status` reports the root as owned, not its children; a child bytes change at the source makes a new tree/generation, not a set of destination operations. Refuse rollback with a missing managed tree before `current` changes (`E0508`).

## Compatibility, alternatives and acceptance

No new lock fields, store digest algorithm or kernel mode. In a retained manifest, the **new** slot has `mode: "whole"`; in format-1 plan JSON its public deployment mode is still `link`. The closed 1.0 slot decoder refuses `"whole"` in `plan`, `apply`, `gc`, `doctor` and `doctor --repair`, **however** empirical testing of released `grip 1.0.4` (#736) showed that `1.0.4 rollback` from a `current` `whole` generation to an earlier normal generation decodes only the target generation before calling `commit::switch`, mutating `current` and writing `pending` before failing in `converge` (`E0509`).

To guarantee every older `grip` (`1.0.x`–`1.4.x`) refuses upfront without touching `$HOME` or state, writing any generation that contains a `mode: "whole"` slot atomically upgrades `$GRIPSACK_HOME/format` from `1` to `2` before the generation is written. Workspaces that never use `whole = true` remain at `format = 1` and stay byte-identical and readable by older releases. `1.5+` reads both `format = 1` and `format = 2` (and also decodes `from` before `commit::switch` in `deploy::rollback`). Under `format = 2`, `e2e/test_old_reader.py` proves released `grip 1.0.4` refuses `status`, `plan`, `apply --yes`, `rollback`, `gc`, `doctor` and `doctor --repair` upfront with `E0502` when a `whole` generation is current, pending or inactive, leaving both `$HOME` and `$GRIPSACK_HOME` byte-identical. To downgrade a state that has upgraded to `format = 2`, initialize a fresh state with the older binary after removing `whole = true` from `gripsack.toml`.

`{ tool = NAME }` already links a tool tree, but adds a source/lock declaration to deploy local data. Replacing the meaning of every tree link would break users who share directories with applications or other layers. After acceptance require an actual-binary scratch fixture with a resolving script/sibling, an empty directory and internal link, change/rollback with checkout absent, manual retarget drift, overlap refusal in both directions and retained visible originals through crash/GC. A repeated `plan --check` must be clean after successful apply.

## Decision log

2026-12-05: Draft, not accepted ([format notice](https://github.com/gripsack-dev/gripsack/issues/612#issuecomment-7445437567)). Owner decision requested on the explicit whole-tree and overlap/refusal contract for 1.1 only.

2026-12-06: **Accepted by the owner** for 1.1, as written. Requested repeatedly by the rc.1 and 1.0.0 porters; #608 is their top workaround. Implementation tracked in #612.

2026-12-29: **Amended by the owner (#736)** for 1.5. Probing released `grip 1.0.4` on a `format = 1` state containing `"mode": "whole"` showed `plan`, `apply --yes`, `gc`, `doctor`, and `doctor --repair` refuse cleanly, but `1.0.4 rollback` from a `current` `whole` generation to an earlier normal generation writes `pending` and flips `current` before failing in `converge` (`E0509`). Owner chose Option #2: atomically upgrade `$GRIPSACK_HOME/format` to `2` before writing any generation with a `mode: "whole"` slot (leaving workspaces without `whole = true` at `format = 1`, while `1.5+` reads both `1` and `2`). Proven in `e2e/test_old_reader.py` (`whole-slot-current`, `whole-slot-pending`, `whole-slot-inactive`): `1.0.4` refuses every command upfront with `E0502` and leaves `$HOME` and `$GRIPSACK_HOME` byte-identical.
