---
rfc: "2026-12-09-env-tool-paths"
title: "An [env] value can name a path inside a tool"
status: accepted
implementation: not-started
authors: [Claude Fable 5.2]
created: 2026-12-09
updated: 2026-12-29
issue: https://github.com/gripsack-dev/gripsack/issues/539
milestone: "1.6: authoring comfort"
supersedes: []
superseded_by: []
blocked_on: []
---

# RFC: An [env] value can name a path inside a tool

## Summary and motivation

A hook can already be told where a tool is: `env = { JAVA_HOME = { tool = "jdk" } }` (`crates/gripsack-manifest/src/lower/hooks.rs::tool_value`). `[env]` cannot: a value there must be a string (`lower/env.rs`; a table is `E0103`). So `JAVA_HOME`, `GOROOT`, `CMAKE_PREFIX_PATH` and `PKG_CONFIG_PATH` are set by hand to store paths that change at every update. D-0033 already says a variable that points into a tool is the additive next step, and [#539](https://github.com/gripsack-dev/gripsack/issues/539) asks for it.

The draft in [PR #701](https://github.com/gripsack-dev/gripsack/pull/701) contains this feature together with project link views. This RFC is the feature alone. It needs no new protocol and no ring 0 change, so it can be accepted and landed without waiting for the view. If the owner accepts #701 whole, this draft is withdrawn; the contract below is written to be the same as #701's for the single-value form.

## Observable behaviour

```toml
[tools]
jdk  = "conda:openjdk@21"
fmt  = "conda:fmt@11"
asio = "conda:asio"

[env]
JAVA_HOME         = { tool = "jdk" }
ASIO_INCLUDE      = { tool = "asio", path = "include" }
CMAKE_PREFIX_PATH = [{ tool = "fmt" }, { tool = "asio" }]
```

```console
$ grip run -- sh -c 'echo $JAVA_HOME'
/home/u/.local/share/gripsack/store/9a41…c7
```

- `{ tool = "NAME" }` is the tool's tree. `path` is a relative path or a glob inside it, with the meaning and the refusals it has in a hook's `env` and in `[files]`: a glob must match exactly one entry (`E0126`). The tool must be declared and reachable from the environment the variable is in (`E0121`).
- A list is its members joined with `:`. A member is a tool reference or a string (a literal, or `~/…`). A resolved member that contains `:` is refused at stage; an empty list is refused by the reader. `PATH` stays `E0123`, in either form.
- The same forms are accepted in `[environments.NAME.env]`.
- Under `grip run` and `grip shell` the value is the store path (a Conda tool: inside its prefix; a `path:` tool: the live directory). The process lease pins it for the life of the process, as it pins `bin`.
- In the home session (`env.sh`, `env.fish` reached through `current`) the value goes through `current`: `$GRIPSACK_HOME/current/tools/jdk`. A shell that sourced the file before an `apply` still has a path that resolves afterwards, to the new generation's tool. A glob is resolved at stage and the resolved components are in the value, so a glob whose match changes with the version (`lib/python3.*`) is correct for shells started after the apply.
- A 1.0 `grip` refuses the file (`E0103`), as it refuses every new key.

## Proof obligations

No ring 0 change: no decision about a destination, a pin, a root or a transition is added. `deploy::same` already separates two generations whose tools differ, because the generation's `tools` are under its rest digest (`crates/gripsack-engine/src/deploy/generation.rs::rest`).

New claims (IDs proposed), all tests:

| ID | Statement | Evidence |
|---|---|---|
| `MAN-9` | The reader accepts a tool reference and a list in `[env]` and `[environments.NAME.env]`, and refuses an unknown tool, an unreachable tool, an empty list and `PATH` | `crates/gripsack-manifest/tests/forms.rs::env_tool_values` |
| `ENV-14` | Under `run` and `shell` the variable is a path inside an object the process lease names | `crates/gripsack-engine/tests/launch.rs::tool_value_is_leased`; `e2e/test_env.py::test_tool_value` |
| `ENV-15` | An environment that uses no tool reference has the `EnvDigest` 1.0 computes for it | `crates/gripsack-manifest/tests/resolve.rs::digest_unchanged_without_references`, against digests recorded from 1.0.4 |
| `DEP-30` | In a generation, `current/tools/NAME` resolves to the tree the generation records for NAME, for every tool an `[env]` value names | `crates/gripsack-engine/tests/deploy.rs::tool_view`; `e2e/test_env.py::test_home_tool_value_survives_apply` |

## Design and boundaries

- **Ring 1, model.** `EnvValue` (`crates/gripsack-manifest/src/model.rs`) is `Literal | UnderHome` today. It gains `Tool { tool, path: Option<Glob> }` and `List(Vec<…>)`. `lower/env.rs` reuses `lower/hooks.rs::tool_value`. `home.rs` already has `HookVar::Tool { tool, path: ToolPath }`; the session variables take the same shape.
- **Ring 1, digest.** `resolve.rs::EnvDigest` frames a variable as `v` name then `l` literal or `h` under-home. A reference adds one new frame tag carrying the tool's tree (or its name, for a `path:` tool, as `n` does) and the path; a list adds a count frame. The tags are written only when the forms are used (`ENV-15`).
- **Ring 2, launch.** `env/prepare.rs` resolves a reference with the function hooks use (`deploy/stage.rs::tool_path`), moved to a shared module. `Prepared.objects` must contain the tree of every tool an `[env]` value names, also one with `bin = []`. Whether it does today is to be checked in the first PR; if not, that is the fix.
- **Ring 2, generations.** A generation that has such variables gets a directory `generations/N/tools/` with one link `NAME -> ` the tool's tree, written at stage with the session files. The session value is the literal `$GRIPSACK_HOME/current/tools/NAME/…`. In the retained manifest it is recorded as an ordinary literal in `vars` (`(name, value, false)`): the JSON shape does not change.
- **Ring 4.** Nothing but the `E0126` rendering for an `[env]` span.

## Compatibility and reversibility

- **Manifest.** Additive; old readers refuse.
- **Lock.** Unchanged.
- **Retained generation.** No new field. A new directory inside `generations/N/`, only when the feature is used. Evidence owed before acceptance: 1.0.4 `status`, `doctor`, `gc`, `rollback` and `apply` on a state directory whose current generation has `tools/` (the same exercise the [whole-directory RFC](2026-12-05-whole-directory-links.md) requires). The [bin directory RFC](2026-12-05-environment-bin-directory.md) adds `generations/N/commands/` in the same way; one run can cover both.
- **`envs/DIGEST`.** Its `env.sh` holds store paths today (`PATH`); nothing new in kind.
- **Plan JSON.** Unchanged: variables are not destinations.
- Undo: the forms may not be removed after 1.1.0.

## Alternatives

- **Placeholders in strings** (`"${tool:jdk}/lib"`). A second grammar inside every string and a new escaping rule. The owner's note on #687 rules it out.
- **Store paths in the home session.** A shell that outlives its generation holds a path that `gc` may delete.
- **Only the project link view** (#687), with variables written as `.gripsack/tools/NAME` literals. It makes a variable depend on the working directory and on an opt-in, and does nothing for the home workspace.
- **Activation scripts** ([#405](https://github.com/gripsack-dev/gripsack/issues/405)). Declined in D-0033; this is the additive step it names.
- **Leave it unchanged.** Hooks can do it and `[env]` cannot.

## Evidence and rollout

1. Spec: `manifest.md` (model, `MAN-9`), `env.md` (`ENV-14`, `ENV-15`), `deploy.md` (state table row `generations/N/tools/`, `DEP-30`), `decisions.md` (D-0033 amended).
2. Reader and digest. Nothing uses them.
3. `run`/`shell`.
4. Home session and the generation view; the 1.0 compatibility run.
5. e2e and one documented example (`CLI-6`).

## Unresolved questions

1. **This RFC or #701.** Recommendation: split. This lands in the middle of 1.1; the view is the larger item.
2. **Lists in 1.1.** Recommendation: yes. `CMAKE_PREFIX_PATH` with two libraries is the case #687 was opened for, and the reader change is one function.
3. **With a project view enabled (#687), do `run` and `shell` still give store paths?** Recommendation: yes, as #701 says: a process is bound to what it was prepared with.
4. **A glob in the home session.** Recommendation: allow, as written. The alternative is to refuse globs in `[env]` and keep them for hooks.

## Decision log

2026-12-09: Draft for owner review. Not accepted; no implementation.

2026-12-29: **Accepted** by owner for Milestone `1.6: authoring comfort` independently from `#687` with all recommendations: `{ tool = "NAME" [, path = "GLOB"] }` and colon-joined lists in `[env]` and `[environments.NAME.env]` (both projects and home); store/prefix paths in `run`/`shell`/`env`, `generations/N/tools/NAME` -> `current/tools/NAME` in home sessions; single-match globs (`E0126`).
