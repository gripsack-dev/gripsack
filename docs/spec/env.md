# Environments, `run`, `shell`, activation

## Purpose

An environment is the default tools and variables plus, optionally, one named environment and the environments it extends. `grip run` and `grip shell` start a process inside it; `grip apply` deploys it to the home. Starting a process must not race with `gc`, and entering a directory must never fetch or run anything the user did not prepare.

## Code

`gripsack-manifest`: `resolve.rs`. `gripsack-engine`: `env/mod.rs`, `env/prepare.rs`, `env/launch.rs`, `env/roots.rs`, `env/activate.rs` (1.2.0). `gripsack-host`: `proc/` (bounded spawn and `exec`, the adapter behind `Spawn`; `proc/conda.rs` belongs to [store.md](store.md)). Model: `models/Launch.tla`.

## Interface

```rust
// gripsack-manifest::resolve — pure
pub struct ResolvedEnv { pub name: Option<EnvName>, pub tools: Vec<ResolvedTool>, pub commands: Map<CommandName, StorePath>,
                         pub vars: Map<VarName, String>, pub digest: EnvDigest }
pub fn resolve(m: &Manifest, lock: &Lock, env: Option<&EnvName>, host: &HostFacts) -> Result<ResolvedEnv, Report>;

// gripsack-engine::env
pub fn prepare(env: &ResolvedEnv, caps: &SyncCaps) -> Result<Prepared, Report>;           // sync + envs/DIGEST/
pub fn launch_plan(p: &Prepared, command: Command, host: &HostFacts) -> Launch;           // pure: program, argv, envp
pub fn launch(plan: Launch, root: ProcessRoot, spawn: &impl Spawn) -> Result<Never, Report>;
pub fn activation(lock: &Lock, prepared: &[EnvDigest], dir: &Path) -> Activation;         // 1.2.0; pure
```

## Rules

- **Membership.** A named environment is the default's tools and variables, then those of each environment it `extends` in the order written, then its own; the later wins on a clash of variable names ([machines.md](machines.md)). Tool names are unique in the file, so tools never clash. `-e default` is the default.
- **Commands.** Each tool exposes its `bin` from the lock. Two tools exposing one name is `E0215`, found by `resolve`, before anything is fetched.
- **Host check.** `resolve` compares each tool's `glibc` and `host_libraries` from the lock with `HostFacts`; a tool the host cannot run is `E0401`.
- **Variables.** `[env]` values are literal; a leading `~/` becomes the home directory. `GRIP_ENV` is the environment's name (`default` when unnamed). `PATH` is the environment's command directory, then the caller's `PATH`.
- **What a command gets.** A command in `~/.local/bin` or in `envs/DIGEST/bin` is a symlink that resolves to the tool's own executable. Nothing stands between: no launcher, no wrapper, no added variable. Started through the link, the process has the caller's environment unchanged, and it finds its own files from its own path (`/proc/self/exe`, `$ORIGIN`), which lies in its tree or prefix in the store.
- **Conda commands are not activated.** `CONDA_PREFIX` is not set, and no script under `etc/conda/activate.d` and no post-link script of a package is run or read: not by a link, not by `grip run`, not by `grip shell`. Locking names the packages that carry one (`W0308`, [store.md](store.md)). A tool that needs a variable gets it from `[env]`. A script that needs the prefix reaches it through a `[files]` entry `{ tool = "NAME" }` at a destination of its choice, which follows the current generation.
- **Where commands sit on `PATH`.** Home commands are linked into `~/.local/bin` and nowhere else; the directory is not a setting. Whether it comes before or after another directory is the shell's `PATH`, set in a profile the home deploys: `export PATH="$PATH:$HOME/.local/bin"` in a layer's drop-in lets a machine's own tools win. A command that must be found without any profile (a hook's clean environment, an editor's server, `sudo`) is a `[files]` line with an absolute destination, `"/usr/local/bin/NAME" = { tool = "TOOL", path = "bin/NAME" }`: a stable link like any other ([deploy.md](deploy.md)).
- **Prepared environment.** `envs/DIGEST/bin/NAME` are symlinks to the commands in the store, and `envs/DIGEST/env.sh`, `env.fish` hold the variables. `DIGEST` is over the sorted (command, store path) pairs and variables, so a prepared directory is never edited: a different environment is a different directory. It is derived state; deleting it costs one `sync`.

## Launch protocol

| Step | Holds | Does |
|---|---|---|
| 1 | — | Complete the lock if allowed ([lock.md](lock.md)); `resolve` |
| 2 | `store` shared | `prepare`: fetch what is missing, build `envs/DIGEST` |
| 3 | `store` shared | Create `roots/processes/ID` listing `DIGEST` and its store digests; take an exclusive `flock` on it and keep the descriptor open across `exec` |
| 4 | — | Release the store lock; `exec` the command (`run`) or `$SHELL` (`shell`) |
| 5 | the root's `flock`, until the process and every descriptor heir exit | The kernel releases it. `gc` removes a root whose lock it can take |

`grip` does not stay behind as a supervisor: after step 4 the tool is the process, and its exit status is the command's.

## Activation (1.2.0, reserved now)

`grip env` and `grip hook` print the variables of an environment only when `envs/DIGEST` for the current lock already exists. `grip hook` appends `~/.local/bin` to `PATH` only when no entry of `PATH` is that directory; it never moves, removes or prepends an entry, so the order a profile chose stands. They take `FsRead` and `Host` only: they cannot fetch, write or run. A directory whose environment is not prepared prints a one-line note to stderr and nothing to stdout.

## Claims

| ID | Statement | Kind | Evidence |
|---|---|---|---|
| `ENV-1` | `resolve` is a pure function of manifest, lock, name and host facts | type | No port parameter; `gripsack-manifest` is `core` with no capability |
| `ENV-2` | In one environment no two tools expose the same command | test | `crates/gripsack-manifest/tests/resolve.rs::command_clash` |
| `ENV-3` | `launch_plan` puts the environment's commands first on `PATH`, keeps the caller's `PATH` after it, and sets no variable the manifest did not name except `PATH` and `GRIP_ENV` | test | `crates/gripsack-engine/tests/launch.rs::environment_is_exact` |
| `ENV-4` | No store object named by a live process root, or by a process holding the shared store lock, is deleted | tlc | `models/Launch.tla:NoUseAfterFree` |
| `ENV-5` | The lock protocol cannot deadlock | tlc | `models/Launch.tla:NoWaitCycle` (no process waits for itself through others), with TLC's deadlock check on |
| `ENV-6` | A root whose process and heirs have exited is collectable; one that has a live heir is not | test | `e2e/test_roots.py::dead_supervisor_live_child` |
| `ENV-7` | Activation performs no write and opens no connection | type | `activation` is pure; `grip env` receives `FsRead` and `Host` |
| `ENV-8` | A command started through its link runs the tool's own executable with the caller's environment unchanged, and for a Conda tool no file under `etc/conda/activate.d` is opened | test | `e2e/test_commands.py::links_are_direct` |
| `ENV-9` | The line `grip hook` prints leaves `PATH` unchanged when it already has `~/.local/bin`, at whatever position, and otherwise adds it as the last entry | test | `e2e/test_activation.py::path_is_appended_never_moved` |

Relies on A6.

## Errors

`E0401` the host cannot run a tool (glibc too old, a host library missing) · `E0402` unknown environment · `E0403` command not found in the environment · `E0404` no workspace found (says how to create a project or a home) · `E0405` `init` refused ([cli.md](cli.md)) · `E0215` command clash.

## Design

- **Sans-IO**: `resolve` and `launch_plan` produce values; `launch` is the only effect.
- **Liveness is a held lock, not a recorded PID.** PIDs are reused and supervisors die; a lock is released by the kernel exactly when nobody can use the object any more. See D-0010.
- **A prepared environment is immutable and input-addressed**, which is what lets activation be read-only.
