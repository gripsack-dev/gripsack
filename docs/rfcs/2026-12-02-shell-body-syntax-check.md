---
rfc: "2026-12-02-shell-body-syntax-check"
title: "Syntax-check bash hook and check bodies before the generation flips"
status: accepted
implementation: complete
authors:
  - tknawara
created: 2026-12-02
updated: 2026-12-02
issue: https://github.com/gripsack-dev/gripsack/issues/445
milestone: core-v0.63.0
supersedes: []
superseded_by: []
blocked_on: []
---

# RFC: Syntax-check bash hook and check bodies before the generation flips

## Summary and motivation

`grip apply` syntax-checks every `run_bash` command body used by a workspace hook or file check before any destination changes. A syntax error today first appears when the hook runs, which is after the generation is linked. A failed `post_link` hook is recorded as degraded and never rolls back (RFC 0001 §3.8), and an `on_remove` hook fails only at removal time. The evidence is the 0.62.0 authoring feedback (entry 2). Out of scope: `sh` bodies (covered once #322 gives them a line map at IR11), tasks, and any linting beyond parsing.

## Observable behaviour

Before: a body containing `if then` applies, links the generation, then the hook fails as degraded.

After: `grip apply` refuses, nothing at the destination changes, no generation is published, and the diagnostic names the authored line.

The error reads `bash syntax error: syntax error near unexpected token `then'` and is labelled at `gripsack.ts:14`.

A body that enables `shopt -s extglob` and then uses `!(x)` is accepted. `grip check` and `grip plan` execute nothing and do not report the error.

## Proof obligations

No kernel or protocol change, so no Lean theorem changes. The behaviour is ring 2, in `gripsack-exec` only, and is tested rather than proved: pure unit tests for the stderr parse and line remap, and real-binary e2e tests for refusal and acceptance. The check relies on the existing process supervisor's verification role and lease protocol.

## Design and boundaries

`gripsack-exec` (`workspace::hooks::syntax`) runs the prepared command's argv with `-n -O extglob` inserted immediately before `-c`, as a `ProcessRole::Verify` process under a durable process lease, the declared apply deadline and captured stderr. It runs inside hook preparation and file-check preparation, after the context is captured and before any destination mutation. The preparation path used by plan and readonly mode never reaches it. `-O extglob` prevents a false rejection of `!(a)` that appears after `shopt -s extglob`, a statement a parse-only run never executes.

On a non-zero exit, bash's `gripsack-bash: -c: line N: ...` diagnostic is parsed and line N is mapped through the command's IR `line_map` to the authored `gripsack.ts` line. The diagnostic uses the command span's file, falling back to the command span when there is no `line_map` or N is out of range. This is the first core consumer of `line_map`. A file-check body is checked once per apply however many files it covers. No new IR field, schema change or dependency edge is introduced.

## Compatibility and reversibility

Workspaces with valid bodies behave as before, at the cost of one extra short launch per distinct bash body per apply. Workspaces with a body bash rejects at parse time now fail apply instead of failing at hook time. Retained contexts, generations and rollback are unchanged. Removing the check is a local code deletion. The check is not skipped when a generation is unchanged: deciding that soundly would require the retained context digest comparison to precede preparation, which it does not.

## Alternatives

- Check at plan time: rejected. Plan executes nothing, and checking only when the interpreter is already realized would make plan output depend on store state.
- Run shellcheck in core: rejected. RFC 0059 step 5 removes griplint, and a user-declared `check` that runs a packaged shellcheck on a file-deployed script already works.
- No check: rejected. It leaves the degraded-after-link failure mode the issue reports.

## Evidence and rollout

Unit tests in `workspace/hooks/syntax.rs` cover the stderr parse and the `line_map` remap, including fallbacks. `e2e/test_workspace_hooks.py` covers a hook and a file check with a syntax error (apply fails, generation and destination unchanged, source line cited) and a `shopt -s extglob` body that passes. One change delivers the finish line.

## Unresolved questions

None.

## Decision log

- 2026-12-01 — accepted by owner direction (tknawara): the owner delegated acceptance to the triage of the 0.62.0 authoring feedback ("see what they accept … start executing") and confirmed the release plan. Accepted with the modifications above. Plan-time checking and core shellcheck rejected.
- 2026-12-02 — implemented as designed. Skipping the check for an unchanged context digest was not adopted (see Compatibility and reversibility).
