# The lock and the resolver

## Purpose

`gripsack.lock` records what each tool needs to be used again. It pins the bytes of a remote source and of a `path:` tool; for an `editable:` tool it names a live workspace directory instead. `grip lock`, `grip update`, `--locked` and "a command completes the lock" are one pure plan over (manifest, lock, request), followed by a driver that resolves only the tools the plan names.

## Code

`gripsack-kernel`: `lock.rs` (the plan), `version.rs` (version choice). `gripsack-manifest`: `lock/mod.rs` (the inputs of the plan), `lock/model.rs`, `lock/read/mod.rs`, `lock/read/block.rs`, `lock/read/tool.rs`, `lock/read/platform.rs`, `lock/read/launch.rs`, `lock/raw.rs` (the file as pieces of text), `lock/write.rs`, `snapshot.rs` (what the directories of `path:` tools hold). `gripsack-engine`: `lock/mod.rs`, `lock/driver.rs` and `lock/driver/`, `lock/infer.rs`, `fetch/github.rs` (release lists), `fetch/checkout.rs` (running `git` through `Spawn`); a `conda:` tool's solve is `fetch/conda/tool.rs` ([store.md](store.md)). `gripsack-cli`: `commands/lock.rs` (`lock`, `update`, and the step of a launch that completes the lock).

## Interface

```rust
// gripsack-kernel::lock — names are interned by the caller
pub struct Key { pub platform: PlatformId, pub name: NameId, pub spec: SpecDigest }   // what a pin is found by
pub enum Request { Complete, UpdateAll, Update(Vec<NameId>) }
pub enum Action { Keep, Resolve, Move, Drop }
pub fn plan(platform: PlatformId, declared: &[(NameId, SpecDigest)], locked: &[Key], request: &Request) -> Vec<(Key, Action)>;
pub fn settled(plan: &[(Key, Action)]) -> bool;          // every action is Keep
pub fn unknown(declared: &[(NameId, SpecDigest)], request: &Request) -> Vec<NameId>;   // the names of an Update that are not declared

// gripsack-kernel::version
pub struct Tag { pub parts: Vec<u64>, pub prerelease: bool }   // parts is empty when the tag is not a version
pub fn choose(tags: &[Tag], wanted: &[u64]) -> Option<usize>;
pub fn admits(target: &[u64], needs: &[u64]) -> bool;           // `needs` is not greater than `target`, part by part

// gripsack-manifest::lock
pub fn read(file: FileId, text: &str) -> Result<Lock, Report>;
pub fn write(lock: &Lock) -> String;
pub struct Lock { pub tools: Vec<LockedTool>, /* sorted by name and spec */ pub keys: Vec<RawBlock>, pub foreign: Vec<RawBlock>,
                  pub outdated: bool /* read from version 1 */ }
pub struct LockedTool { pub name: ToolName, pub source: Source, pub requirement: Option<VersionReq>, pub spec: SpecDigest,
                        pub version: String, pub inferred: Vec<Fact>, pub trust: Option<Trust>, pub channels: Vec<Channel>,
                        pub platform: Platform, pub siblings: Vec<Sibling>, pub raw: Option<RawBlock> }
pub enum Trust { Attested, UpstreamDigest, MirrorTofu }
pub struct Sibling { pub platform: String, pub raw: RawBlock }   // the tables of another platform
impl Lock { pub fn pin(&self, name: &ToolName, spec: SpecDigest) -> Option<&LockedTool>; }
pub fn declared(m: &Manifest) -> Vec<(&ToolName, SpecDigest)>;   // each name with each spec it is given, once, ascending
pub fn stated_glibc(m: &Manifest, name: &ToolName, spec: SpecDigest) -> Option<Stated>;   // the least of the declarations a pin answers

// gripsack-engine::lock::driver — `start` is where the command was started, for the names a diagnostic shows
pub enum Request { Complete, UpdateAll, Update(Vec<String>) }
pub enum Mode { Write, Check, Locked }
pub fn ensure(ws: &Workspace, start: &Path, request: &Request, mode: Mode, caps: &LockCaps, sources: &mut Sources) -> Result<(Outcome, Loaded), Report>;   // the observed pair, with the lock replaced if written
pub fn ensure_locked(fs: &impl FsRead, ws: &Workspace, start: &Path, request: &Request, sources: &mut Sources) -> Result<Loaded, Report>;   // `--locked`
pub fn pending(fs: &impl FsRead, ws: &Workspace, start: &Path, request: &Request, sources: &mut Sources) -> Result<Vec<(String, Action)>, Report>;   // the plan without its `Keep`s
pub fn pending_in(loaded: &Loaded, request: &Request) -> Result<Vec<(String, Action)>, Report>;   // the same plan over an existing reading
pub fn check(fs: &impl FsRead, ws: &Workspace, start: &Path, sources: &mut Sources) -> Result<bool, Report>;   // `lock --check`
pub struct LockCaps { fs, net, spawn, spool, locks, host, network, state, environment, mirrors, limits, time, progress }   // no clock reading is exposed
pub struct Outcome { pub resolved: Vec<Line>, pub dropped: Vec<ToolName>, pub changed: bool, pub written: bool }
```

## The plan

A **pin** is what the lock holds for one declaration. It is found by its key: a platform, the tool's name and the spec digest of the declaration. So two layers may declare one name for two sources or versions, and each declaration has its own pin; two that declare it alike share one. The name is part of the key because the inferred commands of a tool can depend on it ([select.md](select.md)). `declared` is every such pair of the file, in every layer: one lock serves every environment and every machine ([machines.md](machines.md)).

| Pin is | `Complete` | `UpdateAll` | `Update(names)` |
|---|---|---|---|
| Declared, not in the lock | Resolve | Resolve | Resolve |
| Declared, in the lock | Keep | Move | Move if named, else Keep |
| Declared, in the lock for another platform | Keep | Keep | Keep |
| In the lock, not declared | Drop | Drop | Drop |

A changed declaration has a new spec, so it is the first row for the new pin and the last for the old one. The driver then says only what is locked: a pin that was replaced is not a tool that left the file. A name in `Update(names)` that is not declared is `E0221`: `unknown` lists them; every pin of a named tool moves. A pair occurs once in `declared` and a key once in `locked`, and the plan lists the declared pairs in their order and then the other pins of the lock. `Resolve` and `Move` do the same work (resolve against the remote); they differ in what is printed (`Locked` or `old → new`).

| Mode | Then |
|---|---|
| `Write` | Resolve what the plan names, write the lock if it changed |
| `Check` (`lock --check`, `update --check`) | Compute the same result, write nothing, exit 1 if it differs. `lock --check` stops after the plan and needs no network |
| `Locked` (`--locked`) | If the plan is not settled, refuse with `E0220` naming the tools. No port but `FsRead` is in scope |

## Resolving one tool

```text
tags, assets (Net) ─► version::choose ─► select::select ─► download, verify, unpack (store.md)
                  ─► tree::strip, tree::commands, ELF facts ─► LockedTool
```

- **Version choice.** `wanted` is the numeric prefix the manifest gave (`"14"` is `[14]`; none is `[]`). A tag's `parts` are its leading numeric components after an optional `v`. `choose` returns the tag with the greatest `parts` among those that are versions, are not pre-releases and whose `parts` start with `wanted`; equal `parts` resolve to the earlier position in `tags`. Parts are compared as numbers from the left, and a version that continues another is the greater: `1.2` is less than `1.2.0`. A requirement that is not numeric (`@nightly`) selects the tag with exactly that name, pre-release or not, in the driver. No tag: `E0222`. Whether a release is a pre-release is what the release API says of it; a draft is not a release. The list is read in pages of 100, ten at most, and every page is read: the API orders by creation date, so no match settles the choice early. Page 1 is read alone (the API's answer says no more about how many pages follow); the rest are requested concurrently, `width` at a time, where `width` is the window (four) divided by the number of tools being locked, at least one, so a lookup's concurrent pages and the other tools' requests stay within the four-request window (D-0104). The answers are taken in page order: the list is the serial reading's list, ending at the first page that is not full, and the error reported is that of the lowest-numbered page the serial reading would have reached; answers and errors past the first short page are dropped. At most `width - 1` requests are wasted, each past the last page.
- **Integrity when locking.** The download's SHA-256 is compared with every digest the release states for the asset: the one the release API reports, and the one in the publisher's file `ASSET.sha256` when the release has that file. A mismatch is `E0301`. A checksum file that cannot be fetched, or that says nothing about the asset, is no evidence and no failure. Its forms are one digest alone, the lines of `sha256sum` and those of `shasum --tag`.
- **Trust.** `trust_grade` says who vouches for the bytes besides whoever locked them: `attested`, the publisher's checksum file; `upstream_digest`, the service that gives the file (the release API, the index of a Conda channel, a commit, which names its tree); `mirror_tofu`, nobody: the bytes are those the first download brought. `attested` is no signature: a publisher whose release was taken over vouches for what the attacker put there. A `path:` tool pins no bytes and has no grade. Every pin's grade is in `update --check --json` and in `status` ([cli.md](cli.md)).
- **Conda** is one solve by the helper; the lock records every package of the solve. **Git** records the commit and tree digest; a full commit in the manifest never moves, and a tool without one is locked to the remote's `HEAD`. git's own directory is not part of the tree. The checkout is staged by `fetch/checkout.rs` (`Git::tree`), for the lock and for every later fetch of the locked commit ([env.md](env.md)), so both seal the same tree.
- **Which sources infer.** A download (`github:`, `url:`) gets its `strip`, its commands and its ELF facts from the rules of [select.md](select.md). A working tree (`git:`, `path:`, `editable:`) is taken as it is: nothing is stripped, it exposes only the commands `bin` names, and the ELF facts are read for those.
- **A `path:` tool is what its directory holds** (#944, D-0131). The directory is in the workspace, so its content is part of what the file declares: whoever reads the file reads the directories of its `path:` tools too (`store::directory::observed`), and the tree digest is part of `spec`. So an edited directory is a changed declaration, with no rule of its own: `lock --check` answers no, `--locked` refuses (`E0220`), and the next command that locks takes the directory again. Locking copies it into `store/DIGEST`, and the pin records `tree`. There is no `trust_grade`: the bytes are the user's own. A link that leaves the directory, or leads nowhere in it, is `E0303`; a directory that cannot be read, or is reached through a link, is `E0404`. The directory is read whole by each command that reads the file, so a large or a constantly changing one is better `editable:`.
- **An `editable:` tool is live.** Its `spec` is of the declaration alone and its pin has neither `sha256` nor `tree`. Editing the directory makes nothing stale, takes effect at once in every environment and every generation that has the tool, and `grip rollback` does not undo it. `grip env --json`, `grip status` and `grip plan` say so ([env.md](env.md)).
- **The glibc a tool is locked for** is the glibc it is held to ([manifest.md](manifest.md), `[environments.NAME] glibc`): its own `glibc`, else the least of the environments that contain it, else the glibc of the machine that locks. For a Conda tool it is the `__glibc` of the solve ([store.md](store.md)). For a download it is the most the tool may need: after the ELF facts are read, `version::admits` decides, and a candidate that needs more is refused with the other candidates shown, as `E0224` when the file states the glibc and as `E0223` when it is this machine's. With `[defaults] glibc`, no glibc of the locking machine enters the lock, so a laptop locks for an older machine.
- **A stated glibc is checked again by `resolve`**, offline, for every tool of every environment: a locked tool that records a greater `glibc` than the one stated for it is `E0224`. Lowering `[defaults] glibc` or an environment's `glibc` therefore names every tool that has to change, and only those, on any machine. The help names the line that holds it: the tool's, `[environments.NAME]` (with a label at its `glibc`) or `[defaults]`.
- **Other host checks when locking** are for the machine that locks, so they are made for the tools of the environment in use and for no other: host libraries, that a dynamically linked musl program is not chosen on a glibc host, and this machine's own glibc (`E0223`, with the other candidates). The environment in use is the one a command names, else the default. A tool only another environment has may be for another machine: what its programs need is recorded, and `resolve` compares it with the machine that uses it (`E0401`).

## The file

`version = 2`, one `[[pin]]` block per pin sorted by name and then spec. The block's own keys say which declaration it answers; everything that was found for a platform is in that platform's table, `[pin.linux-x86_64]`.

```toml
# gripsack.lock
version = 2

[[pin]]
name = "ripgrep"
source = "github:BurntSushi/ripgrep"
spec = "5d0c9e1f2a4b7c88"

[pin.linux-x86_64]
version = "14.1.1"
inferred = ["asset", "strip", "bin", "abi"]
trust_grade = "upstream_digest"
url = "https://github.com/BurntSushi/ripgrep/releases/download/14.1.1/ripgrep-14.1.1-x86_64-unknown-linux-musl.tar.gz"
sha256 = "ca978112ca1bbdcafac231b39a23dc4da786eff8147c4e72b9807785afee48bb"
tree = "3e23e8160039594a33894f6564e1b1348bbd7a0088d42c4acb73eeaed59c009d"
strip = 1
bin = { rg = "rg" }
```

- **Other platforms.** Every table of a pin below another platform's name is a sibling. This `grip` does not read it. When it resolves the pin again it writes the siblings back byte for byte, after its own tables, and they leave only with the pin. A pin without `[pin.linux-x86_64]` is `E0202`: this `grip` cannot use it.
- **Version 1** (grip 1.x) had one `[[tool]]` block per name, with `version` or `rev` and `inferred` beside `source`, and no grade. It is read into the same model, and a settled one is used as it is by every command, `--locked` included. `grip check` says so (`W0225`). `grip lock` and `grip update`, and any command that writes the lock, write version 2; no pin moves and nothing is asked. A grade version 1 did not record is the least that can be true: `upstream_digest` for `conda:` and `git:`, whose digest always came from upstream, and `mirror_tofu` for a download. The next `update` learns the real one. Unknown keys inside a `[[tool]]` block are not carried over; no released `grip` wrote any. A 1.x `grip` refuses version 2 with `E0201`.

- **Another GitHub.** A tool with `host` records `host` after `source`, and `asset_id` in its platform table: the number that host's API gave the asset. Its `url` is composed as for github.com, `https://HOST/OWNER/REPO/releases/download/TAG/NAME`, and names the asset. The bytes are requested from the API, `https://HOST/api/v3/repos/OWNER/REPO/releases/assets/ID`, the one place where the host takes a token ([store.md](store.md), Credentials). The number is a route, like a mirror: it cannot change what `sha256` admits.
- **Upstream only.** Every URL in the lock is upstream's, composed from the declaration. A download mirror is never written, so the lock is the same behind a mirror and without one ([store.md](store.md)).
- **A block.** `name`, `source`, `host` (another GitHub only), `spec`, `channels` (Conda only), then `[pin.linux-x86_64]` with `version`, `inferred`, `trust_grade`, `url`, `asset_id`, `sha256`, `tree`, `strip`, `bin`, `glibc`, `host_libraries`, `packages`, optional `[pin.linux-x86_64.launch]` (#611), in this order; a key with nothing to say is left out, but `bin` is always written. `source` is the short form of the declaration, `KIND:LOCATION[@VERSION]`. A `git:` tool has `rev`, its commit, where the others have `version`; a `url:`, `path:` or `editable:` tool may have neither. `bin` maps each direct command to the path of its program in the tree (`{}` when a tool exports only command launchers).
- **Command launchers** (#611, [RFC](../rfcs/2026-12-05-command-launchers.md)). Optional `[pin.linux-x86_64.launch]` maps each launcher command name (sorted by name) to its canonical `run` array: `[PROGRAM, ARG, …]`, with `tool` explicit on every `{ tool, path }` word, word order preserved, and empty `prefix` omitted. The lock holds no generated script, local store path, or expanded `HOME`. Readers reject duplicate names across `bin` and `launch` (`E0215` / `E0202`), malformed launcher words (`E0202`), and stale recipes via `spec` (`E0220`). **A 1.0.x reader** refuses the manifest's launcher syntax in `bin` (`E0103`) and the lock's version (`E0201`), checked by `e2e/test_old_reader.py`, case `command-launcher`.
- **A tool made of parts** (1.1, #633). `source = "url:"`; its platform table has no `url`, `sha256` or `strip`, and one `[[pin.linux-x86_64.part]]` per part after `packages`, in ascending order of `path`, each with `path`, `url` (upstream's), `sha256` and `strip`. `tree` and `bin` are those of the assembled tree. The writer sorts them, so the bytes do not depend on the order parts were fetched in. A 1.0 reader finds a `url:` tool without `url` in a lock of version 1 and refuses the block (`E0202`); it cannot fetch one part and take it for the tool.
- **Writer.** One fixed layout: key order, quoting and line breaks are a function of the data. A `Keep` tool is written from its `raw` block, byte for byte, so fields a newer `grip` added survive. A block is the text from its `[[pin]]` line to the next `[[pin]]` line or unknown table, comments included, without the blank lines that end it. Unknown top-level keys follow `version`; unknown tables follow the tools.
- **Reader.** Refuses any `version` but `2` and `1` (`E0201`), and then looks at nothing else. Ignores unknown keys in a known table and unknown top-level tables, and carries them in `raw`, `keys` and `foreign`. A pin whose `inferred` list names a fact that is missing is `E0202`. So is a block that cannot be used: a name twice with one spec; a grade that is none of the three, or none where the pin has bytes; a key of the wrong type or a value its type refuses; no `[pin.linux-x86_64]`; a `github:` or `url:` tool without `url`, `sha256`, `tree`, `strip` or `bin` (a tool made of parts: without `tree`, `bin` or a part, or a part without `path`, `url`, `sha256` or `strip`, or with paths that clash), or with `host` and no `asset_id`; a `conda:` tool without `bin` or `packages`; a `git:` tool without `rev`, `tree` or `bin`; a `path:` tool without `tree` or `bin`; an `editable:` tool without `bin` (a `path:` pin of version 1 is read as one, since it was the live directory); and tools that are not written as `[[pin]]` blocks, each followed by its own tables. Text that is not TOML is `E0101`.
  A lock whose first non-whitespace byte is `{` has the shape of the pre-1.0 JSON lock, not a TOML document. Report a single `E0101` at the opening brace and ask the user to move the lock away and run `grip lock`. Do not parse or convert the old pins.
- **Staleness** is the plan under `Complete`: a declared pair without a pin is new, or changed when a pin of its name is dropped in the same plan, and a pin whose pair is not declared has left the file. `grip check --locked` reports it as `E0220`.
- **Atomicity.** The driver writes `gripsack.lock.tmp`, syncs, renames, under the workspace lock: `locks/workspace-HASH` of the state directory, the hash being of the workspace's path. The two files are read after the lock is taken. Every tool that cannot be resolved is in one report, and then nothing is written.
- **A `conda:` tool** is solved through the helper for the glibc it is locked for, its channels routed through the mirrors, and recorded with upstream's URLs. Its packages are downloaded and its prefix built while it is locked, because its commands are what its own package installs in `bin/` (a hidden file and one that is not executable are not commands), and a stated `bin` must name a file of the prefix (`E0214`). `W0308` follows the `Locked` line when a package of the solve carries scripts ([store.md](store.md)). A tool already locked asks nothing.
- **Which mirrors.** `lock`, `update` and the step of `sync`, `run` and `shell` that completes the lock route every request through the mirrors of the home's current generation; `apply` through those of the environment it applies ([store.md](store.md), Download mirrors).

The coordinator admits up to four tools ahead, counting both GitHub release-list lookups and asset pins against that same window (D-0098). It consumes their results and emits progress in plan order. The download, admission, diagnostics and lock writer use the same data as a serial lookup. Per-tool lookup time measures the actual request; intervals can overlap.

When pinning downloads, at most four independent assets may be fetched, verified and unpacked ahead of the writer. A worker owns only its private staging tree; the coordinator takes results in plan order, never completion order. Before publishing a validated staged pin it consults `lock::publish_pin` with the number of refusals already consumed. Zero permits publication. Otherwise it abandons the tree. All workers are joined, including after a refusal, and diagnostics for later invalid tools still belong in the same ordered report. A settled plan starts no workers. Timings measure each actual phase, not time waiting for the coordinator; their sum can exceed wall time.

On a project `update` that writes a changed lock, compare resolved environment digests before and after with the kernel's byte-exact `ids::Digest::same` (K6). Name each changed environment and advise configuring its build directories again ([env.md](env.md)); this is an output projection, not a new pinning or retention decision.

## Claims

| ID | Statement | Kind | Evidence |
|---|---|---|---|
| `LOCK-1` | The plan has exactly one action per pin, for the pins declared for this platform and those of the lock and for no other; the pins that are `Drop` are exactly those whose name is not declared with their spec | lean | `Gripsack.Kernel.Lock.plan_keyed_by_spec_covers` |
| `LOCK-2` | Minimal change: a pin that is still declared is `Keep` unless the request names its tool. `Complete` moves no pin and `Update(names)` moves only pins of `names` | lean | `Gripsack.Kernel.Lock.plan_minimal`, `Gripsack.Kernel.Lock.plan_complete_monotone`, `Gripsack.Kernel.Lock.plan_update_moves_named_specs` |
| `LOCK-3` | `settled` is true exactly when the lock already answers the manifest: every declared pair has its pin for this platform, and every pin's pair is declared | lean | `Gripsack.Kernel.Lock.settled_iff` |
| `LOCK-4` | `choose` returns a tag that is a version, is not a pre-release and whose parts start with `wanted`; no such tag has greater parts, and of equal ones it is the first | lean | `Gripsack.Kernel.Version.choose_greatest` |
| `LOCK-5` | Under `Locked` and under `lock --check` nothing is written and no connection is opened | type | `ensure_locked(&impl FsRead, …)`; no `Fs`, `Net` or `Spawn` parameter |
| `LOCK-6` | `write` is a function of the lock's data: `write(read(write(l))) = write(l)`, and no clock, host name or absolute path can enter (the optional progress observer returns no time to the driver and `LockedTool` has no path field) | test | `crates/gripsack-manifest/tests/lock.rs::write_is_canonical` |
| `LOCK-7` | A `Keep` tool's block is byte-identical after any command | test | `crates/gripsack-engine/tests/lock.rs::kept_blocks_are_untouched` |
| `LOCK-8` | A lock with unknown keys or an unknown top-level table reads, and writing it back keeps them | test | `crates/gripsack-manifest/tests/lock.rs::unknown_survives` |
| `LOCK-9` | For a pinned source, a second machine produces the same tree digests from the lock alone | test | `e2e/test_reproduce.py::second_machine` |
| `LOCK-10` | With a settled lock and a filled store no command opens a connection | test | `e2e/test_offline.py::refusing_server` |
| `LOCK-11` | `admits(target, needs)` is true exactly when `needs` is not greater than `target`, the parts compared as numbers from the left, so `2.9` is less than `2.28` | lean | `Gripsack.Kernel.Version.admits_iff_le` |
| `LOCK-12` | With `[defaults] glibc`, two machines with different glibc write the same lock, and a download that needs more than the stated glibc is refused on both | test | `crates/gripsack-engine/tests/lock.rs::stated_glibc_is_host_independent` |
| `LOCK-13` | A tool with `host` is listed and fetched from that host's API and from no other host, and its download and tree are checked against the lock as for github.com | test | `e2e/test_github_host.py::enterprise_release` |
| `LOCK-14` | `unknown` returns exactly the names `Update` asks to move that are not declared, in the request's order (`E0221`) | lean | `Gripsack.Kernel.Lock.unknown_spec` |
| `LOCK-15` | A pre-1.0 JSON lock gives one syntax diagnostic naming the old format and how to replace it | test | `crates/gripsack/tests/diagnostics.rs::every_code` (`E0101-legacy-lock`) |
| `LOCK-16` | Re-solving a Conda tool reports changed packages even when the tool version stays pinned, without listing unchanged packages or more than 20 names | test | `e2e/test_conda_dedup.py::test_conda_solve_changes` |
| `LOCK-17` | Permuting concurrent GitHub release lookup completion preserves lock bytes, retained raw blocks and ordinary completion output. A throttled host stops receiving newly admitted work | test | `e2e/test_lock.py::concurrent_release_order`, `e2e/test_lock.py::shared_release_cooldown` |
| `LOCK-18` | A validated staged pin at the head of the plan may be published exactly when the consumed prefix contains no refusals | lean | `Gripsack.Kernel.Lock.publish_pin_spec` |
| `LOCK-19` | A pin admitted under the least glibc stated for a tool is admitted under every stated glibc at or above it | lean | `Gripsack.Kernel.Version.admits_under_least`, `Gripsack.Kernel.Version.admits_least_all` |
| `LOCK-20` | An environment's `glibc` holds exactly the tools it contains: lowering it under a settled lock refuses those whose locked glibc is now too new (`E0224`, naming `[environments.NAME]`), in every environment that contains them and on every machine, and no other tool | test | `crates/gripsack-manifest/tests/resolve.rs::an_environment_glibc_holds_only_the_tools_it_contains` |
| `LOCK-21` | A lock with a tool made of parts reads and writes back byte for byte, with its parts in ascending order of path whatever order they were read in | test | `crates/gripsack-manifest/tests/lock.rs::parts_round_trip` |
| `LOCK-22` | The released 1.0.4 refuses a lock with a tool made of parts as `E0202` and writes nothing | test | `e2e/test_old_reader.py::previous_release_reads_or_refuses`, case `url-parts` |
| `LOCK-23` | Reading the remaining release pages concurrently lists the same releases in the same order as reading them one after another, whatever order the pages answer in and at any width: the last page is never dropped, no page past the tenth is read, the error reported is that of the lowest page the serial reading reaches, and at most `width - 1` requests are wasted | test | `crates/gripsack-engine/tests/lock.rs::pages_answered_out_of_order_list_the_releases_the_serial_reading_lists`, `crates/gripsack-engine/tests/lock.rs::the_last_page_is_listed_whatever_the_width`, `crates/gripsack-engine/tests/lock.rs::a_history_is_read_to_ten_pages_and_no_further`, `crates/gripsack-engine/tests/lock.rs::the_error_of_the_lowest_page_is_the_one_reported`, `crates/gripsack-engine/tests/lock.rs::a_lookup_wastes_fewer_requests_than_its_width` |
| `LOCK-24` | A lock with `[pin.linux-x86_64.launch]` round-trips canonically (explicit `tool`, preserved word order, empty `prefix` omitted, colliding names across `bin` and `launch` refused); the released 1.0.4 refuses a launcher manifest (`E0103`) and the lock (`E0201`) | test | `crates/gripsack-manifest/tests/lock.rs::launch_round_trip`, `e2e/test_old_reader.py::test_previous_release_reads_or_refuses` |
| `LOCK-25` | A pin for another platform is kept while its tool is declared with its spec, whatever is asked | lean | `Gripsack.Kernel.Lock.plan_preserves_other_platforms` |
| `LOCK-26` | Two layers that declare one name for two versions have two pins in one lock, and a change of one replaces that one and leaves the other's block as it was | test | `crates/gripsack-engine/tests/lock.rs::two_environments_bind_two_versions_of_one_tool`, `crates/gripsack-manifest/tests/lock.rs::two_versions_of_one_tool_have_two_pins`, `e2e/test_two_versions.py::test_two_versions_run_side_by_side` |
| `LOCK-27` | Every pin with bytes has the grade of the best evidence that agreed with its download, and evidence that disagrees refuses it | test | `crates/gripsack-engine/tests/lock.rs::a_pin_says_who_vouches_for_its_bytes`, `e2e/test_two_versions.py::test_the_grade_of_every_pin_is_reviewed` |
| `LOCK-28` | A tool the environment in use does not have is locked on a machine that cannot run it, with what it needs recorded; one it has is refused (`E0223`) | test | `crates/gripsack-engine/tests/lock.rs::only_the_tools_in_use_have_to_run_on_this_machine` |
| `LOCK-29` | A lock of version 1 reads as the same pins, is used as it is when settled, and is written as version 2 without a request and with no pin moved | test | `crates/gripsack-engine/tests/lock.rs::a_lock_of_version_1_is_written_as_version_2_without_a_request`, `crates/gripsack-manifest/tests/lock.rs::version_1_reads_and_is_written_as_version_2` |
| `LOCK-30` | The tables of another platform are written back byte for byte when their pin is resolved again | test | `crates/gripsack-manifest/tests/lock.rs::siblings_survive`, `crates/gripsack-engine/tests/lock.rs::another_platforms_tables_survive_every_command` |
| `LOCK-31` | A `path:` pin answers exactly while its directory has the tree it was locked with, an `editable:` pin whatever its directory holds; the old bytes give the old pin again | test | `crates/gripsack-engine/tests/lock.rs::an_edited_path_tool_is_a_changed_declaration_and_an_editable_one_is_not`, `e2e/test_trees.py::test_a_path_tool_runs_from_the_store` |

## Errors

`E0201` unsupported lock version · `E0202` incomplete block · `E0220` lock is not settled under `--locked` · `E0221` update of an undeclared tool · `E0222` no release satisfies the version · `E0223` the chosen asset cannot run on this host · `E0224` a tool needs a newer glibc than the one stated for it · `W0225` the lock is of version 1 · `E0211` to `E0215` from [select.md](select.md).

## Design

- **Lock as data, commands as one decision.** Four commands and two flags reduce to `plan` plus a mode. See D-0005.
- **Capability-passing** makes `--locked` a property of a signature instead of a flag checked in many places.
- **Raw-block preservation** gives forward compatibility without a version bump: 1.0.0 can rewrite a lock written by 1.3.0.
- **Greatest version, not latest date**, so the answer does not depend on when a patch for an old series was published. See D-0006.
