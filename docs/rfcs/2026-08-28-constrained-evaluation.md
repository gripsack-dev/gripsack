---
rfc: "2026-08-28-constrained-evaluation"
title: "Constrained TypeScript evaluation and explicit trust"
status: "accepted"
implementation: "partial"
authors: ["tknawara"]
created: "2026-08-28"
updated: "2026-11-29"
issue: "https://github.com/gripsack-dev/gripsack/issues/263"
milestone: "core-v0.17.0"
supersedes: []
superseded_by: []
blocked_on: []
legacy_id: "0013"
---

# RFC: Constrained TypeScript evaluation and explicit trust

> **Backfill note (2026-11-20).** D1–D7 shipped; D8's gripresolve executable protocol never shipped and was explicitly outside that implementation. The old path-only grant and trust-all bypass were replaced by approval of captured source bytes and policy, used consistently across rounds (0048 R1). Workspaces replaced defineEnv (0055); 0059 step 2 separately proposes narrowing what must be approved, not dropping trust or reviving resolver plugins.
> [Original design 0013](https://github.com/gripsack-dev/gripsack/blob/7924bc2b844d109dbb520040f5954ad237007ff3/plan/0013-constrained-evaluation.md) · [tracking issue #263](https://github.com/gripsack-dev/gripsack/issues/263). The text below is the historical record.

> **Amendment note (2026-11-29).** D7 no longer describes the shipped trust flow. [#409](https://github.com/gripsack-dev/gripsack/issues/409) (core 0.59) removed digest-bound source/policy approval instead of narrowing it, so the last sentence of the backfill note above is superseded: 0059 step 2 ([#319](https://github.com/gripsack-dev/gripsack/issues/319)) was closed as not planned. The as-built flow is recorded under D7; the follow-ups are tracked in [#421](https://github.com/gripsack-dev/gripsack/issues/421) and [#433](https://github.com/gripsack-dev/gripsack/issues/433). The sandbox decisions D1–D6 are unchanged.

- Status: draft
- Date: 2026-08-28
- Amends: 0001 §3.3 (frontends), §5 (facts), §7 (trust), 0002 §3
  (resolvers), 0005 §1/§3/§5 (runtime, eval order, protocol)

## 1. The problem

Two defects in the eval boundary, both visible in the shipped code:

1. **Invisible inputs.** Facts were self-detected inside the frontend
   process (`process.platform`, `process.report` for glibc,
   `existsSync("/lib/ld-musl-…")`), and any module could read
   `process.env`, the filesystem, or the network. Same repo + same
   lockfile + same declared host did not guarantee the same graph, and
   nothing could say why. The dual self-detection already produced five
   parity bugs the golden corpus caught on debut (0.16.1).
2. **Trust.** `grip apply --repo git@…` cloned and immediately executed
   arbitrary code with the user's full credentials. `grip check` — the
   command you point CI at — did the same.

The fix is not a purity language (Starlark/CUE/Nix — rejected; "no
custom language" is the differentiator). It is: **the config is normal
typed TypeScript; gripsack controls what that code can observe;
external effects are explicit, inspectable, and locked.**

## 2. Decisions

### D1 — TypeScript is the single frontend; Python is removed

One frontend, one eval, one language. The Python package, the embedded
frontend, the venv provisioning path, uv, and the dual-frontend parity
corpus are all deleted. The IR remains the contract, so a community
Python frontend is welcome out-of-tree — it is just not ours.

The honest cost: the zero-provisioning bootstrap (0.16.2) dies with it.
Deno cannot be a directory app under a system interpreter. Mitigation,
not retention: the runtime is provisioned exactly like uv/pixi/bun were
(D2), and the frontend *source* stays embedded in the binary (D3).

The parity corpus is replaced by a golden IR snapshot corpus: fixture
envs evaluated to IR, diffed byte-exact modulo spans. It keeps the
regression value; the cross-language value dies with the second
language.

### D2 — Deno, deny-by-default, provisioned not bundled

The frontend runtime is Deno, spawned as a subprocess (0001 §3.3 stands:
the core never embeds a runtime). Deno is chosen over bun for exactly
one reason: the permission model. The spawn contract:

```
deno run --no-remote --cached-only --no-lock \
    --allow-read=<repo>,<inputs dir>,<provisioned frontend> \
    <driver.ts> <repo> --inputs <path>
```

No `--allow-env`/`--allow-net`/`--allow-run`/`--allow-ffi`/`--allow-sys`:
denied by absence. Module code can read its own repo (tree payloads,
node_modules) and nothing else; every host observation arrives through
the inputs envelope (D4). Deno's default-denied npm lifecycle scripts
match the supply-chain posture.

Provisioning: `DENO_RELEASE` in `gripsack-fetch/src/host.rs`, same
`ToolRelease` pattern as uv/pixi — version + per-platform sha256 baked
into the source (never a fetched sidecar), downloaded into
`$GRIPSACK_HOME/tools/`, `GRIPSACK_DENO` escape hatch first, a deno on
PATH second, the pinned download last.

Not bundled into grip, deliberately: the crates.io 10MB crate limit
kills `cargo install`; the musl tarball would balloon 4×; Deno's CVE
cadence would become grip's. Embedding V8 (`deno_core`/`rusty_v8`) was
considered and rejected: `deno_core` ships no permission system (that
lives in `deno_cli`, not a library), musl-static V8 is not a boring
path, and the subprocess boundary is the architecture.

Platform support: eval runtimes exist for glibc Linux x86_64/aarch64
and macOS x86_64/aarch64. Deno ships no musl build; musl hosts get a
clear `grip doctor` error. The grip binary itself stays musl-static
(the release stage is unchanged); the e2e gate's *runtime* stage moves
to a glibc base — a static musl grip runs fine there.

### D3 — The frontend source stays embedded; only the runtime provisions

The driver and `@gripsack/core` ship inside the grip binary (the same
trick as the embedded Python frontend), materialized under
`$GRIPSACK_HOME/frontend/ts-<version>/`. The DSL version always matches
the core; a repo's own `node_modules/@gripsack/core` install still wins
when it shadows the embedded copy (the deliberate-pin rule is
unchanged). What downloads is Deno alone, once, hash-verified.

### D4 — Facts and inputs are core-injected, via file, never argv/env

The core detects facts in Rust — os, arch, libc (`ldd --version` for
the glibc version, the musl loader path as the musl tell, `darwin` on
macOS), hostname — merges tags, and writes one JSON document:

```json
{
  "version": 1,
  "host": "laptop",
  "facts": {"os": "linux", "arch": "x86_64", "libc": "glibc-2.36",
            "hostname": "box"},
  "tags": ["gui", "work"],
  "probes": {},
  "settings": {}
}
```

The path travels as `--inputs <path>`. Not argv (world-visible in
`ps`), not env (leaks to children). The frontend's `facts.ts` loses all
detection code; `HostFacts` becomes a parsed type, not a probe. This
deletes the dual self-detection bug class by construction: one
detector, in the core, feeding one frontend.

### D5 — The frontend returns a value; no registration by side effect

The current entrypoint is root `gripsack.ts`, returning one workspace value:

```ts
import {
  defineWorkspace, file, literalText, profile, trackedCopyTo, workspace,
} from "@gripsack/core";

const home = profile("home", {
  files: [file({
    content: literalText("editor = \"vi\"\n"),
    destination: trackedCopyTo("~/.config/example.toml"),
  })],
});

export default defineWorkspace(() => workspace({ outputs: [home] }));
```

Ordinary TypeScript functions compose output values. `defineWorkspace` receives
`ctx = { facts, tags, probe, settings }`; the driver calls it and emits the
workspace envelope. There is no global registry, import-order registration or
`hosts/<name>.ts` fallback. Re-invocation with bound probe results remains the
same pure authoring boundary. Plan0055 retires the original module API.

### D6 — Effects are symbolic requests; the core binds them (two-stage eval)

Sandboxed eval *cannot* run probes (no `--allow-run`, no filesystem
beyond the repo) — so a probe call can only ever be a request. That
constraint is a feature: it forces the effects into the envelope.

```
eval₁:  ctx.probe.executable("nvidia-smi") records
        {"kind": "executable", "name": "nvidia-smi", "span": …} into
        the eval envelope's probe_requests and returns the bound value
        from inputs.probes (absent → false)
bind:   the core evaluates the closed enum of probe kinds
        (executable: PATH lookup; file_exists: absolute-path stat)
eval₂:  re-run with inputs.probes populated
fixpoint: if eval₂ requests new probes, iterate; cap 4 rounds, then
        E1xx "probe set unstable" — a probe depending on a probe is an
        authoring error, not a fixpoint
```

The IR that crosses into the core stays fully concrete — invariant
0001 §9.3 ("the core executes IR verbatim; all conditional logic lives
in eval") survives, because binding happens *before* emission, on the
frontend's side of the boundary, with core-supplied data. No
conditional nodes in the schema, no `ir_version` bump.

Probe results are recorded in the run log (0009 §2 rule 7) and
summarized by `grip plan` under a host-inputs header. Probe semantics
are deliberately *not* locked: they re-evaluate every run, so plugging
in a GPU changes the next plan with zero repo changes. That is the
honest behavior for hardware; the plan header is what keeps it from
reading as nondeterminism.

### D7 — Captured source and policy require explicit approval

**Superseded by [0048 R1](2026-09-24-review-response-0-42-0.md#r1--approve-and-evaluate-the-same-source-bundle),
and again by [#409](https://github.com/gripsack-dev/gripsack/issues/409) in core 0.59.**
The original path-only convenience rule and ambient CI bypass from this
decision's first implementation no longer authorize current evaluation. Since
0.59 the approval described in the rest of this section does not either: the
paragraphs below the as-built list are the 0048 R1 record, kept for history.

As built since 0.59 (`crates/gripsack/src/commands/guard.rs`, `remote.rs`,
`trust.rs`):

- Running grip on a repository on disk is consent. There is no source or policy
  approval, and `trust.toml`, `grip trust add`/`inspect` and
  `GRIPSACK_TRUST_ALL` are gone; stale trust files in an upgraded home are
  ignored.
- The plan is the guardrail. `grip plan` lists hook bodies, fetch domains and
  destinations outside `~` that are new since the last successful apply of the
  same repository. `grip apply` asks on a terminal only when such items exist;
  `--yes` answers for scripts; without a terminal and without `--yes` it
  refuses and changes nothing.
- A `--repo <git url>` is trusted on first use, once per normalized origin URL.
  The prompt comes after the sandboxed evaluation, because it shows what the
  repository declares; the sandbox (D2), not the prompt, is the boundary.
  `grip trust list` and `grip trust remove <url>` manage the records.
- `reviewed.json` in the home records what the last successful apply showed,
  keyed by repository identity (the checkout path). It is a convenience: only
  `apply` writes it, it never gates evaluation, and losing it makes every item
  new again.
- Evaluation is unchanged: capture precedes evaluation, every fixpoint round
  reads the same captured bytes, and each evaluation still writes a private
  receipt of its source, runtime, round inputs and outcome.

Open follow-ups, not decided here: the points in
[#421](https://github.com/gripsack-dev/gripsack/issues/421) (the 2026-11-29
grooming pass proposes keeping the behaviour above; the owner may override) and
the removal of the approval-era plumbing in
[#433](https://github.com/gripsack-dev/gripsack/issues/433).

The approval key is canonical repository identity + copied source-bundle
digest + actual evaluator/native-action/runtime policy. HEAD and credential-free
remote metadata are informational only. Capture precedes prompting and every
fixpoint round consumes those same copied bytes. The admitted read set includes
ignored/untracked content, dirty submodules, configuration and explicit SDK pins;
excluded Git/runtime state is unavailable, not an ambient read fallback.

Private `trust.toml` v2 stores explicit source/policy approvals and retained
legacy entries. Legacy entries require renewal; no invented digest or default
grant upgrades them. `grip trust inspect --json` is non-evaluating and shows the
inventory, changes and fingerprints. Non-TTY approval requires
`grip trust add --bundle <expected> --policy <expected>`; changes between
inspection and approval fail. `GRIPSACK_TRUST_ALL=1` is a migration error.

Check, plan, apply and update use the same prepared-evaluation owner, including
cloned repos. Adopt approves before inspecting targets or generating source;
generated source needs renewed approval, and `--resume` continues without
rewriting it. `--yes` never grants trust. Doctor inspects operator runtime and
package metadata without evaluating repo code or granting source authority.

Per-evaluation private v1 receipts bind source, policy, runtime, immutable
round-input digests and process outcomes. Completion means frontend success,
not IR validation, build, activation or source intent. Capture protects against
live worktree edits and sandboxed repo code, not arbitrary privileged/same-UID
mutation of trusted runtime storage. The digest covers copied bytes; it is not
an atomic multi-file view of a concurrently edited original.

### D8 — Resolvers become executables (specified here, built next)

0002 rung 2 ("ordinary credentialed Python at eval") is repealed —
Python eval no longer exists. Custom resolution becomes a third plugin
kind, `gripresolve-<name>`, on the 0009 envelope (NDJSON, structured
diagnostics, codespacing):

```toml
[resolvers.artifactory]
package = "gripresolve-artifactory==2.1.0"
env = ["ARTIFACTORY_TOKEN"]        # enforced: spawned env is scrubbed
network = ["artifacts.company.com"] # declared: shown in plan, not enforced
```

Env filtering is real enforcement (the process is spawned with exactly
the declared vars). Network scoping is **declared, not enforced** —
per-process egress control is not achievable user-scoped without a
localhost filtering proxy, and a manifest that pretends to be a sandbox
is security theatre. Honesty over decoration; the declaration still
buys plan-time visibility and a future enforcement point.

Built-in resolution (0002 §8) is unaffected: it already lives in the
core at lock/update time. `grip update --dry-run` (roadmap) folds into
this work — "resolve, don't write" is the natural read mode of a
resolve phase. This is the next doc's scope, not this one's.

## 3. What dies

- `python/` frontend, PyPI package, pyright story, `GRIPSACK_PYTHON`
- the embedded Python frontend and its build.rs embed
- uv provisioning, `[eval] deps`, `GRIPSACK_UV`
- bun provisioning, `GRIPSACK_BUN`, the bun `ToolRelease`
- the dual-frontend parity corpus → golden IR snapshot corpus
- side-effect module registration in the TS frontend
- frontend-side fact detection (`facts.ts` becomes pure data)

## 4. What is untouched

- The IR schema, `ir_version`, and the core's pass pipeline (0004 §4) —
  probes bind before emission; the core never sees a conditional
- `gripfetch-*` protocol and conformance — fetchers were already the
  right shape; `gripfetch-apt` needs no change
- Store, generations, ownership modes, activation, scheduling
- The musl-static release build

## 5. Sequencing

This doc's D1–D7 land together (one PR series, one gate): runtime
swap, envelope, facts, sandbox, defineEnv, probes, trust, deletions.
D8 is the follow-up doc.
