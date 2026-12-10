---
rfc: "2026-12-06-environment-glibc"
title: "State the glibc of the machines that apply an environment"
status: accepted
implementation: complete
authors: [Claude Opus 5.5]
created: 2026-12-06
updated: 2026-12-06
issue: https://github.com/gripsack-dev/gripsack/issues/632
milestone: "1.1: authoring comfort"
supersedes: []
superseded_by: []
blocked_on: []
---

# RFC: State the glibc of the machines that apply an environment

## Problem

`[defaults] glibc` binds every tool (D-0029). A home with an old machine (`space`, glibc 2.28) and a new one (`laptop`, 2.39) sets `[defaults] glibc = "2.28"`. Then every tool declared only under `[environments.laptop.tools]` is held to 2.28, which it will never run on. Each such tool hits `E0224` and must be rewritten in table form with its own `glibc = "2.39"` (1.0.0 porting feedback, item 13). The number is a fact about a machine, but the file has to repeat it once per tool.

D-0029 rejected "a glibc per environment: the lock names no environment". This RFC keeps the lock free of environment names. The glibc a tool is held to stays a pure function of the manifest: it is derived from which environments contain the tool. Nothing environment-shaped enters the lock.

## Proof obligations first

| Boundary | Required evidence |
|---|---|
| `stated(m, tool)` (new, `gripsack-manifest`, pure) | Returns the tool's own `glibc` if it has one. Otherwise it returns the least `glibc(E)` over the environments `E` whose layers contain the tool, ignoring environments that state none. Otherwise `None` (the locking machine, as today). Test it as a table over the layer fixtures of [machines.md](../spec/machines.md). A mutant that takes the *greatest* instead of the least, or that reads only the declaring layer and not every environment that extends it, must fail a test. |
| Soundness, Lean over `version::admits` | `admits(min S, x) → ∀ s ∈ S, admits(s, x)`, from `LOCK-11` (`admits_iff_le`) and the totality of the version order. This is the claim users feel: when `check` passes, every environment that contains a tool can run what the lock pinned for it, as far as glibc goes. |
| `resolve` / `check` (`E0224`, D-0080) | They compare the locked `glibc` with `stated`, not with `[defaults] glibc`, and still offline and the same on every machine. Witness: lower `space`'s glibc under a settled lock. `check` names exactly the tools `space` contains whose locked glibc is now too high, and no laptop-only tool. |
| Spec digest (`MAN-5`) | For a `conda:` tool without its own `glibc`, the effective glibc in the digest becomes `stated(m, tool)` instead of `[defaults] glibc`. Witness: when no environment states a glibc, every spec digest is byte-identical to 1.0.0's on the RFC examples and the porting fixture. |

No kernel decision table, deployment rule or store format changes.

## Contract

```toml
[defaults]
glibc = "2.28"               # unchanged: the glibc of the default environment, and the fallback

[environments.laptop]
glibc = "2.39"               # new, optional: the glibc of the machines that apply `laptop`

[environments.laptop.tools]
typst = "github:typst/typst"  # no per-tool glibc needed
```

- **`glibc(E)`** for an environment is the latest `glibc` among E's layers, the same fold as variables ([machines.md](../spec/machines.md), Fold). The layers are the default, then E's `extends`, then E. The default layer's value is `[defaults] glibc`. So an environment that states nothing has `[defaults] glibc`, as in 1.0.0. `default` itself is an environment with value `[defaults] glibc`.
- **The glibc a tool is held to** is its own `glibc`. Without one, it is the least `glibc(E)` over every environment E that contains the tool, `default` included when the tool is declared at the top level. Without any such value, it is the locking machine's glibc, unchanged. A tool is declared in exactly one layer, so the environments that contain it are known from the file alone.
- This value replaces "its own `glibc`, else `[defaults] glibc`" everywhere [lock.md](../spec/lock.md) uses it: in the Conda solve's `__glibc`, in the `admits` check of a download when locking, and in the `E0224` check of `resolve` and `check`.
- **Effect on the porting case.** Top-level tools stay at `min(2.28, 2.39) = 2.28`. Laptop-only tools are held to 2.39. A tool in a layer that both machines extend is held to 2.28.
- **Diagnostics.** `glibc` on an environment follows the existing `glibc` grammar. `E0224`'s help line names where the bound comes from: the tool, `[environments.NAME]`, or `[defaults]`. Then the user knows which line to edit. No new code.

## What changes for existing files

Nothing, unless an environment states `glibc`. Without one, every environment's value is `[defaults] glibc`, so the minimum is `[defaults] glibc` and every lock, spec digest and diagnostic is the same as in 1.0.0. A file that uses the key is refused by a 1.0.0 reader (`E0102`, unknown key), as every additive manifest key is. The lock format does not change.

One sentence of [machines.md](../spec/machines.md) gets weaker and has to be reworded. "Moving a tool between layers changes no byte of the lock" becomes "…unless an environment states its own `glibc`": moving a `conda:` tool between layers with different values changes its effective glibc, and so its spec digest and solve. That is intended, because the tool now runs on other machines.

## Alternatives

- **Do nothing (the 1.0.0 answer).** One `glibc = "2.39"` per laptop-only tool, which forces table form. It is cheap when there are few such tools. It costs a line per tool and repeats a machine fact. If the owner judges the count small, close #632 and document the pattern in the reference.
- **The declaring layer's glibc only** (`tool.glibc ?? layer.glibc ?? defaults`). This is simpler, but unsound: a tool in a layer held to 2.39 that an old machine's environment `extends` would pass `check` and fail at launch there (`E0401`). The minimum over containing environments is what makes `check` catch it on any machine.
- **Record the environment in the lock.** D-0029 rules this out, and the lock would stop being shared unchanged across machines.

## Acceptance witness

After approval, use the porting fixture: two environments, `[defaults] glibc = "2.28"`, `laptop` with `glibc = "2.39"`, and a laptop-only download that needs 2.39. `grip lock` succeeds on a 2.39 host and on a 2.28 host and writes byte-identical locks (`LOCK-12` extended). `grip check` passes. Move that tool to the top level: `check` reports `E0224`, naming `[defaults]` as the bound. Add `space` extending a layer that contains it: `check` reports `E0224` naming `space`. Remove the key: the lock is byte-identical to the 1.0.0 lock of the same file.

## Decision log

2026-12-06: Proposed for owner review in 1.1, from the 1.0.0 porting feedback (item 13). It would amend D-0029's rejection of a per-environment glibc. The lock stays free of environment names. No decision or implementation.

2026-12-06: **Accepted by the owner** for 1.1, as written. Users of the 1.0.0 port asked for it repeatedly; the design keeps the lock version, the kernel decision tables and the store unchanged. Implementation tracked in #632.

2026-12-09: **Implemented** for 1.1 (#632, #727, #728), as written. As built: `layers::stated_glibc` in `gripsack-manifest` is the one function `resolve`, the lock driver (download check and Conda `__glibc`) and the spec digest call; of equal values the default, then environments by name, win, so a file without an environment `glibc` gives 1.0's bound, labels and help byte for byte. Claims: `LOCK-19` (Lean, `admits_under_least`), `LOCK-20`, `MACH-12`, `MAN-9`. The lock-time `E0224` help is unchanged; the `resolve` one names `[environments.NAME]`.
