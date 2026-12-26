---
rfc: "2026-12-18-run-declared"
title: "Refuse a command the environment does not declare"
status: accepted
implementation: not-started
authors: [Claude Fable]
created: 2026-12-18
updated: 2026-12-26
issue: https://github.com/gripsack-dev/gripsack/issues/798
milestone: "1.2: launchers, directory links, shell activation"
supersedes: []
superseded_by: []
blocked_on: []
---

# RFC: Refuse a command the environment does not declare

The code and the claim ID are provisional: the implementation takes the next free ones.

## Summary and motivation

`grip run -- pytest` puts the environment's commands first on `PATH` and keeps the caller's `PATH` behind them (D-0066). On a laptop whose home has `pytest`, a project that forgot to declare it passes; in CI it fails, or worse, runs another version. D-0066 chose the fallback on purpose and rejected refusing by default. An option that asks for the refusal changes neither decision.

```console
$ grip run --declared -- pytest -q
error[E0406]: `pytest` is not a command of the environment `default`
 |
 = help: add the tool that provides it to `[tools]`, or run without `--declared` to use the caller's PATH
```

## Proof obligations first

None in the kernel. The check is a lookup in the command map that `resolve` (ring 1) already returns for the environment, the same map from which the command directory is built; no new decision function, no observation. The obligation is a test of agreement: the name `--declared` accepts is the program that then runs.

Provisional claim: `ENV-14`, test: with `--declared`, `run` starts COMMAND exactly when the environment's command map has it, and then starts the file that map names; otherwise it refuses with `E0406` before anything is fetched, prepared or started.

## Contract

1. `grip run --declared [-e ENV] -- COMMAND [ARGS…]`. COMMAND must be a name in the resolved environment's commands: a command of a tool, or an alias the file declares. Layers are folded first, as for any `run`.
2. A COMMAND that contains `/` is refused with the same code: an explicit path is not a declaration. The help line says to name the command.
3. The refusal comes from the file and the lock alone, before `sync`: nothing is downloaded to say no. Exit status as for `E0403`.
4. Nothing else changes. `PATH` for the child is what it is today, so a declared script may still call an undeclared program. The documentation says so in one sentence: the option checks the first executable and is not a sandbox.
5. `grip shell` has no such option. Hooks do not either: a hook's first line already names `env NAME` or an absolute path (D-0061).

## Compatibility and reversibility

Additive. A binary before this release refuses `--declared` as an unknown option, so a CI script that depends on the refusal fails loudly on an old binary and never falls back in silence. No file, lock or state change. Removing the option from a script restores today's behaviour.

## Alternatives

- **Refuse by default.** Rejected by D-0066; it would break every `grip run -- make`.
- **A key in the file** (`[environments.NAME] declared_only = true`). It would change what `grip run` means from one clone to the next and is a second place to look. Not taken; a recipe file or the CI script carries the option.
- **A variable** (`GRIPSACK_RUN_DECLARED=1`). Ambient configuration that changes which program runs. Not taken.
- **A clean `PATH`** (only the environment). Breaks `sh`, `git` and `make` in every script; a different feature with a different name, not proposed.

## Evidence and rollout

One fixture, a workspace that declares `rg` and an alias, on a host whose `PATH` has `pytest`: `run -- pytest` runs the host's; `run --declared -- pytest` is `E0406` with an empty store afterwards; `run --declared -- rg` and the alias run the environment's file (checked by `/proc/self/exe` or a marker, not by exit status); `run --declared -- ./rg` is `E0406`; `-e NAME` and a layered command behave the same. A diagnostic fixture `E0406-not-declared/`. The option's row in `cli.md` and the snapshot of `grip run --help`.

## Unresolved questions

1. Whether `E0406` should name the closest command of the environment. That is #488's did-you-mean and should use its function, or nothing.

## Decision log

2026-12-18: Drafted by Claude Fable from the triage of #798.

2026-12-26: **Accepted by the owner**, with the option spelled `--declared`.
