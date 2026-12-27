---
rfc: "2026-12-25-hook-inputs"
title: "A hook declares what it reads: destinations and variables in watch"
status: superseded
implementation: not-started
authors: [Claude Fable]
created: 2026-12-25
updated: 2026-12-27
issue: https://github.com/gripsack-dev/gripsack/issues/795
milestone: "1.3: generalized hook inputs"
supersedes: []
superseded_by:
  - "2026-12-27-generalized-hook-inputs"
blocked_on: []
---

# RFC: A hook declares what it reads: destinations and variables in watch

Claim IDs, the decision number and the new diagnostic code are provisional: open drafts (#749, #805) take numbers from the same ranges. The implementation takes the next free ones.

## Summary and motivation

A hook's `watch` list is the declaration of what the hook reads. In 1.1 an entry names workspace files. This RFC adds two kinds of entry, told apart by how they are written:

- a **destination**, `"~/.config/app/**"` or `"/etc/app.conf"`: the hook is due when a deployed entry it names is added, removed or changed;
- a **variable**, `{ env = "EDITOR" }`: the hook is due when the value the manifest gives it changes.

It adds no key, no phase and no ordering. A hook still runs where it always ran: after converge, when every destination is in place.

The evidence:

1. **A field report on 1.1.4 (2026-12-25).** A workspace has two hooks that read deployed files: one merges settings, one bootstraps from deployed configuration. It keeps both out of `[hooks]`, reruns them from a wrapper after every `grip apply`, and then needs a marker file so that its verification hook knows whether those steps have run. On 1.1.4 a hook does start after its file is in place, but editing that file's source makes a generation and runs no hook:

   ```console
   $ grip apply                      # generation 1; the hook reads ~/.config/app/base.json: {"v":1}
   $ echo '{"v":2}' > home/.config/app/base.json
   $ grip apply
   Applied generation 2              # the file is deployed; no hook ran
   ```

2. **The 1.0 RFC's own recipe** for scheduled jobs: two `copy` files and a hook that runs `systemctl --user`. Editing the timer deploys it and the manager keeps the old unit (#795).
3. **Layers.** Workspace `watch` names a source path. With `home.work/` over `home/`, which source deploys depends on the environment, so the author lists both and gets a run for an edit the active layer hides. A file that comes out of a tool has no workspace path at all.
4. **Variables.** Gripsack hands every hook the variables of `[env]`, and they are the one thing it hands a hook that is not in the hook's digest. On 1.1.4, changing `[env] EDITOR` makes a generation and does not rerun a hook that writes a file from `$EDITOR`. There is no field report for this half; the owner asked that the model cover it.

An issue is not enough: this changes what a manifest key accepts, adds a proved kernel function and defines a digest that retained generations keep.

This RFC absorbs the draft `2026-12-18-hook-watch-destinations`, which was never filed, and reverses that draft's decline of the variable half.

**Outside this decision:** the caller's environment, as input or as pass-through; an order between hooks other than their names; a second hook phase; the bytes a destination holds in `$HOME`.

## Observable behaviour

```toml
[files]
"~/.config/app/fragments/base.json" = { copy = "configs/app/base.json" }
"~/.config/systemd/user/backup.timer" = "copy"

[env]
EDITOR = "hx"

[hooks]
merge-settings = { run = "hooks/merge-settings", watch = ["~/.config/app/fragments/**"] }
reload-units   = { run = "hooks/reload-units", watch = ["~/.config/systemd/user/backup.*"] }
editor-config  = { run = "hooks/editor-config", watch = [{ env = "EDITOR" }] }
```

| Entry of `watch` | Names | The hook is due when |
|---|---|---|
| A relative glob, `"inputs/**"` | Workspace files (1.1) | A matched file's bytes change, or the set of matched files does. Unchanged in every byte |
| A glob that starts with `~/` or `/` | Destinations of the generation being applied, after the layers are folded: a file of the home tree, an entry of `[files]`, a command link | A matched destination appears or goes, or its entry changes: another mode, other content, another executable or private bit, another external target |
| `{ env = "NAME" }` | The variable `NAME` as the manifest gives it to this hook | Its value changes, or it becomes set or unset. An empty value is not an unset one |

Before, the second and third forms are refused (`E0107`, `E0103`). After:

```console
$ echo '{"v":2}' > configs/app/base.json
$ grip plan
Would create a generation for `default`
  run hook merge-settings
$ grip apply
Applied generation 2
Ran hook merge-settings            # after the file is in place; it reads {"v":2}
$ grip apply                       # nothing to do
```

What follows from the rules below, without further rules:

- An edit of a base file that the active layer hides runs nothing. `grip apply work` after `grip apply`, where the layers deploy different bytes, runs the hook.
- Removing the entry, or changing `copy` to `link`, runs it.
- Editing the deployed copy in `$HOME` does not: the generation did not change. That is drift, reported as today, and when the hook next runs it reads the edited file.
- `"~/.config/app/**"` selects the destination `~/.config/app` itself and every destination below it, so it works whether the tree is deployed file by file or as one directory link.
- `grip rollback N` runs the hook when the digest retained in generation N differs from the last success, with the retained script and without the workspace.
- A refused apply (`E0501`) starts no hook, as today.

## Proof obligations

| Decision | Obligation and counterexample |
|---|---|
| `gripsack_kernel::glob::path(pattern, path) -> bool` (moved from ring 1, where it is `home::matches`) | Bytes in, components split at `/`: `*` and `?` within a component by `glob::matches`, a whole component `**` for any number of components, none included. Proved over the Aeneas translation: it is total, and a pattern with no `*`, no `?` and no `**` component matches exactly the equal path. Mutants: one that compares a literal pattern as a prefix, one that makes `**` take exactly one component. Its equality with a reference matcher is #510's and is not claimed. Ring 1 calls it, so `exclude`, a tool's `path` glob and both kinds of `watch` share one matcher |
| `gripsack_kernel::watch::selected(patterns, destinations) -> Vec<usize>` (new, pure) | Returns exactly the indices `i` for which some pattern matches `destinations[i]` by `glob::path`, ascending, each once. Mutants: one that stops at the first match, one that never tests the last destination, one that requires every pattern to match. Nothing calls it until all three are killed |
| `gripsack_kernel::deploy::same(from, to)` | Unchanged. The hook digest is in the generation's rest and `same` compares the rest (`DEP-28`). A destination's slot and the variables are already in the generation, so this RFC makes no generation that 1.1 would not make; it makes a hook due in one |
| Due, run, record (engine) | Unchanged from hook watch: `plan` and `apply` compute one digest from the same staged generation and compare it with `hooks/NAME`; a kill between the record's removal and the hook's exit retries |
| Tested, not proved | The digest's framing and hashing (engine). The lookup of a variable's value (ring 1, `home_plan`, a pure join). The reader's refusals |
| Not claimed | That the hook's effect matches what it read. `watch` is still invalidation: the hook reads the files and the variable itself |

Provisional claims, all in `deploy.md` unless said: `HOOK-3` (lean, `selected`), `HOOK-4` (lean, `glob::path`, in `select.md` beside `glob::matches`), `HOOK-5` (test, the destination fixture), `HOOK-6` (test, the variable fixture), `HOOK-7` (test, a hook without the new entries keeps its 1.1 digest bit for bit, over recorded digests), `HOOK-8` (test, a hook starts only after converge has finished: it reads the new content of a destination the same apply deployed), `MAN-14` (test, the three spellings and their refusals, in `manifest.md`).

## Design and boundaries

**Ring 1, `gripsack-manifest`.** `Hook.watch` becomes `Vec<Spanned<Watch>>` with `enum Watch { Workspace(Glob), Destination(Glob), Variable(VarName) }`. `HookPlan` carries the workspace globs as today, the destination patterns as data, and for each watched variable its name and the value `home_plan` found. The reader:

1. **A string that starts with `~/` or `/`** is a destination pattern. After that prefix it follows the grammar `watch` has: `*` and `?` within a component, a whole component `**`. `~` or `/` alone, a trailing `/`, an empty, `.` or `..` component and a NUL are `E0107`.
2. **Any other string** is a workspace glob, exactly as in 1.1, the `.git` rule included.
3. **A table** must be `{ env = "NAME" }` and nothing else. `NAME` is a `VarName`, so `PATH` and a malformed name are `E0105`. Another key is `E0102`; a value that is not a string is `E0103`; any other kind of entry is `E0103` as today.
4. **A name the file never sets** is refused by `read` (provisional `E0132`): no `[env]` table of the file, the default's or an environment's, and not this hook's own `env`. This is the file-wide check a tool reference has (D-0042). A glob may match nothing; a name is a reference.
5. **Layers** are unchanged: a later layer's hook of the same name replaces the whole hook, `watch` included.

**Ring 0, `gripsack-kernel`.** `glob::path` and `watch::selected`, above. The kernel sees bytes; it does not know what a destination is.

**Ring 2, `gripsack-engine`.** `stage::build`, for `plan` and again for `apply`:

6. **Selection.** After the slots are built and sorted, the hook's destination patterns and the destinations as the generation spells them (`~/P` or `/P`) go to `watch::selected`. Matching is on those bytes: `~` is not expanded, case is not folded, and no path is resolved. A pattern that matches nothing selects nothing, so a first match and a last removal both count. A pattern that names a path inside a directory deployed as one link (a `{ tool = "NAME" }` entry; from 1.2 a whole-directory link) selects nothing: write the directory, or `DIR/**`.
7. **The value of a variable** is what the manifest gives this hook: its own `env` value when it sets the name (the entry then adds nothing its digest lacks), else the applied environment's `[env]` value after the layers are folded, else unset. The caller's process is never consulted, also for a name of the fixed pass-through list such as `LANG`.
8. **The digest.** `D1` is the hook's 1.1 digest: its own digest, then the workspace `watch` digest when it has a workspace glob. A hook with no destination pattern and no variable entry has exactly `D1`. Otherwise its digest is the SHA-256 of:

   ```text
   "gripsack-hook-inputs-v1" NUL
   D1                                      32 bytes
   u64le(n)  slot × n                      the selected slots, ascending by destination bytes
   u64le(m)  variable × m                  the watched names, ascending by name bytes, each once

   slot     = u64le(len) destination  u64le(len) mode  object(32)  exec(1)  private(1)
   variable = u64le(len) name  state(1)  u64le(len) value
   ```

   `mode` is the word the generation manifest writes (`link`, `copy`, `block`; from 1.2 `whole`). `object` is the slot's: for a block the digest of its content, for an entry out of a tool the tool's tree and the path in it, for an external link its descriptor, so a new target counts and the target's own content never does. What the slot displaced is not in it: a take-over is not a change of content. `state` is 0 for unset, 1 for a literal and 2 for a value under the home directory, with `value` as the generation records it.
9. **No new traversal and no new read.** Destination and variable entries read no file. A hook with only such entries does not start the workspace walk.
10. **When it runs** does not change: after `pending` is removed, in name order, the hooks that are due. Every destination of the generation that could be installed is in place by then. A watched destination that is drift, or that an edit raced, holds what the user left there and is reported as today; the hook is not withheld for it. A repair from no generation still runs every hook (D-0038; #805 narrows what counts as a repair, not this).
11. **Rollback and recovery** use the digest and the script the generation retains. They do not open the workspace and do not select again.

**Ring 4.** `plan` lists the hook among those due, as today; `plan --json` does not change. Saying which input made it due belongs to #793, by name and never by value.

## Compatibility and reversibility

- **Nothing that reads today changes meaning.** A relative glob is a workspace glob as before. The two new spellings are refused by every release so far.
- **Digests.** A hook without the new entries has its 1.1 digest, bit for bit (`HOOK-7`): no hook becomes due by upgrading.
- **A 1.1 or 1.2 reader** refuses a `~/` or `/` entry with `E0107` and a table entry with `E0103`, and changes nothing. A 1.0 reader refuses `watch` altogether (`E0102`). Both are checked by `e2e/test_old_reader.py` (D-0103), cases `hook-watch-destination` and `hook-watch-variable`.
- **Retained state.** No field is added to the lock, the generation manifest, `pending`, a hook record or `plan --json`. A generation written with such a hook holds an ordinary digest, so an older reader that rolls back to it runs the retained hook as it runs any.
- **Undoing it.** Removing the entries returns the hook to `D1`; it runs once and is settled. The cost of withdrawing the feature is one run of each hook that used it.
- **The 1.0 RFC** gets one dated line in its decision log when this ships, as its 2026-12-11 entry did for the 1.1 keys.

## Alternatives

- **Leave it.** The wrapper in the report is the result: hooks outside `[hooks]`, run at every apply, and a marker file to tell a verification step what has run.
- **A new key: `inputs`, `watch_files`, `watch_env`.** Two keys for one idea, and two reader paths. `~/` is how a destination is written everywhere in the file and is refused in `watch` today; a table entry is how `bin` already mixes strings with one-key tables.
- **`"$EDITOR"` or `"env:EDITOR"` as strings.** Both are valid workspace globs in 1.1.4 and are accepted today. Giving them a new meaning would change a file that reads.
- **Every `[env]` variable in every hook's digest.** It is the consistent rule, and it is not additive: every hook of a workspace with `[env]` would run once on upgrade and again at every variable edit.
- **The caller's environment as an input.** A hook's digest is part of the generation, so the generation would depend on who ran `apply`: a terminal and a scheduled run would make generations of each other's, and a rollback would compare against a caller that is gone. The digest of a short secret is a way to guess it. The rule that a changed socket does not make a hook due (#607) stays.
- **A manifest list of caller variables passed through** (asked for in the report; `inherit` in #607 and #712). A variable that changes what a hook does and is in no digest makes the success record wrong. The report's own use shows it: the marker makes the hook skip two checks and exit 0, and Gripsack records that it succeeded. A rollback or a recovery runs the hook under whatever process finishes it. A hook that must know it is run by Gripsack states so in its own `env`, which is in its digest.
- **A phase after apply, or `after = ["HOOK"]`.** There is one phase and it is already after every destination. Order is the hooks' names; a hook that reads what another writes sorts after it, or is the same script.
- **Watching the bytes in `$HOME`.** It makes `plan` hash the home, turns drift into hook runs and makes a rollback depend on the present.
- **Withholding a hook while a watched copy is drifted.** A copy is the mode for a file its application rewrites; such a hook would never run.

Evidence that would change the choice: a field report of a hook that needs a caller's value and cannot compute it, or of a workspace where hook names cannot express the order.

## Evidence and rollout

The fixture is one binary test with counter hooks, checked by the hooks' results, the generations, the record writes and `plan --json`, never by the exit status alone.

| Step | Expected |
|---|---|
| Apply twice | Each hook ran once; the hook read the deployed file's content |
| Edit `home.work/…/backup.timer`, apply `work` | Generation made; `reload-units` ran once and read the new file |
| Edit `home/…/backup.timer`, hidden by `home.work/`, apply `work` | `reload-units` did not run |
| `apply`, then `apply work` | It ran at each switch |
| Remove the timer from the file, apply | It ran once |
| Edit the deployed copy, apply | Drift reported; it did not run |
| A watched copy that the first apply adopts | `plan --check` and `apply` agree on whether the hook is due (`CLI-7`) |
| A tool is updated and `~/.local/bin/NAME` is watched | The hook ran once |
| A pattern below a `{ tool = "NAME" }` directory; then `DIR/**` | Nothing selected; then the hook is due when the tool changes |
| The hook fails once | It is listed as due, and the next apply retries it |
| Move the workspace aside, `rollback` | It ran once with the retained script |
| Change `[env] EDITOR`; then an unrelated variable | `editor-config` ran once; then not |
| Unset `EDITOR` in the applied layer; set it to `""` | It ran at each change |
| `{ env = "EDITER" }` | `E0132`, with the span of the name |
| The same file with a 1.1.4 binary | `E0107` or `E0103`; nothing changed |

Steps, each safe to land alone, in this order:

1. **Spec.** `deploy.md` (Watched inputs, Hooks), `manifest.md`, `select.md`, `cli.md`, a decision record (provisional `D-0113`), `pending.txt`.
2. **Kernel.** `glob::path` moved and proved, `watch::selected` proved, each with its mutants; ring 1 calls `glob::path`. Nothing else calls them yet.
3. **Destinations.** Reader, `home_plan`, the digest, the fixture, the old-reader case, the reference page.
4. **Variables.** Reader, `home_plan`, the digest's second section, the fixture rows, the old-reader case. This step has no field report behind it and can be dropped or deferred without changing steps 1 to 3: the framing already has its section, empty.

The finish line: the workspace of the report declares its two hooks in `[hooks]` with destination entries, and its wrapper runs `grip apply` and nothing after it.

## Unresolved questions

None that blocks acceptance. Left to the implementation: the final claim, decision and code numbers, and whether the single-pass form of `glob::path` (one remembered `**`) or the recursive one is the cheaper proof.

## Decision log

2026-12-25: **Accepted in advance by the owner.** The owner read the 1.1.4 field report, approved its proposal that a hook declares its inputs, said that it is the better form of an earlier idea to rerun hooks when variables change, and authorized the RFC that came out of it to be recorded as accepted. The body was drafted by Claude Fable after that approval. Where it is narrower than the proposal, the tracking issue says so: the declaration is the existing `watch` key and not a new one, a variable is the manifest's and never the caller's, and no caller variable is passed through. Absorbs the unfiled draft `2026-12-18-hook-watch-destinations`.

2026-12-25: The owner confirmed, after the RFC was written, that a watched variable is the manifest's and never the caller's.
