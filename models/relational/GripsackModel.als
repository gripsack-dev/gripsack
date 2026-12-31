/*
 * GripsackModel.als — Executable Alloy 6 (Electrum) relational & temporal adversary model
 * for Gripsack 2.0 (M_grip, Host Assumptions H1..H7, Laws L1..L15).
 *
 * References:
 *   - docs/spec/model.md
 *   - docs/rfcs/2026-12-31-model-and-completeness-basis.md
 *   - docs/rfcs/2026-12-31-generalized-file-lenses.md
 *   - docs/rfcs/2026-12-31-monoidal-layers-and-spec-lock.md
 *   - docs/rfcs/2026-12-31-observation-execution-and-leases.md
 *
 * Models all settled owner decisions (2026-12-31):
 *   1. Per-File Origin Ledger OUTSIDE Immutable Generations (#945, #950):
 *      Generations are immutable manifests (`genMode`, `genTarget`). `origin` (k0) lives in a
 *      per-destination state ledger outside generations: rolling back across an unmanage+edit
 *      window (`manage(x) -> unmanage -> user edits z -> manage -> rollback(gen1) -> unmanage`)
 *      restores the user's latest origin `z`, never resurrecting stale `x`.
 *   2. Exact-Undo Lens Scope vs Honest `seed` Complement Initializer (#947, #950):
 *      Constant-complement `without` invariance is scoped to exact-undo modes (`link`, `whole`,
 *      untouched `copy`, `absent`). `seed` writes once iff `Absent`, records a `seedCreatedByGrip`
 *      bit + `seedInitVal`, never overwrites user/app edits, and removes on unmanage ONLY if
 *      Gripsack created the file and its bytes are unchanged since seed.
 *   3. Tree-Structured Filesystem Paths & Strict `apply` vs `apply --take-over` (#946):
 *      Explicit `Path.parent` tree (`PrefixCoherent`: no file/link can sit strictly below another
 *      file or whole-dir link). Default strict `apply` refuses foreign user files, drift, and
 *      Phase-1 restored-origin path-tree collisions (`E0518`) with zero writes; `--take-over`
 *      archives blocking origins/drift into `displacedRecords`.
 *   4. `-e L1,L2` DAG Once-Per-Layer Linearization (#941, #954):
 *      `-e L1,L2` constructs an anonymous synthetic environment `extends = [L1, L2]` linearized
 *      over the layer DAG so every shared base layer `B` (`B <- L1, B <- L2`) is folded AT MOST
 *      ONCE before both `L1` and `L2` (never re-applying `B` after `L1`).
 *   5. Spec-Addressed Lock Monotonicity (A2) & Unified 5-Kind Lease GC Safety (A6):
 *      `(Platform, SpecDigest) -> Pin` completion moves zero existing pins; `update(S)` moves
 *      only specs in `S`; `gc` deletes nothing transitively reachable from `Gen`, `Proc`,
 *      `Project`, `Pin`/build-dir, or `Displaced` leases.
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

// Immutable generation records (written once when committed; rollback switches pointer to an old Gen)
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
    // Prefix-free generation manifest: nothing managed strictly below any managed file/WholeDir entry
    some g.genMode[p] => (all q: p.~(^parent) | no g.genMode[q])
  }
}

abstract sig LeaseKind {}
one sig GenLease, ProcLease, ProjectLease, PinLease, DisplacedLease extends LeaseKind {}

// ============================================================================
// 2. Layer DAG & `-e L1,L2` Multi-Layer Linearization Sub-Model (#941, #954)
// ============================================================================

sig ConfigKey {}
abstract sig PatchOp {}
one sig PutBase, PutOverride, MaskKey extends PatchOp {}

sig EnvLayer {
  layerExtends: set EnvLayer,
  patch: ConfigKey -> lone PatchOp,
  hasPrependToken: set ConfigKey
}

fact AcyclicLayerDag {
  no l: EnvLayer | l in l.^layerExtends
}

// Multi-layer selector `-e L1,L2` modeled as an anonymous synthetic environment extending `[L1, L2]`
one sig MultiEnvQuery {
  leftEnv: one EnvLayer,
  rightEnv: one EnvLayer,
  // Honest topological order over reachable closure `(leftEnv + rightEnv).*layerExtends`:
  // strict total order where parents precede children and left branch precedes independent right branch.
  dagBefore: EnvLayer -> set EnvLayer
}

fun queryReach: set EnvLayer {
  (MultiEnvQuery.leftEnv + MultiEnvQuery.rightEnv).*layerExtends
}

fact ValidDagLinearization {
  let R = queryReach, ord = MultiEnvQuery.dagBefore {
    ord in R -> R
    // Irreflexive, transitive, total over reachable layers (each layer appears ONCE)
    no (iden & ord)
    ord.ord in ord
    all disj a, b: R | (a -> b) in ord or (b -> a) in ord
    // Topological: every extended parent comes strictly before the layer extending it
    all x: R, p: x.layerExtends | (p -> x) in ord
    // Deterministic left-first branch tie-break: layers reachable from leftEnv precede
    // layers reachable only from rightEnv (unless rightEnv is itself an ancestor of leftEnv)
    all a: (MultiEnvQuery.leftEnv).*layerExtends, b: R - (MultiEnvQuery.leftEnv).*layerExtends |
      (a -> b) in ord
  }
}

// Honest evaluation of `-e L1,L2` over unique topological DAG order:
// latest layer in `dagBefore` declaring `patch[k]` wins (or none if unobserved/masked).
fun honestEvalPatch[k: ConfigKey]: lone PatchOp {
  let declarers = { l: queryReach | some l.patch[k] },
      winner = { w: declarers | all other: declarers - w | (other -> w) in MultiEnvQuery.dagBefore } |
  winner.patch[k]
}

// Buggy naive concatenation `linearize(L1) ▷ linearize(L2)` (#954 critique ce7):
// re-runs every ancestor in `rightEnv.*layerExtends` AFTER all of `leftEnv.*layerExtends`, so a shared
// base `B in leftEnv.^layerExtends & rightEnv.^layerExtends` re-applies its patch after `leftEnv`!
fun naiveConcatEvalPatch[k: ConfigKey]: lone PatchOp {
  let rightDecl = { l: (MultiEnvQuery.rightEnv).*layerExtends | some l.patch[k] },
      leftDecl  = { l: (MultiEnvQuery.leftEnv).*layerExtends | some l.patch[k] },
      rightWin  = { w: rightDecl | all other: rightDecl - w | (other -> w) in MultiEnvQuery.dagBefore },
      leftWin   = { w: leftDecl  | all other: leftDecl - w  | (other -> w) in MultiEnvQuery.dagBefore } |
  (some rightDecl) implies rightWin.patch[k] else leftWin.patch[k]
}

// Shared base prepend duplication detector: in naive `linearize(L1) ++ linearize(L2)`,
// any shared ancestor `b in leftEnv.*layerExtends & rightEnv.*layerExtends` with `k in b.hasPrependToken`
// is folded twice instead of once!
fun duplicatedPrependLayers[k: ConfigKey]: set EnvLayer {
  ((MultiEnvQuery.leftEnv).*layerExtends & (MultiEnvQuery.rightEnv).*layerExtends) & (hasPrependToken.k)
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

  // Settled Decision 1: `origin` (k0) lives per-path OUTSIDE immutable generations!
  var origin: Path -> lone NodeVal,
  var coveredOrigin: Path -> lone NodeVal,
  var displacedRecords: Path -> set Digest,

  // Only used by Mutant_GenerationScopedOriginResurrectsStaleX to model generation-embedded origin:
  var genOriginSnap: Gen -> Path -> lone NodeVal,
  var committedGens: set Gen,
  var currentGen: lone Gen,

  // Settled Decision 2: `seed` creation tracking (avoiding #921 on unmanage & protecting modified seeds)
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
// 4. Tree Invariant, Constant-Complement Projection & Lease Reachability
// ============================================================================

fun descendants[p: Path]: set Path { p.~(^parent) }
fun ancestors[p: Path]: set Path { p.^parent }

// Settled Decision 3: Tree-structured filesystem invariant (`PrefixCoherent`).
// No regular file, symlink, copy, seed, or WholeDir link at `p` (`L[p] != WasAbsent`)
// can have any live node strictly below `p`. (Occupied `q` implies every ancestor `a` is an
// implicit real directory, modeled by `L[a] = WasAbsent`.)
pred PrefixCoherent[L: Path -> NodeVal] {
  all p: Path | L[p] != WasAbsent => (all q: descendants[p] | L[q] = WasAbsent)
}

fun activeManagedAncestors[p: Path, m: Path -> Mode]: set Path {
  ancestors[p] & (m.Mode)
}

pred isDrifted[p: Path] {
  some World.mode[p]
  World.mode[p] in ExactUndoMode
  World.live[p] != World.base[p]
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
         + (World.committedGens.genTarget)[Path]) & Digest)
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
  no World.genOriginSnap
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
  World.genOriginSnap' = World.genOriginSnap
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
// 6. Phase 1 Withdraw + Phase 2 Install (Strict Refusal, Rollback & Mutants)
// ============================================================================

fun phase1Val[
  p: Path,
  toMode: Path -> Mode,
  srcOrigin: Path -> NodeVal,
  seedClobberBug: Bool
]: one NodeVal {
  // 1. Descendant previously covered by a managed ancestor `a` (e.g. WholeDirMode or AbsentMode at `a`)
  (some activeManagedAncestors[p, World.mode]) implies (
    let a = activeManagedAncestors[p, World.mode] |
    (no (toMode[a] & ExactUndoMode) and not isDrifted[a] and some World.coveredOrigin[p])
      implies World.coveredOrigin[p]
      else WasAbsent
  )
  // 2. Path `p` leaving `SeedMode`:
  // Honest Decision 2: remove ONLY if Gripsack created `p` AND its bytes are unchanged since seed!
  else ((World.mode[p] = SeedMode and toMode[p] != SeedMode) implies (
    (seedClobberBug = TrueBool)
      implies WasAbsent
      else ((p in World.seedCreatedByGrip and World.live[p] = World.seedInitVal[p])
              implies WasAbsent
              else World.live[p])
  )
  // 3. Path `p` leaving `ExactUndoMode` (either to unmanaged `no toMode[p]` OR to `SeedMode`):
  // If settled (`not isDrifted[p]`), restore `srcOrigin[p]`; if drifted, keep user's live edit in
  // `$HOME` (`Unrestored`) and archive `srcOrigin[p]` in `displacedRecords`!
  else ((some World.mode[p] and World.mode[p] in ExactUndoMode and no (toMode[p] & ExactUndoMode)) implies (
    (not isDrifted[p])
      implies srcOrigin[p]
      else World.live[p]
  )
  // 4. Otherwise `p` stays as-is into Phase 2
  else World.live[p]))
}

fun phase1Map[
  toMode: Path -> Mode,
  srcOrigin: Path -> NodeVal,
  seedClobberBug: Bool
]: Path -> NodeVal {
  { p: Path, v: NodeVal | v = phase1Val[p, toMode, srcOrigin, seedClobberBug] }
}

// Whether switching to `toMode`/`toVal` encounters foreign bytes, drift, or a Phase-1 path-tree
// ancestor/descendant collision (`E0518`) that requires `--take-over` consent!
pred switchNeedsConsent[
  toMode: Path -> Mode,
  toVal: Path -> NodeVal,
  p1: Path -> NodeVal
] {
  // (a) Foreign pre-existing node at an incoming ExactUndoMode destination
  (some p: Path |
    (no World.mode[p] or World.mode[p] = SeedMode) and
    some toMode[p] and toMode[p] in ExactUndoMode and
    p1[p] != WasAbsent and p1[p] != toVal[p])
  or
  // (b) Live drift on an already-managed ExactUndoMode destination being updated
  (some p: Path |
    some World.mode[p] and World.mode[p] in ExactUndoMode and
    some toMode[p] and toMode[p] in ExactUndoMode and
    isDrifted[p] and World.live[p] != toVal[p])
  or
  // (c) Tree collision 1: incoming target at `p` collides with an occupied descendant `q` in `p1`
  (some p: Path, q: descendants[p] |
    some toMode[p] and not (p in World.mode.ExactUndoMode) and p1[q] != WasAbsent)
  or
  // (d) Tree collision 2 (Fable ce2 / E0518): incoming target at `q` sits strictly below an ancestor
  // `a` where Phase 1 restored (or user placed) a regular file `p1[a] != WasAbsent`!
  (some q: Path, a: ancestors[q] |
    some toMode[q] and no toMode[a] and p1[a] != WasAbsent)
}

// All-or-nothing strict refusal: when default `grip apply` (without `--take-over`) hits any
// foreign file, drift, or restored-origin tree collision, it refuses BEFORE any write outside state!
pred StrictApplyRefuses[g: Gen] {
  let p1 = phase1Map[g.genMode, World.origin, FalseBool] |
    switchNeedsConsent[g.genMode, g.genTarget, p1]
  unchangedHome
  World.storeObjects' = World.storeObjects
  unchangedLockAndLeases
  World.lastStep' = StepApplyRefused
}

// Core Two-Phase Switch (covers strict `apply`, `apply --take-over`, `rollback`, and `switch empty`)
pred ExecuteSwitch[
  gOpt: lone Gen,
  toMode: Path -> Mode,
  toVal: Path -> NodeVal,
  takeOver: Bool,
  isRollback: Bool,
  isEmptyTarget: Bool,
  forgetEqualBytesBug: Bool,
  singleCarriedBug: Bool,
  genScopedOriginBug: Bool,
  seedClobberBug: Bool,
  flatPathBug: Bool,
  skipConsentBug: Bool
] {
  // Target digests must already be staged in `storeObjects`
  all p: Path | (some toVal[p] and toVal[p] in Digest) => (toVal[p]).*refs in World.storeObjects

  isRollback = TrueBool => (one gOpt and gOpt in World.committedGens and toMode = gOpt.genMode and toVal = gOpt.genTarget)
  isEmptyTarget = TrueBool => (no gOpt and no toMode and no toVal and isRollback = FalseBool and takeOver = FalseBool)
  (isRollback = FalseBool and isEmptyTarget = FalseBool) => (one gOpt and not (gOpt in World.committedGens) and toMode = gOpt.genMode and toVal = gOpt.genTarget)

  // Source of `origin` during rollback/withdraw:
  // Honest Decision 1 uses `World.origin` (per-path ledger outside generations).
  // Mutant_GenerationScopedOriginResurrectsStaleX loads `World.genOriginSnap[gOpt]` on rollback!
  let effOrigin =
    ((genScopedOriginBug = TrueBool and isRollback = TrueBool)
      implies (gOpt.(World.genOriginSnap))
      else World.origin),
      p1 = phase1Map[toMode, effOrigin, seedClobberBug] {
    (flatPathBug = FalseBool) => PrefixCoherent[p1]
    World.phase1Live' = p1

    // Non-directory file modes (`LinkMode`, `CopyMode`, `SeedMode`) cannot overwrite a non-empty
    // directory (`E0506`); only `WholeDirMode` (or `AbsentMode` with `--take-over`) may capture
    // a directory subtree with occupied descendants.
    (flatPathBug = FalseBool) => (
      all p: Path |
        (toMode[p] in (LinkMode + CopyMode + SeedMode))
          => (all q: descendants[p] | p1[q] = WasAbsent)
    )

    // Consent enforcement: default strict apply/rollback (takeOver = FalseBool) cannot proceed if consent is needed!
    (skipConsentBug = FalseBool and isEmptyTarget = FalseBool and switchNeedsConsent[toMode, toVal, p1])
      => takeOver = TrueBool

    World.mode' = toMode
    World.base' = toVal

    all p: Path {
      let covAnc = activeManagedAncestors[p, toMode],
          hasManagedDesc = { q: descendants[p] | some toMode[q] } |

      // Branch 1: `p` sits strictly below a managed target ancestor `a` (e.g. `WholeDirMode` or `AbsentMode` at `a`)
      (some covAnc) => {
        no World.origin'[p]
        no World.latestPreManageOrigin'[p]
        not (p in World.seedCreatedByGrip')
        no World.seedInitVal'[p]
        (flatPathBug = FalseBool) => World.live'[p] = WasAbsent else World.live'[p] = p1[p]
        (covAnc in World.mode.Mode)
          implies World.coveredOrigin'[p] = World.coveredOrigin[p]
          else World.coveredOrigin'[p] = p1[p]
      }

      // Branch 2: `p` is an unmanaged ancestor above an incoming managed descendant `q` (ce2 / E0518!)
      else (no toMode[p] and some hasManagedDesc) => {
        no World.origin'[p]
        no World.coveredOrigin'[p]
        no World.latestPreManageOrigin'[p]
        not (p in World.seedCreatedByGrip')
        no World.seedInitVal'[p]
        // Honest tree switch: if `takeOver = TrueBool` consented over a blocking restored file `p1[p]`,
        // `p1[p]` is archived to `displacedRecords` and `p` becomes a directory (`WasAbsent`).
        // Mutant_FlatMapAllowsFileUnderFile leaves `live'[p] = p1[p]` (file under file!).
        (flatPathBug = FalseBool) => World.live'[p] = WasAbsent else World.live'[p] = p1[p]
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
          // Mutant_SeedClobbersModifiedFile overwrites modified/existing file on re-apply!
          (seedClobberBug = TrueBool)
            implies World.live'[p] = toVal[p]
            else World.live'[p] = p1[p]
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

        // Subcase 5a: `unmanaged (or SeedMode) -> ExactUndoMode`
        (no World.mode[p] or World.mode[p] = SeedMode) => {
          World.latestPreManageOrigin'[p] = p1[p]
          (forgetEqualBytesBug = TrueBool and p1[p] = toVal[p])
            implies World.origin'[p] = WasAbsent
            else ((genScopedOriginBug = TrueBool and isRollback = TrueBool)
                    implies World.origin'[p] = effOrigin[p]
                    else World.origin'[p] = p1[p])
        }

        // Subcase 5b: `ExactUndoMode -> ExactUndoMode`
        else {
          World.latestPreManageOrigin'[p] = World.latestPreManageOrigin[p]
          (singleCarriedBug = TrueBool and isDrifted[p] and takeOver = TrueBool)
            implies World.origin'[p] = World.live[p]
            else World.origin'[p] = effOrigin[p]
        }
      }
    }

    (flatPathBug = FalseBool) => PrefixCoherent[World.live']

    // Archive displaced user bytes, intermediate take-over drift, unrestored origins, and blocking tree files
    all p: Path |
      let hasManagedDesc = { q: descendants[p] | some toMode[q] },
          newlyArchived =
            (((no World.mode[p] or World.mode[p] = SeedMode) and some toMode[p] and toMode[p] in ExactUndoMode
              and p1[p] != toVal[p] and skipConsentBug = FalseBool) implies (p1[p] & Digest) else none)
            // Consented take-over OR `same, not own` (`isDrifted[p]` with `live[p] = toVal[p]`) on
            // `managed -> managed` MUST archive `live[p]` into `displacedRecords` (`DisplacedLease`),
            // otherwise a subsequent unmanage (`origin = WasAbsent`) + `gc` would lose `live[p]`!
            + ((isDrifted[p] and (takeOver = TrueBool or World.live[p] = toVal[p])
                and some toMode[p] and toMode[p] in ExactUndoMode)
                implies (World.live[p] & Digest) else none)
            + ((isDrifted[p] and no (toMode[p] & ExactUndoMode))
                implies (effOrigin[p] & Digest) else none)
            + ((some activeManagedAncestors[p, toMode] and not (activeManagedAncestors[p, toMode] in World.mode.ExactUndoMode))
                implies (p1[p] & Digest) else none)
            + ((no toMode[p] and some hasManagedDesc and takeOver = TrueBool and flatPathBug = FalseBool)
                implies (p1[p] & Digest) else none) |
      World.displacedRecords'[p] = World.displacedRecords[p] + newlyArchived

    // Commit generation metadata (immutable once in `committedGens`)
    (isEmptyTarget = TrueBool) => {
      World.committedGens' = World.committedGens
      no World.currentGen'
      World.genOriginSnap' = World.genOriginSnap
    } else (isRollback = TrueBool) => {
      World.committedGens' = World.committedGens
      World.currentGen' = gOpt
      World.genOriginSnap' = World.genOriginSnap
    } else {
      World.committedGens' = World.committedGens + gOpt
      World.currentGen' = gOpt
      World.genOriginSnap' =
        (World.genOriginSnap - (gOpt -> Path -> NodeVal))
        + { g: gOpt, p: Path, v: World.origin'[p] | some World.origin'[p] }
    }

    let captured =
      ((Path.(World.origin') + Path.(World.coveredOrigin')) & Digest) + Path.(World.displacedRecords') |
    World.storeObjects' = World.storeObjects + captured.*refs
  }

  World.userProtected' = World.userProtected
  unchangedLockAndLeases
  World.lastStep' =
    ((isEmptyTarget = TrueBool) implies StepSwitchEmpty
     else ((isRollback = TrueBool) implies StepRollback
           else ((takeOver = TrueBool) implies StepApplyTakeOver else StepApplyStrict)))
}

// Concurrent user or stateful application edit in `$HOME` (Host Assumption E6: replace node by path)
pred UserOrAppEdit[p: Path, dNew: Digest] {
  no activeManagedAncestors[p, World.mode]
  all a: ancestors[p] | World.live[a] = WasAbsent
  all q: descendants[p] | World.live[q] = WasAbsent
  World.live[p] != dNew

  World.live' = World.live ++ (p -> dNew)
  World.mode' = World.mode
  World.base' = World.base
  World.origin' = World.origin
  World.coveredOrigin' = World.coveredOrigin
  World.displacedRecords' = World.displacedRecords
  World.genOriginSnap' = World.genOriginSnap
  World.committedGens' = World.committedGens
  World.currentGen' = World.currentGen
  World.seedCreatedByGrip' = World.seedCreatedByGrip
  World.seedInitVal' = World.seedInitVal
  World.phase1Live' = World.phase1Live
  World.latestPreManageOrigin' = World.latestPreManageOrigin

  let keptByGrip = (World.origin[p] + World.coveredOrigin[p] + World.displacedRecords[p]) & Digest,
      matchesGripRemovable =
        ((some World.mode[p] and World.mode[p] in ExactUndoMode and dNew = World.base[p])
         or (World.mode[p] = SeedMode and p in World.seedCreatedByGrip and dNew = World.seedInitVal[p])),
      addedUserByte = (matchesGripRemovable implies none else dNew) |
  World.userProtected' =
    (World.userProtected - (p -> Digest))
    + (p -> ((World.userProtected[p] - (World.live[p] - keptByGrip)) + addedUserByte))

  World.storeObjects' = World.storeObjects
  unchangedLockAndLeases
  World.lastStep' = StepUserEdit
}

// Spec-Addressed Lock Completion (`grip lock`) & Update (`grip update S`)
pred LockComplete[moveExistingPinBug: Bool] {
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
      (moveExistingPinBug = FalseBool) => {
        World.lockPins'[plat, s] = World.lockPins[plat, s]
      } else {
        (some World.upstream[plat, s])
          implies (one World.lockPins'[plat, s] and World.lockPins'[plat, s] in World.upstream[plat, s])
          else World.lockPins'[plat, s] = World.lockPins[plat, s]
      }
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

pred GcStep[ignoreBuildPinLeaseBug: Bool] {
  let keptKinds = (ignoreBuildPinLeaseBug = TrueBool) implies (LeaseKind - PinLease) else LeaseKind,
      kept = reachableFromLeases[keptKinds] |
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
// 7. Trace Parameterization: Honest System vs. Planted Critique/RFC Mutants
// ============================================================================

pred SystemTrace[
  forgetEqualBytesBug: Bool,
  singleCarriedBug: Bool,
  genScopedOriginBug: Bool,
  seedClobberBug: Bool,
  flatPathBug: Bool,
  skipConsentBug: Bool,
  gcPinBug: Bool,
  movePinBug: Bool
] {
  Init
  always (
    (some g: Gen, take: Bool |
      ExecuteSwitch[g, g.genMode, g.genTarget, take, FalseBool, FalseBool,
                    forgetEqualBytesBug, singleCarriedBug, genScopedOriginBug,
                    seedClobberBug, flatPathBug, skipConsentBug])
    or (some g: Gen, take: Bool |
      ExecuteSwitch[g, g.genMode, g.genTarget, take, TrueBool, FalseBool,
                    forgetEqualBytesBug, singleCarriedBug, genScopedOriginBug,
                    seedClobberBug, flatPathBug, skipConsentBug])
    or ExecuteSwitch[none, none -> none, none -> none, FalseBool, FalseBool, TrueBool,
                     forgetEqualBytesBug, singleCarriedBug, genScopedOriginBug,
                     seedClobberBug, flatPathBug, skipConsentBug]
    or (some g: Gen | StrictApplyRefuses[g])
    or (some p: Path, d: Digest | UserOrAppEdit[p, d])
    or LockComplete[movePinBug]
    or LockUpdate
    or (some plat: Platform, s: SpecDigest, pin: Pin | UpstreamDrift[plat, s, pin])
    or (some k: LeaseKind, d: Digest | LeaseAcquire[k, d])
    or (some k: LeaseKind, d: Digest | LeaseDrop[k, d])
    or GcStep[gcPinBug]
    or Stutter
  )
}

pred HonestTrace {
  SystemTrace[FalseBool, FalseBool, FalseBool, FalseBool, FalseBool, FalseBool, FalseBool, FalseBool]
}

// ============================================================================
// 8. Non-Vacuity Happy-Path Run (MUST be SAT -> expect 1)
// ============================================================================

pred HappyPath {
  HonestTrace
  // Shared-base diamond `B <- L1, B <- L2` where `L1` overrides `B` and `L2` is silent:
  some b: EnvLayer, k: ConfigKey |
    let l1 = MultiEnvQuery.leftEnv, l2 = MultiEnvQuery.rightEnv |
    l1 != l2 and b in l1.layerExtends and b in l2.layerExtends and
    b.patch[k] = PutBase and l1.patch[k] = PutOverride and no l2.patch[k] and
    honestEvalPatch[k] = PutOverride
  // Exact 6-step rollback-across-unmanage workflow (#950 Decision 1):
  // start at x -> manage(Gen1) -> unmanage -> user edits to z -> manage(Gen2) -> rollback(Gen1) -> unmanage restores z!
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

run HappyPath for 3 but 2 Path, 2 Gen, 4 NodeVal, 3 Digest, 3 EnvLayer, 1 ConfigKey, 1 ToolName, 1 Platform, 2 SpecDigest, 2 Pin, 7 steps expect 1

// ============================================================================
// 9. Core Safety & Soundness Assertions (MUST be UNSAT -> expect 0)
// ============================================================================

// 1. Decision 1 (#945, #950): `origin` lives per-path OUTSIDE generations — immutable across
//    both `--take-over` double-displacement AND `rollback` across prior unmanage+edit windows!
pred OriginOutsideGenerationsProp {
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

assert DoubleDisplacePreservesOrigin {
  HonestTrace => OriginOutsideGenerationsProp
}
check DoubleDisplacePreservesOrigin for 3 but 2 Path, 2 Gen, 5 NodeVal, 4 Digest, 1 EnvLayer, 1 ConfigKey, 1 ToolName, 1 Platform, 1 SpecDigest, 1 Pin, 7 steps expect 0

// 2. Decision 2 (#947, #950): Constant-complement `without` invariance scoped honestly to
//    exact-undo modes (`LinkMode`, `WholeDirMode`, `CopyMode`, `AbsentMode`)
pred isPathOrAncestorDrifted[p: Path] {
  isDrifted[p] or (some a: activeManagedAncestors[p, World.mode] | isDrifted[a])
}

pred WithoutExactModesProp {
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

assert WithoutInvariantAcrossSwitches {
  HonestTrace => WithoutExactModesProp
}
check WithoutInvariantAcrossSwitches for 3 but 2 Path, 2 Gen, 4 NodeVal, 3 Digest, 1 EnvLayer, 1 ConfigKey, 1 ToolName, 1 Platform, 1 SpecDigest, 1 Pin, 6 steps expect 0

// 3. A5 & Decision 3: Nothing user/app-authored is ever lost, AND default strict `apply`
//    never overwrites a foreign pre-existing user file or drifted file without `--take-over`!
pred NothingLostAndConsentProp {
  always (
    all p: Path, d: World.userProtected[p] |
      d in (World.live[p] + World.origin[p] + World.coveredOrigin[p] + World.displacedRecords[p])
      and (d in (World.origin[p] + World.coveredOrigin[p] + World.displacedRecords[p])
            => d in World.storeObjects)
  ) and always (
    World.lastStep' = StepApplyStrict =>
      (all p: Path |
        ((no World.mode[p] or World.mode[p] = SeedMode) and some World.mode'[p] and World.mode'[p] in ExactUndoMode)
          => (World.phase1Live'[p] = WasAbsent or World.phase1Live'[p] = World.base'[p]))
  )
}

assert NothingLost {
  HonestTrace => NothingLostPropAndConsent
}

pred NothingLostPropAndConsent {
  NothingLostAndConsentProp
}
check NothingLost for 3 but 2 Path, 2 Gen, 4 NodeVal, 3 Digest, 1 EnvLayer, 1 ConfigKey, 1 ToolName, 1 Platform, 1 SpecDigest, 1 Pin, 6 steps expect 0

// 4. Decision 2 (#947): `seed` writes once iff absent, never overwrites modified files,
//    and removes on unmanage ONLY if Gripsack created the file and its bytes are unchanged!
pred SeedHonestProp {
  always (
    all p: Path |
      (World.lastStep' in (StepApplyStrict + StepApplyTakeOver + StepRollback) and
       World.mode'[p] = SeedMode and World.phase1Live'[p] != WasAbsent)
        => World.live'[p] = World.phase1Live'[p]
  ) and always (
    all p: Path |
      (World.lastStep' = StepSwitchEmpty and World.mode[p] = SeedMode and
       not (p in World.seedCreatedByGrip and World.live[p] = World.seedInitVal[p]))
        => World.live'[p] = World.live[p]
  )
}

assert SeedNeverOverwritesAppEdit {
  HonestTrace => SeedHonestProp
}
check SeedNeverOverwritesAppEdit for 3 but 2 Path, 2 Gen, 4 NodeVal, 3 Digest, 1 EnvLayer, 1 ConfigKey, 1 ToolName, 1 Platform, 1 SpecDigest, 1 Pin, 6 steps expect 0

// 5. Decision 3 (#946): Tree-structured filesystem invariant (zero file-under-file at Init,
//    Phase-1 barrier, or post-Phase-2; restored ancestor file refuses strict descendant install)
pred TreeCoherenceProp {
  always (
    PrefixCoherent[World.live] and
    PrefixCoherent[World.phase1Live]
  )
}

assert TreePathNoFileUnderFile {
  HonestTrace => TreeCoherenceProp
}
check TreePathNoFileUnderFile for 3 but 3 Path, 2 Gen, 4 NodeVal, 3 Digest, 1 EnvLayer, 1 ConfigKey, 1 ToolName, 1 Platform, 1 SpecDigest, 1 Pin, 6 steps expect 0

// 6. Decision 4 (#954): `-e L1,L2` DAG linearization applies shared base `B` at most once,
//    preserving `L1`'s override or mask when `L2` is silent on key `k`
pred DiamondDagOnceProp {
  all b: EnvLayer, k: ConfigKey |
    let l1 = MultiEnvQuery.leftEnv, l2 = MultiEnvQuery.rightEnv |
    (l1 != l2 and not (l1 in l2.^layerExtends) and not (l2 in l1.^layerExtends) and
     b in l1.^layerExtends and b in l2.^layerExtends and
     some b.patch[k] and some l1.patch[k] and l1.patch[k] != b.patch[k] and
     (all x: (l2.*layerExtends - l1.*layerExtends) | no x.patch[k]))
      => honestEvalPatch[k] = l1.patch[k]
}

assert DiamondLayerLinearizedOnce {
  DiamondDagOnceProp
}
check DiamondLayerLinearizedOnce for 4 but 4 EnvLayer, 2 ConfigKey, 1 Path, 1 Gen, 2 NodeVal, 1 Digest, 1 ToolName, 1 Platform, 1 SpecDigest, 1 Pin, 1 steps expect 0

// 7. A2 & A6: Spec-addressed lock pin monotonicity & CALM 5-kind lease GC safety
pred PinAndCalmLeaseProp {
  always (
    (World.lastStep' = StepLockComplete =>
      (all plat: Platform, s: SpecDigest |
        some World.lockPins[plat, s] => World.lockPins'[plat, s] = World.lockPins[plat, s]))
    and
    (World.lastStep' = StepLockUpdate =>
      (all plat: Platform, s: SpecDigest - World.lastUpdatedSpecs' |
        World.lockPins'[plat, s] = World.lockPins[plat, s]))
    and
    (World.storeObjects).refs in World.storeObjects
    and
    reachableFromLeases[LeaseKind] in World.storeObjects
    and
    (World.lastStep' != StepGc => World.storeObjects in World.storeObjects')
  )
}

assert SpecLockAndCalmLeaseSafety {
  HonestTrace => PinAndCalmLeaseProp
}
check SpecLockAndCalmLeaseSafety for 3 but 2 Path, 1 Gen, 4 NodeVal, 3 Digest, 2 EnvLayer, 1 ConfigKey, 1 ToolName, 2 Platform, 2 SpecDigest, 2 Pin, 6 steps expect 0

// ============================================================================
// 10. Calibrating Non-Vacuous Mutants (ALL MUST be SAT -> expect 1)
// ============================================================================

// Mutant 1 (#921): Pre-1.7.4 forgetting equal pre-existing bytes deletes user file on rollback/unmanage
assert Mutant_ForgetEqualBytes_921 {
  SystemTrace[TrueBool, FalseBool, FalseBool, FalseBool, FalseBool, FalseBool, FalseBool, FalseBool]
    => NothingLostAndConsentProp
}
check Mutant_ForgetEqualBytes_921 for 3 but 1 Path, 1 Gen, 3 NodeVal, 2 Digest, 1 EnvLayer, 1 ConfigKey, 1 ToolName, 1 Platform, 1 SpecDigest, 1 Pin, 5 steps expect 1

// Mutant 2 (1.7 single-slot `displaced`/`carried`): Double-displacement clobbers pre-Gripsack k0
assert Mutant_SingleCarriedClobbersOrigin {
  SystemTrace[FalseBool, TrueBool, FalseBool, FalseBool, FalseBool, FalseBool, FalseBool, FalseBool]
    => OriginOutsideGenerationsProp
}
check Mutant_SingleCarriedClobbersOrigin for 3 but 1 Path, 2 Gen, 5 NodeVal, 4 Digest, 1 EnvLayer, 1 ConfigKey, 1 ToolName, 1 Platform, 1 SpecDigest, 1 Pin, 6 steps expect 1

// Mutant 3 (#950 critique F3.3): Storing `origin` inside immutable generation manifests resurrects
// stale `x` instead of latest edited origin `z` on `manage(x)->unmanage->edit(z)->manage->rollback(gen1)`!
assert Mutant_GenerationScopedOriginResurrectsStaleX {
  SystemTrace[FalseBool, FalseBool, TrueBool, FalseBool, FalseBool, FalseBool, FalseBool, FalseBool]
    => OriginOutsideGenerationsProp
}
check Mutant_GenerationScopedOriginResurrectsStaleX for 3 but 1 Path, 2 Gen, 5 NodeVal, 4 Digest, 1 EnvLayer, 1 ConfigKey, 1 ToolName, 1 Platform, 1 SpecDigest, 1 Pin, 7 steps expect 1

// Mutant 4 (#947 critique F2.2): `seed` clobbering a modified file or deleting it unconditionally on unmanage
assert Mutant_SeedClobbersModifiedFile {
  SystemTrace[FalseBool, FalseBool, FalseBool, TrueBool, FalseBool, FalseBool, FalseBool, FalseBool]
    => SeedHonestProp
}
check Mutant_SeedClobbersModifiedFile for 3 but 1 Path, 2 Gen, 4 NodeVal, 3 Digest, 1 EnvLayer, 1 ConfigKey, 1 ToolName, 1 Platform, 1 SpecDigest, 1 Pin, 5 steps expect 1

// Mutant 5 (#946 critique F4 ce2/ce3): Flat path map ignoring `Path.parent` installs a file strictly
// below a restored regular file (`ENOTDIR` / file-under-file)!
assert Mutant_FlatMapAllowsFileUnderFile {
  SystemTrace[FalseBool, FalseBool, FalseBool, FalseBool, TrueBool, FalseBool, FalseBool, FalseBool]
    => TreeCoherenceProp
}
check Mutant_FlatMapAllowsFileUnderFile for 3 but 2 Path, 2 Gen, 4 NodeVal, 3 Digest, 1 EnvLayer, 1 ConfigKey, 1 ToolName, 1 Platform, 1 SpecDigest, 1 Pin, 5 steps expect 1

// Mutant 6 (Critique F3.1 ce1): Default `apply` without `--take-over` overwriting user's foreign file!
assert Mutant_DefaultApplyOverwritesUserFile {
  SystemTrace[FalseBool, FalseBool, FalseBool, FalseBool, FalseBool, TrueBool, FalseBool, FalseBool]
    => NothingLostAndConsentProp
}
check Mutant_DefaultApplyOverwritesUserFile for 3 but 1 Path, 1 Gen, 4 NodeVal, 3 Digest, 1 EnvLayer, 1 ConfigKey, 1 ToolName, 1 Platform, 1 SpecDigest, 1 Pin, 4 steps expect 1

// Mutant 7 (#954 critique F5.2 ce7): Naive `default ▷ linearize(L1) ▷ linearize(L2)` re-applies
// shared base `B` after `L1`, undoing `L1`'s override/mask and duplicating `B`'s prepends!
assert Mutant_NaiveConcatReappliesSharedBase {
  all b: EnvLayer, k: ConfigKey |
    let l1 = MultiEnvQuery.leftEnv, l2 = MultiEnvQuery.rightEnv |
    (l1 != l2 and not (l1 in l2.^layerExtends) and not (l2 in l1.^layerExtends) and
     b in l1.^layerExtends and b in l2.^layerExtends and
     some b.patch[k] and some l1.patch[k] and l1.patch[k] != b.patch[k] and
     (all x: (l2.*layerExtends - l1.*layerExtends) | no x.patch[k]))
      => (naiveConcatEvalPatch[k] = l1.patch[k] and no duplicatedPrependLayers[k])
}
check Mutant_NaiveConcatReappliesSharedBase for 3 but 3 EnvLayer, 1 ConfigKey, 1 Path, 1 Gen, 2 NodeVal, 1 Digest, 1 ToolName, 1 Platform, 1 SpecDigest, 1 Pin, 1 steps expect 1

// Mutant 8 (#689): GC ignoring pinned build-dir compiler lease (`PinLease`)
assert Mutant_GcIgnoresBuildLease_689 {
  SystemTrace[FalseBool, FalseBool, FalseBool, FalseBool, FalseBool, FalseBool, TrueBool, FalseBool]
    => PinAndCalmLeaseProp
}
check Mutant_GcIgnoresBuildLease_689 for 3 but 1 Path, 1 Gen, 3 NodeVal, 2 Digest, 1 EnvLayer, 1 ConfigKey, 1 ToolName, 1 Platform, 1 SpecDigest, 1 Pin, 5 steps expect 1

// Mutant 9 (A2): `grip lock` completion moving an existing `(Platform, SpecDigest)` pin on upstream drift
assert Mutant_CompleteMovesPinnedSpec {
  SystemTrace[FalseBool, FalseBool, FalseBool, FalseBool, FalseBool, FalseBool, FalseBool, TrueBool]
    => PinAndCalmLeaseProp
}
check Mutant_CompleteMovesPinnedSpec for 3 but 1 Path, 1 Gen, 3 NodeVal, 2 Digest, 1 EnvLayer, 1 ConfigKey, 1 ToolName, 1 Platform, 1 SpecDigest, 2 Pin, 5 steps expect 1
