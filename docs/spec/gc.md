# Retention and collection

## Purpose

`grip gc` deletes store objects and generations that nothing kept needs. Deleting is the one irreversible thing Gripsack does to its own state, so what is live is computed by a proved function and the deletion is a plan the engine only carries out.

## Code

`gripsack-kernel`: `retention.rs`. `gripsack-engine`: `gc/mod.rs`, `gc/inventory.rs`, `gc/sweep.rs`. Model: `models/Launch.tla`.

Today `retention.rs` is the 0.63 module, kept with its proofs (K4): `admit_gc`, `plan_prune`, `plan_delete`, `closure` and `rooted` over manifests and paths, under the theorems `Gripsack.Kernel.admit_gc_spec`, `plan_prune_spec`, `plan_delete_spec`, `closure_spec` and `rooted_spec`. #507 restates it as the one `plan` over an `Inventory` below, and the claims name the theorems of that function. The file keeps its name, `retention.rs` and not `retain.rs`: the Lean files and the mutants are keyed to it.

## Interface

```rust
// gripsack-kernel::retention — digests and generation numbers only
pub struct Inventory { pub generations: Vec<GenerationId>,            // ascending
                       pub current: Option<GenerationId>, pub pending: Option<GenerationId>,
                       pub manifests: Vec<(GenerationId, Vec<Digest>)>, // every digest a manifest names, displaced included
                       pub roots: Vec<Digest>,                          // from live roots, already expanded
                       pub objects: Vec<Digest> }                       // what the store holds
pub struct Plan { pub prune: Vec<GenerationId>, pub delete: Vec<Digest> }
pub fn plan(inv: &Inventory, keep: usize) -> Plan;

// gripsack-engine::gc
pub fn collect(s: &Settled, keep: usize, caps: &GcCaps) -> Result<GcReport, Report>;
pub fn preview(keep: usize, fs: &impl FsRead, locks: &impl Locks) -> Result<GcReport, Report>;   // --dry-run
```

## What is live

| Root | Where | Live while |
|---|---|---|
| Retained generations | The newest `keep` generations, `current`, and `pending` | Always |
| Their objects | Every digest in a retained manifest: entries, displaced files, tools, hooks | The generation is retained |
| Projects | `roots/projects/HASH`: the workspace path and the digests its lock names | A `gripsack.toml` still exists at the recorded path |
| Processes | `roots/processes/ID` | Its `flock` is held ([env.md](env.md)) |
| Environments | `roots/environments/NAME` (written from 1.2.0) | The file exists |
| Displaced files | `roots/displaced/NAME`: an object converge took out of `$HOME`, or could not put back, with its destination and its permission bits ([deploy.md](deploy.md)) | The file exists. gc removes none, and 1.0.0 has no command that does: a file of the user's is not deleted because generations were pruned |
| Dependencies | A prefix keeps its packages; an `envs/DIGEST` directory keeps the trees its links point to | The referrer is live |

`keep` is `[home] keep_generations` (default 5) or `--keep N`. `apply` prunes generations beyond it with the same `plan`, deleting no store object.

## Protocol

| Step | Holds | Does |
|---|---|---|
| 1 | `lifecycle` exclusive | `recover` first: `collect` takes `&Settled`, so it cannot run while converge is pending |
| 2 | `store` exclusive | Read the inventory: generations, manifests, roots (dropping process roots whose lock can be taken), object names |
| 3 | both | `retention::plan` |
| 4 | both | For each digest in `delete`: give the root of `store/D` its owner's write bit back, rename it into `staging/`, then remove it. For each generation in `prune`: the same. Remove everything else in `staging/`. Below `staging/` a directory gets its owner's write bit back before its entries are removed |
| 5 | — | Release; report bytes freed |

A crash in step 4 leaves either the object in the store or debris in `staging/`; neither is a half-deleted object under a valid name. The object may be left with a root its owner may write: it is complete, the next `gc` plans its deletion again, and a fetch that wants it meanwhile seals the root through `present` ([store.md](store.md), D-0049). The write bit comes first because an ordinary user cannot move a directory it may not write, nor remove an entry from one.

**`staging/` never holds the only copy of a user's file.** What comes out of a destination stays beside it under the destination's temporary name until it is published and recorded (`Keep`, [deploy.md](deploy.md)); `staging/` sees a copy on its way into the store. So step 4 may remove everything there, after any crash. A temporary beside a destination is not gc's: the next converge that visits the destination examines it.

`store/` and `private/` are one store to `gc` ([store.md](store.md), Shared and private): `objects` is what either root holds, and a digest that a retained manifest or a root names is kept under both. So `plan` stays a function of digests, and the rare object held twice costs its size until neither is named.

## Claims

| ID | Statement | Kind | Evidence |
|---|---|---|---|
| `T5` | `plan.delete` contains no digest named by a retained manifest (as an entry or as displaced) or by `roots` | lean | `Gripsack.Kernel.Retention.plan_deletes_nothing_live`; until #507, `Gripsack.Kernel.plan_delete_spec` over the carried `plan_delete`, with `Gripsack.Kernel.closure_spec`, `Gripsack.Kernel.rooted_spec` and `Gripsack.Kernel.admit_gc_spec` |
| `GC-1` | `plan.prune` never contains `current`, `pending`, or one of the newest `keep` generations | lean | `Gripsack.Kernel.Retention.plan_prunes_only_old`; until #507, `Gripsack.Kernel.plan_prune_spec` over the carried `plan_prune` |
| `GC-2` | `plan.delete` is a subset of `objects`, and `plan` with `keep` at least the number of generations prunes nothing | lean | `Gripsack.Kernel.Retention.plan_within_inventory` |
| `GC-3` | The inventory the engine builds contains every root kind of the table above | test | `crates/gripsack-engine/tests/gc.rs::every_root_kind_pins` |
| `GC-4` | `preview` deletes nothing | type | `preview` takes `FsRead` |
| `GC-5` | Killed at any step, the store holds only complete objects and every live digest is still present | test | `crates/gripsack-engine/tests/gc_crash.rs::every_cut` |
| `GC-6` | `collect` removes no file under `roots/displaced/` and no object one of them names, with every generation but the current one pruned; and it never touches a temporary beside a destination | test | `crates/gripsack-engine/tests/gc.rs::displaced_records_stay` |

`ENV-4` covers `gc` running beside `run`, `shell` and `sync`. Relies on A3, A5, A6.

## Errors

`E0602` the current generation's manifest is missing or unreadable (nothing is deleted) · `E0603` a root file is unreadable (nothing is deleted; names the file).

## Design

- **Mark and sweep over a snapshot, as a pure plan.** The inventory is data, the plan is data, and the theorem is about the function that connects them.
- **Fail closed.** An unreadable root or manifest stops the collection; it is never treated as empty.
- **One mutator.** `gc` is the only code that removes from the store ([store.md](store.md), `STORE-2`).
