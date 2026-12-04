# Deployment: generations, the decision, converge

## Purpose

Make `$HOME` match a generation, switch generations in one rename, and never lose a byte the user wrote. `apply`, `rollback` and recovery are the same three steps: **stage, commit, converge**. The kernel decides everything; the engine observes and performs one command at a time.

## Code

`gripsack-kernel`: `deploy.rs` (entries, `decide`, `carry`, `worklist`), `converge.rs` (the machine), `block.rs` (splice), `generation.rs` and `publication.rs` (numbering), `selection.rs` (transaction identity: `TransactionId`, `SelectionIdentity`, byte-exact `same`, `fresh`), `ids.rs` (the interned `DestId`, `Digest` and `CmdId`; `GenId` and `TxId` name the two above). `gripsack-engine`: `deploy/mod.rs`, `deploy/stage.rs`, `deploy/commit.rs`, `deploy/interpret.rs`, `deploy/observe.rs`, `deploy/hooks.rs`, `state.rs` (layout). Models: `models/Lifecycle.tla`; from 0.7.4 `proofs/Model/`.

`selection.rs` is carried from 0.63 with its proofs (K6) and nothing in 0.7 calls it yet: the design below has `current` and `pending` and no transaction. #479 either names a generation's identity with it in the manifest or deletes it with its theorems and mutant; it does not stay unused.

## State

On disk, under `$GRIPSACK_HOME` (the RFC's table is the contract):

| Path | Holds |
|---|---|
| `format` | `1` |
| `generations/N/manifest` | Destination → entry, sorted; the tools, hooks, environment name and download mirrors of the generation (the name is what a later plain `apply` uses, the mirrors are what every fetch on the machine uses, and `same` compares both: [machines.md](machines.md), [store.md](store.md)). Never changes |
| `generations/N/{home,bin,session}/` | Links into the store, derived from the manifest |
| `current` | Symlink to `generations/N`, replaced by rename |
| `pending` | Present while converge is unfinished: the number of the generation being left, `0` for none |
| `hooks/NAME` | Digest of the hook run that last succeeded |

The lifecycle phase is a function of two names, so a process that starts after a crash knows where it is without any memory:

| `pending` | Phase |
|---|---|
| absent | **Settled** on `current` |
| present | **Converging** from `pending` to `current` |

A block in a user's file is contract too: the lines between `>>> gripsack module=M sha=H mode=O >>>` and `<<< gripsack module=M <<<`, in the file's comment style, exactly as `block.rs` writes them. `M` is always `gripsack`, whatever environment is applied: a file holds at most one Gripsack block, and switching environments rewrites it in place instead of leaving the old one behind (D-0019, #412). The format is the one the kept proofs are stated over.

## Interface

```rust
// gripsack-kernel::deploy — destinations and digests are interned
pub enum Mode { Link, Copy, Block }
pub struct Entry { pub mode: Mode, pub digest: Digest, pub exec: bool, pub displaced: Option<Digest> }
pub enum Live { Absent, Stable, File { digest: Digest, exec: bool }, Span { digest: Digest }, Other }
pub enum Action { Nothing, Install, Displace, Remove { restore: Option<Digest> }, Drift }

pub fn decide(from: Option<&Entry>, to: Option<&Entry>, live: &Live, consent: bool) -> Action;
pub fn carry(from: Option<&Entry>, to: Entry) -> Entry;                    // a still-managed path keeps its displaced digest
pub fn worklist(from: &Manifest, to: &Manifest) -> Vec<DestId>;            // from ∪ to, minus destinations that are Link in both
pub fn same(a: &Manifest, b: &Manifest) -> bool;

// gripsack-kernel::converge
pub fn start(from: Manifest, to: Manifest, consent: Vec<DestId>) -> (Converge, Command);
pub fn step(state: Converge, event: Event) -> (Converge, Command);

// gripsack-engine::deploy — `Lifecycle` is the exclusive lifecycle lock; `Staged` and `Converging` cannot be built elsewhere
pub fn recover(l: &Lifecycle, caps: &DeployCaps) -> Result<Settled, Report>;                 // converge if pending
pub fn stage(s: &Settled, plan: Vec<DestinationPlan>, consent: Consent, caps: &DeployCaps) -> Result<StageOutcome, Report>;
pub fn commit(staged: Staged, caps: &DeployCaps) -> Result<Converging, Report>;
pub fn rollback(s: &Settled, to: GenerationId, caps: &DeployCaps) -> Result<Converging, Report>;
pub fn converge(c: Converging, caps: &DeployCaps) -> Result<(Settled, ConvergeReport), Report>;
pub enum StageOutcome { Unchanged, Staged(Staged), Refused(Vec<Drifted>) }
pub fn preview(plan: Vec<DestinationPlan>, fs: &impl FsRead) -> Result<Vec<(Destination, Action)>, Report>;   // grip plan
```

`Live` is observed per mode: `Stable` is a symlink whose target is exactly this destination's path under `current/`; `File` is a regular file with its content digest; `Span` is a regular file holding the marked block, with the digest of the block's content; a block destination with no marked block is `Absent`.

## The decision

`own` means: `Stable`, or `File`/`Span` whose digest is `from`'s. `met` means the live object is already what `to` asks for (`Link` and `Stable`; `Copy` and `File` with `to`'s digest and executable bit; `Block` and `Span` with `to`'s digest). `same` means its bytes equal `to`'s digest in any form.

| Live | `to` present | `to` absent, `from` present |
|---|---|---|
| `met` | Nothing | — |
| `Absent` | Install | Nothing |
| `own`, not `met` | Install | Remove, restoring what `from` displaced |
| `same`, not `own` | Install | — |
| anything else | Drift; with consent, Displace | Nothing |

With neither `from` nor `to`, the action is Nothing. This is the RFC's table with its implicit "already done" row written out.

## Lifecycle transitions

| Phase | Event | Next | Durable effect |
|---|---|---|---|
| Settled | `stage`, manifest `same` as current, every destination `met` | Settled | None (T7) |
| Settled | `stage`, manifest `same` as current, some destination not `met` | Converging | No generation. Write `pending` as `0`, sync: converge runs as from the empty manifest, so its work list is every destination, links included. It repairs what is absent or `own` and reports the rest as Drift |
| Settled | `stage`, another manifest, some destination is Drift without consent | Settled | None outside the state directory; refused |
| Settled | `stage`, otherwise | Staged(N) | Store filled, displaced objects stored, `generations/N` written and synced. Consent for a drifted destination of an equal manifest is this row: the displaced digest makes the manifest differ |
| Staged(N) | `commit` | Converging | Write `pending`, sync; rename `current`, sync |
| Settled | `rollback(K)` | Converging | The same commit, to an existing generation |
| Converging | `converge` | Settled | One command per destination of the work list; sync; remove `pending`; then hooks |
| Staged(N) | crash | Settled | `generations/N` is unreferenced; gc removes it; its number is not reused |
| Converging | crash | Converging | The next command that takes the lifecycle lock calls `recover` first |
| Converging | `stage`, `rollback`, `gc` | — | Not reachable: these take `&Settled`, which only `recover` and `converge` return |

A crash between writing `pending` and renaming `current` leaves Converging from N to N: every decision is Nothing and `pending` is removed.

## The converge machine

`converge::step` walks the work list. For each destination it emits `Observe`, takes `Observed(live)`, calls `decide`, and then:

| Action | Command | Result event and what follows |
|---|---|---|
| Nothing | — | Next destination |
| Drift | `Report(d, Drift)` | Next |
| Install into `Absent` | `Create(d)`: `symlink`, or `rename_noreplace` of a staged copy | `Created`: next. `Exists`: observe again, at most three times, then `Report(d, Raced)` |
| Install over an object, Displace | `Exchange(d)`: staged object ↔ destination | `Exchanged(out)`: if `out` is what was observed, `Discard`; otherwise `Keep(out)` and `Report(d, Displaced)` |
| Remove | `Withdraw(d)`: rename the destination into staging | `Withdrawn(out)`: the same examination; then `Create(d)` from the restored blob if there is one |
| Any action on a `Block` | `Splice(d)`: read, `block::upsert` or `block::remove`, write a temporary, `Exchange` | `Exchanged(out)`: if `out` is not the bytes that were read, exchange back and observe again |
| End of list | `Sync`, `ClearPending`, `Halt(report)` | |

`Keep(out)` stores `out` as a blob and records it as displaced; nothing that came out of `$HOME` is deleted unless its bytes are already in the store. The engine's interpreter is one `match` over `Command` with one port call per arm and no decision of its own. On a filesystem without atomic exchange (A1 does not hold: WSL `drvfs`), `Exchange` is performed as check then rename and the destination is marked best-effort in `plan` and `status`. Where the filesystem does not store an executable bit, `met` compares bytes only (#416).

## Claims

| ID | Statement | Kind | Evidence |
|---|---|---|---|
| `DEP-1` | `decide` returns Install, Displace or Remove only when the live object is absent, `own`, `same`, or consent was given; Displace only with consent | lean | `Gripsack.Kernel.Deploy.decide_writes_only` |
| `DEP-2` | After its own action is performed, `decide` on the result returns Nothing | lean | `Gripsack.Kernel.Deploy.decide_idempotent` |
| `DEP-3` | `decide` equals the table above on every input | test | `crates/gripsack-kernel/tests/decide.rs::rfc_table` |
| `DEP-4` | `carry` keeps `displaced` exactly while the destination is in both manifests | lean | `Gripsack.Kernel.Deploy.carry_keeps_displaced` |
| `DEP-5` | `worklist` contains every destination of `from ∪ to` that is not `Link` in both, once | lean | `Gripsack.Kernel.Deploy.worklist_complete` |
| `DEP-6` | A new generation's number exceeds every number ever allocated | lean | `Gripsack.Kernel.Publication.allocate_exceeds_floor` |
| `DEP-7` | The machine never emits `Discard` for an object that is not `own` or `same`, and emits `ClearPending` only after `Sync` | lean | `Gripsack.Kernel.Converge.step_discards_only_known` |
| `DEP-8` | The interpreter performs exactly the port call each command names, on `MemFs` and on the real adapter | test | `crates/gripsack-host/tests/conformance.rs::commands` |
| `T1` | Old or new: every destination holds what `from` put there, what `to` puts there, or what an edit put there | tlc | `models/Lifecycle.tla:OldOrNew`; `crates/gripsack-engine/tests/deploy_crash.rs::every_cut` |
| `T2` | Recovery: converge then finish reaches Settled with every destination `met` or Drift, and repeating it changes nothing | tlc | `models/Lifecycle.tla:RecoveryConverges`; `deploy_crash.rs::recovery_is_idempotent` |
| `T3` | Nothing silently lost: an object replaced or removed has its bytes in the store, and a displaced one is reported | tlc | `models/Lifecycle.tla:NothingLost`; `deploy_crash.rs::edit_between_check_and_exchange` |
| `T4` | Atomic switch: a destination linked in both generations changes content exactly at commit, and no inode in `$HOME` changes | test | `e2e/test_generations.py::update_changes_no_inode` |
| `T6` | A block install or removal leaves every byte outside the span unchanged | lean | `Gripsack.Kernel.Block.upsert_preserves_outside`, `Gripsack.Kernel.Block.remove_preserves_outside` |
| `T7` | Applying a manifest equal to the current one creates no generation. When every destination is `met` it performs no write; otherwise it writes only what converge decides for the destinations that are not | test | `crates/gripsack-engine/tests/deploy.rs::equal_manifest_is_a_no_op`, `crates/gripsack-engine/tests/deploy.rs::equal_manifest_repairs` |

`T5` is in [gc.md](gc.md). From 0.7.4, `T1` to `T4` and `T7` become `lean`: the machine is `Tauten.Machine.RMachine` over the extracted `converge::step`, the world interprets its commands on the storage model and adds `edit` and `crash` as adversary steps, and each theorem is an invariant proved with `rsys_inv_of_step`. Relies on A1, A2, A3, A5.

## Errors

`E0501` destination holds a foreign object (Drift at stage; shows `adopt` and `--take-over`) · `E0502` state directory predates 0.7 · `E0503` generation does not exist · `E0504` managed block is malformed · `E0505` a hook failed (reported; the generation stands) · `W0510` a destination was displaced during converge · `W0511` destination is on a filesystem without atomic exchange.

## Design

- **An explicit state machine in the kernel, typestate only at the engine's edge.** A crash erases every in-memory type, so the phase must be data read from disk; but within one process, `Settled`, `Staged` and `Converging` tokens make an out-of-order call a compile error. See D-0008.
- **The driver is an interpreter of a proved plan**: the converge sequence is kernel code, so the gap between model and driver is one `match`. See D-0009.
- **Idempotent reconcile, snapshot not log**: no journal exists; the manifest that `current` names is the only truth, and recovery is converge again.
- **Displace, never destroy**: every removal from `$HOME` is a rename whose result is examined.
