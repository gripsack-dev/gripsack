module GripsackReset

-- Pure static / one-step relational model for the 2027 Gripsack Reset (<= 180 LOC).
-- A1: Platform/Pin -> StoreDigest -> Generation closure & lock stability.
-- A2: Consent, origin, displacement, unchanged re-apply, and 3-Gen post-rollback apply.
-- A3: GC lease & quarantine reachability (no dead env_pins, no grip_binary).

sig Platform {}
sig SpecDigest {}
sig StoreDigest {}
sig Path {}

sig Pin { platform: one Platform, spec: one SpecDigest, target: one StoreDigest }
sig Gen { entries: Path -> lone StoreDigest, genPins: set Pin }

sig State {
  pins: set Pin,
  store: set StoreDigest,
  privateStore: set StoreDigest,
  current: lone Gen,
  committed: set Gen,
  retained: set Gen,
  processRoots: set StoreDigest,
  projectRoots: set StoreDigest,
  live: Path -> lone StoreDigest,
  origin: Path -> lone StoreDigest,
  displaced: Path -> set StoreDigest,
  quarantined: set StoreDigest
}

pred SameHome[s, s2: State] {
  s2.privateStore = s.privateStore and s2.current = s.current and s2.committed = s.committed and
  s2.retained = s.retained and s2.processRoots = s.processRoots and s2.projectRoots = s.projectRoots and
  s2.live = s.live and s2.origin = s.origin and s2.displaced = s.displaced and s2.quarantined = s.quarantined
}

pred SameLockAndRoots[s, s2: State] {
  s2.pins = s.pins and s2.store = s.store and
  s2.processRoots = s.processRoots and s2.projectRoots = s.projectRoots and s2.quarantined = s.quarantined
}

-- A1: Lock & generation closure (no disconnected Pin).
pred UniquePinKeys[ps: set Pin] {
  all p1, p2: ps | (p1.platform = p2.platform and p1.spec = p2.spec) implies p1 = p2
}

pred WellFormed[s: State] {
  UniquePinKeys[s.pins]
  all g: s.committed | g.genPins in s.pins and Path.(g.entries) in (g.genPins.target + s.store)
  s.pins.target in s.store and s.processRoots in s.store and s.projectRoots in s.store
  s.current in s.committed and s.retained in s.committed
  Path.(s.origin) in s.privateStore and Path.(s.displaced) in s.privateStore
}

pred LockComplete[s, s2: State] {
  WellFormed[s] and s.pins in s2.pins and UniquePinKeys[s2.pins]
  s2.store = s.store + s2.pins.target
  SameHome[s, s2]
}

pred LockUpdate[s, s2: State, plat: Platform, sd: SpecDigest] {
  WellFormed[s] and UniquePinKeys[s2.pins]
  all p: s.pins | (p.platform != plat or p.spec != sd) implies p in s2.pins
  all p: s2.pins | (p.platform != plat or p.spec != sd) implies p in s.pins
  s2.store = s.store + s2.pins.target
  SameHome[s, s2]
}

-- A2: Consent, displacement, unchanged re-apply, and 3-Gen post-rollback apply.
pred Drifted[s: State, p: Path] {
  some p.(s.live) and p.(s.live) != p.(s.current.entries)
}

pred ReapplySameGen[s, s2: State] {
  WellFormed[s] and some s.current and (all p: Path | not Drifted[s, p])
  SameLockAndRoots[s, s2] and SameHome[s, s2]
}

pred ApplyGen[s, s2: State, g: Gen, consent: set Path] {
  WellFormed[s] and g.genPins in s.pins and Path.(g.entries) in s.store
  all p: Path | Drifted[s, p] implies (p in consent or p.(s2.live) = p.(s.live))
  all p: Path | (not Drifted[s, p] or p in consent) implies p.(s2.live) = p.(g.entries)
  all p: Path | (Drifted[s, p] and p in consent) implies p.(s.live) in p.(s2.displaced)
  s.origin in s2.origin and s.displaced in s2.displaced
  s2.privateStore = s.privateStore + Path.(s2.origin) + Path.(s2.displaced)
  s2.current = g and s2.committed = s.committed + g and s2.retained = s.retained + g
  SameLockAndRoots[s, s2]
}

pred RollbackGen[s, s2: State, g: Gen] {
  WellFormed[s] and g in s.committed and g != s.current
  all p: Path | Drifted[s, p] implies p.(s2.live) = p.(s.live)
  all p: Path | not Drifted[s, p] implies p.(s2.live) = p.(g.entries)
  s2.current = g and s2.committed = s.committed and s2.retained = s.retained
  s2.privateStore = s.privateStore and s2.origin = s.origin and s2.displaced = s.displaced
  SameLockAndRoots[s, s2]
}

-- A3: GC lease & quarantine reachability.
fun ReachableStore[s: State]: set StoreDigest {
  Path.(s.current.entries) + Path.(s.retained.entries) +
  s.processRoots + s.projectRoots + s.pins.target
}

fun ReachablePrivate[s: State]: set StoreDigest {
  (some s.quarantined) => s.privateStore else (Path.(s.origin) + Path.(s.displaced))
}

pred GcStep[s, s2: State] {
  WellFormed[s]
  s2.store = s.store & ReachableStore[s]
  s2.privateStore = s.privateStore & ReachablePrivate[s]
  s2.current = s.current and s2.committed = s.committed and s2.retained = s.retained
  s2.pins = s.pins and s2.processRoots = s.processRoots and s2.projectRoots = s.projectRoots
  s2.live = s.live and s2.origin = s.origin and s2.displaced = s.displaced and s2.quarantined = s.quarantined
}

-- Checks (all expect 0; scope 4 >= max run scope 3 + 1 for assay M3).
assert LockCompleteMovesNoPin {
  all s, s2: State | LockComplete[s, s2] implies
    (all p: s.pins | p in s2.pins and p.target in s2.store)
}

assert LockUpdateMovesOnlyTarget {
  all s, s2: State, plat: Platform, sd: SpecDigest |
    LockUpdate[s, s2, plat, sd] implies
      (all p: s.pins | (p.platform != plat or p.spec != sd) implies p in s2.pins)
}

assert ReapplyPreservesSettledHome {
  all s, s2: State | ReapplySameGen[s, s2] implies
    (s2.current = s.current and s2.live = s.live and s2.origin = s.origin and s2.displaced = s.displaced)
}

assert ApplyPreservesUnconsentedAndSavesDisplaced {
  all s, s2: State, g: Gen, consent: set Path |
    ApplyGen[s, s2, g, consent] implies
      (all p: Path | (some p.(s.live) and p.(s.live) != p.(s.current.entries)) implies
        ((p not in consent and p.(s2.live) = p.(s.live)) or
         (p in consent and p.(s.live) in p.(s2.displaced) and p.(s.live) in s2.privateStore)))
}

assert RollbackHonorsConsent {
  all s, s2: State, g: Gen |
    RollbackGen[s, s2, g] implies
      (all p: Path | (some p.(s.live) and p.(s.live) != p.(s.current.entries)) implies p.(s2.live) = p.(s.live))
}

assert GcPreservesReachableAndQuarantinedPrivate {
  all s, s2: State | GcStep[s, s2] implies
    (Path.(s.current.entries) in s2.store and s.processRoots in s2.store and s.projectRoots in s2.store and
     Path.(s.origin) in s2.privateStore and Path.(s.displaced) in s2.privateStore and
     (some s.quarantined implies s.privateStore in s2.privateStore))
}

check LockCompleteMovesNoPin for 4 expect 0
check LockUpdateMovesOnlyTarget for 4 expect 0
check ReapplyPreservesSettledHome for 4 expect 0
check ApplyPreservesUnconsentedAndSavesDisplaced for 4 expect 0
check RollbackHonorsConsent for 4 expect 0
check GcPreservesReachableAndQuarantinedPrivate for 4 expect 0

-- Scenario witnesses (all expect 1; scope strictly smaller than checks for M3).
run ScenarioReapplySameGen {
  some s, s2: State | ReapplySameGen[s, s2] and some Path.(s.live)
} for 2 expect 1

run ScenarioPostRollbackThirdGenApply {
  some s1, s2, s3: State, g1, g2, g3: Gen |
    g1 != g2 and g2 != g3 and g1 != g3 and
    s1.current = g2 and g1 in s1.committed and g2 in s1.committed and
    RollbackGen[s1, s2, g1] and ApplyGen[s2, s3, g3, none]
} for 3 expect 1

run ScenarioGcQuarantineHoldsPrivate {
  some s, s2: State, d: StoreDigest |
    some s.quarantined and d in s.privateStore and
    d not in (Path.(s.origin) + Path.(s.displaced)) and
    GcStep[s, s2] and d in s2.privateStore
} for 2 expect 1
