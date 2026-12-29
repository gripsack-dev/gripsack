---
rfc: "2026-12-05-command-launchers"
title: "Expose a tool command with a fixed argument vector"
status: accepted
implementation: complete
authors: [OpenAI Codex]
created: 2026-12-05
updated: 2026-12-29
issue: https://github.com/gripsack-dev/gripsack/issues/611
milestone: "1.1: authoring comfort"
supersedes: []
superseded_by: []
blocked_on: []
---

# RFC: Expose a tool command with a fixed argument vector

## Proof obligations first

- **Selection:** keep the translated Rust `tree::commands` and its Lean `commands_executable` theorem for ordinary commands. A non-executable JS file is an *argument*, never admitted as a program by weakening inference. The launcher is executable; its program must separately pass executable admission. A mutant accepting a non-executable first item must fail, while the same file as a script argument must pass. No shell snippets enter the selection kernel.
- **Publication/retention:** the existing `retention::plan(inventory, keep)` must exclude the launcher, its program/data trees and the packages of its prefix from deletion whenever a retained generation or live project/process root pins them (T5 over the Aeneas translation). Actual root gathering is an engine/host obligation: drop the interpreter tree from the inventory constructor and an offline launch after GC must fail the fixture. A `path:` input remains a live path, not a synthetic GC root.
- **Launch boundary (tested, not proved):** the executable receives exactly the admitted fixed argv followed by the caller's arguments, byte-for-byte, including spaces, empty strings, quotes, `$`, backticks, leading `-` and newlines. There is no second word split, glob, environment expansion of literal data, shell evaluation of input, or lookup of an interpreter on the caller's PATH. A mutant joining words with spaces must fail an argv recorder. `exec` preserves cwd, signal handling at the exec boundary and program exit status. The host supplies `/bin/sh`, executable files and filesystem access; validation cannot freeze a mutable `path:` tool.

## Contract

Choose **(b)** from [the report](https://github.com/gripsack-dev/gripsack/issues/611). These commands work for a client that launches a home command directly, not just inside a hook or `grip run`. Leave ordinary exports as direct symlinks. The following uses local tool trees for readability; the recipe does not depend on the source kind:

```toml
[tools]
runtime = { path = "tools/runtime", bin = [] }
server = { path = "tools/server", bin = [{ tsserver = { run = [{ tool = "runtime", path = "bin/node" }, { path = "lib/tsserver.js" }] } }, { checker = { run = [{ tool = "runtime", path = "bin/node" }, { path = "cli.mjs" }] } }] }
lua = { path = "tools/lua", bin = [{ luals = { run = [{ path = "bin/lua-language-server" }, "--metapath", { path = "meta" }] } }] }
python = { conda = "python", bin = [{ py = { run = [{ path = "bin/python3" }, "-I", "-X", { home = ".cache/grip-py", prefix = "pycache_prefix=" }] } }] }
```

**Admission.** The new `bin` member is `{ COMMAND = { run = [PROGRAM, ARG, …] } }`. `PROGRAM` is `{ path = REL [, tool = NAME] }`, never a command alias, launcher, shell string or machine PATH search. `path` is relative to the tool declaring the command unless `tool` names another concrete tool of the resolved environment. An explicit `bin = []` on the interpreter tool does not hide its file. Reject an unbound tool in any environment exposing the recipe; do not implicitly add a dependency or resolve cycles of launchers. Check duplicate names across direct exports and launchers together (`E0215`).

An argument is a literal TOML string, `{ path = REL [, tool = NAME] [, prefix = STRING] }` or `{ home = REL [, prefix = STRING] }`. Reject unknown fields, mixing `home` and `tool`/`path`, NUL, invalid references, absolute paths and `.`/`..` in a `REL`. No interpolation, suffix language or implicit interpretation of strings as paths. A `path` argument names a file or directory within its tool tree; resolve internal links only if they stay beneath that tree. Check presence and the program's executability when inputs are materialized, before exposing a command or flipping `current`. A relative `home` argument is joined to the invoking process's absolute `HOME` **at launch**, not to the locking machine's home. Refuse an absent, empty or non-absolute `HOME` when such an argument is used. Do not create the path. The optional literal prefix and resolved path are **one argument**. Thus the Python argument works with `-I`, which would ignore a Python-specific environment variable; no command writes a cache into the prefix on Gripsack's behalf.

**Lock and plan.** Keep `version = 1` and the existing `[tool.linux-x86_64].bin` map of direct names to relative executable paths; write an empty map when the tool exports only recipes. Add optional `[tool.linux-x86_64.launch]`: each key is one command, its value the canonical `run` array above, with `tool` explicit on every tool-relative word, preserving word order and omitting empty prefixes. Old readers may ignore this new table; never insert a dummy program or change the type of an old `bin` value. New readers reject a duplicate name across the maps, malformed recipes, or recipes absent from a matching declaration. Include the normalized recipe in its tool's `spec` with a new framed tag **only for recipes**: changing a literal/word order invalidates that specification; whitespace, TOML key order and absent features do not. A stale or incomplete lock under `--locked` refuses before publication. The lock contains neither a generated script, local store prefix nor expanded home. `plan --json` format 1 emits `mode: link, kind: launcher, tool: OWNER, source: ""` for this variant (no single relative file supplies it); old plans retain their values.

**Serving the command.** Prepare an immutable executable in a derived one-command tree, shared by prepared environments and generation command slots when the resulting bytes are equal. One fixed `/bin/sh` renderer emits `exec` with a separately single-quoted absolute program and each fixed word, using safe literal quoting for every byte, the guarded and quoted HOME expansion only for typed `home` words, and final `"$@"`. Do not substitute user strings into shell syntax. Give each launcher an identity from the rendered bytes including resolved input locations; include launcher identity, concrete referenced tool trees/prefixes (actual workspace locations for `path:`) and command name in the prepared environment/generation as applicable. A changed pin changes the resulting command even if the owner's own tree did not change. Hook resolution of `#!/usr/bin/env COMMAND` must select that same executable and hash its identity. Pin the derived launcher and dependencies in every corresponding GC inventory, including the generation during rollback. `grip run`, hooks and public command links use the same prepared command. Ordinary commands retain the [no-wrapper contract](../spec/env.md#rules); this is not a new activation system, template language or ambient `GRIPSACK_TOOL_*` namespace.

## Compatibility, alternatives and acceptance

Unmodified files retain their lock bytes, direct links, plan JSON, prepared digest and hook receipts. A 1.0 reader refuses a manifest using an object instead of the old alias string; it must not silently execute just the interpreter. A retained launcher is an ordinary executable tree deployed through an ordinary stable link with its dependencies pinned. To remove it, restore the previous declaration and relock or roll back a home generation with 1.1. The alternative of exporting each tool tree would suit scripts run by Gripsack but would leave clients that launch `tsserver` directly needing a wrapper and environment setup; general templates could execute code during planning and are outside the static manifest contract.

Acceptance witnesses (still to be run **only after approval**): offline scratch tool and interpreter trees with a non-executable script, argument-recording executable and a sandbox Conda prefix. Exercise all three launch paths, under an empty/minimal caller environment and a PATH with a decoy interpreter. Verify `-I` gets a cache prefix outside the store, no prefix writes, argv boundaries, actual `--metapath` access and a propagated nonzero exit. Change the interpreter pin, retain the old generation, GC and roll back: the old command must invoke the old interpreter without a fetch. Cross-read old locks, assert normalized lock and format-1 plan output, check failure on missing or escaping program/data and stale recipe. Do not accept the RFC on the strength of the examples alone.

## Decision log

2026-12-05: Option (b) proposed for 1.1 ([format notice](https://github.com/gripsack-dev/gripsack/issues/611#issuecomment-7445437198)); no owner decision, product change or implementation.

2026-12-06: **Accepted by the owner** for 1.1 (option (b): typed program/argument words), as written. Requested repeatedly by the rc.1 and 1.0.0 porters; #608 is their top workaround. Implementation tracked in #611.

2026-12-29: **Complete** (#611, #744–#747). Implemented typed launcher lowering, canonical `[tool.linux-x86_64.launch]` lock table and optional framed `spec` digest section, pure `/bin/sh` renderer (`env/launcher.rs`), confined in-tree program/path verification, deterministic derived one-command store trees, GC pins across generations/rollback/Conda prefixes, `plan --json` (`kind: "launcher", source: ""`), hook `#!/usr/bin/env COMMAND` resolution, 1.0.4 reader compatibility (`e2e/test_old_reader.py`), and offline e2e coverage (`e2e/test_env.py::test_launchers`, `e2e/test_links.py::test_home_launcher`).
