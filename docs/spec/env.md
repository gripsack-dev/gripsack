# Environments, `run`, `shell`, activation

## Purpose

An environment is the default tools and variables plus, optionally, one named environment and the environments it extends. `grip run` and `grip shell` start a process inside it; `grip apply` deploys it to the home. Starting a process must not race with `gc`, and entering a directory must never fetch or run anything the user did not prepare.

## Code

`gripsack-manifest`: `resolve.rs`. `gripsack-engine`: `env/mod.rs`, `env/prepare.rs`, `env/launch.rs`, `env/roots.rs`, `env/activate.rs` (0.7.2). `gripsack-host`: `proc/` (bounded spawn and `exec`, the adapter behind `Spawn`; `proc/conda.rs` belongs to [store.md](store.md)). Model: `models/Launch.tla`.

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
pub fn activation(lock: &Lock, prepared: &[EnvDigest], dir: &Path) -> Activation;         // 0.7.2; pure
```

## Rules

- **Membership.** A named environment is the default's tools and variables, then those of each environment it `extends` in the order written, then its own; the later wins on a clash of variable names ([machines.md](machines.md)). Tool names are unique in the file, so tools never clash. `-e default` is the default.
- **Commands.** Each tool exposes its `bin` from the lock. Two tools exposing one name is `E0215`, found by `resolve`, before anything is fetched.
- **Host check.** `resolve` compares each tool's `glibc` and `host_libraries` from the lock with `HostFacts`; a tool the host cannot run is `E0401`.
- **Variables.** `[env]` values are literal; a leading `~/` becomes the home directory. `GRIP_ENV` is the environment's name (`default` when unnamed). `PATH` is the environment's command directory, then the caller's `PATH`.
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

## Activation (0.7.2, reserved now)

`grip env` and `grip hook` print the variables of an environment only when `envs/DIGEST` for the current lock already exists. They take `FsRead` and `Host` only: they cannot fetch, write or run. A directory whose environment is not prepared prints a one-line note to stderr and nothing to stdout.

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

Relies on A6.

## Errors

`E0401` the host cannot run a tool (glibc too old, a host library missing) · `E0402` unknown environment · `E0403` command not found in the environment · `E0404` no workspace found (says how to create a project or a home) · `E0215` command clash.

## Design

- **Sans-IO**: `resolve` and `launch_plan` produce values; `launch` is the only effect.
- **Liveness is a held lock, not a recorded PID.** PIDs are reused and supervisors die; a lock is released by the kernel exactly when nobody can use the object any more. See D-0010.
- **A prepared environment is immutable and input-addressed**, which is what lets activation be read-only.
