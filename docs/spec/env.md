# Environments, `run`, `shell`, activation

## Purpose

An environment is the default tools and variables plus, optionally, one named environment and the environments it extends. `grip run` and `grip shell` start a process inside it; `grip apply` deploys it to the home. Starting a process must not race with `gc`, and entering a directory must never fetch or run anything the user did not prepare.

## Code

`gripsack-kernel`: `env_admit.rs`, `env_expr.rs` (layers of one variable), `view.rs`. `gripsack-manifest`: `resolve/mod.rs`, `resolve/digest.rs`, `resolve/checks.rs`, `resolve/commands.rs`. `gripsack-engine`: `env/mod.rs` (`sync`, `run`), `state/home.rs` (the state directory, opened), `state/roots.rs` (what a root file says), `store/entry.rs` (one entry of a tool's tree), `session.rs` (a variable resolved, evaluated, and written for a shell: `env.sh`, `env.fish`, `grip env`, the hooks), `env/vars.rs` (`[env]` against the tools), `env/prepare.rs`, `env/prepare/bring.rs` (a tool's object from its block of the lock), `env/prepare/prefetch.rs`, `env/prepare/directory.rs` (`envs/DIGEST`), `env/prepare/warm.rs` (the warm fast path), `env/launch.rs`, `env/roots.rs`, `env/activate.rs`, `env/view.rs`. `gripsack-cli`: `commands/env.rs` (`sync`, `run`, `shell`, `env`, `hook`). `gripsack-host`: `proc/` (bounded spawn and `exec`, the adapter behind `Spawn`; `proc/conda.rs` belongs to [store.md](store.md)). Model: `models/Launch.tla`.

## Interface

```rust
// gripsack-manifest::resolve — pure
pub struct HostFacts { pub glibc: Option<(u32, u32)>, pub libraries: Set<String> }   // sonames the host has, of those the lock asks for
pub struct ResolvedTool { pub name: ToolName, pub tree: Option<Sha256>, pub locked: LockedTool }
pub struct StorePath { pub tool: ToolName, pub tree: Option<Sha256>, pub path: RelPath }
pub struct ResolvedEnv { pub name: Option<EnvName>, pub tools: Vec<ResolvedTool>, pub commands: Map<CommandName, StorePath>,
                         pub vars: Map<VarName, EnvValue>, pub digest: EnvDigest }
impl EnvDigest { pub fn with_trees(self, trees: impl IntoIterator<Item = (&ToolName, &[u8])>) -> EnvDigest }   // each `editable:` tool and its directory; unchanged when there is none
pub fn resolve(m: &Manifest, lock: &Lock, env: Option<&EnvName>, host: &HostFacts) -> Result<ResolvedEnv, Report>;

// gripsack-engine::env
pub fn open_state(fs: &impl Fs, location: &Path) -> Result<State, EnvError>;             // store/, staging/, envs/, roots/processes/, roots/projects/
pub fn host_facts(fs: &impl FsRead, host: &Host, lock: &Lock) -> HostFacts;
pub fn prepare(env: &ResolvedEnv, caps: &SyncCaps) -> Result<Prepared, EnvError>;         // fetch + envs/DIGEST/
pub fn roots::pin(p: &Prepared, state: &State, fs: &impl Fs, roots: &impl Locks) -> io::Result<ProcessRoot>;
pub fn launch_plan(p: &Prepared, command: Command, place: &Place, host: &Host) -> Launch; // pure: program, argv, variables
pub fn launch(plan: Launch, p: &Prepared, root: ProcessRoot, spawn: &impl Spawn, roots: &impl Locks) -> Result<Never, EnvError>;
pub fn sync(env: &ResolvedEnv, caps: &SyncCaps) -> Result<Prepared, EnvError>;            // steps 2 of the protocol
pub fn run(env: &ResolvedEnv, command: Command, place: &Place, host: &Host, caps: &LaunchCaps) -> Result<Never, EnvError>;   // steps 2 to 4
pub fn activation(env: &ResolvedEnv, place: &Place, state: &Path, prepared: bool) -> Activation; // pure
pub fn render_env(act: &Activation, shell: Shell, host: &Host) -> String;                        // pure
pub fn render_hook_init(shell: HookShell, state: Option<&Path>) -> String;                       // pure
```

An `EnvError` has the code of its diagnostic, as a `StoreError` has ([store.md](store.md)).

## Rules

- **Membership.** A named environment is the default's tools and variables, then those of each environment it extends, then its own; layers of one variable compose, and a layer may remove what an earlier one gave ([machines.md](machines.md)). Where two layers give one tool name, the later one's is the tool, so an environment has one tool of a name and two environments may have two. `-e default` is the default.
- **Commands.** Each tool exposes its `bin` from the lock. Two tools exposing one name is `E0215`, found by `resolve`, before anything is fetched.
- **Declared-only run (`--declared`, #798).** `grip run --declared [-e ENV] -- COMMAND [ARGS…]` accepts only a bare command name in the resolved environment's command map (direct exports, aliases, and command launchers, after layer folding). A path containing `/` or a name absent from the resolved environment is refused with `E0406` from the manifest and lock alone, before anything is fetched, prepared, or started. When accepted, `launch_plan` executes the exact prepared entry under `envs/DIGEST/bin/COMMAND` so an absent or unusable entry never falls through to the caller's `PATH`. The child's `PATH` is unchanged (`--declared` checks the first executable and is not a sandbox).
- **Host check.** `resolve` compares each tool's `glibc` and `host_libraries` from the lock with `HostFacts`; a tool the host cannot run is `E0401`. When a required glibc version cannot be determined, refuse with help to restore the system probe. An unknown version is not evidence that glibc is absent.
- **Missing from the lock.** A tool of the environment that the lock does not hold, or holds for another declaration, is `E0220` at its declaration: nothing is taken from such a block. A tool of another environment is not asked for.
- **Variables.** What a value may be is in [manifest.md](manifest.md); a leading `~/` becomes the home directory. `{ prepend, append }` puts its members around the caller's value, and an unset or empty one is no member. `{ unset = true }` takes the variable away. `GRIP_ENV` is the environment's name (`default` when unnamed). For `run` and `shell`, `PATH` is the environment's command directory, then the caller's `PATH` with what the file adds around it. For an apply hook it is the deployed commands in `~/.local/bin`, then `/usr/local/bin:/usr/bin:/bin` and the caller's nonempty `PATH`, with the same around both. Nothing the file adds comes before the commands, so a locked tool is never hidden (D-0129). `[env]` is for what `grip` starts: the command of `run`, the shell of `shell` and the hooks of `apply`. `grip` itself reads only the environment it was started with, so an `HTTPS_PROXY` in a layer's `[env]` is the proxy of that machine's tools and hooks, and the proxy, certificates and tokens Gripsack fetches with come from the process environment alone ([store.md](store.md), Credentials and the network's settings).
- **The caller's environment.** `run` and `shell` start the user's own command, so it keeps every variable the caller has; the variables above are set over them. `grip` takes no setting from it. It reads one variable of it only when the file extends that variable, for the value the command gets (`Host::callers`). `launch_plan` lists what is set and what is taken away, and `Spawn::exec` lays both over the process's own ([architecture.md](architecture.md), Ports).
- **The shell's name.** `run` and `shell` set `GRIPSACK_SHELL` and `GRIPSACK_ROOT`, the markers `VIRTUAL_ENV` and `IN_NIX_SHELL` are for other tools. `GRIPSACK_SHELL` is the environment's name in the home workspace (`default`, `cpp`), and in a project the manifest's top-level `name` (#690) or else the project's directory name, followed by `:` and the environment's name when it is not the default (`api`, `api:cpp`, or `lc-cpp`, `lc-cpp:cpp`). `GRIPSACK_ROOT` is the workspace's directory. A `grip shell` inside another replaces both. Gripsack never edits a prompt: a prompt reads the variable ([A prompt](#a-prompt)).
- **Environment identity (`GRIPSACK_ENV_ID`, #797, D-0117).** `run` and `shell` set `GRIPSACK_ENV_ID` to `1-` followed by the first 16 lower-case hexadecimal digits of the digest that names `envs/DIGEST` (`EnvDigest`, folded with `editable:` directories via `EnvDigest::with_trees`). It is computed before `GRIPSACK_ENV_ID` is set, so it is never an input of itself. Use it to key build trees across toolchain updates (`cmake -B build/$GRIPSACK_ENV_ID`). It does not cover the caller's `PATH`, host libraries, or the live bytes of a `path:` tool.
- **What a command gets.** A command in `~/.local/bin` or in `envs/DIGEST/bin` is a symlink that resolves to the tool's own executable. Nothing stands between: no launcher, no wrapper, no added variable. Started through the link, the process has the caller's environment unchanged, and it finds its own files from its own path (`/proc/self/exe`, `$ORIGIN`), which lies in its tree or prefix in the store.
- **Conda commands are not activated.** `CONDA_PREFIX` is not set, and no script under `etc/conda/activate.d` and no post-link script of a package is run or read: not by a link, not by `grip run`, not by `grip shell`. Locking names the packages that carry one (`W0308`, [store.md](store.md)). A tool that needs a variable gets it from `[env]`. A script that needs the prefix reaches it through a `[files]` entry `{ tool = "NAME" }` at a destination of its choice, which follows the current generation.
- **Where commands sit on `PATH`.** Home commands are linked into `~/.local/bin`, or into the one directory a home environment names with `bin` (1.1, [manifest.md](manifest.md)), and nowhere else. Whether it comes before or after another directory is the shell's `PATH`, set in a profile the home deploys: `export PATH="$PATH:$HOME/.local/bin"` in a layer's drop-in lets a machine's own tools win. A machine whose clients search only another directory (an editor's server that reads no profile) names it: `[environments.remote] bin = "/usr/local/bin"`. One command that must be found without any profile is a `[files]` line with an absolute destination, `"/usr/local/bin/NAME" = { tool = "TOOL", path = "bin/NAME" }`: a stable link like any other ([deploy.md](deploy.md)).
- **Prepared environment.** `envs/DIGEST/bin/NAME` are symlinks to the commands in the store, and `envs/DIGEST/env.sh`, `env.fish` hold the variables. `DIGEST` is over the sorted (command, store path) pairs and variables, so a prepared directory is never edited: a different environment is a different directory. It is derived state; deleting it costs one `sync`.
- **An `editable:` tool has no object.** Its tree is the directory of the workspace it names, as it is now: nothing is copied into the store, a root pins nothing for it, and `bin/NAME` links to the program in the workspace, at the path the lock records for the command. Such a link leaves the store, so the directory of an environment with an `editable:` tool is named by `DIGEST` hashed again with each such tool's name and directory (`EnvDigest::with_trees`): the same file in two workspaces is two directories, and an environment without an `editable:` tool keeps the `DIGEST` every machine computes.
- **A `path:` tool is an object like a download** (#944). Its commands link into `store/DIGEST`, and two workspaces with one content share one environment. A machine whose store lacks the object takes the directory of the workspace, and only when it is the tree the lock names.
- **Purity** (#944). `grip env --json` has `purity` for each tool and for the environment: `hermetic` when what runs is what was locked, `live_editable` for an `editable:` tool and any environment with one. `grip status` names the live tools, and `purity` is a member of each of its pins.

## Launch protocol

| Step | Holds | Does |
|---|---|---|
| 1 | — | Complete the lock if allowed ([lock.md](lock.md)); `resolve` |
| 2 | `store` shared | `prepare`: fetch what is missing, build `envs/DIGEST` |
| 3 | `store` shared | Write the project root of this workspace and environment, `roots/projects/HASH` (`workspace PATH`, `environment NAME`, `env DIGEST`, its store digests; replaced whole, [gc.md](gc.md)), as `sync` does. Create `roots/processes/ID` listing `DIGEST` and its store digests (`env DIGEST`, then a digest per line; `ID` is the number after the greatest in use, taken by an exclusive create); take an exclusive `flock` on it and keep the descriptor open across `exec` (`Locks::pass_on`) |
| 4 | — | Release the store lock; `exec` the command (`run`) or `$SHELL` (`shell`) |
| 5 | the root's `flock`, until the process and every descriptor heir exit | The kernel releases it. `gc` removes a root whose lock it can take |

`grip` does not stay behind as a supervisor: after step 4 the tool is the process, and its exit status is the command's.

What is built today: a tool that is a download (`github:` on github.com or on another GitHub, and `url:`), fetched with the lock's `strip`; a `git:` tool, whose locked commit is checked out by `git` through `Spawn` into `staging/`, without git's own directory, and published only when its tree digest is the lock's (`E0302` otherwise; `E0305` when `git` is missing or fails), by the code that locked it ([lock.md](lock.md)); a `path:` tool; and a `conda:` tool, whose missing packages the helper downloads and whose prefix is built from them ([store.md](store.md)), its commands linked from the prefix's `bin/`. An object the store holds is not fetched again, so `git` and the Conda helper are then not started. Step 1 completes the lock with `grip lock`'s driver unless `--locked` forbids it; what is locked is said as `grip lock` says it, and a lock that already answers costs one reading of the two files. Resolution uses the same manifest and lock that passed the plan, not a second observation of either path. If the initial plan is pending, discard that observation: the writer reads both files under the workspace lock and hands back its manifest and the lock it completed. This is consistency with the plan, not an atomic filesystem transaction for two independently edited files.

For groups of adjacent missing GitHub and URL assets, up to four worker threads retrieve and verify bodies. The coordinator unpacks and publishes in resolved tool order. Conda and Git retain their position in that order. A failed asset prevents publication of later tools and of the environment. The caller holds the shared store lock throughout (D-0097).

**Project updates and build caches (#689).** After writing a changed lock, `grip update` names each project environment (including inherited environments) whose resolved command/variable digest changed between the two locks for this manifest. The workspace and its `editable:` directories are the same in that comparison. This compares actual environment identities, not tool versions: a pin change with the same commands, trees and variables is not a changed environment. An environment without a valid identity on both sides is not a pair of different digests. A settled, refused or check-only update, `lock`, and an update of the home workspace do not print this advice. No project is prepared merely to print it. Reconfigure affected build directories (`cmake -B build --fresh` or a new directory). A later direnv reload replaces the root: the compiler and headers named by old CMake/clangd caches may then be collected ([gc.md](gc.md)). No build files are deleted by Gripsack.

## A prompt

`GRIPSACK_SHELL` is for the prompt. Starship shows it with its `env_var` module:

```toml
# ~/.config/starship.toml
[env_var.GRIPSACK_SHELL]
format = "[🎒 $env_value]($style) "
style  = "bold green"
```

Without a prompt framework, one line in `~/.bashrc` or `~/.zshrc`: `PS1="${GRIPSACK_SHELL:+($GRIPSACK_SHELL) }$PS1"`.

## direnv (`use gripsack`, #688)

Place a three-line library function in `~/.config/direnv/lib/gripsack.sh`:

```sh
use_gripsack() {
  watch_file gripsack.toml gripsack.lock
  eval "$(grip env ${1:+-e "$1"})"
}
```

Then write `use gripsack` (or `use gripsack cpp`) in `.envrc`. Reloads use read-only `grip env` (`ENV-7`) with no fetch or root write; `direnv` restores previous variables on leaving.

## Activation (#326, #796, #797)

- **`grip env [-e ENV] [--shell sh|fish] [--json]`** prints the shell variables of the resolved environment (`PATH`, `[env]`, `GRIP_ENV`, `GRIPSACK_SHELL`, `GRIPSACK_ROOT`, `GRIPSACK_ENV_ID`) only when `envs/DIGEST` for the current lock already exists. When the environment is not prepared, it prints a one-line note to stderr and nothing to stdout. With `--json`, it prints one JSON object containing `diagnostics`, `environment`, `id` (`GRIPSACK_ENV_ID`, D-0117), `prepared` (`true` or `false`), `root`, and `commands` (each `{"name", "tool", "path"}`, `#796`) regardless of whether `envs/DIGEST` exists. It receives `FsRead` and `Host` only (`ENV-7`): it never fetches, writes, runs a child, or creates a root.
- **`grip hook bash|zsh|fish`** prints shell code that (1) sources the home `[env]` from `$GRIPSACK_HOME/current/session/env.{sh,fish}` when present, (2) appends `~/.local/bin` to `PATH` only when no entry of `PATH` is that directory (never moving, removing or prepending it, `ENV-9`), and (3) installs a directory-change hook that activates prepared project environments or home `activate_in` directories (longest matching prefix; a project overrides `activate_in`), restores previous `PATH` and variables exactly on leaving, prints a one-line stderr note on entering an unprepared project, and performs constant work per prompt (zero subprocesses when `PWD` has not changed).
- **Live views and collection.** `grip gc` (and `doctor --repair`) scans `/proc/*/environ` through `FsRead` and keeps every prepared view `envs/DIGEST` named on any live process's `PATH` (and the store objects its links point to), even after a project's lock moves on and `sync` replaces `roots/projects/HASH` ([gc.md](gc.md), `models/Launch.tla`).

## Claims

| ID | Statement | Kind | Evidence |
|---|---|---|---|
| `ENV-1` | `resolve` is a pure function of manifest, lock, name and host facts | type | No port parameter; `gripsack-manifest` is `core` with no capability |
| `ENV-2` | In one environment no two tools expose the same command | test | `crates/gripsack-manifest/tests/resolve.rs::command_clash` |
| `ENV-3` | `launch_plan` puts the environment's commands first on `PATH`, keeps the caller's `PATH` after it, and sets no variable the manifest did not name except `PATH`, `GRIP_ENV`, `GRIPSACK_SHELL`, `GRIPSACK_ROOT` and `GRIPSACK_ENV_ID` | test | `crates/gripsack-engine/tests/launch.rs::environment_is_exact` |
| `ENV-4` | No store object named by a live process root, or by a process holding the shared store lock, is deleted | tlc | `models/Launch.tla:NoUseAfterFree` |
| `ENV-5` | The lock protocol cannot deadlock | tlc | `models/Launch.tla:NoWaitCycle` (no process waits for itself through others), with TLC's deadlock check on |
| `ENV-6` | A root whose process and heirs have exited is collectable; one that has a live heir is not | test | `e2e/test_roots.py::dead_supervisor_live_child` |
| `ENV-7` | Activation performs no write and opens no connection | type | `activation` is pure; `grip env` receives `FsRead` and `Host` |
| `ENV-8` | A command started through its link runs the tool's own executable with the caller's environment unchanged, and for a Conda tool no file under `etc/conda/activate.d` is opened | test | `e2e/test_commands.py::links_are_direct` |
| `ENV-10` | `run` and `shell` set `GRIPSACK_SHELL` to the environment's name in the home workspace and to `PROJECT` or `PROJECT:ENV` in a project (using top-level `name` when declared, else the project directory name, #690), and `GRIPSACK_ROOT` to the workspace's directory; a `grip shell` inside another replaces both | test | `crates/gripsack-engine/tests/launch.rs::the_shell_is_named_for_the_prompt`; the real binary in `e2e/test_env.py::the_shell_names_itself` |
| `ENV-9` | The line `grip hook` prints leaves `PATH` unchanged when it already has `~/.local/bin`, at whatever position, and otherwise adds it as the last entry | test | `e2e/test_activation.py::path_is_appended_never_moved` |
| `ENV-11` | A locked `git:` tool is published only as the tree the lock names, on any machine, by the checkout that locked it; with the object in the store `git` is not started | test | `crates/gripsack-engine/tests/prepare.rs::a_git_tool_is_checked_out_again_as_the_tree_the_lock_names`; the real binary in `e2e/test_trees.py::a_git_tool_runs_from_the_locked_tree` |
| `ENV-12` | An `editable:` tool has no store object; its commands are exactly those `bin` names, linked to the workspace's own files, and two workspaces never share a prepared directory that holds such a link | test | `crates/gripsack-engine/tests/prepare.rs::an_editable_tool_links_its_commands_into_the_workspace`; the real binary in `e2e/test_trees.py::test_an_editable_tool_runs_from_the_workspace` |
| `ENV-13` | Independent asset transfers overlap during a cold locked apply. When an earlier tool fails, later assets and the generation stay unpublished | test | `e2e/test_parallel_prepare.py::overlap_without_out_of_order_publication` |
| `ENV-14` | `env_admit::admits` is total and admits a tool iff the host's glibc satisfies `version::admits` whenever required and every required host library is present | lean | `Gripsack.Kernel.EnvAdmit.admits_spec` |
| `ENV-15` | With `--declared`, `grip run` starts `COMMAND` exactly when the resolved environment declares it (direct export, alias, or launcher) and executes `envs/DIGEST/bin/COMMAND` without falling back to the caller's `PATH`; otherwise (including any path containing `/`) it refuses with `E0406` before anything is fetched, prepared, or started | test | `crates/gripsack-engine/tests/launch.rs::declared_runs_only_environment_command`, `e2e/test_env.py::test_run_declared` |
| `ENV-16` | Under `run` and `shell`, a typed `[env]` tool path or colon-joined list resolves to concrete store/prefix/workspace paths inside objects named by the process lease (including `bin = []` tools), refusing non-unique globs and resolved `:` in list members (`E0126`) | test | `crates/gripsack-engine/tests/launch.rs::tool_value_is_leased`, `e2e/test_env.py::test_tool_value` |
| `ENV-17` | An environment that uses no typed `[env]` tool reference or list keeps the exact 1.0 `EnvDigest` | test | `crates/gripsack-manifest/tests/resolve.rs::digest_unchanged_without_references` |
| `ENV-18` | `run` puts what `prepend` and `append` name around the caller's value, without a separator where there is none; the environment's commands stay first in `PATH`; an unset variable is not in the command's environment | test | `crates/gripsack-engine/tests/launch.rs::a_variable_extends_the_callers`, `e2e/test_variables.py::run_extends_the_callers_variables` |
| `ENV-19` | Reading `env.sh` a second time changes no variable | test | `e2e/test_variables.py::a_session_file_read_twice_changes_nothing` |
| `ENV-20` | Leaving a directory restores each variable the hook extended or took away | test | `e2e/test_variables.py::leaving_a_directory_restores_what_was_extended` |
| `ENV-21` | An expression is a function of the value before it, and `env_expr::compose` composes those functions | lean | `Gripsack.Kernel.EnvExpr.env_expr_compose_meaning` |
| `ENV-22` | Folding some layers of a variable first changes nothing, and a layer that adds nothing is the identity on either side | lean | `Gripsack.Kernel.EnvExpr.env_expr_assoc`, `Gripsack.Kernel.EnvExpr.env_expr_id` |
| `ENV-23` | Nothing before an unset is left, and what a later layer adds lies outside what earlier ones added | lean | `Gripsack.Kernel.EnvExpr.env_expr_unset_clears`, `Gripsack.Kernel.EnvExpr.env_expr_prepend_order` |
| `ENV-24` | A `path:` tool runs from the object the lock names, taken from the workspace where the store lacks it, and an environment with one is the same in every workspace; `grip env --json` calls an environment `live_editable` exactly when a tool of it is `editable:` | test | `crates/gripsack-engine/tests/prepare.rs::a_path_tool_is_taken_from_the_workspace_as_the_tree_the_lock_names`, `e2e/test_activation.py::test_env_json_and_read_only` |
| `VIEW-1` | `view::decide` is total: a conflict always returns `RefuseConflict`; an already-owned equal identity at `Start` returns `NoOp`; switching (`PublishPointer`) requires non-conflict ownership and `UnionRooted`; narrowing old-only pins (`NarrowRoot`) requires non-conflict ownership, `has_old = true`, and `PointerSynced` | lean | `Gripsack.Kernel.View.decide_spec`, `Gripsack.Kernel.View.decide_conflict_refuses`, `Gripsack.Kernel.View.decide_equal_noop`, `Gripsack.Kernel.View.decide_publish_requires_union_root`, `Gripsack.Kernel.View.decide_narrow_requires_pointer_synced` |
| `VIEW-2` | With top-level `tool_paths = true` in a project (refused in home with `E0134`), `sync`/`run`/`shell` maintain `.gripsack/tools/NAME` (default) and `.gripsack/environments/ENV/tools/NAME` (named) for all tools including `bin = []` via a per-(workspace, environment) state pointer to `envs/DIGEST/tools`, refuse unowned `.gripsack` without writing, survive every crash cut and `gc`, and keep `EnvDigest` distinguishing `bin = []` trees while opt-out files keep 1.0 digests | test | `crates/gripsack-engine/tests/launch.rs::project_tool_view_lifecycle_and_conflict`, `e2e/test_env.py::test_project_tool_paths` |

Relies on A6.

## Errors

`E0401` the host cannot run a tool (glibc too old, a host library missing) · `E0402` unknown environment · `E0403` command not found in the environment or on the caller's `PATH` · `E0404` no workspace found (says how to create a project or a home) · `E0405` `init` refused ([cli.md](cli.md)) · `E0406` command not declared by the selected environment (`grip run --declared`) · `E0215` command clash.

## Design

- **Sans-IO**: `resolve` and `launch_plan` produce values; `launch` is the only effect.
- **Liveness is a held lock, not a recorded PID.** PIDs are reused and supervisors die; a lock is released by the kernel exactly when nobody can use the object any more. See D-0010.
- **A prepared environment is immutable and input-addressed**, which is what lets activation be read-only.
