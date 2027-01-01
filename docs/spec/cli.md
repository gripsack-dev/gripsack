# The CLI and diagnostics

## Purpose

`grip` turns arguments into one request to the engine and turns the answer into text, JSON and an exit status. It decides nothing. Every failure a user sees is a diagnostic with a stable code, a place in a file where there is one, and what to do next.

## Code

`gripsack-kernel`: `discover.rs`. `gripsack-cli`: `lib.rs`, `cli.rs` (clap types only), `commands/mod.rs` (one function per command; a command that outgrows it becomes `commands/NAME.rs`), `commands/self_update.rs` (`update::self_update` over the ports of `Caps`), `output.rs` (`Output`, the only place a command writes), `output/observe.rs` (the progress of tool work as lines while it happens), `render.rs` (diagnostics as text and JSON), `exit.rs`. `gripsack`: `main.rs` (builds the adapters, nothing else). `gripsack-engine`: `progress.rs` (observations of tool work), `update.rs` and `update/`, `workspace.rs` (discovery), `workspace/init.rs` (`init`). `gripsack-manifest`: `diag.rs` (`Span`, `Diagnostic`, `Report`, `Sources`), `diag/code.rs` (`Code`).

## Interface

```rust
// gripsack-manifest::diag
pub enum Code { File(FileCode), Declaration(DeclarationCode), Lock(LockCode), Fetch(FetchCode),
                Workspace(WorkspaceCode), Deploy(DeployCode), Store(StoreCode), Command(CommandCode), Bug(BugCode) }
#[repr(u16)] pub enum FileCode { TomlSyntax = 101, UnknownKey = 102, /* … the table below, by area … */ }
pub enum Severity { Error, Warning }
pub struct Span { pub file: FileId, pub start: u32, pub end: u32 }      // bytes
pub struct Diagnostic { pub code: Code, pub message: String, pub primary: Option<Span>,
                        pub labels: Vec<(Span, String)>, pub notes: Vec<String>, pub help: Option<String> }
pub struct Report(Vec<Diagnostic>);                                       // never empty

// gripsack-cli::commands: every command has this shape
fn run(args: Args, caps: &Caps, out: &mut Output) -> Result<Outcome, Report>;
pub fn dispatch(cli: Cli, carried: &impl Carried, caps: &Caps, out: &mut Output) -> ExitCode;
// gripsack-cli::output: built by `main` from the two streams, by a test from two buffers
pub struct Terminal { pub stdout: bool, pub stderr: bool, pub colour: bool }
impl Output<'_> {
    pub fn new(stdout: &mut dyn Write, stderr: &mut dyn Write, terminal: Terminal) -> Self;
    pub fn line(&mut self, text: &str);                 // a result: stdout
    pub fn say(&mut self, text: &str);                  // what the command itself says: stderr
    pub fn progress(&mut self, text: &str);             // stderr, on a terminal or under --verbose
    pub fn diagnostics(&mut self, d: &[Diagnostic]);    // text on stderr; kept for the object under --json
    pub fn sources(&mut self) -> &mut Sources;          // the texts spans point into
}
// gripsack-cli::exit
pub enum Outcome { Done, Difference, HooksFailed }                                     // Difference: what a --check found
pub fn status(result: &Result<Outcome, Report>) -> u8;                    // 0, 1, 2 or 3
```

A command prints nothing: it writes to the `Output` it is given, and no file of `gripsack-cli` has a `print` (clippy's `print_stdout` and `print_stderr` are denied with no exception). `dispatch` renders the `Report` a command returns and decides the exit status. `self-update` runs like every command, over `Caps` and an `Installation` that only it is given: the work is the engine's (`update.rs`, every effect through a port), and the binary hands it the locks of a directory (the installation's), the running binary's path and a `Spawn` bounded for a `--version` probe (#571). It is the one exception to the `Report`: it writes to the same `Output`, and a failure is one `grip: MESSAGE` line and no diagnostic.

## Commands

This table and the table of arguments and options below are the whole surface; an RFC proposes a command and does not define it once it is here. Each command is a thin call:

| Command | Workspace | Engine entry | Ports beyond `FsRead`, `Host` | Locks |
|---|---|---|---|---|
| `init` | — | `workspace::init` | `Fs` | — |
| `check` | project or home | `workspace::discover`, `manifest::read`, `lock::read`, `resolve`. Of what `resolve` finds in every environment, what is the same on every machine: `E0215` and `E0224`, offline (D-0066). In the home workspace, a missing workspace file source is `E0126` at its manifest entry, independent of the lock (D-0091). With a lock that answers the file, `home::home_plan` checks every environment: `E0125`, `E0126`, `E0128` and `E0129`, with no state directory; a removed destination that nothing gave is `E0135`. With `--locked`, a lock that does not answer the file is `E0220` ([lock.md](lock.md)). In a project, each home-only table and `home/` is a note, `W0130` | — | — |
| `lock`, `update` | project or home | `lock::driver::ensure`; `pending` first, so a lock that answers ends there. `lock --check` is `pending` alone and `--locked` is `ensure_locked` | `Fs`, `Net`, `Spawn`; optional phase observer for `lock --verbose`; none with `--locked` and with `--check` on `lock` | workspace, then shared store while resolving |
| `sync` | project or home | `lock::driver::ensure` unless `--locked`, `resolve`, `env::sync` | `Fs`, `Net`, `Spawn`, `Clock` | workspace, store shared |
| `run`, `shell` | project or home | `resolve`, `env::run` (`prepare`, `roots::pin`, `launch`) | the same | the same, then the process root |
| `plan` | home | `home_plan`, `stage::preview_plan`, `PreviewPlan::preview` (observes and decides; performs nothing; explains every new generation, `#793`). With `--rollback [N]`, `stage::preview_rollback` previews a retained generation without opening the workspace (`#794`). With `--check`, exits 1 unless `apply` would do nothing | — | lifecycle shared |
| `apply` | home | `recover`, `stage`, `commit`, `converge` | `Fs`, `Net`, `Spawn`, `Clock` | workspace, lifecycle, store shared |
| `rollback` | home | `recover`, `rollback`, `converge` | `Fs`, `Spawn` | lifecycle |
| `generations`, `status` | home | `overview::read` or `overview::status` respectively; `status` also `lock::driver::pending` and `PreviewPlan::preview` | — | lifecycle shared |
| `gc` | — | `gc::collect`; `gc::preview` with `--dry-run` | `Fs` | lifecycle, store |
| `doctor` | — | `gc::verify::verify`; with `--repair`, `gc::verify::repair`: `gc`-style removal of corrupt objects | `Fs` with `--repair` | lifecycle, store; shared without `--repair` |
| `self-update` | — | `update::self_update`, `update::replace_binary` | `Fs`, `Net`, `Spawn`, `Clock`, `Locks` | its own, beside the binary |
| `add`, `remove` | project or home | `author::add`, `author::remove` ([authoring.md](authoring.md)) | `Fs`, `Net`, `Spawn` | workspace, store shared |
| `release` | home | `recover`, `author::release::prepare`, `deploy::release`, `converge`, `Prepared::write` ([authoring.md](authoring.md#release)); no hook runs | `Fs`, `Spawn` | workspace, lifecycle |
| `adopt` | home | `author::adopt` ([authoring.md](authoring.md)) | `Fs` (workspace only; `FsRead` on `$HOME` and state) | workspace, lifecycle shared |
| `env` | project, `activate_in`, or home | `workspace::discover`, `resolve`, `env::activate::activation`, `env::activate::render_env` | — (`ENV-7`) | — |
| `hook` | — | `env::activate::render_hook_init` | — (`Host` only) | — |

No name is reserved. A name earlier versions had (`build`, `why-owns`, `store-verify`, `hooks`, `trust`, …) does not exist: clap's unknown-subcommand message is the answer, with no tombstone.

**Workspace discovery** is a pure function of the starting directory's ancestors and `Host`: the nearest `gripsack.toml` at or above `-C DIR` or the current directory; else the home workspace `${XDG_CONFIG_HOME:-~/.config}/gripsack`; `--home` skips the search. `plan`, `apply`, `rollback`, `release`, `generations` and `status` always use the home workspace. On the first `apply --yes`, if there is no home workspace or broken registration and `--home` was not given, discover the nearest project and register it as by `init --home` before applying. An existing home workspace takes precedence over the starting directory.

- `workspace::discover` observes through `FsRead` from the root of the filesystem and then calls `workspace::choose`, which sees only a list of booleans (does this ancestor hold the file), whether the home workspace holds one and where it is among the ancestors. Links are followed while a directory is reached, so a workspace is known by a path with no link in it: started in `~/.config/gripsack` or in the repository it links to, a command is in the home workspace, and not in a project. `XDG_CONFIG_HOME` counts when it is an absolute path.
- With neither a project nor a home workspace the answer is one `E0404` that says how to create either. A start that is not a directory is `E0404` too, also when a home workspace exists.
- If workspace discovery cannot reach a directory through a symlink, `E0404` names the first link in the supplied path. Use the existing directory's physical path with `-C`; for a broken home workspace link, correct its target. A valid directory link still works, including the one made by `init --home`.
- When resolving a `path:` or `editable:` tool, the starting point is the workspace **directory**, not the filesystem root. No component of the declared tool directory may be a symlink, even to another directory inside the workspace. `E0404` names the first such link; use the physical workspace-relative path instead. For a tree outside the workspace, place it inside before declaring it.
- A diagnostic names a file of the workspace by its bare name when the command was started in the workspace, and by its whole path otherwise.
- Every directory from the root to the start has to be searchable, and none has to be readable: discovery reaches each one by name and lists none, and the port opens a directory that cannot be listed for lookups alone (`/home` at `0711`, a state directory of another user).

**`grip init [DIR]`** writes a starter `gripsack.toml` (a `[tools]` table with one commented tool) into DIR, the starting directory by default, which must exist. The file is written under another name and renamed without replacing, so a `gripsack.toml` that exists is never changed: that is `E0405`. **`grip init --home [DIR]`** makes the directory the home workspace: it keeps a `gripsack.toml` that is there (a fresh clone of a dotfiles repository needs nothing else), writes the starter otherwise, creates `home/`, and links `${XDG_CONFIG_HOME:-~/.config}/gripsack` to the directory unless it is that directory (creating a missing `${XDG_CONFIG_HOME:-~/.config}` with mode `0700` per the XDG Base Directory specification, #578). Run again it does nothing. When another home workspace exists it refuses with `E0405` before it writes anything. It writes no environment.

**Environment of `plan` and `apply`:** the name given; `default` for the default; with no name, the environment of the current generation ([machines.md](machines.md)). A bare `--take-over` consents for every drifted destination of the plan, so it is written after the name.

**`grip generations`** lists every generation, newest first, as a result on stdout: its number, when its manifest was written (the file's time; a filesystem without one says so), its environment, `current`, the one a convergence that is not finished is leaving, and whether a rollback can reach it: every object it names is in the store, which is what `rollback` asks before the switch (`E0508`).

**`grip status`** shows on stdout the current generation, a convergence that is not finished, whether the lock answers the file (`lock --check`'s question), whether `apply` would change anything (one call of `PreviewPlan::preview`, the call `plan --check` makes), and any destination that is drifted, foreign, or best-effort with its remedies (`#325`: leave it, `grip adopt` / `cp` for an edited copy, `grip apply --take-over`, and `"copy"` when a link was replaced by a regular file). Its `Trust:` line counts the pins of the lock by grade ([lock.md](lock.md)) and names those nobody but the first download vouches for; `--json` lists every pin as `{"name", "version", "trust_grade"}` in `pins`. After a clean apply it prints only the summary. It reads and writes nothing else, and its exit status is 0 whatever it shows.

**Does the lock answer the file.** `grip lock --check` is the way to ask: 0 when it does, 1 when it does not, offline and writing nothing. Two other commands meet the question on the way to their own and answer in their own terms:

| Command | Asks | A lock that does not answer |
|---|---|---|
| `lock --check` | Would `grip lock` change the lock? | 1: the difference a `--check` found |
| `check --locked` | Is the workspace valid as it is committed? | 2: `E0220` beside any other error of the file. For CI |
| `status` | What does this home look like? | 0: one line of the report. Never for a script |

**Who owns a path.** `grip status PATH` says whether a path is a destination of the current generation, and then its mode, the layer that supplies it and its origin, what stood there before Gripsack. Without a path it also lists the records of `roots/displaced/`: each file that converge displaced unexpectedly, that `--take-over` replaced at a managed path, or that could not be put back, with its destination and the path `private/DIGEST/NAME` to copy it from (`DEP-22`). It is what `why-owns` was. With `--json` (#327), `status` emits one JSON object under the `status` member.

**`grip doctor`** checks the state directory through `FsRead` alone, under the lifecycle and store locks held shared: its `format` (`E0502`, `E0514`); the modes of its directories, as `E0509` refuses them (D-0074); every generation's manifest (`E0602`) and every object it names (`E0508`); every record of `roots/displaced/` and its object, the only copy of a file of the user's (`E0508`); every origin the ledger names (`E0508`, `E0603`); the other root files (`E0603`). Each finding is a diagnostic, and any one makes the exit status 2. It says on stderr what a stopped process left (an entry of `staging/`, a `.staged-N` name, a cut-short `*.new` write, a temporary beside a destination of the current generation) and the roots that name objects the store lacks, and removes none of it: the next recovery, `gc` or converge does. `--store` hashes every object again (`E0601`): a Package object against the tree the prefix that uses it records, and a recorded Conda prefix (excluding `conda-meta/gripsack-tree`) against `conda-meta/gripsack-tree` (#709); an unrecorded pre-1.7 prefix is counted and never failed. `--repair` hashes every object under both locks held exclusively. For a corrupt tree or recorded Conda prefix deployed by the current or pending generation, re-fetch the locked tool, reassemble the Conda prefix from its packages, or re-admit the workspace source, verify the tree and atomically exchange it under its original name ([store.md](store.md#repairing-a-deployed-tree)). When no verified replacement is available the original remains named and the command reports the failure. Displaced originals stay protected. A missing live `path:` source is reported by path. Other corrupt objects are removed as `gc` removes one, by rename into `staging/` and the sweep. One corrupt object never stops the repair of another (#489 refines what is kept in 1.3.0).

**`plan --check`** is the read-only question "is this home what the workspace says": it exits 0 when the manifest equals the current generation's, every destination is `met`, no hook is due and no convergence is pending ([deploy.md](deploy.md), T7), and 1 otherwise. Per-destination drift in `status` is 1.3.0 (#325).

**`plan --json`** writes the plan itself as the member `plan` of the one object, beside `diagnostics`. It is a contract from 1.0.0, versioned by `format`: a member is added under the same `format`, and one that changes or goes raises it. The renderer walks the sorted source list once alongside the sorted decisions. A destination only in the current generation consumes no source, so its `kind`, `source` and `tool` are null.

```json
{"diagnostics": [],
 "plan": {"format": 1, "environment": "default", "new_generation": true, "pending": false, "nothing": false,
          "hooks": ["fonts"], "unprobed": [],
          "destinations": [{"destination": "~/.bashrc", "action": "install", "mode": "link", "kind": "file",
                            "source": "home/.bashrc", "tool": null, "takes_over": false, "unprobed": false}]}}
```

| Member | Means |
|---|---|
| `environment` | The environment applied: the one named, else the current generation's; `default` for the default |
| `new_generation` | `apply` would write a generation: the manifest is not the current one's |
| `pending` | A convergence was interrupted and `apply` finishes it first |
| `nothing` | `apply` would do nothing: what `plan --check` answers with 0 |
| `hooks` | The names of the hooks that are due, in scheduled execution order |
| `hook_reasons` | (1.3, #795, #815) One object per due hook in scheduled execution order: `{"name": "…", "reason": "repair" \| "unrecorded" \| "changed", "inputs": [{"kind": "…", "key": "…", "op": "added" \| "removed" \| "modified"}]}` (never variable values) |
| `unprobed` | The directories in which a file reads `0777` and no verdict has been recorded yet in `$GRIPSACK_HOME/modeless` by `apply`: `apply` probes them, `plan` writes nothing and cannot (deploy.md, Order; #578) |
| `reasons` | (1.7, #793) Ordered reasons why a new generation is proposed (`content`, `command`, `tool`, `hook`, `env`, `environment`, `mirrors`, `bin`, `record`); empty when no generation is proposed and uncapped in JSON |
| `rollback` | (1.7, #794) Present only under `plan --rollback [N]`: the target generation number |
| `destinations` | Every destination of the plan and of the current generation, sorted, also those with nothing to do |
| `destination` | As the manifest writes it: `~/P` or `/P`. A command is `~/.local/bin/NAME`, or (1.1) `DIR/NAME` in the environment's command directory (manifest.md): `plan` and `status` show a moved command as a removal at the old path and an addition at the new one, and no member is added (#610) |
| `action` | The kernel's decision: `nothing`, `install`, `displace` (what stands is kept under `private/` and the entry put there), `remove`, `restore`, `unrestored` (what was displaced cannot go back and is kept), `drift` (`apply` refuses without `--take-over`) |
| `mode` | `link`, `copy`, `block`, (2.0) `patch`, `seed` or `absent` |
| `kind` | What the workspace deploys there: `file`, `executable`, `symlink`, `tool`, `tree` (#612, a whole-directory link), (1.1) `external-link`, (#611) `launcher`, or (2.0) `keys` or `absent`; `null` for a destination only the current generation has. A `{ tool, as = "copy" }` entry (#711) emits `mode: "copy"`, `kind` `file`, `executable` or `symlink`, `tool: "NAME"`, and `source` the path inside the tool's tree (format stays 1) |
| `source` | The path in the workspace (canonical directory path without trailing `/` for `kind: "tree"`), or in the tool's tree (`""` for the whole tree and for a `launcher`); `null` as for `kind`, for an external link, and for keys written in the entry |
| `purity` | (2.0, #944) Only `"live_editable"`, on a destination that comes from an `editable:` tool: a rollback does not bring back what it held |
| `target` | (1.1) Only for `kind: "external-link"`: the path its link names, as written. Absent on every other destination |
| `tool` | The tool, for a `{ tool }` entry and a command; else `null` |
| `takes_over` | The action displaces what stands there: a take-over the generation records, which `apply` performs without asking again |
| `unprobed` (of a destination) | The action depends on whether the directory keeps permission bits, which `plan` cannot tell: it is the action `apply` takes where none are kept, files compared by their bytes, and `nothing` is then false |
| `content` (of a destination) | (1.7, #793) `"changed"` when the destination's action is `nothing` and its content changes behind its link; absent otherwise |

**Global options:** `-C DIR`, `--home`, `--locked`, `--yes`, `--verbose`, accepted before or after the command; `--json` on `check`, `lock`, `update`, `sync`, `plan`, `apply`, `rollback`, `generations`, `status`, `gc`, `doctor` and `env`; `--check` on `lock`, `update`, `plan` and `self-update`. Every reporting command with `--json` writes one JSON object to stdout (`{"diagnostics": [...], ...}`) in both success and failure and writes no prose to stderr (#327); its command member carries `"format": 1` (members are only ever added under the same format; `check --json`, `plan --json` and `env --json` keep their existing shapes). The whole surface, which `--help` prints and the snapshots fix (`CLI-1`):

| Command | Arguments and options |
|---|---|
| `init` | `[DIR]`, `--home` |
| `check` | `--json` |
| `lock` | `--check`, `--json` |
| `update` | `[NAME]...`, `--check`, `--json` |
| `sync` | `-e ENV`, `--json` |
| `run` | `-e ENV`, `--declared`, `COMMAND...` |
| `shell` | `-e ENV` |
| `plan` | `[ENV]`, `--check`, `--json`, `--rollback [N]` |
| `apply` | `[ENV]`, `--take-over [PATH]...`, `--json` |
| `rollback` | `[N]`, `--json` |
| `release` | `PATH...` |
| `generations` | `--json` |
| `status` | `[PATH]`, `--json` |
| `gc` | `--dry-run`, `--keep N`, `--json` |
| `doctor` | `--store`, `--repair`, `--json` |
| `self-update` | `--check`, `--reinstall`, `--version VERSION` |
| `add` | `-e ENV`, `--name NAME`, `SPEC...` |
| `remove` | `NAME...` |
| `adopt` | `-e ENV`, one of `--copy`, `--seed`, `--block` and `--patch KEYS`, `PATH` |
| `env` | `-e ENV`, `--shell SHELL`, `--json` |
| `hook` | `SHELL` |

`grip detach` is another name of `grip release`.

`-e ENV` is also `--env ENV`; `default` names the default environment. No other option has a second spelling: `-C` and `--yes` have no long or short form. `self-update --reinstall` replaces the installed release with itself and `--version VERSION` installs that release and never an older one; the two are the installer's and come from 0.63. Without `--version`, `self-update` follows the API's `releases/latest`, which never names a pre-release, and refuses one; `--version` may name a pre-release (`1.0.0-rc.2`). Versions are ordered as semver orders them: a pre-release before its release, numeric identifiers as numbers (`rc.2 < rc.10`).

**Exit status:** 0 success; 1 a `--check` found a difference (the lock would change, a pin would move, `apply` would do something, a newer release exists); 2 a refused command or other failure (every `Err(Report)`, including a refused apply, and a command line that clap refuses); 3 the generation is current but one or more of its post-convergence hooks failed. This includes retrying a due hook without creating a generation, and hooks after rollback. Status 3 names each failed hook on stderr (`E0505`); do not undo the generation. Warnings alone are 0. `run` and `shell` return the command's own status, whatever it is.

## Rendering

- Text is rendered with `annotate-snippets`, the renderer rustc uses, to stderr; colour when stderr is a terminal and `NO_COLOR` is unset or empty. The shape is fixed: `error[E0211]: message`, ` --> file:line:column`, the source line with the span underlined by carets, `= note:` lines, one `= help:` line. A label is a second place of the same file under dashes with its text, or an excerpt of another file after `:::`. Two diagnostics are separated by an empty line. A diagnostic without a place is its headline, notes and help.

  ```text
  error[E0104]: unknown source `npm:`
   --> gripsack.toml:2:8
    |
  2 | fish = "npm:fish"
    |        ^^^^^^^^^^
    |
    = help: write "KIND:LOCATION" or "KIND:LOCATION@VERSION"; the sources are `github:`, `conda:`, `git:`, `url:`, `path:` and `editable:`

  error[E0402]: unknown environment `rust`
   |
   = help: the file has `default`, `cpp`
  ```
- `--json` writes one object to stdout: `{"diagnostics":[{"code":"E0211","severity":"error","message":…,"file":…,"start":…,"end":…,"line":…,"column":…,"notes":[…],"help":…}], …}`. Text and JSON come from the same `Diagnostic`.
- Tool completion in `lock` and `apply` is live: the `Locked` line is written as each tool resolves; `apply` also writes `Ready NAME` as each selected tool becomes available (including a reused tool). These lines are flushed to stderr, plain in a pipe. `Locked` identifies a resolved pin, not a partially written file: a later refusal still leaves the lock unchanged. A settled `lock` remains silent.
- With `--verbose`, these two commands also report monotonic elapsed milliseconds for phases actually attempted, beside the tool name: `lookup` (release list, Git HEAD or Conda solve), `download`, `unpack` and `link` (building a Conda prefix or the environment’s command links). An `editable:` tool is timed as local `inspect`, not as a download. Home planning, deployment and pruning have separate `plan`, `deploy` and `prune` times, and each hook that runs is timed as `NAME: hook`, so the phases account for an apply up to its last hook. Inside `deploy`, `home` reports where that time went, as `deploy PART` lines, each summed over its pieces and followed by `for N`, the number of destinations or objects, when it counts any: `observe` (reading each destination's live state), `admit` (publishing objects to the store, with their directory syncs), `generation` (writing the generation's links and manifest), `commit`, then converging each destination by its kind, `link`, `copy`, `block` and `command` (a tool's command), and the destination-less `sync` (every directory converge wrote in) and `state` (hooks, notes and `pending`). A part that does not run, such as `admit` on an unchanged apply, is not reported. Timing a failed phase does not report the tool ready. Cache hits have no fabricated phase times.
- Other progress goes to stderr and never to a pipe that is not a terminal unless `--verbose`. Progress is what a command says on the way to something else: `Locking N tools` in every command, and the `Locked`, `Updated` and `Dropped` lines when `sync`, `run` or `shell` completes the lock first, so `grip run -- CMD` in a pipe or a script writes what CMD writes and nothing else.
- What a command was asked to say is not progress and is written to stderr always: the lines of `lock` and `update` below, also under `--check`, and the `Created` lines of `init`. `apply`, `rollback` and a recovery print one line before `Applied generation N` / `Rolled back to generation N` for each destination where converge performed a Restore: `Put back PATH (file)` for a file and `Put back PATH (link to TARGET)` for a link, with `TARGET` read as text from the kept object without resolving it (#817). Stdout carries results: the object of `--json`, the line of `self-update`, and what `generations` and `status` show. `doctor` says on stderr what it checked, as `gc` says what it did.
- `lock` and `update` say one line per pin: `Locked NAME VERSION (ASSET)   COMMANDS` for a tool that is new or whose declaration changed, `Updated NAME OLD → NEW` for a pin that moved, `Dropped NAME` for a tool that left the file; a pin an update found where it was says nothing. Under `--check` the words are `Would lock`, `Would update` and `Would drop`, and `update --check` also writes `Held NAME VERSION (newest NEWEST; the file says @REQ)` for each `github:` tool held behind a newer eligible release (informational, exit status unchanged; `held` in `--json`; #799). In `--json`, each object of `tools` carries `trust_grade` (`attested`, `upstream_digest`, `mirror_tofu`, or `null` for a tool without pinned bytes), so `update --check --json` is the review of every pin (`LOCK-27`). A settled lock of version 1 is rewritten by `lock`, which says `gripsack.lock is written as version 2`. A commit is shown by its first twelve digits.
- When both pins are Conda solves, list package changes beneath that tool, ordered by package name: `NAME OLD → NEW` (`-` for a missing side). Show versions, or the build, digest or URL that distinguishes otherwise identical pins. After 20 changes say `and N more`. If only packages moved, the update heading gives the unchanged tool version once. A first solve has no previous solve to compare.
- For a `url:` tool made of parts (#633), `update` lists each part whose bytes moved beneath the tool, in ascending order of path: `PATH: OLD → NEW`, each the first twelve digits of the part's `sha256`; a part that is new or gone has `-` on that side. A part whose bytes did not move says nothing.
- A message states what is wrong in terms of the user's file. A help line gives text that can be pasted. No message mentions an internal type.

## Codes

A code keeps its meaning forever; codes are added, never reused or renumbered. `W` codes are warnings.

| Range | Area | Codes |
|---|---|---|
| `E01xx` | `gripsack.toml` | `E0101` TOML syntax or duplicate key · `E0102` unknown key · `E0103` wrong type · `E0104` unknown source or malformed tool string · `E0105` invalid name · `E0106` invalid path or destination · `E0107` invalid glob · `E0108` invalid version requirement · `E0109` key not valid for this source · `E0110` invalid download mirror (not an `https` prefix ending in `/`, or with credentials) · `E0111` invalid `host` (not a bare DNS name, or `github.com`) · `E0121` unknown tool · `E0122` unknown environment in the file · `E0123` `PATH` replaced instead of extended · `E0124` unsupported `schema` · `E0125` a hook's first line names no interpreter: `env NAME` that is no command or tool of the environment, or a line that is neither `#!/usr/bin/env NAME` nor an absolute path · `E0126` a `[files]` source is missing or its glob does not match exactly one entry · `E0127` invalid `extends` · `E0128` a file under `home/` or `home.NAME/` is hidden by a `[files]` entry · `E0129` one destination lies inside another or is given twice, also when the two spellings differ only in case · `W0130` home-only table in a project · `W0131` a `home.NAME/` directory matches no environment · `E0132` unbound hook input reference (`{ env }`, `{ hook }`, or `{ dest }` in `hook.env`) · `E0133` hook dependency cycle across `{ hook = "NAME" }` inputs · `E0134` project-only key (`name`) in the home workspace · `E0135` `{ remove = true }` of what no earlier layer has |
| `E02xx` | Lock and inference | `E0201` · `E0202` · `E0211` to `E0215` · `E0220` to `E0224` · `W0225` the lock is of version 1, which `grip lock` rewrites as version 2 ([lock.md](lock.md), [select.md](select.md)) |
| `E03xx` | Fetch and integrity | `E0301` to `E0307`, `W0308` ([store.md](store.md)): on a solve, scripts of named Conda packages or new dependencies; after a transitive archive change, warn unless the scripts are known to be unchanged. If the old Package was collected, warn. A settled lock does not read the store for this warning |
| `E04xx` | Environments and workspaces | `E0401` to `E0404` ([env.md](env.md)) · `E0405` `init` would replace a `gripsack.toml` or a home workspace that exists, or cannot write · `E0406` `grip run --declared` asked for a path or a command not declared in the selected environment ([env.md](env.md)) |
| `E05xx` | Deployment | `E0501` to `E0509`, `W0510` to `W0512`, `E0513` to `E0514`, `W0515` (one line per `apply` with effective UID zero: read-only store modes do not protect it from root writes; [store.md](store.md#running-as-root)), `E0516` an external link names itself or the state directory, `W0517` (`doctor`) an external link's target is not found, `E0518` something stays where a destination, or a directory above it, has to be ([deploy.md](deploy.md)), `E0519` the file at a destination of `patch` cannot be patched ([patch.md](patch.md)) |
| `E06xx` | State, gc, doctor | `E0601` to `E0603` ([store.md](store.md), [gc.md](gc.md)) |
| `E07xx` | Command line | `E0702` invalid tool SPEC or no derived tool name (`grip add`) · `E0703` tool name already declared in the table with a different source, or alike in another layer (`grip add`) · `E0704` `grip remove` names a tool the file does not declare · `E0705` tool is still referenced by `[files]`, `[env]`, `[hooks]` or a launcher (`grip remove`) · `E0706` target table is written in a form `grip` does not edit · `E0707` path cannot be adopted into the home workspace (`grip adopt`) · `E0708` workspace already holds a different file for the adopted path · `E0709` path cannot be released (`grip release`) ([authoring.md](authoring.md)) |
| `E09xx` | Internal | `E0901` an invariant failed; this is a bug in grip |

## Claims

| ID | Statement | Kind | Evidence |
|---|---|---|---|
| `CLI-1` | `grip --help` and every `grip COMMAND --help` equal the checked-in snapshots, which equal the table of commands and options above | test | `crates/gripsack/tests/help.rs::snapshots`; the snapshots against that table in `scripts/test_command_table.py` |
| `CLI-2` | Every `Code` has a fixture whose rendered text and JSON are checked exactly | test | `crates/gripsack/tests/diagnostics.rs::every_code`: one directory of `tests/fixtures/diagnostics/` or more per code, the workspace as written and the command line, run whole over the in-memory ports |
| `CLI-3` | No file of `gripsack-cli` names `gripsack-host`, `std::fs`, `std::net`, `std::env` or `std::process` (but `ExitCode`); a command touches the world only through `Caps` | test | `scripts/check_architecture.py::commands_do_not_import_host`, which `--self-check` calibrates |
| `CLI-4` | The exit status is 1 only for a `--check` difference, 2 for every `Err(Report)` and 3 for the settled generation with failed hooks | test | `crates/gripsack/tests/exit.rs::mapping`, over every code and with the real binary |
| `CLI-5` | Workspace discovery finds the nearest file from any depth and never leaves the home workspace for home commands | lean | `Gripsack.Kernel.Discover.choose_spec`, `Gripsack.Kernel.Discover.home_never_picks_project` |
| `CLI-6` | Every example on the website and in the RFC runs as written | test | `e2e/test_documented_examples.py::all`, `scripts/test_release.py::verify_site` |
| `CLI-7` | `grip plan --check` exits 0 exactly when an `apply` at that moment would create no generation, write nothing, run no hook and leave no destination drifted, and it writes nothing itself | test | `e2e/test_plan_check.py::agrees_with_apply` |
| `CLI-8` | Discovery lists no directory: a workspace is found below a directory the user may search and not read | test | `crates/gripsack-engine/tests/discover.rs::a_workspace_below_a_directory_that_cannot_be_listed_is_found`; the adapter in `crates/gripsack-host/src/fs/real.rs::a_directory_that_is_searchable_and_not_readable_is_passed_through`; the real binary as another user in `e2e/test_discovery.py::a_workspace_below_a_directory_another_user_cannot_list` |
| `CLI-9` | While a later tool is blocked, `lock` and `apply` flush each completed tool to stderr, plain in a pipe; only `--verbose` reports elapsed time around actual phases, and timing never changes the lock | test | `e2e/test_progress.py::progress_precedes_completion` |
| `CLI-10` | An external link (`{ symlink = "/PATH" }`) is `kind: "external-link"` with its `target` in `plan --json`; with the real binary it starts dangling, changes nothing of `plan --check` while its target appears, changes and goes, keeps its public inode across a change of target and a rollback, is drift when replaced by a direct link and is taken over and restored as a link; `doctor` warns `W0517` with exit 0, and `gc` and `doctor --repair` leave the target as it was | test | `e2e/test_links.py::test_external_symlink`, `e2e/test_links.py::test_external_symlink_restores_a_dangling_original` |
| `CLI-11` | `update` of a `url:` tool made of parts names exactly the parts whose bytes moved, one line each, and re-pins only those | test | `e2e/test_lock.py::test_url_parts` |
| `CLI-12` | With the real binary, an environment's command directory (`bin`, #610) receives the commands instead of `~/.local/bin`: a client whose `PATH` is only that directory runs them, a hook runs them through its generation, the user's program there is untouched, a foreign one at a command's path is `E0501`, an update keeps the link's inode, switching environments and a rollback move the links, and a directory that is a link into the workspace is `E0507` | test | `e2e/test_links.py::test_bin_directory` |
| `CLI-13` | With the real binary, command launchers (`#611`) emit `mode: "link", kind: "launcher", source: ""` in `plan --json`, run across `grip run`, hooks, and deployed home command links under an empty caller environment and a decoy `PATH`, preserve exact argv boundaries and non-zero exits, keep Conda prefixes read-only with `{ home, prefix }`, and survive interpreter pin updates + `gc` + rollback offline | test | `e2e/test_env.py::test_launchers`, `e2e/test_links.py::test_home_launcher` |
| `CLI-14` | With the real binary, `{ link = "dir/", whole = true }` (`#612`) emits `mode: "link", kind: "tree", source: "dir", tool: null` in `plan --json`, runs a script resolving a sibling inside its immutable store tree, preserves an empty directory and internal relative symlink, survives content change and rollback with the checkout absent, reports manual retarget as drift, switches to a destination inside it and back with one `apply` or `rollback`, keeps visible originals through crash and `gc`, and exits 0 on repeated `plan --check` | test | `e2e/test_trees.py::test_whole_directory_link` |
| `CLI-15` | A new generation is never proposed without a printed reason: `stage::diff_reasons` returns empty iff the two generation manifests are equal across generated manifest pairs (`#793`) | test | `crates/gripsack-engine/tests/deploy.rs::reasons_explain_every_new_generation` |
| `CLI-16` | `grip plan --rollback [N]` previews a retained generation without opening the workspace or writing anything, matches what `grip rollback N` then does across link edits, copies, displaced restores, drift, external links, due hooks, missing objects (`E0508`), and pending convergence (`#794`) | test | `e2e/test_plan_reasons.py::test_plan_rollback_matches_rollback` |

## Errors

The registry above.

## Design

- **Functional core, imperative shell**: `main` is the only place that holds real authority, and it holds no logic.
- **Errors are values with identity.** A code is an enum variant, so adding a failure without a code, a fixture and a row here does not pass `check_spec.py`.
- **One renderer, one structure** for text and JSON, so they cannot disagree.
- **One sink.** A command is given its `Output` as it is given its ports, so a test reads exactly what a user would, and whether a line is a result, a statement or progress is decided where it is written and not by which macro was at hand.
