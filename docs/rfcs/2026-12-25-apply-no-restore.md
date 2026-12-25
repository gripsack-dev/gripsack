---
rfc: "2026-12-25-apply-no-restore"
title: "Stop carrying what a destination displaced, and keep it as a record"
status: draft
implementation: not-started
authors: [Claude Fable]
created: 2026-12-25
updated: 2026-12-25
issue: https://github.com/gripsack-dev/gripsack/issues/715
milestone: null
supersedes: []
superseded_by: []
blocked_on:
  - "Owner: is #715 wanted, and may the 1.0 RFC's command table and 'take-over is reversible' be amended for it"
---

# RFC: Stop carrying what a destination displaced, and keep it as a record

Draft for owner review. Nothing here is accepted. The owner's approval of 2026-12-25 covered the hook proposal of the same field report, and this document amends two things the 1.0 RFC fixes, so it is not recorded as accepted under that approval. Claim and code numbers are provisional.

## Summary and motivation

`grip apply --take-over` keeps what stood at a destination, and every later generation that manages the path carries it. When the path stops being managed, it comes back. That is the contract and it is right for a file the user wrote.

After a migration from 0.x it is wrong twice over, and both are field reports:

- **#715, 1.0.2:** removing destinations restored about 500 stale `.venv` and `.pyc` files, which the porter deleted by hand.
- **1.1.4, 2026-12-25:** removing a tool put back `~/.local/bin/NAME`, a link 0.x made into its own store. That store went with the 0.x state directory, so the link dangles. Reproduced on 1.1.4: `plan` says `put back ~/.local/bin/dolt (link)`, `apply` prints only `Applied generation 3`. Every command link of a migrated home carries one, and each retirement brings one back; the reporter wrote a sweep to delete them.

The decision: one explicit option that says "I do not want these back", and that deletes nothing.

```console
$ grip apply --no-restore
warning[W0512]: what `~/.local/bin/dolt` held before gripsack is no longer put back; it is kept at `…/private/b97d…/dolt`
 …one line for each…
Applied generation 12
```

After it, removing `dolt` removes the link and restores nothing.

**Outside this decision:** dropping a displaced record (the other half of #715; `GC-6` stays as it is), and any detection of what a 0.x release left.

## Observable behaviour

`grip apply [ENV] [--take-over [PATH…]] [--no-restore [PATH…]]`

- **Bare `--no-restore`:** every destination of the current generation that carries a displaced object stops carrying it.
- **With paths:** those destinations only, written as for `--take-over`. A path that is not a destination of the current generation, or that carries nothing, is refused before anything changes (provisional `E0518`), with the list of destinations that do carry something.
- **What happens to the object:** it gets a record under `roots/displaced/`, as it would after a second take-over. `grip status` lists it, `gc` keeps it, and the warning says where to copy it from. Nothing is deleted from `$HOME` or from the store.
- **It is a new generation.** The manifest differs by the missing `displaced`, so `rollback` to the generation before it carries the object again, and a later removal from that line restores it.
- **It never applies to what the same apply takes over.** `--take-over` and `--no-restore` may be given together; the second names only what the generation being left carries.
- An apply with nothing carried does nothing new and says nothing.

## Proof obligations

| Decision | Obligation and counterexample |
|---|---|
| `gripsack_kernel::deploy::carry(from, to, release)` | Today `carry(from, to)` keeps `from`'s `displaced` whenever the destination is in both manifests (`DEP-4`, `carry_keeps_displaced`). With `release` true it returns `to` with no `displaced`; with `release` false it is today's function on every input. The theorem is restated as "kept exactly while the destination is in both manifests and was not released". Mutants: one that ignores `release`, one that drops `displaced` when `release` is false |
| `deploy::dropped`, `converge::step` | Unchanged. `dropped(from, to)` already names what `from` displaced and `to` does not carry, and the machine already emits `Record` before it leaves the destination (`DEP-7`). An entry of `to` that carries nothing where `from` carried `K` is the case `Lifecycle.tla` calls `forsaken` (`fd # td` with an entry in `to`), reachable today by a rollback across a take-over; `NothingLost` and `Reported` hold by the record. To confirm when the spec is edited: that the model's manifests include this pair |
| `decide` | Unchanged. The destination is `met`; the action is Nothing |
| Tested | Which destinations a bare flag and a list select (engine, over `MemFs`), the refusal, and the binary fixture below |

Provisional claims: `DEP-4` restated; `DEP-54` (test, the fixture).

## Design and boundaries

Stage holds the consent, as it does for `--take-over`: `Consent` gains the released paths, stage passes `release` to `carry` for each destination, and the entry is written without `displaced`. Consent ends there, as data in the generation; converge, recovery and rollback read no flag (D-0045). The driver has no `if` of its own: whether an entry carries is `carry`'s answer.

A crash after the commit is finished by the next command from the two manifests, like any switch: `dropped` names the object again and the record is written again under the same name.

## Compatibility and reversibility

- No format changes: a generation whose entry has no `displaced`, and a displaced record, are both things 1.0 writes.
- An older reader sees an ordinary generation and an ordinary record.
- The 1.0 RFC is amended in its decision log: the command table gains the option, and "Take-over is reversible … stop managing the path … and it comes back" gains "unless the user released it".
- Undoing a release is `grip rollback`, while the generation before it is retained; after that, the file is copied back from the path the record names.

## Alternatives

- **Leave it, and document a sweep.** What the reporter has. It takes a second tool at every retirement, for the life of the home.
- **Do not restore a link into the state directory.** Decidable for the 0.x case (a name under `store/` that is not 64 hex digits is no 1.x object) and needs no action from the user. Rejected: it is detection of an earlier release's layout, which #630 declined for the 0.x block markers; it changes the proved decision table and `DEP-14`; and it does nothing for the 500 regular files of the first report.
- **`--no-restore` that deletes**, as #715 first read. Rejected in the 2026-12-18 triage and here: a destructive choice on the everyday command. This option keeps every object.
- **A command that drops records.** Wanted eventually and separate: it restates `GC-6` and deletes a user's bytes. This RFC is useful without it; the kept objects of a migrated home are small or few.
- **`grip gc` reports dangling links in `$HOME`.** `gc` deletes from the state directory and never reads `$HOME` (D-0062), and after a restore the link is not Gripsack's.

## Evidence and rollout

One binary fixture: a home with a foreign link and a foreign file at two destinations; `apply --take-over`; `apply --no-restore PATH` for one; remove both entries; apply. Expected: the released destination is absent and its object is under a record that `status` lists; the other is restored exactly; `plan --check` exits 0 afterwards; a `rollback` to before the release, then a removal, restores the first as well. A path that carries nothing is `E0518` and changes nothing.

Order: spec (`deploy.md`, `cli.md`, a decision record), kernel with its proof and mutants, engine and CLI with the fixture, then the migration page (#630): "after the first apply of a migrated home, `grip apply --no-restore`".

## Unresolved questions

1. Owner: accept at all, and for which release. Recommended: yes; it is small and two reports ask for it.
2. The option's name. `--no-restore` is the word #715 used; it now means "keep, do not put back".
3. Whether `plan` should show what a bare flag would release. Not proposed: `apply` prints each, and nothing is lost by running it.

## Decision log

2026-12-25: Drafted by Claude Fable from the 1.1.4 field report and #715. Not accepted.
