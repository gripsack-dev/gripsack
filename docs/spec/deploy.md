# Deployment: generations, the decision, converge

## Purpose

Make `$HOME` match a generation, switch generations in one rename, and never lose a byte the user wrote. `apply`, `rollback` and recovery are the same three steps: **stage, commit, converge**. The kernel decides everything; the engine observes and performs one command at a time.

## Code

`gripsack-kernel`: `deploy.rs` (entries, `decide`, `carry`, `worklist`), `converge.rs` (the machine), `block.rs` (splice), `generation.rs` and `publication.rs` (numbering), `selection.rs` (transaction identity: `TransactionId`, `SelectionIdentity`, byte-exact `same`, `fresh`), `ids.rs` (the interned `DestId`, `Digest` and `CmdId`; `GenId` and `TxId` name the two above). `gripsack-engine`: `deploy/mod.rs`, `deploy/stage.rs`, `deploy/commit.rs`, `deploy/interpret.rs`, `deploy/observe.rs`, `deploy/hooks.rs`, `deploy/generation.rs` (the manifest's format: JSON, `format: 1`, slots sorted by destination; everything but the slots is the kernel's `rest` digest), `state.rs` (layout, and `read`: what `generations` and `status` show, through `FsRead`). `gripsack-cli`: `commands/deploy.rs` (`plan`, `apply`, `rollback`), `commands/state.rs` (`generations`, `status`). Models: `models/Lifecycle.tla`, `models/Splice.tla`; from 1.4.0 `proofs/Model/`.
`gripsack-kernel`: `capture.rs` decides each transition of the one-shot directory takeover. `gripsack-engine`: `deploy/retained.rs` stores its receipts and provides the read-only path inventory for `status` and `doctor`.

`selection.rs` is carried from 0.63 with its proofs (K6) and nothing in 1.0 calls it yet: the design below has `current` and `pending` and no transaction. #479 either names a generation's identity with it in the manifest or deletes it with its theorems and mutant; it does not stay unused.

## State

On disk, under `$GRIPSACK_HOME` (the RFC's table is the contract):

| Path | Holds |
|---|---|
| `format` | `1`, a line. Written when the state directory is made and read by every command that opens it: another value is refused with `E0502`. Without the marker, `store`, `generations` or `roots` means incomplete or damaged 1.0 state (`E0514`); other entries mean earlier state (`E0502`), except that `locks/` and `format.new` may precede initialization. Neither refusal changes the state |
| `generations/N/manifest` | Destination → entry, sorted: mode, object, the executable bit, the private bit, and what was displaced with all its permission bits; the tools, hooks, environment name and download mirrors of the generation (the name is what a later plain `apply` uses, the mirrors are what every fetch on the machine uses, and `same` compares both: [machines.md](machines.md), [store.md](store.md)). Never changes |
| `generations/N/{home,root,bin,session}/` | Links into the store, derived from the manifest. `home/P` serves the destination `~/P`, `root/P` the absolute destination `/P` |
| `current` | Symlink to `generations/N`, replaced by rename |
| `pending` | Present while converge is unfinished: the number of the generation being left (`0` for none), or, for a directory takeover only, JSON naming `from`, `to` and the explicitly consented destinations with their archived objects and modes. Rollback and repair do not inherit this consent |
| `roots/displaced/NAME` | One record for each object that converge took out of `$HOME`, or could not put back, and that no entry of the generation names: the destination, the object, its twelve permission bits (for a directory, also those of every entry below it, by path), the generation that was being entered, and which of the two it was. `NAME` is the SHA-256 of the destination, the object and the bits, so writing a record again changes nothing. A gc root that nothing removes ([What converge keeps](#what-converge-keeps), [gc.md](gc.md)) |
| `captures/NAME` | Owner-private (`0700`, files `0600`) receipts for the exact public source and same-filesystem aside. Before the one permitted move a receipt is **planned**; only after syncing the public parent can it be **retained**. An interrupted plan does not prove the move happened. Receipts for exchange working slots identify paths to inspect, not authority over their current occupants |
| `hooks/NAME` | Digest of the hook run that last succeeded: over its script, its variables and the tools it names. Removed before the hook starts and written when it exits 0. A hook is due when this differs or is absent, so an empty state directory runs every hook again ([Hooks](#hooks)) |
| `generations/high-water` | The highest generation number given so far, written before a prune; numbers are allocated above it, so pruning the newest generations after a rollback never gives a number twice ([gc.md](gc.md)) |
| `store/D`, `private/D` | The objects ([store.md](store.md)) |
| `roots/{projects,processes,environments}/NAME` | The other gc roots: a project's by `sync`, `run`, `shell` and `apply`, a process's by `run` and `shell`, an environment's by hand and from 1.2.0 by `env`; their format is in [gc.md](gc.md) |
| `locks/`, `staging/`, `envs/D/` | The lock files; what is on its way into or out of the store, emptied by every recovery; prepared environments, derived and rebuildable |

If a removal stopped at read-only store objects and `grip` reports `E0514`, inspect the state first. To discard it, replace `DIR` with the state directory in `chmod -R u+w DIR && rm -rf DIR`.

The lifecycle phase is a function of two names, so a process that starts after a crash knows where it is without any memory:

| `pending` | Phase |
|---|---|
| absent | **Settled** on `current` |
| present | **Converging** from `pending` to `current` |

A block in a user's file is contract too: the lines between `>>> gripsack module=M sha=H mode=O >>>` and `<<< gripsack module=M <<<`, in the file's comment style, exactly as `block.rs` writes them. `M` is always `gripsack`, whatever environment is applied: a file holds at most one Gripsack block, and switching environments rewrites it in place instead of leaving the old one behind (D-0019, #412). The format is the one the kept proofs are stated over.

**Who can read it.** Every link in `$HOME` resolves through `current`, so part of the state directory is passed through by others: `current`, `generations/N/` with `home/`, `root/` and `bin/`, and `store/`. The rest is its owner's alone: the manifest, `session/`, `pending`, `hooks/`, `roots/` with its records, and `private/`, the root that holds the objects of copies and blocks and everything displaced. The modes and `E0509` are in [store.md](store.md) (Shared and private); `area` says which root holds an entry's object. See D-0060.

## Interface

```rust
// gripsack-kernel::deploy — destinations and digests are interned
pub enum Mode { Link, Copy, Block }
pub struct Kept { pub object: Digest, pub perm: u16 }                      // what stood at a destination, with all its permission bits
pub struct Entry { pub mode: Mode, pub object: Digest, pub exec: bool, pub private: bool, pub displaced: Option<Kept> }
pub enum Live { Absent, Stable, Node { object: Digest, perm: u16 }, Span { digest: Digest }, Other }
pub enum Action { Nothing, Install, Displace, Remove, Restore(Kept), Unrestored(Kept), Drift }

pub fn decide(from: Option<&Entry>, to: Option<&Entry>, live: &Live) -> Action;
pub fn known(from: Option<&Entry>, to: Option<&Entry>, out: &Live) -> bool;  // may be discarded: own, same, or exactly what either displaced
pub fn dropped(from: Option<&Entry>, to: Option<&Entry>) -> Option<Kept>;   // what `from` displaced and an entry of `to` does not carry
pub fn private(perm: u16) -> bool;                                         // no bit for group or others
pub fn bits(exec: bool, private: bool) -> u16;                             // 0644, 0755, 0600 or 0700
pub fn landing(standing: Option<u16>, exec: bool) -> u16;                  // the bits of a copy that replaces `standing`: never wider
pub fn written(to: &Entry, standing: Option<u16>) -> u16;                  // `landing` when it has the entry's two bits, else `bits`
pub fn carry(from: Option<&Entry>, to: Entry) -> Entry;                    // a still-managed path keeps what it displaced
pub fn worklist(from: &Manifest, to: &Manifest) -> Vec<DestId>;            // from ∪ to; what only `from` has comes first
pub fn same(a: &Manifest, b: &Manifest) -> bool;
pub enum Area { Shared, Private }                                          // the roots store/ and private/ (store.md)
pub fn area(mode: Mode) -> Area;                                           // Shared for Link, Private for Copy and Block; what came out of a destination is always Private

// gripsack-kernel::converge
pub fn start(from: Manifest, to: Manifest) -> (Converge, Command);          // no consent: it is `displaced` in `to`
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

**Observing.** A destination is observed without following a link at it. `Stable` is a symlink whose target is exactly this destination's path under `current/`: a link is Gripsack's only by that target, never by pointing somewhere into the state directory. `Node` is any other symlink, or a regular file: `object` is the digest of the tree of one entry named by the destination's final component, computed by the function that names store objects ([store.md](store.md)), and `perm` is the twelve permission bits (none for a link). A file is executable, the kind `x` of its object, when any of its three execute bits is set, and private when `perm` has no bit for group or others. Of the twelve bits a comparison reads only these two; the rest are observed so that what is displaced can be kept with them. `Span` is a regular file holding the marked block, with the digest of the block's content; a regular file with no marked block is `Absent` for a block. A directory, a device, a socket or a FIFO is `Other`: stage never displaces it, with or without consent (`E0506`). A directory that comes out of an exchange or a withdraw all the same (the user made it between the observation and the step) is not known, and is kept whole like a file ([What converge keeps](#what-converge-keeps)).

**An entry** says what the destination must be. `object` is what a link resolves to or a copy is written from; for a block it is the blob of the content; for a `{ tool }` entry it is the tool's tree and the path inside it, which no live file equals. Two permission bits belong to a file's identity, as in a Nix archive and in chezmoi's `executable_` and `private_` (D-0037): `exec`, which comes from the source and is part of `object`, and `private`. A link is never private: it resolves into the store. A copy is private exactly when `landing(standing, exec)` is, where `standing` is the bits of the regular file stage found at the destination when that file is `own`, has `to`'s object, or consent was given, and nothing otherwise.

**An external link** (1.1, #613, [RFC](../rfcs/2026-12-05-external-symlink.md)) is a `link` slot with `external_target`, the target as the manifest writes it. Its `object` is a **descriptor**: a tree of two regular non-executable files, `kind` holding `external-link-v1` and `target` holding the target's text, without a newline, published under `store/` like any link object and named by its tree digest; no object of one entry has that digest. `source` is `$GRIPSACK_HOME/store/D`, a real sealed object, so a 1.0 reader sees a normal link slot whose source exists. Only the generation's own link, `home/P`, names the target: `write_generation` makes it from the slot's text after `stage::described` has checked that the descriptor is in the store, is the slot's object, and holds `external-link-v1` and exactly that text; a missing, corrupt or another's descriptor stops the apply before any switch (`E0509`). A target that is the destination itself, or under the state directory, is `E0516` when the plan is staged. The two hops are `~/P` → `current/home/P` (the stable link, as for every link) and `current/home/P` → the target, so another target changes what the public link reaches at the switch and no inode in `$HOME` (T4). No command reads, opens or resolves the target: `check`, `plan`, `apply`, `rollback`, recovery and `gc` observe the destination as every destination, by `readlink` text, so a link made straight to the target is a foreign `Node`, never `Stable`, and `--take-over` keeps it as a link. A satisfied public link is satisfied while its target is missing, and a rollback restores the old spelling whatever it names. `doctor` alone looks the target of each external link of the current generation up, by metadata, every link on its path followed; a component missing or not a directory, a loop, or a lookup that fails is `W0517`, an advisory that fails nothing and that `--repair` leaves alone. A generation without `external_target` reads as in 1.0. **A 1.0.x reader** of a generation with one (checked by `e2e/test_old_reader.py`, case `external-link`; [D-0103](decisions.md)): the manifest has no `deny_unknown_fields`, so it ignores `external_target` and sees a `link` slot whose `source` is the descriptor, a sealed object that exists. Rollback availability (`present`) and `doctor` find it; `gc` keeps it through `source` and `object`; a rollback to the generation serves its existing `home/P`, which already names the target, since no reader rebuilds a written generation. Nothing of 1.0.x reads the target. A clean downgrade removes the declaration with 1.1 first.

When planning a workspace link, its slot and `store/D/NAME` source use the same one-entry tree digest, computed once from the same immutable name, kind and payload. This reuse is local to planning, not a cache across observations: admission still checks what is published. A block's slot instead identifies normalized content, not the private payload tree used to serve it.

**The bits a copy is written with.** `landing` is `0644` or `0755` into absence; over a file it keeps that file's bits, clears every execute bit for a plain file, and for an executable one adds execution to each class that can read. It never adds a read or a write bit. Converge writes `written(to, standing)`, with the bits it observed: `landing` when that has the entry's two bits, and otherwise `bits(exec, private)`, one of `0644`, `0755`, `0600` and `0700`, whatever the umask. So a new copy is `0644` or `0755`; an updated copy keeps the bits it had, a `0664` from a umask of 002 included; a file taken over keeps the bits its owner gave it, and a private one stays private; and an entry that finds nothing, or a file with other identity bits (a rollback, a restore into absence), is written with exactly `bits`. Bits beyond the two are the user's and are never a difference: a `0664` file and a `0644` file with equal bytes are the same file. A `chmod` that changes one of the two on a managed copy is an edit like any other.

### First adoption and take-over of a copy (#710)

First adoption compares the regular file's bytes with the source's, even when their executable bits differ. For a matching unmanaged file, or a foreign file explicitly taken over, clear other-write and take execution from the source using the standing-file landing rule. Leave the group read/write bits alone: a plain `0664` under umask 002 still lands at `0664` (D-0037). A private copy stays private. Displacement still records and restores the **original** twelve bits (`DEP-14`). On a filesystem confirmed not to keep modes, compare bytes only.

Admission belongs to the switch, not the generation: record the observed object and original mode in `pending`. Converge exchanges over that exact preimage; its post-exchange check still protects a racing writer. Repair of a managed copy gets no such admission, even though its synthetic `from` is empty. Do not chmod through a link or mutate a hard-linked sibling. Read-only `plan` reports observed and entry modes, never a filesystem diagnosis inferred from `0777`.

## The decision

A `Node` *is* an entry when it has the entry's object, which includes the executable bit, and `private(perm)` is the entry's `private`. It is *exactly* a `Kept` when it has its object and all twelve of its bits. `own` means: `Stable`; or a `Node` that is `from`; or a `Span` with `from`'s digest. `met` means the live object is already what `to` asks for (`Link` and `Stable`; `Copy` and a `Node` that is `to`; `Block` and a `Span` with `to`'s digest). `same` means a `Node` that is `to`, whatever the mode. Equal bytes with another executable or private bit are neither; any other bit makes no difference, so the umask a foreign file was created under does not decide whether it is the same.

The first row that applies decides. `K` is what `from` displaced at the destination.

| Live | `to` present | `to` absent, `from` displaced nothing | `to` absent, `from` displaced `K` |
|---|---|---|---|
| `met` | Nothing | — | — |
| exactly `K` | (the rows below) | — | Nothing: it is back |
| `Absent` | Install | Nothing | Restore `K` |
| `own`, not `met` | Install | Remove | Restore `K` |
| `same`, not `own` | Install | — | — |
| exactly what `to` displaced | Displace | — | — |
| anything else | Drift | Nothing | Unrestored `K` |

With neither `from` nor `to`, the action is Nothing. The column for `to` present is the RFC's table with its implicit "already done" row written out; the other two say when a displaced file returns.

**Consent.** For a file or link, stage stores what stands at the destination and records it as the entry's `displaced`; converge reads no flag. A directory, for a non-block entry only, requires an explicit `--take-over` covering its live destination on this apply. Stage copies its tree and modes; before capture, converge publishes the displaced record and syncs it, then records and syncs the exact planned source and visible aside. The one no-replace rename captures **whatever currently occupies this live path**, not necessarily the archived directory. A later repair or rollback never inherits this authority. Directories are not automatically restored; the private archive and visible original are for the owner.

**A displaced file is carried, put back or recorded.** When converge leaves a destination, what `from` displaced there is in one of three places. `to` carries it. Or it stands at the destination again, exactly. Or a record under `roots/displaced/` names it and the user is told (`W0512`): that is `Unrestored`, when the path is no longer managed and holds something that is neither Gripsack's nor the displaced file; and it is `dropped`, when `to` has an entry that displaced something else or nothing, after a second take-over or a rollback across one. No generation has to be retained for a displaced file to survive. See D-0044.

## Lifecycle transitions

| Phase | Event | Next | Durable effect |
|---|---|---|---|
| Settled | `stage`, manifest `same` as current, every destination `met` | Settled | None (T7), then the hooks that are due |
| Settled | `stage`, manifest `same` as current, some destination not `met` | Converging | No generation. Write `pending` as `0`, sync: converge runs as from the empty manifest. It repairs what is absent or `own`, displaces what stands exactly as the generation recorded it displaced, and reports the rest as Drift. Every hook runs after it ([Hooks](#hooks)) |
| Settled | `stage`, another manifest, some destination is Drift without consent | Settled | None outside the state directory; refused |
| Settled | `stage`, otherwise | Staged(N) | Store filled, displaced objects stored, `generations/N` written and synced. Consent ends here, as the `displaced` of an entry. Consent for a drifted destination of an equal manifest is this row: the displaced digest makes the manifest differ |
| Staged(N) | `commit` | Converging | Write `pending`, sync; rename `current`, sync ([Durability](#durability)) |
| Settled | `rollback(K)` | Converging | The same commit, to an existing generation. Refused before the switch when an object that generation names is not in the store (`E0508`): a rollback restores exactly or does not start |
| Converging | `converge` | Settled | One command per destination of the work list; sync; when `pending` is `0`, remove every `hooks/NAME`; say what was kept; remove `pending` and sync the state directory; then the hooks that are due |
| Staged(N) | crash | Settled | `generations/N` is unreferenced; gc removes it; its number is not reused |
| Converging | crash | Converging | The next command that takes the lifecycle lock calls `recover` first |
| Converging | `stage`, `rollback`, `gc` | — | Not reachable: these take `&Settled`, which only `recover` and `converge` return |

A crash between writing `pending` and renaming `current` leaves Converging from N to N: every decision is Nothing and `pending` is removed.

## The converge machine

`converge::step` walks the work list: every destination of `from` or `to`, a link in both included. `Observe` drives the directory capture subprotocol below if this pending operation includes one, then returns the actual live object. A pre-existing sibling, even a familiar temporary spelling, is not a returned object. Then comes `Record(d)` when `dropped` names something, then `decide`, and then:

| Action | Command | Result event and what follows |
|---|---|---|
| Nothing | — | Next destination |
| Drift | `Report(d, Drift)` | Next |
| Unrestored | `Record(d)`, `Report(d, Unrestored)` | Next |
| Install or Restore into `Absent` | `Create(d)`: `rename_noreplace` of the temporary: a symlink, a copy, or what was displaced with its kind and all twelve of its bits. Where the filesystem has no `RENAME_NOREPLACE` (`EINVAL`), an exclusive `linkat` of a file or `symlinkat` of a link at the destination, then the temporary's name removed while it is still that object (#589) | `Created`: next. `Exists`: observe again, at most three times, then `Report(d, Raced)` |
| Install or Restore over an object, Displace | `Exchange(d)`: temporary ↔ destination | `Exchanged(out)`: examine `out`. `Missing`: observe again, counted like `Exists` |
| Remove | `Withdraw(d)`: rename the destination to the temporary | `Withdrawn(out)`: examine `out` |
| Any action on a `Block` | `Splice(d)`: read, `block::upsert` or `block::remove`, write a temporary with the bits that were read, `Exchange` | `Exchanged(out)`: if `out` is what was read, its bytes and all twelve bits, `Discard`. Otherwise exchange back and examine what that returns: `Discard` only the very file the splice wrote, unchanged, and `Keep` anything else. Then observe again |
| End of list | `Sync`, `ForgetHooks` when the converge started from no generation, `Announce`, `ClearPending`, `Halt(report)` | |

**Examining.** What an exchange or withdrawal returned in this operation is *known* when it is `own`, `same`, or exactly what `from` or `to` records as displaced. Gripsack discards a known return; anything else gets a private copy and displaced record. A directory stays intact in its visible working slot. On restart there is no return receipt that proves who owns today's occupant: keep it in place and report its exact path, even when the bytes match.

**Restore is one step.** What was displaced comes back by `Exchange` with Gripsack's own object, or by `Create` into absence. There is no moment at which the destination holds neither, and no crash after which a restore is owed and forgotten: a destination that is absent gets the file, and one that holds exactly the displaced file is done. The cost is stated: recovery cannot tell a restore that never happened from a file that was put back and then removed by the user before recovery ran, and it errs towards the file, which comes back once more. See D-0044.

**A splice.** The file is the user's and is written by editors and shells while converge runs. What the exchange returns is compared with what was read by its bytes and all twelve of its bits, so a `chmod` in between is not undone. When it differs, the user's file goes back where it was, and what comes out the second time is discarded only if it is the very file the splice wrote, by identity and not by content alone: a file written in between that merely equals it is the user's and is kept. See D-0048.

**Temporaries.** Work stays in the destination's own directory. A slot that may receive a directory is visible from inception. Names have bounded length independent of the destination; create exclusively and never clear a collision. Use fresh storage beside any pre-existing sibling. A record of a public path permits inspection, not moving or deleting its current occupant. `status` and `doctor` individually identify retained or ambiguous paths, including unjournaled legacy temporary and `gone` names. They do not follow a final symlink or enter an unknown tree.

**Order.** The work list has the destinations only `from` has before those of `to`. A path whose spelling, case or kind changed (a file where a directory was) is therefore withdrawn before it is installed, and a filesystem that folds case cannot have the removal delete what was just written. On such a filesystem the new spelling reads as occupied when the apply is staged, and the apply is refused before any write. Directories are created as needed and never removed. A destination whose directory resolves into the workspace or into `$GRIPSACK_HOME` is refused at stage (`E0507`): a deployment never writes into its own source. The engine's interpreter is one `match` over `Command` with one port call per arm and no decision of its own. On a filesystem without atomic exchange (A1 does not hold: WSL `drvfs`), `Exchange` is performed as check then rename and the destination is marked best-effort in `plan` and `status`. On one without `RENAME_NOREPLACE` (drvfs again, #589), `Create` and a block written into an absent file publish the temporary by an exclusive `linkat` (a file) or `symlinkat` (a link) at the destination instead: these refuse an existing name exactly as the rename does, so nothing that appears at the destination is replaced, and the temporary's name is removed afterwards only while it still names that object. A kill between the two steps leaves the temporary as a second name of the destination, which recovery treats as any interrupted slot. Withdraw, directory take-over, store publication and generation publication keep `rename_noreplace` alone: they move a path a user may be replacing, or publish into the state directory, and an exclusive link followed by an unlink by name could remove a replacement. Where it is missing they fail as before. Where the filesystem does not keep permission bits, a destination is observed with the kind and the two bits of its entry, so that bytes alone are compared, and it is marked best-effort too (#416). `apply` finds such a filesystem by a probe that writes, and only in a directory where a file reads `0777`. `plan` writes nothing, so it stops at that read-only half: in such a directory it decides both ways, says that it could not probe and that `apply` compares files by their bytes there, and marks a destination whose action differs as `unprobed`, which `plan --check` counts as a difference ([cli.md](cli.md), `plan --json`).

## What converge keeps

**`Keep(out)`** copies the whole object through owner-private staging, publishes and syncs it in `private/`, then writes and syncs its displaced record. For a directory this includes the root and interior permission bits, names, kinds, bytes and symlink targets. It never recursively clears a public tree. A racing directory received in an exchange stays permanently in that visible slot; no second rename is authorized. A socket, device or FIFO is not archivable: report the path and leave it intact.

In a directory record, an interior path not representable as UTF-8 is written as `//bytes/` and the hexadecimal bytes of its relative path. This prefix cannot occur in an actual relative path.

**One-shot capture.** For explicit directory takeover, `capture::step` first orders the archive record and durable intent, then authorizes a no-replace rename **only** from the originally consented live path to the fresh visible name in the same directory. Sync the parent before recording success. A definite collision leaves both occupants in place and is reported, not retried. A recovered planned intent never authorizes a rename, even if the aside is absent. If the live path is occupied, stop for inspection; once it is vacant a retry may install into absence. A completed capture likewise permits installation into absence or observation of an already met destination, never recapture. `status` and `doctor` distinguish a planned path from a completed move, and the private archive from the potentially different captured occupant; only the owner decides whether to remove anything there.

**A record is a root.** gc counts every record and removes none ([gc.md](gc.md)). A displaced file therefore outlives the generations: it does not depend on `keep_generations`, and only deleting the state directory loses it. 1.0.0 has no command that drops a record; one is additive.

**`Announce`** reads `roots/displaced/` and writes one warning for each record of the generation being entered: `W0510` for an object that came out of a destination unexpectedly, `W0512` for one that could not be put back. Each names the destination and the path `private/DIGEST/NAME` to copy the file from. It runs before `ClearPending` and from the records, never from memory, so a convergence that was killed after a `Keep` still says so when it finishes. `grip status` lists every record ([cli.md](cli.md)). See D-0043.

## Durability

Every write under `$GRIPSACK_HOME` is synced, the file and then its directory, before the step that relies on it (A2). A power loss therefore finds the names in the order the protocol wrote them.

| Write | Is synced before | A power loss before the sync leaves |
|---|---|---|
| A store object (`publish`) | A manifest or a record names it: stage syncs `store/` and `private/` before it writes `generations/N`, `Keep` syncs `private/` before it writes the record | No object, and no name for it |
| `generations/N` | `pending` is written. The directory is built under `staging/` and renamed into place, so one that exists is complete | No generation, and nothing that names its number |
| `pending` | `current` is renamed. It is written under another name and renamed, so it is whole or absent | Settled on the old generation |
| `current` | The first command of converge | Converging from N to N: every decision is Nothing |
| A destination and its temporary | `ClearPending`: `Sync` is every directory converge wrote in | Converging: recovery decides again |
| `roots/displaced/NAME`, capture intent | The authorized no-replace capture: archive and record first, then synced intent. The parent sync precedes the retained receipt | The live source, or the visible aside; an interrupted intent does not distinguish the two histories and is never replayed |
| The removal of `hooks/NAME` | The hook starts | Not after the sync: a hook that started has no record |
| The removal of `pending` (`ClearPending`) | `recover` and `converge` return `Settled`: before a hook runs, before `stage`, `rollback` and `gc` | Converging again, to the same end (`T2`) |

The last row is why `ClearPending` syncs. gc, and the pruning an `apply` ends with, keep the generation `pending` names. Were the removal not durable, a power loss after a prune would bring back a `pending` that names a generation which no longer exists. See D-0047.

## Hooks

A hook is **due** when `hooks/NAME` is absent or is not the digest of the hook: its script, its variables and the tools it names. Every `apply`, every `rollback` and every recovery ends by running the hooks of the current generation that are due, in name order, after `pending` is removed. An `apply` that finds nothing else to do runs them too.

A hook variable that names a `path:` tool resolves into its live workspace directory ([env.md](env.md)). Editing a file there does not by itself make the hook due: the tool's contents are not part of the hook digest. When the hook next runs, it reads the current files.

| Rule | Why |
|---|---|
| `hooks/NAME` is removed, and the removal synced, before the hook starts; it is written when the hook exits 0 | A hook that failed, or that a crash or a signal cut short, has no record: it is due at every `apply` until it succeeds (`E0505` each time; the generation stands and the other hooks still run) |
| A converge that starts from no generation (`pending` is `0`) removes every `hooks/NAME` after its `Sync` and before `ClearPending`: the first apply, and the repair of an equal manifest | A home that had to be repaired may have lost what its hooks did, and no destination shows that: a machine was rebuilt and its state directory outlived its `$HOME` ([machines.md](machines.md)). A crash before `ClearPending` leaves `pending` at `0` and recovery removes them again; after it they are gone |

So a hook runs at least once for the home it is applied to, and again whenever it changes. The cost is stated: removing one deployed copy and applying runs every hook, which is why a hook must be harmless to repeat. With every destination `met` and every hook recorded, an apply of an equal manifest writes nothing (`T7`), and `grip plan --check` exits 0 only then ([cli.md](cli.md)). See D-0038.

**The launch environment.** The hook starts in the home directory with `HOME`, `GRIP_ENV` and `PATH` (in order: the deployed commands in `$HOME/.local/bin`, the system directories `/usr/local/bin:/usr/bin:/bin`, then the caller's `PATH` if nonempty). It receives these variables from the process running `grip`, only if set:

- `USER`, `LOGNAME`, `LANG`, `LC_*` (a nonempty suffix of ASCII letters, digits or underscores), `TERM`, `SSH_AUTH_SOCK`;
- `HTTPS_PROXY`, `ALL_PROXY`, `NO_PROXY` and their lower-case spellings;
- `SSL_CERT_FILE` and `SSL_CERT_DIR`.

The applied environment's `[env]` overrides these defaults, and the hook's own `env` wins last, by exact name. No other variable is passed through: in particular, no GitHub token, loader setting or arbitrary secret. A hook is trusted workspace code: it can use the forwarded SSH agent and read a password embedded in a proxy URL. Do not print secrets in a hook's error output. Gripsack does not save these caller values in the workspace, store, generation or success record. They are read for the invocation, not added to the hook's digest: a changed socket alone does not run a successful hook again.

**The interpreter** is read from the script's first line by `home_plan`, so `grip check` answers for every environment on any machine. The line says where the interpreter comes from: `env` is the environment, a path is the machine. The script is passed as an argument and need not be executable.

| First line | Runs | Refused |
|---|---|---|
| No `#!` | `/bin/sh SCRIPT` | As the path `/bin/sh` below |
| `#!/usr/bin/env NAME` or `#!/bin/env NAME`: one name and nothing after it | The command `NAME` of the environment, else `bin/NAME` of the tool called `NAME`. It is a store object, and that tool is one the hook names | `E0125` when the environment has neither. The machine's `PATH` is never searched for it |
| `#!/ABSOLUTE/PATH`, then optionally the rest of the line as one argument, as Linux passes it | That program of the machine: `PATH [ARGUMENT] SCRIPT`. It is identified by its path and never by its bytes: a distribution's update of `/bin/sh` or `/bin/bash` makes no hook due and refuses no rollback (#448) | `E0513` by `plan` and by `apply` at stage, when the machine has no executable file there: no generation is written and no hook runs |
| Anything else: a relative path, `env` with an option or a second word, a control character, more than 255 bytes | — | `E0125` |

A rollback and a recovery do not ask again whether the machine has the program: there a hook that cannot start has failed like any other (`E0505`). See D-0061.

## Claims

| ID | Statement | Kind | Evidence |
|---|---|---|---|
| `DEP-1` | `decide` returns Install, Remove or Restore only when the live object is absent, `own` or `same`, and Displace only when it is exactly what `to` records as displaced there, by its object and all twelve bits: no input displaces an unnamed object. For first adoption the switch supplies the exact preimage from `pending` to this comparison, not a displaced object to restore later. Without an exact admission `switch_action` is `decide` | lean | `Gripsack.Kernel.Deploy.decide_writes_only`, `Gripsack.Kernel.Converge.switch_action_spec` |
| `DEP-2` | After an Install, a Displace, a Remove or a Restore is performed, `decide` on the result returns Nothing; Drift and Unrestored change nothing at the destination | lean | `Gripsack.Kernel.Deploy.decide_idempotent` |
| `DEP-3` | `decide` equals the table above on every input | test | `crates/gripsack-kernel/tests/decide.rs::rfc_table` |
| `DEP-4` | `carry` keeps `displaced` exactly while the destination is in both manifests | lean | `Gripsack.Kernel.Deploy.carry_keeps_displaced` |
| `DEP-5` | `worklist` contains every destination of `from ∪ to`, once, a link in both included | lean | `Gripsack.Kernel.Deploy.worklist_complete` |
| `DEP-6` | A new generation's number exceeds every number ever allocated, and the floor it is allocated above never lowers; a list of generations is strictly ascending | lean | `Gripsack.Kernel.Publication.allocate_exceeds_floor`, `Gripsack.Kernel.Publication.floor_never_lowers`, `Gripsack.Kernel.strictly_ascending_spec` |
| `DEP-25` | Carried from 0.63 (K6) until #479 uses or deletes it: a publication is only the allocated generation, above the floor and not yet published, and binds a transaction that differs from the one it replaces; an apply that changes nothing publishes nothing; transaction identity is byte-exact | lean | `Gripsack.Kernel.Publication.publish_admitted`, `Gripsack.Kernel.Publication.vacuous_iff`, `Gripsack.Kernel.fresh_spec`, `Gripsack.Kernel.TransactionId.same_spec` |
| `DEP-7` | The machine emits `Discard` only for an object that is `known`: `own`, `same`, or exactly what `from` or `to` displaced there. It leaves no destination before the `Record` of what `dropped` or Unrestored names. It emits `ClearPending` only after `Sync` and `Announce`. It writes a destination only in answer to its observation and only as `decide` says: a restore is one `Create` or one `Exchange` with the bits that were displaced, and a copy gets the bits `written` gives. `known` computes the predicate above, and `record` sets nothing but the phase | lean | `Gripsack.Kernel.Converge.step_discards_only_known`, `Gripsack.Kernel.Converge.step_records_before_leaving`, `Gripsack.Kernel.Converge.step_clears_after_sync`, `Gripsack.Kernel.Converge.step_writes_as_decided`, `Gripsack.Kernel.Deploy.known_spec`, `Gripsack.Kernel.Converge.record_spec` |
| `DEP-8` | The interpreter performs exactly the port call each command names, on `MemFs` and on the real adapter | test | `crates/gripsack-host/tests/conformance.rs::commands` |
| `DEP-9` | `landing` gives `0644` or `0755` when nothing stands at the destination. Otherwise it keeps the standing bits, clears every executable bit for a plain file, and for an executable file adds execution only to a class that can read. It never adds a read or a write bit, so a private file stays private. On admission `adoption_base` first clears exactly other-write. `written` has the entry's executable and private bit on every input: it is `landing` when that has them, and one of `0644`, `0755`, `0600` and `0700` otherwise | lean | `Gripsack.Kernel.Deploy.landing_never_widens`, `Gripsack.Kernel.Deploy.written_is_the_entry`, `Gripsack.Kernel.Deploy.adoption_base_spec`, `Gripsack.Kernel.Deploy.copy_base_spec`, `Gripsack.Kernel.Deploy.copy_admission_spec` |
| `DEP-10` | A live file whose private bit is not the entry's is not `own`, `met` or `same`, whatever its bytes: `decide` writes there only when it is exactly what `to` records as displaced. Two live files with one object whose permission bits agree on `private` get the same action, whatever their other bits, unless one is exactly what `from` or `to` records as displaced (a displaced record is compared by all twelve bits). The kernel's `private`, `identical` and `exactly` compute *private*, *is* and *exactly* of Observing above | lean | `Gripsack.Kernel.Deploy.decide_bits_are_identity`, `Gripsack.Kernel.Deploy.decide_ignores_other_bits`, `Gripsack.Kernel.Deploy.private_spec`, `Gripsack.Kernel.Deploy.identical_spec`, `Gripsack.Kernel.Deploy.exactly_spec` |
| `DEP-11` | `worklist` puts every destination that only `from` has before every destination of `to` | lean | `Gripsack.Kernel.Deploy.worklist_removes_first` |
| `DEP-12` | After an install the destination has exactly the entry's kind and the bits `written` gives, under any umask, and observing it gives `met`: `0644`, `0755`, `0600` or `0700` into absence, and over a plain `0664` file that is `own` or `same`, `0664`; first adoption and take-over clear other-write, not group-write, and set execution from the source; a link resolves to `store/DIGEST/NAME` with the destination's final component; the bits are set and the file synced before the rename; a splice leaves the file's bits as they were | test | `crates/gripsack-host/tests/conformance.rs::installed_is_met`, `e2e/test_adopt_modes.py::copy_modes` |
| `DEP-13` | Every temporary is in its destination's directory under a bounded name and is created exclusively: a destination on another filesystem than the state directory installs, updates, displaces and restores, and no rename crosses a filesystem | test | `crates/gripsack-engine/tests/deploy.rs::temporaries_are_siblings` |
| `DEP-14` | What was displaced comes back as it was: a file or a link, its bytes or its target, and all twelve of its permission bits, not only the two that identify it. It comes back in one step, by `Exchange` or by `Create`, so no crash leaves a restore owed | tlc | `models/Lifecycle.tla:RestoredExact`; `crates/gripsack-engine/tests/deploy.rs::restore_is_exact`, `crates/gripsack-engine/tests/deploy.rs::every_kind_is_restored_exactly` |
| `DEP-15` | A `[files]` entry with an absolute destination outside `~` that names a tool is a stable link through `current/root/` and resolves to the tool's file | test | `e2e/test_links.py::absolute_destination_into_a_tool` |
| `DEP-16` | A converge that starts from no generation runs every hook of the generation: from a settled home, removing one deployed copy and applying runs each hook once | test | `e2e/test_hooks.py::repair_runs_every_hook` |
| `DEP-17` | A hook that exited with a failure, or was killed, runs at the next `apply` that has nothing else to do, and not at the one after it exited 0 | test | `e2e/test_hooks.py::failed_hook_runs_again` |
| `DEP-18` | `Keep` durably publishes the whole object and record before any removal. At every crash cut the original is at the live path, in a preserved individually reported sibling, or in its private archive. A directory is never recursively removed; its visible aside remains intact. No live object is moved into state staging | test | `crates/gripsack-engine/tests/deploy_crash.rs::keep_every_cut`, `crates/gripsack-engine/tests/deploy_crash.rs::keep_a_directory_every_cut` |
| `DEP-19` | Every write to the state directory is synced before the step that relies on it. `recover` and `converge` return `Settled` only after the removal of `pending` is synced, so gc never removes a generation that `current` or `pending` names, across a power loss as well | tlc | `models/Lifecycle.tla:Retained`; `crates/gripsack-engine/tests/deploy_crash.rs::state_directory_power_loss` |
| `DEP-20` | Converge reads no consent: an `apply --take-over` killed after the switch is finished by the next command, a `rollback` to a generation that displaced a file displaces exactly that file again, and a destination that holds anything else is Drift | test | `crates/gripsack-engine/tests/deploy_crash.rs::take_over_survives_a_kill` |
| `DEP-21` | A splice changes a file only between its markers, also when the file is written, given other bits or removed while it runs: the file as the user last wrote it stands at the destination, is in the temporary or is under a record, and the turn ends | tlc | `models/Splice.tla:UserBytesStand`, `models/Splice.tla:Settles`, `models/Splice.tla:Finishes`; `crates/gripsack-engine/tests/deploy_crash.rs::write_during_splice` |
| `DEP-22` | A converge writes `W0510` or `W0512` for every record of its generation before it removes `pending`, and `grip status` lists every record with its destination and the path to copy it from | test | `e2e/test_displaced.py::warned_and_listed` |
| `DEP-23` | A fresh apply leaves exactly the names of the State table under `$GRIPSACK_HOME`, with `format` holding `1` | test | `crates/gripsack-engine/tests/deploy.rs::a_fresh_apply_has_the_state_table_layout` |
| `DEP-24` | A missing `format` with `store`, `generations` or `roots` is refused as damaged (`E0514`); earlier or foreign state is refused with `E0502`. Both are left byte for byte as they were; an empty directory or one containing only initialization entries is marked | test | `crates/gripsack-engine/tests/deploy.rs::state_another_release_wrote_is_refused_and_left_as_it_was` |
| `HOOK-1` | A hook's interpreter is a function of its first line and the environment, as the table says: `/bin/sh` without `#!`; for `env NAME` the environment's command, else the tool's `bin/NAME`, else `E0125`; for an absolute path that path and at most one argument; `E0125` for any other line. `grip check` reports it for every environment, whatever the machine has | test | `crates/gripsack-manifest/tests/home.rs::hook_interpreters` and `e2e/test_machines.py::check_covers_every_environment` |
| `HOOK-2` | A hook with `#!/bin/bash` runs the machine's bash, and replacing that file makes no hook due. A hook whose path names no executable file on the machine refuses `plan` and `apply` with `E0513` before a generation is written, and no hook of that apply has run | test | `e2e/test_hooks.py::interpreters` |
| `T1` | Old or new: every destination holds what `from` put there, what `to` puts there, what `from` displaced and converge put back, or what an edit put there, the executable and the private bit included | tlc | `models/Lifecycle.tla:OldOrNew`; `crates/gripsack-engine/tests/deploy_crash.rs::every_cut` |
| `T2` | Recovery converges to `met` or Drift absent an ambiguous directory capture requiring inspection. A crash may leave individually reported public paths; recovery preserves them, and a repeated recovery changes nothing | tlc | `models/Lifecycle.tla:RecoveryConverges`, `models/Lifecycle.tla:RepeatChangesNothing`; `deploy_crash.rs::recovery_is_idempotent` |
| `T3` | Nothing silently lost: an object converge replaced or removed was `own` or `same`, so the store has its bytes and its two bits, or it still has a name with all its permission bits until it is put back: its temporary, the `displaced` of an entry in `current` or `pending`, or a record under `roots/displaced/`. Every record is reported before `pending` is removed, after a crash as well | tlc | `models/Lifecycle.tla:NothingLost`, `models/Lifecycle.tla:Reported`; `deploy_crash.rs::edit_between_check_and_exchange` |
| `T4` | Atomic switch: a destination linked in both generations changes content exactly at commit, and no inode in `$HOME` changes | test | `e2e/test_generations.py::update_changes_no_inode` |
| `T6` | A block install or removal leaves every byte outside the span unchanged | lean | `Gripsack.Kernel.Block.upsert_preserves_outside`, `Gripsack.Kernel.Block.remove_preserves_outside` |
| `DEP-26` | The rest of K5: the splice returns its specification; an upsert's output upserts to itself and reads back as the rendered block; a block is removed only when intact; a path that is not a regular file, or whose marker or record names another mode, is never written; a rollback restores a block only from a payload that is its record | lean | `Gripsack.Kernel.Block.splice_ok`, `Gripsack.Kernel.Block.upsert_idempotent`, `Gripsack.Kernel.Block.upsert_round_trip`, `Gripsack.Kernel.Block.decide_block_remove_intact`, `Gripsack.Kernel.Block.decide_block_foreign_untouched`, `Gripsack.Kernel.Block.decide_block_mode_evidence_preserves`, `Gripsack.Kernel.Block.decide_block_restore_exact` |
| `DEP-27` | A no-replace capture command needs explicit live-path consent and an uninterrupted synced intent. A collision or recovered intent cannot issue another capture or authorize any cleanup | lean | `Gripsack.Kernel.Capture.step_authority`, `Gripsack.Kernel.Capture.step_spent` |
| `DEP-33` | `check`, `plan`, `apply`, an equal `apply`, a change of target, `rollback`, recovery and `gc` never ask the port about a component of an external link's target, dangling or not; the public link keeps its inode across a change of target, and `doctor` looks the target up by metadata, entering directories and reading links only | test | `crates/gripsack-engine/tests/deploy.rs::external_link_never_reads_target` |
| `DEP-34` | Only the stable link is Gripsack's at an external link's destination: a link made straight to its target, whose bytes are there, is the displaced original where the entry displaced it and drift elsewhere; a target that is the destination or under the state directory is `E0516`; a descriptor that disagrees with its slot is never served and nothing switches | test | `crates/gripsack-engine/tests/deploy.rs::a_direct_link_to_the_target_is_foreign`, `crates/gripsack-engine/tests/deploy.rs::a_target_in_the_state_directory_or_at_itself_is_refused`, `crates/gripsack-engine/tests/deploy.rs::a_mismatched_descriptor_is_refused_before_switching` |
| `DEP-35` | Killed at every effect of an apply that takes over a link of the user's with an external link, the next command finds the user's link where it was or kept as a link, and the stable link through a generation that names the target as written; a file written over the destination before the exchange is kept; a rollback puts the user's link back and records nothing new | test | `crates/gripsack-engine/tests/deploy_crash.rs::every_cut_of_an_external_take_over`, `crates/gripsack-engine/tests/deploy_crash.rs::a_retarget_that_races_an_external_take_over_is_kept` |
| `DEP-36` | On a filesystem without `RENAME_NOREPLACE`, a copy, a link and a block onto an absent destination are created there and leave no temporary; an object that appears at the destination meanwhile is never replaced; killed at every effect, recovery gives the old or the new generation and the apply then finishes | test | `crates/gripsack-engine/tests/deploy.rs::without_noreplace_an_absent_destination_is_created_exclusively`, `crates/gripsack-engine/tests/deploy_crash.rs::without_noreplace_every_cut_is_old_or_new`, `crates/gripsack-engine/tests/deploy_crash.rs::without_noreplace_a_racing_create_is_not_replaced` |
| `T7` | Applying a manifest equal to the current one creates no generation. When every destination is `met` and no hook is due it performs no write; otherwise it writes only what converge decides for the destinations that are not, and the records of the hooks it runs | test | `crates/gripsack-engine/tests/deploy.rs::equal_manifest_is_a_no_op`, `crates/gripsack-engine/tests/deploy.rs::equal_manifest_repairs` |

`T5` is in [gc.md](gc.md). From 1.4.0, `T1` to `T4` and `T7` become `lean`: the machine is `Tauten.Machine.RMachine` over the extracted `converge::step`, the world interprets its commands on the storage model and adds `edit` and `crash` as adversary steps, and each theorem is an invariant proved with `rsys_inv_of_step`. Relies on A1, A2, A3, A5.

## Errors

`E0501` destination holds a foreign object (Drift at stage; shows `adopt` and `--take-over`; says when only the executable or the private bit differs) · `E0502` the state directory predates 1.0 or has a `format` this release does not read (nothing in it is changed; says to move it aside) · `E0514` incomplete or damaged state (see State above) · `E0503` generation does not exist · `E0504` managed block is malformed · `E0505` a hook failed (reported; the generation stands) · `E0506` a special file, an unconsented directory or a directory at a block destination cannot be installed over · `E0507` a destination's directory resolves into the workspace or the state directory · `E0508` a generation names an object the store does not hold (the rollback is refused before the switch) · `E0509` unsafe state permissions or an incomplete operation (a stopped capture names the paths to inspect) · `W0510` displaced object kept, with its private copy path · `W0511` destination is on a filesystem without atomic exchange · `W0512` what a generation displaced could not be put back, or is no longer carried, and is kept · `E0513` a hook's interpreter is a path at which this machine has no executable file (refused at stage). · `E0516` an external link names its own destination or a path under the state directory · `W0517` (`doctor`) the target of an external link of the current generation is missing, a loop or cannot be checked

## Design

- **An explicit state machine in the kernel, typestate only at the engine's edge.** A crash erases every in-memory type, so the phase must be data read from disk; but within one process, `Settled`, `Staged` and `Converging` tokens make an out-of-order call a compile error. See D-0008.
- **The driver is an interpreter of a proved plan**: the converge sequence is kernel code, so the gap between model and driver is one `match`. See D-0009.
- **Recovery reconciles from the manifest**, except for a one-shot directory capture: the pending commit and its durable receipt prevent replay.
- **Displace, never destroy**: what is not known gets a displaced record; a kept directory remains at a visible path for the owner to inspect. The record roots its archive. See D-0043.
- **A restore is an install of what was displaced**: one exchange or one create, so recovery finds it done or does it. What cannot go back is recorded, never left to a generation that will be pruned. See D-0044.
- **Consent is data**, not a flag at restart: the entry records a displaced file; only the pending commit grants one-shot directory takeover.
- **Every destination is observed**: a stable link costs one `readlink` and no write. See D-0046.
- **Sync before the step that relies on it**, the removal of `pending` included. See D-0047.
- **A file is its name, kind, bytes and two permission bits, executable and private, in one comparison**; what is displaced keeps all twelve. See D-0030 and D-0037.
- **A hook runs at least once for the home it is applied to**: after a repair every hook, after a failure that hook. See D-0038.
- **A hook's first line says where its interpreter comes from**: `env NAME` is the environment's and is checked offline, a path is the machine's and is checked before the generation is written. See D-0061.
- **Temporaries beside the destination**, so that the atomic step exists wherever the destination is. See D-0031.
