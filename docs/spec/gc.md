# Retention and collection

## Purpose

`grip gc` deletes store objects, generations and prepared environments (`envs/DIGEST`) that nothing kept needs. Deleting is the one irreversible thing Gripsack does to its own state, so what is live is computed by a proved function and the deletion is a plan the engine only carries out.

## Code

`gripsack-kernel`: `retention.rs`. `gripsack-engine`: `gc/mod.rs`, `gc/inventory.rs`, `gc/inventory/refs.rs` (from roots and generations to the digests they keep), `gc/inventory/roots.rs` (the root files), `gc/sweep.rs`. `gripsack-cli`: `commands/gc.rs`. Model: `models/Launch.tla`.

`retention.rs` is the one `plan` over an `Inventory` below (#507), under the theorems the claims name; the 0.63 `admit_gc`, `plan_prune`, `plan_delete`, `closure` and `rooted` are gone with their proofs. The file keeps its name, `retention.rs` and not `retain.rs`: the Lean files and the mutants are keyed to it, and the theorems are under `Gripsack.Kernel.Retention`.

## Interface

```rust
// gripsack-kernel::retention — digests and generation numbers only
pub struct Pins { pub generation: GenerationId,
                  pub entries: Vec<Digest>,     // every digest a slot names: entry, tool, hook
                  pub displaced: Vec<Digest> }  // what the generation carries for the user
pub struct Inventory { pub generations: GenerationList,                // ascending
                       pub current: Option<GenerationId>, pub pending: Option<GenerationId>,
                       pub manifests: Vec<Pins>,                       // one per generation
                       pub roots: Vec<Digest>,                         // from live roots, already expanded
                       pub objects: Vec<Digest> }                      // what store/ and private/ hold
pub struct Plan { pub prune: Vec<GenerationId>, pub delete: Vec<Digest> }
pub fn plan(inv: &Inventory, keep: usize) -> Plan;

// gripsack-engine::gc
pub fn collect(s: &Settled, keep: usize, caps: &GcCaps) -> Result<GcReport, GcError>;
pub fn preview(keep: usize, fs: &impl FsRead, state: &Path, locks: &impl Locks, roots: &impl Locks)
    -> Result<GcReport, GcError>;                                                          // --dry-run
pub fn prune(s: &Settled, keep: usize, fs: &impl Fs, state: &State) -> Result<Vec<u64>, GcError>; // apply
```

A generation is retained when it is one of the newest `keep` of the list, `current` or `pending`; the decision is by value, so a list with a number twice is not a way around it. A digest is live when `roots` names it or a manifest that is not pruned names it, as an entry or as displaced. `delete` is what `objects` holds and nothing live names.

`envs/` is planned by the same `plan` over a second `Inventory` (#568): its `objects` are the digests that name a directory of `envs/`, its `roots` the `env HEX` lines of the live roots, and it has no generation and no manifest. `T5` and `GC-2` then say of it what they say of the store: no environment a live root names is in its `delete`, and only what `envs/` holds is. A name under `envs/` that is no digest is not an environment and is left alone.

## What is live

| Root | Where | Live while |
|---|---|---|
| Retained generations | The newest `keep` generations, `current`, and `pending` | Always |
| Their objects | Every digest in a retained manifest: entries, displaced files, tools, hooks. An external link (#613) keeps its descriptor, never its target: the target is text, also when it spells `store/HEX`. A whole-directory link (`mode: "whole"`, #612) keeps the complete shared tree digest named by its `source` under `store/` | The generation is retained |
| Projects | `roots/projects/HASH`: written by `sync`, `run` and `shell` (and `apply`, which syncs the home workspace) under the store lock, shared: the workspace path, the environment's name, what that environment last prepared and its objects. `HASH` is the SHA-256 of the link-resolved workspace path (D-0054), a NUL and the environment's name, so each (workspace, environment) has one root, found again by name, and switching environments keeps both | A `gripsack.toml` still exists at the recorded path, `gc` can read it, and it declares the environment (`default` always). Once the file is gone every root of the workspace keeps nothing, and once the environment is not declared its root keeps nothing; `gc` removes them. A file it cannot read or that is refused is `E0603` |
| Processes | `roots/processes/ID` | Its `flock` is held ([env.md](env.md)) |
| Environments | `roots/environments/NAME` and live `/proc/*/environ` `PATH` views (#326) | The file exists, or a live process names `envs/HEX` on its `PATH` (read through `FsRead`, skipping unreadable or exited processes) |
| Displaced files | `roots/displaced/NAME`: an object converge took out of `$HOME`, or could not put back, with its destination and its permission bits ([deploy.md](deploy.md)) | The file exists. gc removes none, and 1.0.0 has no command that does: a file of the user's is not deleted because generations were pruned |
| Origins | `origins`: what each managed path goes back to ([deploy.md](deploy.md)). One that cannot be read is `E0603` | The ledger names it. The next switch drops the entries of paths no longer managed |
| Dependencies | A prefix keeps its packages; an `envs/DIGEST` directory keeps the trees its links point to; a command launcher (#611) keeps both its derived one-command tree in `store/` and every concrete store tree or Conda prefix (and its packages) referenced by its program and arguments, in every retained generation and live project, process, or environment root (`editable:` inputs remain live workspace paths, not synthetic GC roots) | The referrer is live |
| Prepared environments | `envs/DIGEST`: the directory of links `sync` makes | A live project, process, environment root, or live process `/proc/*/environ` `PATH` names it (`env HEX`). Otherwise `gc` removes it, under the same plan and sweep as an object |

`keep` is `[home] keep_generations` (default 5) or `--keep N`. Under `--dry-run`, `gc` finishes by reporting what stays and why, by root (kept generations, each live project root, each live process root, displaced files, and environment roots, with object counts and no size walk), built from the same `Inventory` after `retention::plan` so it cannot alter the deletion set (#792). `apply` prunes generations beyond it with the same `plan` over an inventory with no object, so it deletes none (#438). It holds the lifecycle lock but not the store lock alone, so it removes only the names it moved into `staging/` itself; the rest of `staging/` waits for the next recovery or `gc`.

A project root is written whole: under `HASH.newN`, a name taken by exclusive create so two launchers of one workspace never share it, synced, renamed over `HASH`, and the directory synced; the same text again writes nothing. Each launch of an environment replaces that environment's root, so when the lock moves, what the environment used before is kept only while another root names it. A `HASH.newN` left by a crash, a project root whose `gripsack.toml` is gone, and the root of a process whose lock can be taken are removed in step 4. A tool a project keeps needs no download at its next `run`, so an offline machine keeps working after `gc`. A prepared environment no live root names goes with the trees only it kept; the next `sync` makes it again.

**Build directories are not roots (#689).** `update` changes the workspace lock, not its last-prepared root. A direnv reload that starts another `grip run` replaces that root, even if the child only dumps its environment and exits. After the next `gc`, a cached `envs/OLD/bin/c++` **or** `store/OLD_PREFIX/bin/c++` can disappear: CMake cannot rebuild and clangd can lose its SDK. An open file, compilation database or exported PATH is not a process lease. After updating a project environment, configure its build directories again (`cmake -B build --fresh` or a new directory), then reload consumers. Gripsack does not delete or edit the build directory and does not extend retention for it.

### Root files

A root under `roots/projects/`, `roots/processes/` or `roots/environments/` is a text file, one item a line, written whole by `deploy::commit::replace` (`0600`):

| Line | Means |
|---|---|
| `HEX` | The object of that digest, under either root |
| `env HEX` | The prepared environment `envs/HEX`: every object its links resolve into |
| `workspace PATH` | (projects, the first line) the workspace the root is for; live while `PATH/gripsack.toml` exists |
| `environment NAME` | (projects, required) the environment the root is for; live while the file declares it. A project root without it, or without `workspace PATH`, is `E0603` |

Empty lines are allowed. A line that is none of these makes the file unreadable (`E0603`). A Conda prefix an object holds keeps the archives and trees its `conda-meta/gripsack-packages` names, one `ARCHIVE TREE` line each. A record of `roots/displaced/` is JSON ([deploy.md](deploy.md)); one whose name ends in `.new` is a write a crash cut short and is skipped.

### Numbers

`generations/high-water` holds the highest number given so far. `gc` and `apply` raise it (`publication::floor_action`) before they prune, and `stage` allocates above it, so a number is never given twice even when the newest generations are pruned after a rollback.

## Protocol

| Step | Holds | Does |
|---|---|---|
| 1 | `lifecycle` exclusive | `recover` first: `collect` takes `&Settled`, so it cannot run while converge is pending |
| 2 | `store` exclusive | Read the inventory: generations, manifests, roots (dropping process roots whose lock can be taken), object names |
| 3 | both | `retention::plan` |
| 4 | both | Raise `generations/high-water`. For each generation in `prune`, then each digest in `delete` under each root that holds it, then each environment in the plan of `envs/`: give the directory its owner's write bit back and rename it into `staging/`. Remove the process roots of processes that ended and the project roots of workspaces that are gone or no longer declare the environment. Then sweep `staging/` as recovery does ([store.md](store.md), D-0076): everything there goes except a name that is still an object's, a generation's or an environment's under its own name, which a power loss can leave. Below `staging/` a directory gets its owner's write bit back before its entries are removed |
| 5 | — | Release; report deleted objects, logical bytes and estimated reclaimable space |

**Space reporting (#791).** Only scheduled `store/` and `private/` object trees contribute to the reported byte totals; pruned generations and `envs/` symlink trees are not measured. Each object's `logical_bytes` is the sum of its entry lengths (`st_size`). `reclaimable_bytes` is an allocation estimate computed during the same single walk of the scheduled objects (never a second whole-store walk): each regular-file inode is counted once by its filesystem allocation (`st_blocks * 512`) only when every hard link (`st_nlink`) lies inside the deletion set, and reported as `unknown` when link-count or allocation metadata is unavailable. Open file handles, filesystem snapshots, shared extents/reflinks and transparent compression limit what any estimate can promise. Space reporting never feeds into `retention::plan`.

During step 4, one in-memory cursor supplies `gc-0`, `gc-1`, … through `gc-18446744073709551615` across all three retirement loops. Each rename is `NOREPLACE`: a collision consumes the candidate without touching its occupant. Exhaustion or another error stops the batch. Each successful rename still syncs its source and then `staging/`; the next collection starts from zero. The cursor is not a root, persistent state or input to the retention plan.

A crash in step 4 leaves either the object in the store or debris in `staging/`; neither is a half-deleted object under a valid name. The object may be left with a root its owner may write: it is complete, the next `gc` plans its deletion again, and a fetch that wants it meanwhile seals the root through `present` ([store.md](store.md), D-0049). The write bit comes first because an ordinary user cannot move a directory it may not write, nor remove an entry from one.

**`staging/` never holds the only copy of a user's file.** What comes out of a destination stays beside it under the destination's temporary name until it is published and recorded (`Keep`, [deploy.md](deploy.md)); `staging/` sees a copy on its way into the store. So step 4 may remove everything there, after any crash. A temporary beside a destination is not gc's: the next converge that visits the destination examines it.

`store/` and `private/` are one store to `gc` ([store.md](store.md), Shared and private): `objects` is what either root holds, and a digest that a retained manifest or a root names is kept under both. So `plan` stays a function of digests, and the rare object held twice costs its size until neither is named.

## Claims

| ID | Statement | Kind | Evidence |
|---|---|---|---|
| `T5` | `plan.delete` contains no digest named by a retained manifest (as an entry or as displaced) or by `roots` | lean | `Gripsack.Kernel.Retention.plan_deletes_nothing_live` |
| `GC-1` | `plan.prune` never contains `current`, `pending`, or one of the newest `keep` generations | lean | `Gripsack.Kernel.Retention.plan_prunes_only_old` |
| `GC-2` | `plan.delete` is a subset of `objects`, and `plan` with `keep` at least the number of generations prunes nothing | lean | `Gripsack.Kernel.Retention.plan_within_inventory` |
| `GC-3` | The inventory the engine builds contains every root kind of the table above | test | `crates/gripsack-engine/tests/gc.rs::every_root_kind_pins` |
| `GC-4` | `preview` deletes nothing | type | `preview` takes `FsRead` |
| `GC-5` | Killed at any step, the store holds only complete objects and every live digest is still present; an environment under `envs/` is whole or gone, also after a power loss and the next recovery | test | `crates/gripsack-engine/tests/gc_crash.rs::every_cut`, `crates/gripsack-engine/tests/gc_crash.rs::every_power_loss_of_an_environment` |
| `GC-6` | `collect` removes no file under `roots/displaced/` and no object one of them names, with every generation but the current one pruned; and it never touches a temporary beside a destination | test | `crates/gripsack-engine/tests/gc.rs::displaced_records_stay` |
| `GC-7` | A root under `roots/environments/` written by hand keeps what it names, and `collect` leaves the file as it was | test | `crates/gripsack-engine/tests/gc.rs::a_hand_written_environment_root_survives` |
| `GC-8` | A missing or unreadable manifest of any generation, or an unreadable root, stops `collect` with `E0602` or `E0603` before anything is removed | test | `crates/gripsack-engine/tests/gc.rs::what_cannot_be_read_stops_the_collection` |
| `GC-9` | `apply`'s pruning removes generations by the same plan and no object, and no number is given twice | test | `crates/gripsack-engine/tests/gc.rs::apply_prunes_generations_and_no_object` |
| `GC-10` | `sync` records a root for each environment of a project, and both keep their objects through `collect`; an environment the file no longer declares, or a `gripsack.toml` that is gone, releases them and its roots are removed; a file `gc` cannot read stops it (`E0603`); an unfinished write of a root is removed | test | `crates/gripsack-engine/tests/gc.rs::a_synced_project_keeps_its_tools_until_its_file_goes` |
| `GC-11` | `collect` removes an `envs/DIGEST` directory exactly when no live project, process or environment root names it, `preview` says the same and removes nothing, and a name under `envs/` that is no digest stays | test | `crates/gripsack-engine/tests/gc.rs::an_environment_no_live_root_names_goes` |
| `GC-12` | An external link's target names no root, also when it spells `store/HEX`, and its descriptor is kept while a retained generation names it | test | `crates/gripsack-engine/tests/gc.rs::external_target_is_not_a_root` |
| `GC-13` | A command launcher pins its derived one-command tree and every concrete store tree or Conda prefix it references across retained generations, rollback, and live roots, so changing an interpreter pin and running `gc` leaves a rolled-back generation's launcher runnable offline | test | `crates/gripsack-engine/tests/gc.rs::launcher_pins_its_inputs` |
| `GC-14` | A `mode: "whole"` slot roots the shared store tree digest named by its `source` across retained generations, so an offline rollback after `gc` still serves the complete directory tree | test | `crates/gripsack-engine/tests/gc.rs::whole_link_roots_its_tree` |

`ENV-4` covers `gc` running beside `run`, `shell` and `sync`. Relies on A3, A5, A6.

## Errors

`E0602` a generation's manifest is missing or unreadable, the current one's or any other's: what it names cannot be told apart from what is loose (nothing is deleted) · `E0603` a root file is unreadable (nothing is deleted; names the file).

## Design

- **Mark and sweep over a snapshot, as a pure plan.** The inventory is data, the plan is data, and the theorem is about the function that connects them.
- **Fail closed.** An unreadable root or manifest stops the collection; it is never treated as empty.
- **One mutator.** `gc` is the only code that removes from the store ([store.md](store.md), `STORE-2`).
