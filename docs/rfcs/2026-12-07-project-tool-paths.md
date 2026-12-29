---
rfc: "2026-12-07-project-tool-paths"
title: "Name tool trees from project files and environments"
status: accepted
implementation: not-started
authors: [Astra]
created: 2026-12-07
updated: 2026-12-29
issue: https://github.com/gripsack-dev/gripsack/issues/687
milestone: "1.6: authoring comfort"
supersedes: []
superseded_by: []
blocked_on: []
---

# RFC: Name tool trees from project files and environments

**Decision requested for 1.1:** give each prepared project environment a directory of **tree** links, including tools with `bin = []`. A config file can name `.gripsack/tools/gcc` without knowing a digest. Give `[env]` the typed references of [#539](https://github.com/gripsack-dev/gripsack/issues/539) in projects **and** home environments. Keep the accepted [#611 launcher argv](2026-12-05-command-launchers.md). These use one resolver for tool identity, not one string-expansion language. This RFC introduces no `{version}`, `${pkgs.foo}`, shell evaluation, project hook or implicit config generation. The manifest is data.

## Proof obligations first

* Ring 1 admits literals, a typed tree/subpath, and an ordered list of such paths in `[env]` and `[environments.NAME.env]`. `PATH` stays reserved (`E0123`); unknown or unavailable tool is `E0121`. Resolve only declared members, never by searching ambient `PATH`. For #539 a subpath glob must resolve to exactly one entry (`E0126`); reject absolute/escaping paths and symlink escapes. Do not extend #611's literal relative path syntax with globs. Test a directory, a library, a name with a space, and zero/two matches. No lock/network effect from reading the manifest.
* Ring 0 decides view transition from observed ownership, old/new identities and publication phase. Prove over the extracted decision: an equal identity needs no write; a conflict never authorizes replacement; switching requires both old and new closures durably rooted; releasing old-only pins requires a durable new pointer. Mutants: follow a foreign link, switch before rooting, release before pointer sync. Identity must distinguish two environments with equal exported commands but different `bin=[]` tool trees, with `path:` roots in different checkouts, or with a typed var/launcher referencing a different input.
* K4's `retention::plan` already protects digests supplied to it (T5; GC-1/2); it cannot prove that inventory was complete. Exercise GC-3/5/8/10/11 on **both** store and prepared-view inventories. Include Conda package closure, launcher dependencies, project deletion and concurrent preparation of two environments. Extend `Launch.tla` with view switch and an old lease; cut each root write, rename and parent sync in `MemFs`. After recovery, a published, owned view names only a complete rooted snapshot, or the operation refuses. Test no replacement of project-owned directories/symlinks. Host exclusion, fsync and same-filesystem rename remain assumptions, not Lean theorems.

## What a project writes

```toml
[project]
tool_paths = true

[tools]
gcc = { conda = "gcc", version = "15", with = ["gxx=15", "cmake", "ninja"], bin = ["g++", { "c++" = "bin/g++" }, "cmake", "ninja"] }
clang-tools = { conda = "clang-tools", version = "23", with = ["clang=23"], bin = ["clangd", "clang-tidy"] }
fmt = { conda = "fmt", bin = [] }
asio = { conda = "asio", bin = [] }
backward-cpp = { conda = "backward-cpp", bin = [] }

[env]
CMAKE_PREFIX_PATH = [{ tool = "fmt" }, { tool = "asio" }, { tool = "backward-cpp" }]
```

The boolean opts into **writing the project's directory**. Don't surprise a read-only checkout already using `grip run`. A project ignores `/.gripsack/` in its own `.gitignore`; Gripsack does not edit tracked files. Refuse an occupied or unowned output, explain the path, leave it untouched. Do not reserve other project paths. A default environment gets `.gripsack/tools/NAME`; a named one gets `.gripsack/environments/ENV/tools/NAME`. Preparing `test` cannot silently retarget the default editor. Each `NAME` denotes the tool root (`store/D`, Conda prefix, or the actual live `path:` directory), not a bin directory. A path tool remains mutable and is not promised store durability.

**One resolver, two lifetimes.** `(environment, tool, optional subpath)` selects a tree or entry in it. For an open file with no Gripsack process, spell the stable project path. For #539, `{ tool = "gcc", path = "lib" }` is one absolute path; omitted `path` is the whole tree. A list joins absolute paths with `:` on Linux in declaration order for consumers such as the *environment variable* `CMAKE_PREFIX_PATH`; reject a colon in a list element's resolved pathname instead of mis-splitting it. Literals stay literal, including `:`. In `run`/`shell`, bind typed variables to the concrete prepared inputs protected by the process lease (also works without opt-in). In a home's sourced session use `current/tools/NAME/...` so a subsequent lookup follows rollback, as #539 requires. If a glob resolves to version-dependent relative components, serve the selected entry via a generation-local link at a stable per-variable/element name under `current`, not a stale expanded suffix. Global `LD_LIBRARY_PATH` reaches every program in the session; it is not activation scoped to one command.

For #611 a tool path in argv is an absolute **concrete** input; `{ tool="gcc", path="…", prefix="--extra-arg=-isystem" }` is **one** word. Literal `"--extra-arg=-isystem"` followed by `{ tool="gcc", path="…", prefix="--extra-arg=" }` gives two words to clang-tidy. The launcher's fixed executable is a typed path such as `{ path="bin/clang-tidy" }` in `clang-tools`, not a lookup of its own exported command. A direct `bin` remains a link. No automatic variables per tool; no reinterpreting strings passed to a shell.

## What update, reload and collection do

`lock`/`update` change pins, **not the published project view**. Successful `sync`, `run` and `shell` for an opted-in environment publish a complete view under the new lock before returning or executing the command. A refused prepare leaves the old view. Do not update N links in place: a reader could see half a toolchain. One lookup through the pointer sees old or new; two independent lookups across a switch are *not* an atomic transaction.

Proposed implementation: keep immutable `tools/` entries in a derived prepared view. Frame sorted tool names and concrete targets into its identity, including library-only tools. The checked-out project's owned `tools` link leads through a per-(canonical workspace, environment) pointer in state to that view. A workspace moved to another path must explicitly reprepare; no pins are inferred by following arbitrary workspace links. Check parent ownership and traverse with held no-follow directory handles; reserve an empty private directory by exclusive creation, never adopt `.gripsack` supplied by an untrusted checkout. Persist enough ownership/identity information in private state to distinguish a replaced binding. An ambiguous or foreign binding is a conflict, not permission to repair it.

Serialize publishers for the same workspace/environment, and keep the shared store lock against GC. (1) Prepare and seal new view and inputs. (2) Write and sync a project root retaining **both** closures, using existing `env HEX` and digest lines. (3) Replace the state pointer by rename; sync its parent. On first creation also durably publish the project's owned binding and sync its parent. (4) Narrow the root to new, subject to any separately accepted history policy. A kill before (2) leaves only garbage; between (2) and (4) either pointer can survive but neither side is collectible. Retry under the same locks, retaining the union until the visible choice is durable. A completed narrow cannot resurrect an old pointer. A root file is GC authority; the visible link shows *what* the project refers to but cannot itself authorize a GC traversal. No `gc` deletion inside the user's project. Specify durable parents when creating new state directories, and stale ownership cleanup, before implementation.

| Reader after reload | Guarantee |
|---|---|
| New open of `.gripsack/tools/fmt` | New tree after successful default prepare. Old tree after a bare lock update. |
| Process launched by `grip run`/`shell` before update | Existing `flock`/inherited FD pins its concrete environment and tool closure until its last holder exits. Looking up a *project alias* afresh may still see new. |
| direnv export, editor or clangd started outside that lease | Exported concrete paths and cached/open files do not retarget. A process already reading one file does **not** pin its siblings. A directory change hook in [#326](https://github.com/gripsack-dev/gripsack/issues/326) may select a prepared view, not fetch, run project code or manufacture a lease by printing text. That issue needs an explicit hold for superseded exported views. Restart/reload or use a leased launch; this RFC does not promise `/proc`-based retention. |
| Old CMake build/compilation DB | Caches can contain **either** `envs/OLD/bin/c++` or `store/OLD/bin/c++`. Stable links do not rewrite these paths or make an ABI change safe. [#700](https://github.com/gripsack-dev/gripsack/pull/700) reproduced both losses after reload + GC. [#689](https://github.com/gripsack-dev/gripsack/issues/689)'s proposed one-distinct-previous hold would buy one replacement, not arbitrary build lifetime. Reconfigure or explicitly root builds if the owner chooses that policy. |

## Worked example: a Kafka-shaped CMake service

An offline scratch witness used real conda-forge GCC/g++ 15.3, clang-tools 23.1 with `clang=23`, fmt 12.2, asio 1.39 and backward-cpp 1.6. Five **separate** directory links, no library headers in the GCC prefix. For the witness the three library links used extracted Package trees, not a claim that the future 1.1 resolver built their closures. CMakeLists declared C++23, `find_package(fmt CONFIG REQUIRED)`, `find_package(Backward CONFIG REQUIRED)` and `find_path(ASIO_DIR asio.hpp REQUIRED)`; that asio distribution ships `asio.pc`, not an `asioConfig.cmake`. The source included `<vector>`, `<float.h>`, fmt, asio and backward.hpp. No editor-global change, no store-wide `--query-driver` glob. The owner repositories and VS Code were not used.

1. **CMake discovery.** Set the three-prefix **environment** list above (emulated with absolute links joined by `:`). Configure with Ninja and `CMAKE_EXPORT_COMPILE_COMMANDS=ON`. Backward's imported target supplied `lib/backward` but the header lives in `include`; set `CMAKE_CXX_FLAGS_INIT` to `-isystem "ABS/.gripsack/tools/backward-cpp/include"` in a configure preset. In a real preset `ABS` is CMake's own `${sourceDir}`, not a Gripsack interpolation. This worked without editing CMakeLists. Built and ran the executable, exit 0.
2. **Project config, generated explicitly.** A project-owned generator, invoked by the *user*, ran `.gripsack/tools/gcc/bin/g++ -E -x c++ - -v` with empty stdin. It rebased the reported include search paths beneath the stable GCC link to absolute paths, excluding GCC's internal `include` and `include-fixed` (clang provides its own builtins). It emitted project-local `.clangd`: `CompileFlags.CompilationDatabase: build` and `CompileFlags.Add` as an array of `-isystem`, absolute-path pairs. Serialize actual strings as YAML/JSON, not shell code. Regenerate when the GCC layout changes. Neither `sync` nor an editor needs to execute the generator implicitly; no project `[hooks]`/`[files]` feature.
3. **clangd and libstdc++.** Ran `.gripsack/tools/clang-tools/bin/clangd --check=ABS/main.cpp` with that config and the generated DB. Result: `All checks completed, 0 errors`; its cc1 args included GCC's target-specific C++ directory and clang's resource directory. An editor using the prepared `clangd` on PATH reads the same project config. No driver execution permission in editor settings.
4. **clang-tidy and libstdc++.** Same executable tree, `clang-tidy --checks=bugprone-use-after-move -p build … ABS/main.cpp`, each include passed as two fixed `--extra-arg` words as described above. Exit 0 without passing `--query-driver` (clang-tidy has no such facility). A #611 recipe can name exact fixed paths for a pinned toolchain, or the explicit project generator can write `.clang-tidy` `ExtraArgs`. Do not pass a shell-joined list as one compiler option.

The first clang-tools-only prefix lacked `lib/clang/23/include/float.h`; the one including `clang=23` had it. Candidate for a **help line**, not an implicit dependency, in [#320](https://github.com/gripsack-dev/gripsack/issues/320): check the matching `clang=N` package when resource headers are missing. These were consumer experiments with hand-built links/config, not an implemented 1.1 feature or a full Kafka/IDE integration test.

## Alternatives, compatibility and acceptance

#539 alone serves environment-aware programs, not a `.clangd` file launched by a separate editor. Stable paths alone would force callers to synthesize OS-specific lists, give a leased process mutable lookup semantics, and not solve home rollback. Project `[files]` or templates broaden write/execution authority for little benefit here. #611 alone exposes an executable but not a library directory for CMake. Keep all three uses typed or ordinary filesystem paths at their consumer boundary.

Opt-out files keep their old prepared digest and acquire no workspace writes. Project view and variables are derived local state, never store paths in a portable lock. #611's optional launcher metadata remains as accepted; #539 variables alone do not change tool pins. A 1.0 writer must refuse a new manifest form, not partially prepare it. Before rollout test downgrade with a new root and old reader (fail closed rather than collect unparseable roots), read-only projects, unmanaged `.gripsack`, concurrent named environments, `path:` roots in two checkouts, spaces/colon rejection, `--locked` stale inputs, GC/recovery at each switch, home rollback and an old leased shell. Re-run all four C++ cases against **actual** new Gripsack links, variables and launchers, with config-only consumer changes, before declaring #687 implemented. No coupling to direnv syntax (#688) or prompt naming (#690).

## Decision log

2026-12-07 — Draft for Dec 9. Owner decision requested on opt-in/ownership, named-env spelling and path-list values; no product or format changes in this PR.

2026-12-29 — **Accepted** by owner for Milestone `1.6: authoring comfort`, scoped to the opt-in stable project tool view (`.gripsack/tools/NAME` and `.gripsack/environments/ENV/tools/NAME`): typed `[env]` references and lists are split into the accepted [env-tool-paths RFC](2026-12-09-env-tool-paths.md) (#539), and typed launcher argv shipped in 1.5.0 ([command-launchers RFC](2026-12-05-command-launchers.md), #611). Opt-in spelling: top-level `tool_paths = true` (consistent with top-level `name` from #690; refused in the home workspace with `E0134`, no `[project]` table).
