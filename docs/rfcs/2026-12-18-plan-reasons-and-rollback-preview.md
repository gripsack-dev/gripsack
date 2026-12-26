---
rfc: "2026-12-18-plan-reasons-and-rollback-preview"
title: "Plan says why: reasons for a generation, content behind links, and a rollback preview"
status: accepted
implementation: not-started
authors: [Claude Fable]
created: 2026-12-18
updated: 2026-12-26
issue: https://github.com/gripsack-dev/gripsack/issues/793
milestone: "1.4: status, explanations and machine output"
supersedes: []
superseded_by: []
blocked_on: []
---

# RFC: Plan says why

Covers #793 and #794. Claim IDs are provisional: the implementation takes the next free ones.

## Summary and motivation

`grip plan` in 1.1.4 lists what happens at each destination. For the commonest change of a linked home, an edited source, nothing happens at the destination: the stable link stays (T4) and the next generation points at other bytes. The plan then reads, in full:

```console
$ grip plan
Would create a generation for `default`
```

and `plan --json` shows every destination with `"action": "nothing"` beside `"new_generation": true`. The output is right and tells the reader nothing to act on. The same holds when only a variable, a hook, the mirrors or a tool changed.

Rollback has the mirror image of the gap: `grip rollback N` refuses what it cannot do, and nothing shows beforehand what it would change.

Both are one comparison, of two generation manifests, shown to a person. This RFC specifies it once and uses it twice.

## Proof obligations first

| Decision | Obligation and counterexample |
|---|---|
| `gripsack_kernel::deploy::changed(from, to)` (new, pure) | Over the two slot lists: the destinations whose slot differs or that exist on one side only, ascending, each once. Proved: it is empty exactly when the slot lists are equal, which is the slot half of `same`. Mutants: compares destinations only; skips the tail of the longer list. |
| Reasons for the rest (engine, not a decision) | The manifest's other members are compared one by one, in a function that destructures `Generation` without a rest pattern, so a member added later does not compile until it has a reason. If `same` is false and no reason was found, one reason of kind `record` is printed. So **a generation is never proposed without a printed reason**; that sentence is the claim, tested by a property over generated pairs of manifests. |
| `preview` with a retained target | No new decision. `decide`, `settle` (#805, 1.1.6) and the hook comparison are the ones `apply` and `rollback` use. Reading N's manifest is what `rollback` does first; availability is `stage::missing`. |
| Not claimed | That what a preview shows is what a later command does. Both commands observe again (as `plan` and `apply` do today). |

Provisional claims: `DEP-53` (lean, `changed`), `CLI-13` (test: reasons are empty exactly when no generation is proposed), `CLI-14` (test: `plan --rollback N` lists what `rollback N` then does, and writes nothing).

## Part 1: reasons

After the first line, one line per reason, in this order. Lines exist only for what differs.

```console
$ grip plan
Would create a generation for `default`
  content ~/.config/nvim/init.lua (link, from home/.config/nvim/init.lua)
  command rg (tool ripgrep changed)
  tool    python
  hook    merge-settings
  env     EDITOR
  mirrors
```

| Kind | Printed when | Names |
|---|---|---|
| `content` | A destination whose action is `nothing` and whose object differs between the two generations | The destination, its mode and the source path the staged generation records |
| `command` | A command link whose tool's tree differs | The command and the tool |
| `tool` | A tool of the environment whose tree differs and that no listed command belongs to | The tool |
| `hook` | A hook added, removed, or with another digest | The hook. Not which of its inputs changed: the generation keeps one digest |
| `env` | A variable added, removed or with another value | The name. Never the value |
| `environment` | The generation is for another environment than the current one | Both names |
| `mirrors`, `bin` | The mirror rules or the command directory differ | Nothing more |
| `record` | The rest differs and none of the above explains it | Nothing more |

Destinations whose action is not `nothing` keep the lines they have today (`install`, `displace`, `remove`, …) and get no second line.

`plan --json`, still `"format": 1`, members added only:

- `plan.reasons`: a list of `{"kind": "content", "name": "~/.config/nvim/init.lua"}` in the order above. For `environment`, `{"kind": "environment", "from": "default", "to": "work"}`.
- On a destination, `"content": "changed"` when it is the subject of a `content` reason. Absent otherwise.

A consumer that knows format 1 ignores both.

Not included: the changed lines (`plan --diff`). The path is printed, and `git diff -- home/.config/nvim/init.lua` in the workspace shows them; #465 removed the diff commands and nothing here brings them back. Download sizes and version numbers that the retained manifest does not hold are not printed.

## Part 2: `grip plan --rollback [N]`

The same preview with the retained manifest of generation N as the target, N defaulting as it does for `rollback`.

```console
$ grip plan --rollback 14
Would roll back `default` from generation 18 to generation 14
  content ~/.config/nvim/init.lua (link)
  remove  ~/.config/systemd/user/backup.timer (copy)
  restore ~/.config/systemd/user/backup.timer (the file that was there before generation 16)
  drift   ~/.config/app/settings.json (copy; edited outside gripsack, would be left as it is)
  hook    reload-units (would run; a hook's earlier effects are not undone)
```

- It reads `generations/N`, the current generation, the live destinations and `hooks/`. It does not open the workspace, fetch, recover, or write, and takes the lifecycle lock shared, as `plan` does.
- A generation that is absent or unreadable, or that names an object the store lacks (`E0508`), is refused with the code and text `rollback N` gives for it, exit 2.
- An unfinished convergence is reported as `plan` reports it, and nothing is predicted past it.
- `--rollback` cannot be combined with `--check`, `--locked` or an environment operand: those are about the workspace, and this preview does not read it. The refusal is a usage error.
- `--json` is the same `plan` object with `"rollback": 14` added.

A preview is not consent. `grip rollback 14` observes again and decides again.

## Compatibility and reversibility

Text on stderr gains lines; `plan --check`'s exit status does not change. JSON gains members under format 1. No lock, generation, receipt or state change. `plan --rollback` on an older binary is an unknown option, exit 2.

## Alternatives

- **`grip generations --diff N M`.** A third reader of manifests with its own output; the preview already compares two.
- **`grip rollback --dry-run`.** `rollback` takes the lifecycle lock exclusively and recovers first; a preview that can never write belongs to `plan`, which already has those properties and that claim.
- **Reasons only in `--json`.** The person at the terminal is the one who was confused.
- **Printing values or hunks.** Values of variables can be secrets by mistake; hunks need the old source, which only the store has, and reading objects to print them is the removed `diff`.

## Evidence and rollout

After #325 (the same preview carries the drift classification) and #327 (the envelope). Spec text in `cli.md` and `deploy.md`; `changed` with its proof; the engine's reasons with the property test; then fixtures: a link-only edit, a copy edit, a tool update with and without commands, a hook edit, a variable edit, a layer switch, each checked in text and JSON; `plan --rollback` across a removed file with a displaced original, an edited copy, an external link, a due hook, a missing object and a pending convergence, each followed by the real `rollback` and compared.

## Unresolved questions

1. Whether `content` lines should be capped for a home with thousands of changed links (after a branch switch). Proposal: print all with `--verbose`, the first 20 and a count otherwise; JSON is never capped.
2. Whether a `copy` whose bytes change should say `content` as well as `install`. Proposal: no; `install` already says it.

## Decision log

2026-12-18: Drafted by Claude Fable from the triage of #793 and #794.

2026-12-26: **Accepted by the owner**, both parts.
