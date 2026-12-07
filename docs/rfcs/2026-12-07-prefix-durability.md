---
rfc: "2026-12-07-prefix-durability"
title: "Reuse the file barrier of a sealed Conda package inode"
status: accepted
implementation: not-started
authors: [Astra]
created: 2026-12-07
updated: 2026-12-07
issue: https://github.com/gripsack-dev/gripsack/issues/658
milestone: "Performance: latency after 1.0"
supersedes: []
superseded_by: []
blocked_on: ["https://github.com/gripsack-dev/gripsack/issues/697 (enabling production admission only)"]
---

# RFC: Reuse the file barrier of a sealed Conda package inode

## Accepted scope; production admission stays off

[Owner decision](https://github.com/gripsack-dev/gripsack/pull/692#issuecomment-7498761965): ship the plan **disabled**. The production adapter reports **not admitted on every mount**, including ext4. Only tests may supply an admitted capability. There is no user or environment override. A separately reviewed rule and a separate enablement PR after [#697](https://github.com/gripsack-dev/gripsack/issues/697) are required; accepting this RFC does not turn the path on.

**Change the Conda prefix sealer, not the Package sealer or the store publication protocol.** When a prefix gains a second name for a regular file whose contents and final mode are already durable, sync the directory that gained the name. Do not `fchmod` and `fsync` the inode again. Only a successful hard link from an immutable Package object on an admitted filesystem earns this exception. A copy of the very same bytes does not.

The [porter](https://github.com/gripsack-dev/gripsack/issues/658) measured 91 s unpacking and **120 s linking** 63 packages. On a different machine, the 1.0.1 Python/IPython/NumPy/Typer prefix (63 packages, 14,363 regular files) took **24.858 s** to link, untraced. In a separate path-resolved trace, 14,153 successful `linkat` calls took **0.99 s**; the 14,153 subsequent `fsync`s of those same inodes took **25.48 s**. Those traced seconds are not a subtraction from the untraced median. At a fixed four packages, the [earlier survey](https://github.com/gripsack-dev/gripsack/issues/658#issuecomment-7493316647) measured `link` at 0.072 / 0.428 / 3.655 s for 11 / 101 / 1,001 payload files; `unpack` independently took 0.150 / 0.476 / 3.525 s and lookup stayed near 0.13 s.

For `grip --verbose lock` the change should be visible in **`link` on a prefix miss**. A prefix hit still needs no construction. Lookup, download, archive extraction, Package hashing/sealing, the package record, prefix validation and tree hashing remain. A prefix of generated or copied files saves no file barriers. This is not a proposal to make `link` equal to raw `linkat` time.

## Proof obligations, before implementation

Two decisions belong in ring 0, not in the Linux adapter. Proposed Rust interfaces are `prefix::needs_own_sync(admitted, arrival) -> bool` for a **regular file**, and a prefix seal plan with a final suffix `finish(postorder_dirs) -> commands`. The rename command in that suffix is executable only after the earlier commands have **succeeded**, not when they have merely been issued. The driver retains ownership of an unpublished stage on failure; no asynchronous barrier completion.

The small Lean model below was checked locally with Lean 4.35.0. `sealedAlias` stands for the witness defined below, not a pathname. `ds` already lists every final directory, including the root, children before parents. The second theorem specifies the **entire** suffix, not just existence of a sync somewhere in a trace.

```lean
inductive Arrival where
  | sealedAlias | rewritten | copied | generated | metadataChanged | unknown
  deriving DecidableEq

def needsOwnSync (admitted : Bool) (a : Arrival) : Bool :=
  match a with
  | .sealedAlias => !admitted
  | .rewritten => true
  | .copied | .generated | .metadataChanged | .unknown => true

theorem skip_iff (ok : Bool) (a : Arrival) :
    needsOwnSync ok a = false ↔ ok = true ∧ a = .sealedAlias := by
  cases a <;> cases ok <;> decide

inductive Cmd where
  | dirSync (id : Nat) | publish
  deriving DecidableEq

def finish (ds : List Nat) : List Cmd := ds.map Cmd.dirSync ++ [.publish]

theorem publish_last (ds : List Nat) :
    (finish ds).dropLast = ds.map Cmd.dirSync ∧ (finish ds).getLast? = some .publish := by
  simp [finish]
```

Both calibrations were rejected: `.rewritten => false` falsifies `skip_iff` even on an admitted mount; prepending `.publish` instead of appending it breaks `publish_last` (a single directory suffices). **These are proofs about a decision over data, not proofs about ext4 or the shipped Rust.** After acceptance and after [#681](https://github.com/gripsack-dev/gripsack/pull/681) lands, put the total theorems and both source mutants on the Aeneas translation, in the axiom audit and proof gate. For the composed plan take the **final tree**, not a caller-supplied count of outstanding syncs. By induction on that tree show the file phase covers every required file after its last write/mode operation, and the directory phase supplies exactly its directories in postorder, root included even for an empty prefix. Dropping an empty child must break this composition claim even though `publish_last` alone would still hold. Check the interpreter stops on the first failed barrier; an error must never produce the `Sealed` value consumed by `publish_prefix`.

## Why the file barrier can be reused

1. A Package producer verifies the archive, hashes the extracted tree, sets a regular file to its final `0444` or `0555` and successfully `fsync`s **after** the last data and mode write. It syncs the hierarchy before giving the Package a store name. This is already required of old as well as new producers; the presence of executable bits alone establishes none of it.
2. A successful `linkat` to that regular file creates a directory binding, **not another data inode**. The file that a reader opens through the new name has the already-synced bytes, size and access mode. Adding a name changes link count and ctime; it is not a no-op on all inode metadata. We rely on the filesystem committing the new binding and its associated link accounting consistently when the **destination directory** is synced. We require neither persistence of a particular timestamp nor a file `fsync` as a substitute for that directory `fsync`. There is no changed entry in the Package directory. Its binding stays live under the store lock.
3. The old prefix walk itself calls `fchmod` even for an unchanged final mode. Remove that call on admitted aliases too; otherwise the walk introduces a fresh metadata operation on the shared inode. Never write or change permissions through the prefix name of a shared file. If another mode or content is needed, create a private replacement, set its final mode, then sync it. Any post-seal content or metadata edit other than link bookkeeping invalidates the witness; do not regain it because the mode happens to look right again.

**Host assumption, not theorem.** In addition to [A1/A2/A5 and store exclusion](../spec/architecture.md), assume a local journaled ext4 mount in `data=ordered` mode, directory `fsync` covering the link transaction and changed directory mode, same-filesystem atomic rename, barriers enabled and the storage stack honoring flushes across power loss. Ordered data is not a substitute for syncing a newly written file. WSL2's Linux ext4 VHD is eligible under the same assumptions; a Windows-backed DrvFS mount is not. XFS and btrfs have hard links and directory syncs, but different logging/replay rules: **no admission in this RFC**, not a claim that they lose links. Likewise no fast path on ext4 with unknown options, overlay, network filesystems or an unidentifiable mount. Fall back to the present full seal (or its existing error if an operation is unsupported); do not silently ignore `fsync` errors.

For production, the ring-3 adapter supplies a positive mount capability for the **held staging directory** from Linux mount identity, filesystem and mount options, not `$HOME`'s spelling, a drive letter, `st_dev` alone or a timing probe. Unknown/ambiguous settings fail closed to full sealing. Require the Package inode and destination on that admitted mount; exclude nested or substituted mounts for which this cannot be established. Starting on another filesystem does not authorize `rename` by copy. Extending admission needs a separately reviewed mount contract and power-cut/replay evidence there. A green `MemFs` test cannot establish the host assumption.

## Which names get which barriers

Carry provenance only for the life of one stage. The engine knows whether the Package was obtained through the published-object path (including `present` on an old object), and which actual `Fs::hard_link` calls succeeded. In the private stage, keep `(filesystem,inode)` of those *source* files; check membership against the **final opened regular file** and check its exact sealed mode. A purported Package discovered in arbitrary caller-supplied input is not a sealed source. Reuse across processes relies on the existing store writer invariant, not just on inspecting a file that looks read-only. The Package name keeps the inode allocated until the build releases the store guard; GC cannot recycle its number in that interval. New bytes are always written to new inodes, never in place. Thus a later package replacing a path or an entire directory, a noarch remap, or an entry point overwriting a linked path cannot inherit a stale pathname decision. The set costs at most one in-memory identity per distinct successfully linked source and is discarded on success, loss or retry. No persisted inode index, no timestamps, no `st_nlink > 1` test, no size or hash equality as proof of a shared inode.

| Final occupant | File action before its parent is synced |
|---|---|
| Admitted, unchanged, same-inode Package link | Neither mode write nor file sync. A noarch **path move** can be this case if it is still a hard link. |
| Prefix replacement, text or binary; copy after refused link (including `EXDEV`); other copy or reflink | Private final bytes, normalize mode, `sync_file`. Same bytes or same mode do not waive it. |
| Generated `noarch: python` entry point or `conda-meta/gripsack-packages` | Private file; set exact final mode then `sync_file`. The record is data, **not** a commit marker. |
| Changed metadata, missing provenance, unsupported mount | No elision. Sync after the last change. Do not mutate a shared inode to give the prefix a different mode. |
| Symbolic link; new directory including an empty one | No file sync through the link. Validate target as today; persist its binding via its parent. For a directory, set mode and sync the directory itself, then its parent. |

## Barrier plan and crash cuts

Keep [`object::place` and D-0049](../spec/store.md) as they are. After resolving collisions, generating the record and validating links, hash the final tree as today. Complete the non-exempt file barriers. Set each **non-root** directory to `0555` and sync it once after its last binding/change, in postorder. Sync the staging root last, still `0700`: an ordinary user must be able to move it to another parent. At that point all contents, including every directory entry, are durable. Only then may `Sealed` cross into `publish_prefix`. For `F` final regular names, `H` eligible shared names and `D` directories including the root, the pre-rename seal costs **`F − H` file syncs and `D` directory syncs**. Publication has its own barriers. There is no new marker, journal or `syncfs`.

| Cut (kill, or power loss with unsynced changes lost selectively) | What recovery can find and do |
|---|---|
| During linking, rewriting, file syncs, directory syncs, or after the staged-root sync but before the rename | No new `store/P`. Any partial or complete stage is unreachable; exclusive store sweep may discard it and a miss rebuilds. Package bindings and their sealed bytes survive. No `pending`/`current` operation follows a failed seal. |
| `rename_noreplace(staging/X, store/P)` succeeded; before `sync_dir(store/)` | After kill the complete tree is visible; after power loss the store name can be absent or present. If present, **all contents** are durable; the root can still be `0700`. A cross-directory rename can leave a staging alias. Sweep compares inode identities and never recursively deletes a stage alias of a published object. A missing prefix is rebuilt. |
| After `sync_dir(store/)`; before/after setting prefix root `0555` but before its `sync_dir` | The name and contents survive. The root may need its existing `present` repair: set `0555`, sync root. Success of fresh publication requires that last barrier. On `AlreadyExists`, abandon the losing stage and use `present` on the winner; mere existence is not a new durability acknowledgement. |
| Published prefix, before a durable consumer | Complete, possibly unreferenced object. An ordinary `lock`/`sync` is **not** a generation switch. Nothing here writes `pending` or `current`. Keep the caller's store-parent barriers before making a durable reference, including on a hit/race. |
| Apply: after store roots are synced, before/after the staged generation is renamed and its parents synced, before `pending` | Old selection (or none); incomplete staged generation is disposable, a numbered one is complete. No new pointer. |
| Write and sync `pending.new` (old generation, or 0), rename to `pending`, sync state directory; only then rename `current.new` to `current` and sync state directory | Before the pending barrier: old selection, pending absent or whole. With pending durable but the pointer sync outstanding: old or new pointer, **both name complete generations** when present. With old pointer, recovery converges old to old; with new, old to new. On a first switch without `current`, preserve the existing phase rules: capture intent can name its complete target; plain numeric pending alone gives `E0509`, not authority to guess a target. |
| Pointer durable; converge in progress or clearing pending | `current` selects new. If `pending` survives, replay converge against observed destinations. Sync destination changes before unlinking `pending` and syncing the state directory. Only then settled, hooks/pruning as today. |

The prefix change stops **before the first rename**. No change to generation numbering, capture intent, `Launch.tla` or the `Lifecycle.tla` switch is needed. Moving a directory barrier past publication is a different proposal: reject it, do not adjust the model to allow a visible partial tree.

**Crash-explorer acceptance test.** In `gripsack-engine` start `MemFs` with a durably sealed Package, not a file whose writes merely happen to be visible. Exercise a small prefix with a linked executable, overwritten alias/private rewrite, generated record and nested empty directory; split fixtures so every pending-update subset fits the explorer. Include link failure/copy, a generated entry point winning a collision, unknown mount, and a losing publisher. Cut after each `Link`, `Mode`, `FileSync`, `DirSync`, `TreePublish` and root close under kill and power loss. Assert: a reachable prefix has every expected name/target, byte and mode (only the published root mode may need `present`); a loser or orphan sweep never damages the Package/winner; retry gives the same complete result. Inject file/dir sync errors and verify no prefix rename after failure of a prerequisite. In the fake, a hard link must be a second binding to **one inode**, a file barrier covers its bytes/mode, and a directory barrier covers entries and its own mode, not child data. Exercise the early-publish mutant with a missing nested entry and the skip-rewrite mutant with lost new bytes. Keep the existing deployment crash and race suites: no new recovery heuristic.

## Local prototype and measurements

**On this machine the real prefix lost 14,153 `fsync` calls, not 14,153 links.** Median `link` fell from **29.463 s** in the released 1.0.2 binary to **5.109 s** in the prototype. The same-compiler control was **26.097 s**. There are still 210 non-shared regular files, 1,654 directories including the root, 1,159 symlinks, two publication barriers, and work to walk, hash and validate the trees.

| Packages / fixture | `link` release (s) | `link` native control (s) | `link` prototype (s) | Whole-lock `fsync` calls: release → prototype | Successful `linkat`, both |
|---|---:|---:|---:|---:|---:|
| 4 / 11 payload files | 0.034 | 0.032 | 0.017 | 91 → 80 | 11 |
| 4 / 101 payload files | 0.165 | 0.165 | 0.020 | 271 → 170 | 101 |
| 4 / 1,001 payload files | 1.531 | 1.503 | 0.051 | 2,071 → 1,070 | 1,001 |
| 63 / 14,363 regular files | 29.463 | 26.097 | 5.109 | 16,037 → 1,884 | 14,153 |

- **Builds:** [released `core-v1.0.2`](https://github.com/gripsack-dev/gripsack/releases/tag/core-v1.0.2) musl `grip` (SHA-256 starts `52d4a4027159`); unmodified tag `b2512b9e` and local-only `survey/prefix-durability` (`8a972ab3` on that tag), separate native GNU `cargo build --release --locked --offline` builds, Rust 1.98.0. Use the native control to separate the policy change from build differences. The prototype tests the inode set and exact mode in the existing postorder hardening walk; it leaves the digest, directory, new-file and publication paths intact. It was run **only** on the measured mount; it is not the production mount-admission code or a proof-bearing implementation.
- **Runs:** non-root WSL2 Linux 6.18.58.1, `/dev/sdd` ext4 `data=ordered`, barriers enabled. Real pinned 1.0.2 helper, loopback HTTPS channel. Fresh private state at the same absolute path for each run (important for embedded prefixes), helper `/tmp` bound to ext4, no system page-cache drop. Per case: three untraced `grip --verbose lock` runs per binary in rotating order; `link` is the median of the reported phase, not whole wall time. Counts are from separate fourth runs of release and prototype, `strace --seccomp-bpf -f -c -w -e trace=fsync,linkat`, **whole command including its helper**, not elapsed times used in the medians.
- **Four-package fixture:** three libraries divide 10, 100 or 1,000 small files among them; `demo` depends on all three and adds `bin/demo`. The generated record adds one more regular file (12 / 102 / 1,002 in the finished prefix). Start with no packages or prefix. Release → prototype `unpack` medians were 0.074 → 0.072, 0.237 → 0.240 and **1.991 → 2.066 s**; lookup was about 0.052 s throughout. The remaining 1,070 flushes at the largest size include the newly extracted packages. Do not read the prefix saving as an unpack saving.
- **Real fixture:** same conda-forge Python closure as the earlier trace; fresh private copies (not hard links into the user's state) of all 63 sealed Package trees, filesystem flushed after setup, no prefix. Repodata reconstructed from the recorded solve; no archive downloads/unpack in the timed runs. Whole-lock wall medians: **29.572 / 26.188 / 5.195 s** (release/control/prototype). In every run, including traced runs, we checked lock bytes, prefix name and a sorted digest of the final paths, modes, bytes and symlink targets at the fixed prefix path, and counted shared regular files. All matched within each fixture. Real lock SHA-256: `0b458c6e320d07fcfac2e3f898fa317dd0fca35f8a61f24c320c9236b609feb9`. These comparisons test output, not power-loss recovery.

## Compatibility, alternatives and review request

No schema, format bump, helper protocol, lock byte, package digest, prefix digest or `conda-meta/gripsack-packages` change. Directories, modes and link targets on disk are the same. Existing valid stores and prefixes remain readable; neither an old prefix hit nor a downgrade triggers repair beyond today's root-mode recovery. Old binaries can read new prefixes. GC follows the same Package references and process/project/generation roots, never the ephemeral inode set. `doctor --store` retains the same Package-tree verification and the same limits for input-addressed prefixes; it gains neither a shortcut nor a new integrity claim.

Full sealing remains the reference and the fallback. Skipping every file sync loses newly written content; testing link count or timestamps cannot identify its durable producer. Syncing the entire filesystem couples prefix latency to unrelated writers and obscures the required order. Optimizing unpacking would require a different argument about **new** bytes. None is necessary to test this change.

**Ask the porter for counts, not package names or home paths:** regular files in the built prefix (including the record), how many are actually links to Package inodes versus rewrites/copies/generated files, and directory count. Ask for `findmnt -T` filesystem type and mount options of the **store and staging** (WSL ext4 VHD or Windows-backed mount?), version, prefix hit/miss and whether Package objects were already present. If practical, ask for three separate verbose `lookup`/`download`/`unpack`/`link` readings and an independent `strace -f -c -e trace=linkat,fsync` run with errors/counts. The possible saving tracks *eligible links times the local cost of the redundant barrier*, not the number of packages. We do not know how much of 120 s that is.

**Implementation order:** change the store/architecture specs, then prove the extracted decisions, then check the crash explorer and wire the disabled adapter and driver; run proof mutants, port conformance, crash cuts and real-binary compatibility/dedup/doctor/GC tests before qualification. No implementation in this PR, no release date, no dependency on accepting the [sparse-apply RFC](https://github.com/gripsack-dev/gripsack/pull/685).

## Decision log

2026-12-07 — Proposed for the Dec 9 review. Owner accepted the narrow same-inode rule, ext4 `data=ordered` with barriers as a host assumption, and fail-closed full sealing. Production admission stays off everywhere pending independent mount-rule review (#697) and a separate enablement PR. Proofs do not certify the mount or the storage device.
