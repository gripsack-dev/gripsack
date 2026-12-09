---
rfc: "2026-12-05-environment-bin-directory"
title: "Select a home environment's public command directory"
status: accepted
implementation: complete
authors: [OpenAI Codex]
created: 2026-12-05
updated: 2026-12-09
issue: https://github.com/gripsack-dev/gripsack/issues/610
milestone: "1.1: authoring comfort"
supersedes: []
superseded_by: []
blocked_on: []
---

# RFC: Select a home environment's public command directory

## Proof obligations first

| Shipped decision | Obligation and witness |
|---|---|
| `layer::winners(claims)` and `deploy::worklist(from,to)` | Last explicit directory wins for the one scalar key. Removals precede additions, including when the same command name moves. Preserve the Lean results over their Aeneas translations; a first-wins mutant and an additions-first mutant must fail. Test the engine's conversion to distinct canonical destination IDs: a command name alone is not a destination. |
| `deploy::decide`, `carry`, `converge::step`, `capture::step` | Exact same per-destination authority as an absolute `[files]` entry. Never transfer an old path's `displaced` object or directory capture consent to a new path. Existing proofs of writes only as decided, carrying displacement and one-shot consent still apply to the translated Rust. A host mutant that keys takeover by basename must fail a two-directory collision test. |
| Filesystem boundary | `renameat2`, sync, writable/searchable parents and the observed path are host facts; test refusal on permission failure and on a symlink alias into the workspace/state. No promise of atomic multi-directory creation or of elevated rights. |

## Contract

A remote editor that starts without reading shell profiles may only search `/usr/local/bin`. Instead of a `[files]` entry for every command, select one deployment directory for that machine's environment:

```toml
[environments.remote]
bin = "/usr/local/bin"
```

- `[home] bin` supplies the default for the home workspace; `[environments.NAME] bin` sets it for that layer. Fold the default, each `extends` in order, then NAME, with the last explicit setting winning. Without one, use `~/.local/bin` exactly as in [1.0](../spec/env.md#rules). `bin` here is a directory, not a tool's `[tools]` `bin` export list or `[env] PATH`. In a project this is a home-only setting: `check` reports the existing home-only note, `run`, `sync` and `shell` do not deploy it. No new top-level `bin` key.
- Admit normalized absolute or `~/` directory names with normal components only; reject `/`, `~`, trailing slash, `.`/`..`, empty components and NUL. Combine the selected directory with **each resolved command name** and run the ordinary home-plan collision checks, including case folding, exact and ancestor conflicts with explicit entries and home files. Resolve parent aliases for admission against `$HOME`, the workspace and `$GRIPSACK_HOME`; two spellings of one live command or a protected destination are not independent slots. Do not claim the directory or its other contents. Show all individual destinations in read-only preview.
- Select **instead of**, not in addition to, the default public directory. No `sudo`, permission change, recursive takeover or search-path edit. Verify applicable parents/capabilities before switching; if impossible to write, refuse naming the path and the remedy (provide an already writable directory or choose a different one). Converge must still handle a later race or permission revocation under the [deployment protocol](../spec/deploy.md), not pretend stage guarantees success. A foreign occupant is drift until takeover covers that exact destination. Remove only an old owned link; restore/record displacement at the path it came from.
- The default public link keeps its frozen target `current/bin/NAME`. At a non-default path, use the same stable target as an explicit entry there: `current/root/usr/local/bin/NAME` or `current/home/P/NAME`. Give hooks a **generation-local commands-only view** for this relocated layout (`generations/N/commands/NAME`); prepend it instead of the default hook command directory, leaving the rest of the hook PATH policy unchanged. Do not put all of `/usr/local/bin` ahead of the declared tools for hooks. Do not populate the absent default's `current/bin/NAME` as a side effect of relocation. The caller's login PATH, project prepared environment, `run` and `shell` are unchanged. A retained relocated generation includes its directory choice and lookup view, usable after rollback without reading the manifest. Switching back withdraws its public links, not the directory.

## Compatibility, alternatives and acceptance

No lock or version change. `plan --json` shows the same `mode: link`, tool/source and action fields at the actual destination; old-only paths get normal removal rows. Retain the explicitly selected non-default directory as an optional generation field; absent means the frozen layout. For a different generation `deploy::same` must see the changed destinations and any effective hook lookup change in `rest`; a changed lookup must invalidate hooks that could otherwise retain the old PATH result. Unconfigured manifests and default-equivalent paths generate the 1.0 layout with no new field or hook churn. 1.0 rejects the configured manifest; it is not a supported executor of hooks in a relocated generation. Reverse with 1.1: apply the default or roll back, rather than moving public links by hand.

Per-command `[files]` works today but duplicates command membership and misses newly exported commands. Adding a second public alias instead would double the destinations and the required takeover decisions.

Required evidence after acceptance: actual binary in a sandbox, two user-writable bin dirs, a noninteractive client with PATH containing only the selected dir, undeclared executable there, plus a foreign collision. Switch layered environments and roll back; check command target, hook command resolution, the unrelated executable and displaced original, inode stability across an update, absence of duplicate links and a no-write repeat. Test unwritable and protected parents and a crash during the move. Check old JSON/retained-generation fixtures in both directions before making downgrade claims. No test writes to a real `/usr/local/bin`.

## Decision log

2026-12-05: Proposed for 1.1 ([format notice](https://github.com/gripsack-dev/gripsack/issues/610#issuecomment-7445436877)); owner to accept or reject replacement-directory semantics. No 1.0 defaults are amended.

2026-12-06: **Accepted by the owner** for 1.1, as written. Requested repeatedly by the rc.1 and 1.0.0 porters; #608 is their top workaround. Implementation tracked in #610.

2026-12-09: **Implemented** for 1.1 (#610, #740, #741, #742, #743), as written. As built: `[home] bin` and `[environments.NAME] bin` lower to a `Destination` (`E0106`; `E0103` for a value that is not a string), folded by `layers::bin` through `layer::winners`; `HomePlan.bin` is set only when the directory is not `~/.local/bin`, so the default stated explicitly is 1.0's layout. The generation's optional `bin` field joins `rest` only when present, and so joins every hook's identity: a change of directory makes hooks due. Hooks of such a generation get `generations/N/commands` first on `PATH`. No kernel change: a moved command is two `DestId`s through the unchanged `worklist` and `decide`. The two mutants the RFC names were already in `proofs/mutants.py` and fail as required: `layer-earliest-layer` and `layer-first-claim-seen` (first wins in the fold, `MACH-2`/`MACH-3`) and `worklist-installs-first` (additions before removals, `DEP-11`); no proof or translation changed, so the `proofs` gate was not rerun. Codes: none new; `W0130` names `[home] bin` and an environment's `bin` in a project. Claims: `MAN-13`, `MACH-13`, `DEP-37` to `DEP-40`, `CLI-12`. Readings of points the RFC leaves open, the conservative one each time: in the generation a command in a command directory is a plain `link` slot (`command` false), served at `home/P` or `root/P`, so 1.0.4 reads, keeps and rolls back to such a generation correctly (`e2e/test_old_reader.py`, case `bin-directory`), instead of serving it at `bin/NAME`, where the generation has nothing; `generations/N/commands/` holds every link of the generation directly in the directory, entries included, as `~/.local/bin` on a 1.0 hook's `PATH` does; parents and aliases are checked by the existing per-destination checks (`E0507` for a directory that resolves into the workspace or the state directory, the deployment protocol's refusals for one that cannot be written), with no new code.
