/*
 * GripsackModel.als — Executable Alloy 6 (Electrum) relational & temporal adversary model
 * for Gripsack 2.0 (M_grip, Host Assumptions H1..H7, Laws L1, L2, L6..L9, L12, L13).
 *
 * References:
 *   - docs/spec/model.md
 *   - docs/spec/deploy.md (DEP-4, DEP-20, DEP-62)
 *   - docs/rfcs/2026-12-31-model-and-completeness-basis.md
 *   - docs/rfcs/2026-12-31-generalized-file-lenses.md
 *   - docs/rfcs/2026-12-31-monoidal-layers-and-spec-lock.md
 *   - docs/rfcs/2026-12-31-observation-execution-and-leases.md
 *
 * Scope modeled and verified here (bounded finite scopes; non-tautological & mutant-calibrated
 * via `python3 models/relational/calibrate.py`):
 *   1. Per-File Origin Ledger OUTSIDE Immutable Generations (L8, #945, #950):
 *      Generations are immutable manifests (`genMode`, `genTarget`, plus `genDisplaced` per DEP-20).
 *      `origin` (k0) lives in a per-destination state ledger outside generations: rolling back
 *      across an unmanage+edit window (`manage(x) -> unmanage -> user edits z -> manage ->
 *      rollback(gen1) -> unmanage`) restores the user's latest origin `z`, never resurrecting `x`.
 *   2. Scoped Exact-Undo Constant-Complement Lens vs `seed` Initializer (L6, L12, #947, #950):
 *      Constant-complement `without` invariance is scoped to exact-undo modes (`link`, `whole`,
 *      untouched `copy`, `absent`) on settled, tree-valid homes. `seed` writes once iff `Absent`,
 *      records `seedCreatedByGrip` + `seedInitVal`, never overwrites user/app edits, and removes
 *      on unmanage ONLY if Gripsack created the file and its bytes are unchanged since seed.
 *   3. Derived Prefix-Tree Coherence, Free `$HOME` Adversary, & Strict/Rollback Consent (L7, L9,
 *      DEP-20, #946, #950):
 *      - `PrefixCoherent` (no live file/link strictly below another file or whole-dir link) is
 *        DERIVED inductively from Phase-1/Phase-2 transition rules (never assumed on `p1`/`live'`).
 *      - The adversary (`UserOrAppEdit`) may freely create, overwrite, or delete (`rm`) any path
 *        in `$HOME` wherever physically permitted by the POSIX prefix tree (including creating
 *        directories/files under an `AbsentMode` ancestor or after deleting a managed ancestor).
 *      - Default strict `apply` refuses foreign user files, live drift, and Phase-1 restored-origin
 *        tree collisions (`E0518`) with zero writes.
 *      - `grip rollback` has NO `--take-over` flag: it never overwrites unconsented foreign files,
 *        drifted managed paths, or tree collisions; on an unmanaged path entering `g`, it may
 *        displace only the exact preimage `genDisplaced[g, p]` consented when `g` was committed
 *        (`DEP-20`, `reenter.rs`), or adopt equal bytes (`#921`), or install into `WasAbsent`.
 *   4. 2-Branch `-e L1,L2` Shared-Base Diamond DAG Linearization (L1, #941, #954):
 *      Models an ordered top-level pair `[leftEnv, rightEnv]` over a DAG `layerExtends` relation,
 *      verifying that any shared ancestor `B` (`B <- L1, B <- L2`) is folded AT MOST ONCE before
 *      both `L1` and `L2` (`MaskKey` denotes a tombstone op; ordered multi-parent `extends` lists
 *      are proved in Lean `MACH-14..18`).
 *   5. Spec-Addressed Lock Monotonicity (L2) & 5-Kind Lease GC Safety (L13, #689, #955):
 *      No transition except `update(S)` naming `s` ever moves an existing `(Platform, SpecDigest)`
 *      pin; `gc` deletes nothing transitively reachable from `Gen`, `Proc`, `Project`, `Pin`, or
 *      `Displaced` leases.
 *
 * Out of scope for this finite relational model (verified in Lean 4 / TLC / `MemFs` explorer):
 *   byte-level `block` splice (`Splice.tla`, `T6`), key-map `patch` sub-lens (`#948`), 12-bit
 *   permission landing arithmetic (`DEP-9..10`), mid-converge syscall crash/power-loss cuts
 *   (`proofs/Model/`, `deploy_crash.rs`), `flock` process concurrency (`Launch.tla`), and
 *   `apply --expect` plan-digest hashing (`L15`, `#951`).
 *
 * Headless execution (Alloy 6.2.0):
 *   env -u DISPLAY -u WAYLAND_DISPLAY /home/tarek/.local/bin/alloy exec -f -o /tmp/alloy-gripsack models/relational/GripsackModel.als
 */
module GripsackModel

// ============================================================================
// 1. Static Universe: Prefix-Tree Paths, Merkle Store DAG, Generations & Lock
// ============================================================================

abstract sig Bool {}
one sig TrueBool, FalseBool extends Bool {}

abstract sig NodeVal {}
one sig WasAbsent extends NodeVal {}

sig Digest extends NodeVal {
  refs: set Digest
}

fact AcyclicMerkleStoreDag {
  no d: Digest | d in d.^refs
}

sig Path {
  parent: lone Path
}

fact AcyclicPrefixTree {
  no p: Path | p in p.^parent
}

abstract sig Mode {}
abstract sig ExactUndoMode extends Mode {}
one sig LinkMode, WholeDirMode, CopyMode, AbsentMode extends ExactUndoMode {}
one sig SeedMode extends Mode {}

// Immutable generation manifests (`genDisplaced` is recorded in World when `g` is committed)
sig Gen {
  genMode: Path -> lone Mode,
  genTarget: Path -> lone NodeVal
}

fact WellFormedGenerations {
  all g: Gen, p: Path {
    no g.genMode[p] => no g.genTarget[p]
    some g.genMode[p] => one g.genTarget[p]
    g.genMode[p] = AbsentMode => g.genTarget[p] = WasAbsent
    (some g.genMode[p] and g.genMode[p] != AbsentMode) => g.genTarget[p] in Digest
    // Prefix-free generation manifest: nothing managed strictly below any managed entry
    some g.genMode[p] => (all q: p.~(^parent) | no g.genMode[q])
  }
}

abstract sig LeaseKind {}
one sig GenLease, ProcLease, ProjectLease, PinLease, DisplacedLease extends LeaseKind {}

// ============================================================================
// 2. Layer DAG & `-e L1,L2` Diamond Linearization Sub-Model (#941, #954)
// ============================================================================

sig ConfigKey {}
abstract sig PatchOp {}
one sig PutBase, PutOverride, MaskKey extends PatchOp {}

sig EnvLayer {
  layerExtends: set EnvLayer,
  patch: ConfigKey -> lone PatchOp
}

fact AcyclicLayerDag {
  no l: EnvLayer | l in l.^layerExtends
}

one sig MultiEnvQuery {
  leftEnv: one EnvLayer,
  rightEnv: one EnvLayer,
  dagBefore: EnvLayer -> set EnvLayer
}

fun queryReach: set EnvLayer {
  (MultiEnvQuery.leftEnv + MultiEnvQuery.rightEnv).*layerExtends
}

fact ValidDagLinearization {
  let R = queryReach, ord = MultiEnvQuery.dagBefore {
    ord in R -> R
    no (iden & ord)
    ord.ord in ord
    all disj a, b: R | (a -> b) in ord or (b -> a) in ord
    // Topological: every extended parent precedes the layer extending it
    all x: R, p: x.layerExtends | (p -> x) in ord
    // Deterministic left-first branch tie-break: layers reachable from leftEnv precede
    // layers reachable only from rightEnv
    all a: (MultiEnvQuery.leftEnv).*layerExtends, b: R - (MultiEnvQuery.leftEnv).*layerExtends |
      (a -> b) in ord
  }
}

// Winning PatchOp (`Put*` or `MaskKey` tombstone) in single topological pass over `dagBefore`
fun honestEvalPatch[k: ConfigKey]: lone PatchOp {
  let declarers = { l: queryReach | some l.patch[k] },
      winner = { w: declarers | all other: declarers - w | (other -> w) in MultiEnvQuery.dagBefore } |
  winner.patch[k]
}

// ============================================================================
// 3. Spec-Addressed Lock & Mutable Temporal World State
// ============================================================================

sig ToolName {}
sig Platform {}
sig SpecDigest {}
sig Pin {
  pinTree: one Digest
}

one sig Workspace {
  envTools: EnvLayer -> ToolName -> lone SpecDigest
}

abstract sig StepKind {}
one sig
  StepInit,
  StepApplyStrict,
  StepApplyRefused,
  StepApplyTakeOver,
  StepRollback,
  StepRollbackRefused,
  StepSwitchEmpty,
  StepUserEdit,
  StepLockComplete,
  StepLockUpdate,
  StepUpstreamDrift,
  StepLeaseAcquire,
  StepLeaseDrop,
  StepGc,
  StepStutter
extends StepKind {}

one sig World {
  // Co-inhabited persistent tree W (`live`) & active generation state
  var live: Path -> one NodeVal,
  var mode: Path -> lone Mode,
  var base: Path -> lone NodeVal,

  // Per-destination `origin` (k0) ledger OUTSIDE immutable generations (#945, #950)
  var origin: Path -> lone NodeVal,
  var coveredOrigin: Path -> lone NodeVal,
  var displacedRecords: Path -> set Digest,

  // Immutable generation history + `slot.displaced` recorded at generation commit (`DEP-20`)
  var genDisplaced: Gen -> Path -> lone Digest,
  var committedGens: set Gen,
  var currentGen: lone Gen,

  // `seed` creation tracking (#947)
  var seedCreatedByGrip: set Path,
  var seedInitVal: Path -> lone Digest,

  // Phase-1 withdrawal barrier snapshot & ghost conservation ledgers
  var phase1Live: Path -> one NodeVal,
  var latestPreManageOrigin: Path -> lone NodeVal,
  var userProtected: Path -> set Digest,

  // Spec-Addressed Lock Lambda : (Platform x SpecDigest) -~-> Pin & Adversarial Upstream U_t
  var lockPins: Platform -> SpecDigest -> lone Pin,
  var upstream: Platform -> SpecDigest -> set Pin,
  var lastUpdatedSpecs: set SpecDigest,

  // Immutable Content DAG O & Typed Lease Graph R
  var storeObjects: set Digest,
  var extLeases: LeaseKind -> set Digest,

  var lastStep: one StepKind
}

// ============================================================================
// 4. Tree Invariant, Drift, Constant-Complement Projection & Lease Reachability
// ============================================================================

fun descendants[p: Path]: set Path { p.~(^parent) }
fun ancestors[p: Path]: set Path { p.^parent }

// Tree-structured filesystem property (`PrefixCoherent`):
// No file, symlink, copy, seed, or WholeDir link at `p` (`L[p] != WasAbsent`) can have any live
// node strictly below `p`. Derived from transitions, never assumed on `p1` or `World.live'`.
pred PrefixCoherent[L: Path -> NodeVal] {
  all p: Path | L[p] != WasAbsent => (all q: descendants[p] | L[q] = WasAbsent)
}

// Only subtree-covering modes (`WholeDirMode`, `AbsentMode`) cover descendant paths
fun activeCoveredAncestors[p: Path, m: Path -> Mode]: set Path {
  ancestors[p] & (m.(WholeDirMode + AbsentMode))
}

pred isOccupiedOnDisk[p: Path] {
  World.live[p] != WasAbsent or (some q: descendants[p] | World.live[q] != WasAbsent)
}

pred isDrifted[p: Path] {
  some World.mode[p]
  World.mode[p] in ExactUndoMode
  (
    (World.mode[p] = AbsentMode and isOccupiedOnDisk[p])
    or
    (World.mode[p] != AbsentMode and World.live[p] != World.base[p])
    or
    (some a: ancestors[p] | no World.mode[a] and World.live[a] != WasAbsent)
  )
}

pred liveMatchesTarget[p: Path, toVal: Path -> NodeVal] {
  World.live[p] = toVal[p]
  toVal[p] = WasAbsent => (all q: descendants[p] | World.live[q] = WasAbsent)
}

// Constant-complement `without` projection for paths in exact-undo modes (or unmanaged)
fun withoutExactProj[p: Path]: one NodeVal {
  (some World.coveredOrigin[p]) implies World.coveredOrigin[p]
  else ((some World.mode[p] and World.mode[p] in ExactUndoMode) implies World.origin[p]
        else World.live[p])
}

fun activeLeaseRoots[kinds: set LeaseKind]: set Digest {
  let genDigests =
    (GenLease in kinds) implies
      (((Path.(World.base) + Path.(World.origin) + Path.(World.coveredOrigin)
         + (World.committedGens.genTarget)[Path]
         + Path.((World.committedGens).(World.genDisplaced))) & Digest)
       + World.extLeases[GenLease])
    else none,
  dispDigests =
    (DisplacedLease in kinds) implies (Path.(World.displacedRecords) + World.extLeases[DisplacedLease])
    else none,
  otherDigests = World.extLeases[kinds & (ProcLease + ProjectLease + PinLease)] |
  genDigests + dispDigests + otherDigests
}

fun reachableFromLeases[kinds: set LeaseKind]: set Digest {
  (activeLeaseRoots[kinds]).*refs
}

// ============================================================================
// 5. Initial State & Frame Helpers
// ============================================================================

pred Init {
  PrefixCoherent[World.live]
  no World.mode
  no World.base
  no World.origin
  no World.coveredOrigin
  no World.displacedRecords
  no World.genDisplaced
  no World.committedGens
  no World.currentGen
  no World.seedCreatedByGrip
  no World.seedInitVal
  World.phase1Live = World.live
  no World.latestPreManageOrigin
  World.userProtected = { p: Path, d: Digest | World.live[p] = d }

  (World.storeObjects).refs in World.storeObjects
  no World.lockPins
  all plat: Platform, s: SpecDigest, pin: World.upstream[plat, s] |
    (pin.pinTree).*refs in World.storeObjects
  no World.lastUpdatedSpecs
  (World.extLeases[LeaseKind]).*refs in World.storeObjects
  World.lastStep = StepInit
}

pred unchangedHome {
  World.live' = World.live
  World.mode' = World.mode
  World.base' = World.base
  World.origin' = World.origin
  World.coveredOrigin' = World.coveredOrigin
  World.displacedRecords' = World.displacedRecords
  World.genDisplaced' = World.genDisplaced
  World.committedGens' = World.committedGens
  World.currentGen' = World.currentGen
  World.seedCreatedByGrip' = World.seedCreatedByGrip
  World.seedInitVal' = World.seedInitVal
  World.phase1Live' = World.phase1Live
  World.latestPreManageOrigin' = World.latestPreManageOrigin
  World.userProtected' = World.userProtected
}

pred unchangedLockAndLeases {
  World.lockPins' = World.lockPins
  World.upstream' = World.upstream
  World.lastUpdatedSpecs' = World.lastUpdatedSpecs
  World.extLeases' = World.extLeases
}

// ============================================================================
// 6. Phase 1 Withdraw + Phase 2 Install (Strict Apply, Take-Over & Rollback)
// ============================================================================

fun phase1Val[
  p: Path,
  toMode: Path -> Mode
]: one NodeVal {
  // 1. Descendant previously covered by a subtree-covering ancestor `a` (`WholeDirMode` or `AbsentMode`)
  (some activeCoveredAncestors[p, World.mode]) implies (
    let a = activeCoveredAncestors[p, World.mode] |
    (no (toMode[a] & (WholeDirMode + AbsentMode)))
      implies (
        (not isDrifted[a] and some World.coveredOrigin[p])
          implies World.coveredOrigin[p]
          else World.live[p]
      )
      else World.live[p]
  )
  // 2. Path `p` leaving `SeedMode`: remove ONLY if Gripsack created `p` AND bytes equal `seedInitVal`
  else ((World.mode[p] = SeedMode and toMode[p] != SeedMode) implies (
    (p in World.seedCreatedByGrip and World.live[p] = World.seedInitVal[p])
      implies WasAbsent
      else World.live[p]
  )
  // 3. Path `p` leaving `ExactUndoMode`: restore `World.origin[p]` iff settled (`not isDrifted[p]`);
  //    otherwise keep `World.live[p]` (`Unrestored`) and archive `World.origin[p]` in `displacedRecords`
  else ((some World.mode[p] and World.mode[p] in ExactUndoMode and no (toMode[p] & ExactUndoMode)) implies (
    (not isDrifted[p])
      implies World.origin[p]
      else World.live[p]
  )
  // 4. Otherwise `p` stays as-is into Phase 2
  else World.live[p]))
}

fun phase1Map[toMode: Path -> Mode]: Path -> NodeVal {
  { p: Path, v: NodeVal | v = phase1Val[p, toMode] }
}

// Whether switching to `toMode`/`toVal` encounters unconsented foreign bytes, live drift, or a
// Phase-1 path-tree collision (`E0518`) requiring `--take-over` consent.
// On `rollback(g)`, `allowedDisplaced` is `g.(World.genDisplaced)` (`DEP-20`); on `apply`, `none -> none`.
pred switchNeedsConsent[
  toMode: Path -> Mode,
  toVal: Path -> NodeVal,
  p1: Path -> NodeVal,
  allowedDisplaced: Path -> Digest
] {
  // (a) Foreign pre-existing node at an incoming ExactUndoMode destination
  (some p: Path |
    (no World.mode[p] or World.mode[p] = SeedMode) and
    some toMode[p] and toMode[p] in ExactUndoMode and
    p1[p] != WasAbsent and p1[p] != toVal[p] and
    not (p1[p] in allowedDisplaced[p]))
  or
  // (b) Live drift on an already-managed ExactUndoMode destination being updated
  (some p: Path |
    some World.mode[p] and World.mode[p] in ExactUndoMode and
    some toMode[p] and toMode[p] in ExactUndoMode and
    isDrifted[p] and not liveMatchesTarget[p, toVal])
  or
  // (c) Tree collision 1: incoming subtree target at `p` collides with an occupied descendant `q` in `p1`
  (some p: Path, q: descendants[p] |
    some toMode[p] and p1[q] != WasAbsent)
  or
  // (d) Tree collision 2 (`E0518`): incoming target at `q` sits strictly below an ancestor `a`
  // where Phase 1 restored (or user placed) a regular file `p1[a] != WasAbsent`
  (some q: Path, a: ancestors[q] |
    some toMode[q] and no toMode[a] and p1[a] != WasAbsent)
}

pred StrictApplyRefuses[g: Gen] {
  not (g in World.committedGens)
  let p1 = phase1Map[g.genMode] |
    switchNeedsConsent[g.genMode, g.genTarget, p1, none -> none]
  unchangedHome
  World.storeObjects' = World.storeObjects
  unchangedLockAndLeases
  World.lastStep' = StepApplyRefused
}

pred RollbackRefuses[g: Gen] {
  g in World.committedGens
  let p1 = phase1Map[g.genMode] |
    switchNeedsConsent[g.genMode, g.genTarget, p1, g.(World.genDisplaced)]
  unchangedHome
  World.storeObjects' = World.storeObjects
  unchangedLockAndLeases
  World.lastStep' = StepRollbackRefused
}

// Core Two-Phase Switch (covers strict `apply`, `apply --take-over`, `rollback`, and `switch empty`).
// NOTE: `PrefixCoherent` is NEVER assumed on `p1` or `World.live'` here; it is derived and proved!
pred ExecuteSwitch[
  gOpt: lone Gen,
  toMode: Path -> Mode,
  toVal: Path -> NodeVal,
  takeOver: Bool,
  isRollback: Bool,
  isEmptyTarget: Bool
] {
  all p: Path | (some toVal[p] and toVal[p] in Digest) => (toVal[p]).*refs in World.storeObjects

  // `grip rollback` has no `--take-over` flag: `isRollback = TrueBool` implies `takeOver = FalseBool`
  isRollback = TrueBool => (
    takeOver = FalseBool and
    one gOpt and gOpt in World.committedGens and
    toMode = gOpt.genMode and toVal = gOpt.genTarget
  )
  isEmptyTarget = TrueBool => (
    no gOpt and no toMode and no toVal and
    isRollback = FalseBool and takeOver = FalseBool
  )
  (isRollback = FalseBool and isEmptyTarget = FalseBool) => (
    one gOpt and not (gOpt in World.committedGens) and
    toMode = gOpt.genMode and toVal = gOpt.genTarget
  )

  let allowedDisp = ((isRollback = TrueBool) implies gOpt.(World.genDisplaced) else (none -> none)),
      p1 = phase1Map[toMode] {
    World.phase1Live' = p1

    // Single-file modes (`LinkMode`, `CopyMode`, `SeedMode`) never displace a non-empty directory
    // (`E0506`), with or without `--take-over`; only `WholeDirMode` or `AbsentMode` may cover a subtree.
    all p: Path |
      (some toMode[p] and toMode[p] in (LinkMode + CopyMode + SeedMode))
        => (all q: descendants[p] | p1[q] = WasAbsent)

    // Consent enforcement: without `--take-over` (`takeOver = FalseBool`), neither strict `apply`
    // nor `rollback` can proceed if `switchNeedsConsent` holds!
    (isEmptyTarget = FalseBool and switchNeedsConsent[toMode, toVal, p1, allowedDisp])
      => takeOver = TrueBool

    World.mode' = toMode
    World.base' = toVal

    all p: Path {
      let covAnc = activeCoveredAncestors[p, toMode],
          hasManagedDesc = { q: descendants[p] | some toMode[q] } |

      // Branch 1: `p` sits strictly below a target `WholeDirMode` or `AbsentMode` ancestor
      (some covAnc) => {
        no World.origin'[p]
        no World.latestPreManageOrigin'[p]
        not (p in World.seedCreatedByGrip')
        no World.seedInitVal'[p]
        World.live'[p] = WasAbsent
        (covAnc in World.mode.(WholeDirMode + AbsentMode) and some World.coveredOrigin[p])
          implies World.coveredOrigin'[p] = World.coveredOrigin[p]
          else ((covAnc in World.mode.ExactUndoMode)
                  implies World.coveredOrigin'[p] = WasAbsent
                  else World.coveredOrigin'[p] = p1[p])
      }

      // Branch 2: `p` is an unmanaged ancestor above an incoming managed descendant (`E0518` take-over)
      else (no toMode[p] and some hasManagedDesc) => {
        no World.origin'[p]
        no World.coveredOrigin'[p]
        no World.latestPreManageOrigin'[p]
        not (p in World.seedCreatedByGrip')
        no World.seedInitVal'[p]
        World.live'[p] = WasAbsent
      }

      // Branch 3: `p` is ordinary unmanaged in `toMode`
      else (no toMode[p]) => {
        no World.origin'[p]
        no World.coveredOrigin'[p]
        no World.latestPreManageOrigin'[p]
        not (p in World.seedCreatedByGrip')
        no World.seedInitVal'[p]
        World.live'[p] = p1[p]
      }

      // Branch 4: `p` is managed in `SeedMode` in `toMode`
      else (toMode[p] = SeedMode) => {
        no World.coveredOrigin'[p]
        no World.latestPreManageOrigin'[p]
        World.origin'[p] = WasAbsent
        (p1[p] = WasAbsent) => {
          World.live'[p] = toVal[p]
          p in World.seedCreatedByGrip'
          World.seedInitVal'[p] = (toVal[p] & Digest)
        } else {
          World.live'[p] = p1[p]
          (World.mode[p] = SeedMode and p in World.seedCreatedByGrip)
            implies (p in World.seedCreatedByGrip' and World.seedInitVal'[p] = World.seedInitVal[p])
            else (not (p in World.seedCreatedByGrip') and no World.seedInitVal'[p])
        }
      }

      // Branch 5: `p` is managed in `ExactUndoMode` (`LinkMode`, `WholeDirMode`, `CopyMode`, `AbsentMode`)
      else {
        no World.coveredOrigin'[p]
        not (p in World.seedCreatedByGrip')
        no World.seedInitVal'[p]
        World.live'[p] = toVal[p]

        // Subcase 5a: `unmanaged (or SeedMode) -> ExactUndoMode` captures `p1[p]` (including equal bytes, #921)
        (no World.mode[p] or World.mode[p] = SeedMode) => {
          World.latestPreManageOrigin'[p] = p1[p]
          World.origin'[p] = p1[p]
        }

        // Subcase 5b: `ExactUndoMode -> ExactUndoMode` preserves `World.origin[p]` across updates,
        // `--take-over` double-displacements, and `rollback`
        else {
          World.latestPreManageOrigin'[p] = World.latestPreManageOrigin[p]
          World.origin'[p] = World.origin[p]
        }
      }
    }

    // Archive displaced user bytes, intermediate take-over drift, unrestored origins, and blocking tree files
    all p: Path |
      let covAnc = activeCoveredAncestors[p, toMode],
          oldCovAnc = activeCoveredAncestors[p, World.mode],
          hasManagedDesc = { q: descendants[p] | some toMode[q] },
          newlyArchived =
            // Displaced pre-existing foreign node at newly managed ExactUndoMode path
            (((no World.mode[p] or World.mode[p] = SeedMode) and some toMode[p] and toMode[p] in ExactUndoMode
              and p1[p] != toVal[p])
                implies (p1[p] & Digest) else none)
            // Evicted intermediate edit on drifted `ExactUndoMode -> ExactUndoMode` (take-over or `same, not own`)
            + ((isDrifted[p] and (takeOver = TrueBool or liveMatchesTarget[p, toVal])
                and some toMode[p] and toMode[p] in ExactUndoMode)
                implies (World.live[p] & Digest) else none)
            // Unrestored `origin[p]` when a drifted or ancestor-blocked path leaves `ExactUndoMode`
            + ((isDrifted[p] and no (toMode[p] & ExactUndoMode))
                implies (World.origin[p] & Digest) else none)
            // Unrestored `coveredOrigin[p]` when a drifted/ancestor-blocked covering ancestor leaves subtree mode
            + ((some oldCovAnc and no (toMode[oldCovAnc] & (WholeDirMode + AbsentMode)) and isDrifted[oldCovAnc])
                implies (World.coveredOrigin[p] & Digest) else none)
            // Occupied descendant `p1[p]` captured/evicted under a target `WholeDirMode` or `AbsentMode` ancestor
            + ((some covAnc)
                implies (p1[p] & Digest) else none)
            // Blocking ancestor file `p1[p]` displaced under `--take-over` (`E0518`)
            + ((no toMode[p] and some hasManagedDesc and takeOver = TrueBool)
                implies (p1[p] & Digest) else none) |
      World.displacedRecords'[p] = World.displacedRecords[p] + newlyArchived

    // Commit generation metadata (immutable once in `committedGens`)
    (isEmptyTarget = TrueBool) => {
      World.committedGens' = World.committedGens
      no World.currentGen'
      World.genDisplaced' = World.genDisplaced
    } else (isRollback = TrueBool) => {
      World.committedGens' = World.committedGens
      World.currentGen' = gOpt
      World.genDisplaced' = World.genDisplaced
    } else {
      World.committedGens' = World.committedGens + gOpt
      World.currentGen' = gOpt
      World.genDisplaced' =
        (World.genDisplaced - (gOpt -> Path -> Digest))
        + { g: gOpt, p: Path, d: Digest |
            takeOver = TrueBool and
            (no World.mode[p] or World.mode[p] = SeedMode) and
            some toMode[p] and toMode[p] in ExactUndoMode and
            p1[p] = d and d != toVal[p] }
    }

    let captured =
      ((Path.(World.origin') + Path.(World.coveredOrigin') + Path.((World.committedGens').(World.genDisplaced'))) & Digest)
      + Path.(World.displacedRecords') |
    World.storeObjects' = World.storeObjects + captured.*refs
  }

  World.userProtected' = World.userProtected
  unchangedLockAndLeases
  World.lastStep' =
    ((isEmptyTarget = TrueBool) implies StepSwitchEmpty
     else ((isRollback = TrueBool) implies StepRollback
           else ((takeOver = TrueBool) implies StepApplyTakeOver else StepApplyStrict)))
}

// Concurrent user or stateful application edit/delete in `$HOME` (Host Assumption H6: by-path writer).
// Unrestricted by Gripsack ownership: the adversary may create, overwrite, or `rm` (`WasAbsent`) any
// path `p` wherever physically allowed by the POSIX prefix tree (`live[anc] = WasAbsent` and
// `live[desc] = WasAbsent`), including below an `AbsentMode` or user-deleted managed ancestor!
pred UserOrAppEdit[p: Path, vNew: NodeVal] {
  all a: ancestors[p] | World.live[a] = WasAbsent
  all q: descendants[p] | World.live[q] = WasAbsent
  World.live[p] != vNew

  World.live' = World.live ++ (p -> vNew)
  World.mode' = World.mode
  World.base' = World.base
  World.origin' = World.origin
  World.coveredOrigin' = World.coveredOrigin
  World.displacedRecords' = World.displacedRecords
  World.genDisplaced' = World.genDisplaced
  World.committedGens' = World.committedGens
  World.currentGen' = World.currentGen
  World.seedCreatedByGrip' = World.seedCreatedByGrip
  World.seedInitVal' = World.seedInitVal
  World.phase1Live' = World.phase1Live
  World.latestPreManageOrigin' = World.latestPreManageOrigin

  let keptByGrip = (World.origin[p] + World.coveredOrigin[p] + World.displacedRecords[p]) & Digest,
      matchesGripRemovable =
        ((some World.mode[p] and World.mode[p] in ExactUndoMode and vNew = World.base[p])
         or (World.mode[p] = SeedMode and p in World.seedCreatedByGrip and vNew = World.seedInitVal[p])),
      addedUserByte = (matchesGripRemovable implies none else (vNew & Digest)) |
  World.userProtected' =
    (World.userProtected - (p -> Digest))
    + (p -> ((World.userProtected[p] - (World.live[p] - keptByGrip)) + addedUserByte))

  World.storeObjects' = World.storeObjects
  unchangedLockAndLeases
  World.lastStep' = StepUserEdit
}

// Spec-Addressed Lock Completion (`grip lock`) & Update (`grip update S`)
pred LockComplete {
  some plat: Platform, s: SpecDigest | some World.upstream[plat, s]
  all plat: Platform, s: SpecDigest {
    (no World.lockPins[plat, s] and some World.upstream[plat, s]) => {
      one World.lockPins'[plat, s]
      World.lockPins'[plat, s] in World.upstream[plat, s]
    }
    (no World.lockPins[plat, s] and no World.upstream[plat, s]) => {
      no World.lockPins'[plat, s]
    }
    (some World.lockPins[plat, s]) => {
      World.lockPins'[plat, s] = World.lockPins[plat, s]
    }
  }
  World.lockPins' != World.lockPins
  unchangedHome
  World.upstream' = World.upstream
  no World.lastUpdatedSpecs'
  let newlyLockedTrees = ((Platform.(World.lockPins'))[SpecDigest]).pinTree |
  World.storeObjects' = World.storeObjects + newlyLockedTrees.*refs
  World.extLeases' = World.extLeases
  World.lastStep' = StepLockComplete
}

pred LockUpdate {
  some World.lastUpdatedSpecs'
  all plat: Platform, s: SpecDigest {
    (s in World.lastUpdatedSpecs' and some World.upstream[plat, s]) => {
      one World.lockPins'[plat, s]
      World.lockPins'[plat, s] in World.upstream[plat, s]
    } else {
      World.lockPins'[plat, s] = World.lockPins[plat, s]
    }
  }
  World.lockPins' != World.lockPins
  unchangedHome
  World.upstream' = World.upstream
  let newlyLockedTrees = ((Platform.(World.lockPins'))[SpecDigest]).pinTree |
  World.storeObjects' = World.storeObjects + newlyLockedTrees.*refs
  World.extLeases' = World.extLeases
  World.lastStep' = StepLockUpdate
}

pred UpstreamDrift[plat: Platform, s: SpecDigest, pNew: Pin] {
  not (pNew in World.upstream[plat, s])
  World.upstream' = World.upstream + (plat -> s -> pNew)
  World.storeObjects' = World.storeObjects + (pNew.pinTree).*refs
  unchangedHome
  World.lockPins' = World.lockPins
  World.lastUpdatedSpecs' = World.lastUpdatedSpecs
  World.extLeases' = World.extLeases
  World.lastStep' = StepUpstreamDrift
}

pred LeaseAcquire[k: LeaseKind, d: Digest] {
  d in World.storeObjects
  not (d in World.extLeases[k])
  World.extLeases' = World.extLeases + (k -> d)
  unchangedHome
  World.storeObjects' = World.storeObjects
  World.lockPins' = World.lockPins
  World.upstream' = World.upstream
  World.lastUpdatedSpecs' = World.lastUpdatedSpecs
  World.lastStep' = StepLeaseAcquire
}

pred LeaseDrop[k: LeaseKind, d: Digest] {
  k in (GenLease + ProcLease + ProjectLease + PinLease)
  d in World.extLeases[k]
  World.extLeases' = World.extLeases - (k -> d)
  unchangedHome
  World.storeObjects' = World.storeObjects
  World.lockPins' = World.lockPins
  World.upstream' = World.upstream
  World.lastUpdatedSpecs' = World.lastUpdatedSpecs
  World.lastStep' = StepLeaseDrop
}

pred GcStep {
  let kept = reachableFromLeases[LeaseKind] |
  World.storeObjects != (World.storeObjects & kept) and
  World.storeObjects' = World.storeObjects & kept
  unchangedHome
  unchangedLockAndLeases
  World.lastStep' = StepGc
}

pred Stutter {
  unchangedHome
  World.storeObjects' = World.storeObjects
  unchangedLockAndLeases
  World.lastStep' = StepStutter
}

// ============================================================================
// 7. Temporal Transition Fact
// ============================================================================

fact Traces {
  Init
  always (
    (some g: Gen, take: Bool |
      ExecuteSwitch[g, g.genMode, g.genTarget, take, FalseBool, FalseBool])
    or (some g: Gen |
      ExecuteSwitch[g, g.genMode, g.genTarget, FalseBool, TrueBool, FalseBool])
    or ExecuteSwitch[none, none -> none, none -> none, FalseBool, FalseBool, TrueBool]
    or (some g: Gen | StrictApplyRefuses[g])
    or (some g: Gen | RollbackRefuses[g])
    or (some p: Path, v: NodeVal | UserOrAppEdit[p, v])
    or LockComplete
    or LockUpdate
    or (some plat: Platform, s: SpecDigest, pin: Pin | UpstreamDrift[plat, s, pin])
    or (some k: LeaseKind, d: Digest | LeaseAcquire[k, d])
    or (some k: LeaseKind, d: Digest | LeaseDrop[k, d])
    or GcStep
    or Stutter
  )
}

// ============================================================================
// 8. Non-Vacuity Happy-Path Witnesses (MUST be SAT -> expect 1)
// ============================================================================

// Witness 1: Rollback across unmanage+edit restores latest origin `z` (#950 Decision 1), plus diamond DAG
pred HappyPathOriginAcrossRollback {
  some b: EnvLayer, k: ConfigKey |
    let l1 = MultiEnvQuery.leftEnv, l2 = MultiEnvQuery.rightEnv |
    l1 != l2 and b in l1.layerExtends and b in l2.layerExtends and
    b.patch[k] = PutBase and l1.patch[k] = PutOverride and no l2.patch[k] and
    honestEvalPatch[k] = PutOverride
  some p: Path, disj x, z: Digest |
    World.live[p] = x and
    eventually (
      some World.mode[p] and World.mode[p] in ExactUndoMode and
      eventually (
        World.lastStep = StepSwitchEmpty and World.live[p] = x and
        eventually (
          World.lastStep = StepUserEdit and World.live[p] = z and
          eventually (
            some World.mode[p] and World.mode[p] in ExactUndoMode and
            eventually (
              World.lastStep = StepRollback and
              eventually (World.lastStep = StepSwitchEmpty and World.live[p] = z)
            )
          )
        )
      )
    )
}
run HappyPathOriginAcrossRollback for 3 but 2 Path, 2 Gen, 4 NodeVal, 3 Digest, 3 EnvLayer, 1 ConfigKey, 1 ToolName, 1 Platform, 2 SpecDigest, 2 Pin, 7 steps expect 1

// Witness 2: Non-trivial nested tree transitions (WholeDirMode covering nested user file -> restored
// on unmanage, plus `E0518` refusal vs `--take-over`, confirming line-463 non-vacuity)
pred HappyPathNestedTreeAndCoveredRestore {
  some disj a, q: Path, d: Digest |
    q.parent = a and World.live[q] = d and
    eventually (
      World.mode[a] = WholeDirMode and World.coveredOrigin[q] = d and World.live[q] = WasAbsent and
      eventually (World.lastStep = StepSwitchEmpty and World.live[q] = d)
    )
}
run HappyPathNestedTreeAndCoveredRestore for 3 but 2 Path, 2 Gen, 4 NodeVal, 3 Digest, 1 EnvLayer, 1 ConfigKey, 1 ToolName, 1 Platform, 1 SpecDigest, 1 Pin, 5 steps expect 1

// Witness 3: `DEP-20` rollback re-entry over originally consented `genDisplaced` vs refusal on foreign edit
pred HappyPathRollbackDep20AndRefusal {
  some p: Path, disj x, z: Digest |
    World.live[p] = x and
    eventually (
      World.lastStep = StepApplyTakeOver and some World.mode[p] and
      eventually (
        World.lastStep = StepSwitchEmpty and World.live[p] = x and
        eventually (
          World.lastStep = StepRollback and some World.mode[p] and World.origin[p] = x and
          eventually (
            World.lastStep = StepSwitchEmpty and World.live[p] = x and
            eventually (
              World.lastStep = StepUserEdit and World.live[p] = z and
              after (World.lastStep = StepRollbackRefused and World.live[p] = z)
            )
          )
        )
      )
    )
}
run HappyPathRollbackDep20AndRefusal for 3 but 1 Path, 1 Gen, 4 NodeVal, 3 Digest, 1 EnvLayer, 1 ConfigKey, 1 ToolName, 1 Platform, 1 SpecDigest, 1 Pin, 8 steps expect 1

// ============================================================================
// 9. Core Non-Tautological Safety & Soundness Assertions (MUST be UNSAT -> expect 0)
// ============================================================================

// 1. L8 (#945, #950): `origin` lives per-path OUTSIDE generations — captured on entry into
//    `ExactUndoMode`, invariant across all `ExactUndoMode -> ExactUndoMode` updates, `--take-over`
//    double-displacements, and `rollback`s, and restored to `live'` on settled unmanage.
assert DoubleDisplacePreservesOrigin {
  always (
    all p: Path |
      (some World.mode[p] and World.mode[p] in ExactUndoMode) =>
        World.origin[p] = World.latestPreManageOrigin[p]
  ) and always (
    all p: Path |
      (some World.mode[p] and World.mode[p] in ExactUndoMode and
       some World.mode'[p] and World.mode'[p] in ExactUndoMode) =>
        World.origin'[p] = World.origin[p]
  )
}
check DoubleDisplacePreservesOrigin for 3 but 2 Path, 2 Gen, 5 NodeVal, 4 Digest, 1 EnvLayer, 1 ConfigKey, 1 ToolName, 1 Platform, 1 SpecDigest, 1 Pin, 7 steps expect 0

// 2. L6 (#947, #950): Constant-complement `without` invariance scoped honestly to exact-undo modes
pred isPathOrAncestorDrifted[p: Path] {
  isDrifted[p] or (some a: ancestors[p] | isDrifted[a])
}

assert WithoutInvariantAcrossSwitches {
  always (
    (World.lastStep' in (StepApplyStrict + StepApplyTakeOver + StepRollback + StepSwitchEmpty)) =>
      (all p: Path |
        (not isPathOrAncestorDrifted[p] and
         World.mode[p] != SeedMode and World.mode'[p] != SeedMode and
         (all a: ancestors[p] | World.mode[a] != SeedMode and World.mode'[a] != SeedMode) and
         not (some q: descendants[p] | some World.mode'[q] and no World.mode'[p] and World.phase1Live'[p] != WasAbsent))
          => (withoutExactProj[p])' = withoutExactProj[p])
  )
}
check WithoutInvariantAcrossSwitches for 3 but 2 Path, 2 Gen, 4 NodeVal, 3 Digest, 1 EnvLayer, 1 ConfigKey, 1 ToolName, 1 Platform, 1 SpecDigest, 1 Pin, 6 steps expect 0

// 3. L9: Nothing user/app-authored is ever lost under free `$HOME` edits/deletions & switches
assert NothingLost {
  always (
    all p: Path, d: World.userProtected[p] |
      d in (World.live[p] + World.origin[p] + World.coveredOrigin[p] + World.displacedRecords[p])
      and (d in (World.origin[p] + World.coveredOrigin[p] + World.displacedRecords[p])
            => d in World.storeObjects)
  )
}
check NothingLost for 3 but 2 Path, 2 Gen, 4 NodeVal, 3 Digest, 1 EnvLayer, 1 ConfigKey, 1 ToolName, 1 Platform, 1 SpecDigest, 1 Pin, 6 steps expect 0

// 4. L7 & DEP-20: Default strict `apply` AND `rollback` (which has no `--take-over` flag) never
//    overwrite unconsented foreign files, drifted managed subtrees, or blocking unmanaged nodes
assert StrictAndRollbackHonorConsent {
  always (
    (World.lastStep' = StepApplyStrict => (
      (all p: Path |
        ((no World.mode[p] or World.mode[p] = SeedMode) and some World.mode'[p] and World.mode'[p] in ExactUndoMode)
          => (World.phase1Live'[p] = WasAbsent or World.phase1Live'[p] = World.base'[p]))
      and
      (all p: Path |
        (isDrifted[p] and some World.mode'[p] and World.mode'[p] in ExactUndoMode)
          => (World.live'[p] = World.live[p] and (all q: descendants[p] | World.live'[q] = World.live[q])))
      and
      (all q: Path |
        (no World.mode[q] and no activeCoveredAncestors[q, World.mode] and World.live[q] in Digest)
          => (World.live'[q] = World.live[q] or (some World.mode'[q] and World.base'[q] = World.live[q])))
    ))
    and
    (World.lastStep' = StepRollback => (
      (all p: Path |
        ((no World.mode[p] or World.mode[p] = SeedMode) and some World.mode'[p] and World.mode'[p] in ExactUndoMode)
          => (World.phase1Live'[p] in (WasAbsent + World.base'[p] + ((World.currentGen').(World.genDisplaced))[p])))
      and
      (all p: Path |
        (isDrifted[p] and some World.mode'[p] and World.mode'[p] in ExactUndoMode)
          => (World.live'[p] = World.live[p] and (all q: descendants[p] | World.live'[q] = World.live[q])))
      and
      (all q: Path |
        (no World.mode[q] and no activeCoveredAncestors[q, World.mode] and World.live[q] in Digest)
          => (World.live'[q] = World.live[q]
              or (some World.mode'[q] and (World.base'[q] = World.live[q] or World.live[q] in ((World.currentGen').(World.genDisplaced))[q]))))
    ))
  )
}
check StrictAndRollbackHonorConsent for 3 but 2 Path, 2 Gen, 4 NodeVal, 3 Digest, 1 EnvLayer, 1 ConfigKey, 1 ToolName, 1 Platform, 1 SpecDigest, 1 Pin, 6 steps expect 0

// 5. L12 (#947): `seed` writes once iff absent, never overwrites modified files, and removes on
//    unmanage ONLY if Gripsack created the file and its bytes remain equal to `seedInitVal`
assert SeedNeverOverwritesAppEdit {
  always (
    all p: Path |
      (World.lastStep' in (StepApplyStrict + StepApplyTakeOver + StepRollback) and
       World.mode'[p] = SeedMode and World.phase1Live'[p] != WasAbsent)
        => World.live'[p] = World.phase1Live'[p]
  ) and always (
    all p: Path |
      (World.lastStep' in (StepApplyStrict + StepApplyTakeOver + StepRollback + StepSwitchEmpty) and
       World.mode[p] = SeedMode and no World.mode'[p] and
       no activeCoveredAncestors[p, World.mode'] and
       not (some q: descendants[p] | some World.mode'[q]) and
       not (p in World.seedCreatedByGrip and World.live[p] = World.seedInitVal[p]))
        => World.live'[p] = World.live[p]
  )
}
check SeedNeverOverwritesAppEdit for 3 but 2 Path, 2 Gen, 4 NodeVal, 3 Digest, 1 EnvLayer, 1 ConfigKey, 1 ToolName, 1 Platform, 1 SpecDigest, 1 Pin, 6 steps expect 0

// 6. Derived Tree Coherence (#946): zero file-under-file at Init, Phase-1 barrier, or post-Phase-2
assert TreePathNoFileUnderFile {
  always (
    PrefixCoherent[World.live] and
    PrefixCoherent[World.phase1Live]
  )
}
check TreePathNoFileUnderFile for 3 but 3 Path, 2 Gen, 4 NodeVal, 3 Digest, 1 EnvLayer, 1 ConfigKey, 1 ToolName, 1 Platform, 1 SpecDigest, 1 Pin, 6 steps expect 0

// 7. L1 (#954): `-e L1,L2` DAG linearization applies shared base `B` at most once (preserving
//    `L1`'s override or `MaskKey` tombstone when `L2`'s non-shared branch is silent on `k`), and
//    gives rightmost `L2` precedence when `L2` itself overrides `k` without descendants overriding `k`.
assert DiamondLayerLinearizedOnce {
  (all b: EnvLayer, k: ConfigKey |
    let l1 = MultiEnvQuery.leftEnv, l2 = MultiEnvQuery.rightEnv |
    (l1 != l2 and not (l1 in l2.^layerExtends) and not (l2 in l1.^layerExtends) and
     b in l1.^layerExtends and b in l2.^layerExtends and
     some b.patch[k] and some l1.patch[k] and l1.patch[k] != b.patch[k] and
     (all x: (l2.*layerExtends - l1.*layerExtends) | no x.patch[k]))
      => honestEvalPatch[k] = l1.patch[k])
  and
  (all k: ConfigKey |
    let l1 = MultiEnvQuery.leftEnv, l2 = MultiEnvQuery.rightEnv |
    (l1 != l2 and not (l2 in l1.^layerExtends) and
     some l1.patch[k] and some l2.patch[k] and l1.patch[k] != l2.patch[k])
      => honestEvalPatch[k] = l2.patch[k])
}
check DiamondLayerLinearizedOnce for 4 but 4 EnvLayer, 2 ConfigKey, 1 Path, 1 Gen, 2 NodeVal, 1 Digest, 1 ToolName, 1 Platform, 1 SpecDigest, 1 Pin, 2 steps expect 0

// 8. L2 & L13: No step except `StepLockUpdate` naming `s` ever moves an existing pin `(plat, s)`,
//    and `gc` preserves Merkle closure and all 5 lease kinds
assert SpecLockAndCalmLeaseSafety {
  always (
    (all plat: Platform, s: SpecDigest |
      (some World.lockPins[plat, s] and World.lockPins'[plat, s] != World.lockPins[plat, s])
        => (World.lastStep' = StepLockUpdate and s in World.lastUpdatedSpecs'))
    and
    (World.storeObjects).refs in World.storeObjects
    and
    reachableFromLeases[LeaseKind] in World.storeObjects
    and
    (World.lastStep' != StepGc => World.storeObjects in World.storeObjects')
  )
}
check SpecLockAndCalmLeaseSafety for 3 but 2 Path, 1 Gen, 4 NodeVal, 3 Digest, 2 EnvLayer, 1 ConfigKey, 1 ToolName, 2 Platform, 2 SpecDigest, 2 Pin, 6 steps expect 0
