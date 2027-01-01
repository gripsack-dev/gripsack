/*
 * GripsackModel.als: a home, the ledger of what stood in it, the lock and the store, while the
 * user edits files and upstream changes. Alloy 6.2. Tracking issue: #950.
 *
 * Contracts: docs/spec/deploy.md (the decision table, D-0132, D-0133), docs/spec/gc.md,
 * docs/spec/lock.md, docs/rfcs/2026-12-31-model-and-completeness-basis.md and its companions.
 * The laws L1 to L15 are numbered in the wiki page The-model.
 *
 * Bounded: every result holds up to the scope of its command, and for this model, not for the
 * shipped code. A trace of N steps is N - 1 commands.
 *
 *   L2           PinsMoveOnlyByUpdate             which pin the lock holds, whatever upstream does
 *   L6           WithoutInvariantAcrossSwitches   the `without` part, over the exact-undo modes
 *   L7, DEP-20   StrictAndRollbackHonorConsent    what may be replaced without `--take-over`
 *   L7           AllOrNothing                     a refused apply changes nothing
 *   L8           OriginReturns                    what stood there first comes back
 *   L9           NothingLost                      between whole commands
 *   L12          SeedNeverOverwritesAppEdit       when a seed is written and when it goes
 *   L13, L14     CollectionRespectsLeases         gc, and the objects a rollback needs
 *   #946         TreePathNoFileUnderFile          derived: no step assumes it
 *
 * The adversary is a user or a program that creates, replaces or removes any file the filesystem
 * lets it, between any two commands, and an upstream that offers anything at any moment. The
 * runs `Attack*` make each attempt and show what comes of it.
 *
 * Not modelled:
 *   - L1, layers and `-e L1,L2`: proved in Lean over the kernel (MACH-14, MACH-15, OVR-2 to
 *     OVR-8). An earlier version of this model assumed the order that it asserted.
 *   - L6: `put-get`, `get-put`, `put-put` and `undo` as laws of their own.
 *   - L9: a crash, a power loss, or an edit while a switch runs. A switch is one step here
 *     (proofs/Model/, Splice.tla, deploy_crash.rs). Nor is it checked that what is kept is
 *     reported.
 *   - L2: a settled lock needs no network, and lock bytes do not depend on the host.
 *   - L12: everything but `seed`.
 *   - `block`, `patch`, `release`, permission bits, two spellings of a path, an empty directory
 *     and the directories Gripsack made.
 *   - Pruned generations (`gc --keep`), the locks of processes (Launch.tla), and `E0508`: no
 *     object is damaged or removed but by `gc`.
 *   - L3, L4, L5, L10, L11, L15.
 *
 * Where the contracts leave room:
 *   - A tree named by the lock alone is no root of gc (gc.md has no such root): `sync` fetches
 *     it again, under the digest of the pin. So nothing here links pins to the store.
 *   - A directory that was taken over returns when its path is let go, as the lens RFC says of
 *     the exact-undo modes. deploy.md and D-0088 keep it aside for the user instead.
 *   - A file of the user's above an `absent` path is refused like one above any destination;
 *     deploy.md does not say.
 *
 * Run: python3 models/relational/calibrate.py
 */
module GripsackModel

// ============================================================================
// 1. The world
// ============================================================================

sig Digest { refs: set Digest }

// A path, and what stands there: a file or a link (one digest), or nothing. A directory is a
// path with something below it; an empty directory is the same as nothing.
sig Path {
  parent: lone Path,
  var live: lone Digest,

  // The ledger of origins, beside the generations (D-0132). `origin` is what stood here before
  // Gripsack; nothing, for a path in `Had`, means that nothing stood here.
  var origin: lone Digest,
  // What Gripsack wrote at a seed (`seeds` in the ledger, DEP-66).
  var seeded: lone Digest,
  // What stood here when a path above was taken over as a directory.
  var covered: lone Digest,
  // `roots/displaced/`: only the user removes a record, and no command does.
  var records: set Digest
}
// The managed paths that are in the ledger. One that is managed and not here was left alone by a
// rollback, or is a seed that found a file.
var sig Had in Path {}

abstract sig Mode {}
// `Link` is also the whole-directory link, as in the kernel (`deploy::Mode::Link`).
one sig Link, Copy, Absent, Seed extends Mode {}

// A generation. `displaced` is part of the manifest: the origins of the time it was written.
sig Gen {
  mode: Path -> lone Mode,
  target: Path -> lone Digest,
  var displaced: Path -> lone Digest
}
var sig Committed in Gen {}
var lone sig Current in Gen {}

fact PathsAreATree { no p: Path | p in p.^parent }

fact WellFormedManifests {
  all g: Gen {
    (g.target).Digest = (g.mode).(Link + Copy + Seed)
    // The manifest reader refuses two destinations of which one is above the other.
    no (g.mode).Mode & below[(g.mode).Mode]
  }
}

var sig Store in Digest {}

// Who holds objects from outside: a process, a project, a pinned directory. The two other kinds
// of lease, retained generations and displaced files, are `Committed` and `records`.
abstract sig Holder { var leases: set Digest }
one sig Process, Project, Pinned extends Holder {}

sig Spec {}
sig Pin {}
sig Platform {
  var pins: Spec -> lone Pin,
  // What upstream offers at this moment. Nothing constrains it: it is the adversary's.
  var upstream: Spec -> set Pin
}

// ============================================================================
// 2. What is typed: the command of this moment and its arguments
// ============================================================================

abstract sig Command {}
one sig Apply, TakeOver, Rollback, Unmanage,
        Edit, Lock, Update, Hold, Drop, Gc, Idle extends Command {}

// Inputs, not records of what happened: they are free in every state, and the next state
// follows from them.
var one sig Now in Command {}
var one sig Arg in Gen {}
var sig Named in Spec {}

fun switching: set Command { Apply + TakeOver + Rollback + Unmanage }

// ============================================================================
// 3. Reading the state
// ============================================================================

fun above[p: set Path]: set Path { p.^parent }
fun below[p: set Path]: set Path { p.^~parent }

fun managed: set Path { Current.mode.Mode }
fun exact: set Path { Current.mode.(Mode - Seed) }

// What Gripsack last wrote at each managed path.
fun wrote: Path -> Digest { (exact <: Current.target) + seeded }

pred Tree[L: Path -> Digest] {
  // Nothing is below a file or a link.
  no L.Digest & below[L.Digest]
}

// Nothing stands at `p`, or only what Gripsack wrote, and nothing is above or below it.
pred Untouched[p: Path] {
  p.live in p.wrote and no (above[p] + below[p]).live
}

// ============================================================================
// 4. A switch: what leaves goes first, then what comes is entered
// ============================================================================

fun entering: lone Gen { Now = Unmanage implies none else Arg }
fun coming: set Path { entering.mode.Mode }
fun comingExact: set Path { entering.mode.(Mode - Seed) }

// The paths that leave and are put back as they were: `own` or absent (the decision table).
fun undone: set Path { { p: managed - coming | Untouched[p] } }

// The home once they are.
fun between: Path -> Digest {
  (Path - undone - below[undone]) <: live + undone <: origin + below[undone] <: covered
}

// Needs no consent: nothing is there, Gripsack's own, or the very bytes that come (#921).
pred Free[p: Path] {
  p.between in p.(wrote + entering.target) and no below[p].between
}

// What the generation displaced when it was written may be displaced again (DEP-20). One that is
// not written yet has displaced nothing.
pred Consented[p: Path] {
  p not in Had + exact
  p.between = p.(entering.displaced)
  no below[p].between
}

// The destinations that are entered; an apply that leaves one alone is refused, a rollback not.
fun entered: set Path { { p: comingExact | Free[p] or Now = TakeOver or Consented[p] } }

// A seed is written where nothing is, or in place of Gripsack's own link.
fun sown: set Path {
  { p: coming - comingExact |
      no below[p].between and (no p.between or (p.(Current.mode) = Link and p.between in p.wrote)) }
}

pred Admitted {
  // An apply writes a generation of its own; a rollback enters one that is written.
  Now in Apply + TakeOver => Arg not in Committed
  Now = Rollback => Arg in Committed
  // E0518: a file where a directory has to be. Only an origin that returns gives way, and only
  // to `--take-over`.
  all x: above[coming] | some x.between => Now = TakeOver and x in undone + below[undone]
  // E0518: a path that leaves and would still be there, inside a destination that comes.
  Now != TakeOver => no (below[coming] & (managed + below[undone])).between
  // E0501, E0506: drift and foreign files.
  Now = Apply => comingExact in entered
}

// What the switch writes, and the paths it had in the ledger and still has.
fun written: set Path { entered + sown }
fun kept: set Path { Had & coming }
// Managed, never Gripsack's, and now the entry's bytes: as good as its own.
fun adopted: set Path { { p: entered & managed - Had | some p.between and p.between in p.wrote } }

pred Switch {
  Current' = entering
  Committed' = Committed + entering
  Now in Apply + TakeOver => displaced' = displaced + entering -> origin'
  Now in Rollback + Unmanage => displaced' = displaced
  live' = (Path - written - below[entered] - above[coming]) <: between + written <: entering.target
  Had' = kept + sown + (entered - adopted)
  origin' = kept <: origin + (entered - adopted - kept) <: between
  seeded' = sown <: entering.target + ((kept & entering.mode.Seed) - sown) <: wrote
  covered' = below[kept] <: covered + below[entered - kept] <: between
  records' = records
    // could not be put back
    + (((managed - coming - undone) <: origin + below[managed - coming - undone] <: covered) - live)
    // an origin that gave way to what is below it
    + above[coming] <: between
    // an edit that a second take-over evicts, and a directory in its place
    + (entered & kept) <: (between - wrote - entering.target - origin)
    + below[entered & kept] <: between
}

// ============================================================================
// 5. Steps
// ============================================================================

pred HomeStays {
  live' = live
  LedgerStays
}

pred LedgerStays {
  origin' = origin
  seeded' = seeded
  covered' = covered
  records' = records
  Had' = Had
  displaced' = displaced
  Committed' = Committed
  Current' = Current
}

// The user or a program, at any path the filesystem lets it write or remove, whoever manages it.
pred EditStep {
  some p: Path {
    some p.live' => no (above[p] + below[p]).live
    live' - p -> Digest = live - p -> Digest
  }
  LedgerStays
}

fun ledger: set Digest { Path.(origin + covered + records) }

// What `gc` keeps (gc.md). A pin of the lock is not among it: what it names is fetched again.
fun roots: set Digest {
  ledger + Path.(Committed.target) + Path.(Committed.displaced) + Holder.leases
}

pred StoreStep {
  Now in switching => Store' = Store + (ledger' + Path.(entering.target)).*refs
  Now = Gc => Store' = Store & roots.*refs
  Now = Hold => (some h: Holder, d: Digest | leases' = leases + h -> d and Store' = Store + d.*refs)
  Now = Drop => (some h: Holder, d: Digest | leases' = leases - h -> d)
  Now not in switching + Gc + Hold => Store' = Store
  Now not in Hold + Drop => leases' = leases
}

pred LockStep {
  all plat: Platform, s: Spec {
    Now = Lock and no plat.pins[s] => plat.pins'[s] in plat.upstream[s]
    Now = Update and s in Named => plat.pins'[s] in plat.upstream[s] or plat.pins'[s] = plat.pins[s]
    not (Now = Lock and no plat.pins[s]) and not (Now = Update and s in Named)
      => plat.pins'[s] = plat.pins[s]
  }
}

fact Traces {
  // Nothing is deployed, held or locked yet. The home and the store are any.
  Tree[live]
  no Current
  no Committed
  no Had
  no origin + seeded + covered + records
  no displaced
  no leases
  no pins
  always {
    Now in switching and Admitted => Switch
    Now in switching and not Admitted => HomeStays
    Now = Edit => EditStep
    Now not in switching + Edit => HomeStays
    StoreStep
    LockStep
  }
}

// ============================================================================
// 6. Laws
// ============================================================================

// No generation in force names `p` or a path above it: it is the user's alone.
pred Users[p: Path] { no (p + above[p]) & managed }
// Gripsack manages `p` and it shows exactly what the generation says.
pred Shows[p: Path] {
  p in exact
  p.live = p.(Current.target)
  no (above[p] + below[p]).live
}

// L8. A path that is no longer managed shows what stood there when Gripsack took it, however
// often it was updated, edited and taken over again, or rolled back in between.
assert OriginReturns {
  always all p: Path {
    let taken = { q: p | Users[q] and after Shows[q] } |
    (Shows[p] and after (Users[p] and no below[p] & managed)
     and (p in exact since some taken))
      => all x: Digest |
        (after x in p.live) iff (p in exact since (some taken and x in p.live))
  }
  // what Gripsack wrote is never taken for what was there before it (DEP-59)
  always all p: Path | no p.(origin' - origin) & p.wrote
}

// L6. What the home would be without Gripsack: the constant complement of the exact-undo modes.
fun without: Path -> Digest {
  (Path - Had - below[Had]) <: live + Had <: origin + below[Had] <: covered
}

assert WithoutInvariantAcrossSwitches {
  always (Now in switching => all p: Path {
    // an edit at a path that leaves stays, in place of the origin (NothingLost has the origin)
    (no x: (p + above[p]) & managed - managed' | not Untouched[x])
    // an origin that gives way to what comes below it, with consent
    and not (Now = TakeOver and p in above[managed'])
    // a path Gripsack never had, where the user wrote the entry's own bytes
    and not (p in exact - Had and some p.live and p.live in p.wrote)
      => p.without' = p.without
  })
}

// L9. Whatever a command removes or replaces was Gripsack's own or survives: in the home, as an
// origin, under what covers it or in a record; and what the ledger names can be read.
assert NothingLost {
  always all p: Path {
    p.(origin + covered + records) in p.(live' + origin' + covered' + records')
    Now != Edit => p.live - p.wrote in p.(live' + origin' + covered' + records')
    p.(origin + covered + records).*refs in Store
    // and a record is of the user's, and of nothing that is an origin or in its place again
    p.(records' - records) in p.(live - wrote + origin + covered) - p.origin' - (p - managed').live'
  }
}

// L7, DEP-20. Without `--take-over` nothing of the user's is replaced, but for the very file
// that the generation of a rollback displaced when it was written.
assert StrictAndRollbackHonorConsent {
  // a strict apply changes no file that is not Gripsack's
  always all p: Path |
    Now = Apply and p.live not in p.wrote => p.live' = p.live
  // an edited path that is let go is left as it is, by every command
  always all p: Path |
    Now in switching and p.live not in p.wrote and no (p + above[p] + below[p]) & managed'
      => p.live' = p.live
  // what comes back when a path is let go is there afterwards, and not under what comes
  always all p: managed - managed' |
    Now in switching - TakeOver and Untouched[p]
      => p.live' = p.origin and all q: below[p] - managed' | q.live' = q.covered
  // nothing that is let go stays above or below what comes (E0518)
  always all p: managed - managed' + (covered - covered').Digest |
    Now in switching - TakeOver and some p.live' => no (above[p] + below[p]) & managed'
  // consent is to what stands at a path that comes or inside it, not above it (D-0133)
  always all p: Path |
    Now in switching and some p.live - p.wrote - p.live' => p in managed' + below[managed']
  // a rollback replaces a file only if the user agreed to it when its generation was written
  always all p: Path, x: Digest, g: Arg |
    Now = Rollback and x in p.live - p.wrote - p.live'
      => p not in Had and once (g not in Committed and after (g in Committed and x in p.origin))
  // and then it does
  always all p: Path, x: Digest, g: Arg |
    Now = Rollback and g = Current' and p in exact' and Users[p] and x in p.live
    and once (g not in Committed and after (g in Committed and x in p.origin))
      => (after Shows[p])
}

// L7. An apply is refused and changes nothing, or the whole home is the generation's.
assert AllOrNothing {
  always (Now in Apply + TakeOver and Current' = Current
    => live' = live and origin' = origin and covered' = covered and records' = records)
  always (Now in Apply + TakeOver and Current' != Current
    => all p: managed' | (after Shows[p]) or (p not in exact' and some (p + below[p]).live'))
}

// L12. A seed is written where nothing is, and only there; it goes when Gripsack wrote it and
// nobody changed it, and only then.
pred Seeded[p: Path] { p.(Current.mode) = Seed }

assert SeedNeverOverwritesAppEdit {
  always all p: Path |
    Now in switching and (after Seeded[p]) and some p.live and not (p.(Current.mode) = Link and p.live in p.wrote)
      => p.live' = p.live
  // nothing is there, the user removed the seed, or Gripsack's own link was there
  always all p: Path |
    Now in switching and Current' != Current and (after Seeded[p]) and no p.covered
    and (no p.live or (p.(Current.mode) = Link and p.live in p.wrote))
      => p.live' = p.(Current'.target) or some below[p].live'
  // Gripsack made the file, and it is as it was made
  always all p: Path, x: Digest |
    ((Seeded[p] and x in p.live) since (Users[p] and no p.live and after (Seeded[p] and x in p.live)))
    and after (Users[p] and no below[p] & managed) and Now in switching
      => no p.live'
  // Gripsack found a file, equal to the seed or not
  always all p: Path |
    ((Seeded[p] and some p.live) since (Users[p] and some p.live and after Seeded[p]))
    and after (Users[p] and no below[p] & managed) and Now in switching
      => p.live' = p.live
}

// #946. Nothing is ever below a file: in the home, and when what leaves is gone and nothing has
// come yet. No step assumes it.
assert TreePathNoFileUnderFile {
  always Tree[live]
  always (Now in switching and Current' != Current => Tree[between])
}

// L2. A pin is what upstream offered when the lock first had the spec, or when an update that
// named it last found something, whatever upstream offers since.
assert PinsMoveOnlyByUpdate {
  always all plat: Platform, s: Spec, x: plat.pins[s] |
    before ((not (Now = Update and s in Named and plat.pins'[s] != plat.pins[s]))
      since (x in plat.upstream[s]
             and ((Now = Lock and no plat.pins[s]) or (Now = Update and s in Named))))
}

// L13, L14. Collection takes nothing that a lease, a file kept for the user or a retained
// generation reaches: a rollback finds every object of its generation (E0508 cannot happen).
assert CollectionRespectsLeases {
  always all h: Holder | h.leases.*refs in Store
  always all g: Committed | Path.(g.target + g.displaced).*refs in Store
}

// ============================================================================
// 7. Attacks
//
// Each run makes the attempt and shows what comes of it.
// ============================================================================

// The user replaces the file between two generations; the older one knows only the first file.
pred AttackStaleOrigin {
  some p: Path, disj x, z: Digest {
    p.live = x and Now = TakeOver
    and after (Shows[p] and x in p.(Current.displaced) and Now = Unmanage
    and after (p.live = x and Now = Edit
    and after (p.live = z and Now = TakeOver
    and after (Shows[p] and Now = Rollback and x in p.(Arg.displaced)
    and after (Shows[p] and Now = Unmanage
    and after (p.live = z))))))
  }
}

// An edit under a first and a second take-over: the edit is recorded, the first file returns.
pred AttackSecondTakeOver {
  some p: Path, disj x, y: Digest {
    p.live = x and Now = TakeOver
    and after (Shows[p] and Now = Edit
    and after (p.live = y and y not in p.wrote and Now = TakeOver
    and after (Shows[p] and y in p.records and Now = Unmanage
    and after (p.live = x))))
  }
}

// A strict apply over a file of the user's, and over an edit of a managed one.
pred AttackStrictApply {
  some p: Path, disj x, y: Digest {
    p.live = x and Now = Apply and p in comingExact and x not in p.(entering.target)
    and after (p.live = x and no Current and Now = TakeOver
    and after (Shows[p] and Now = Edit
    and after (p.live = y and y not in p.wrote and Now = Apply and p in comingExact and y not in p.(entering.target)
    and after (p.live = y and p in Had))))
  }
}

// A file adopted for its equal bytes is the user's all the same (#921).
pred AttackEqualBytes {
  some p: Path, x: Digest {
    p.live = x and Now = Apply and p in comingExact
    and after (Shows[p] and p.live = x and Now = Unmanage
    and after (p.live = x))
  }
}

// A rollback replaces the file its generation displaced, and no other.
pred AttackRollback {
  some p: Path, disj x, z: Digest {
    p.live = x and Now = TakeOver
    and after (Shows[p] and Now = Unmanage
    and after (p.live = x and Now = Rollback and p in comingExact
    and after (Shows[p] and Now = Unmanage
    and after (p.live = x and Now = Edit
    and after (p.live = z and Now = Rollback and p in comingExact and z not in p.(entering.target)
    and after (p.live = z and p in exact and p not in Had))))))
  }
}

// A rollback over an edit of a managed path: it goes on and leaves the edit.
pred AttackRollbackOverEdit {
  some disj p, q: Path, y: Digest {
    no live and Now = Apply
    and after (Shows[p] and Now = Apply
    and after (Shows[p] and Shows[q] and Now = Edit
    and after (p.live = y and y not in p.wrote and Now = Rollback
      and p + q in comingExact and y not in p.(entering.target) and q.wrote != q.(entering.target)
    and after (p.live = y and Shows[q]))))
  }
}

// The origin of a path that leaves would stand where a directory has to be. Refused; with
// consent it gets a record.
pred AttackOriginInTheWay {
  some a, q: Path, x: Digest {
    q.parent = a and a.live = x and Now = TakeOver and a in comingExact
    and after (Shows[a] and Now = Apply and q in comingExact
    and after (Shows[a] and Now = TakeOver and q in comingExact
    and after (Shows[q] and no a.live and x in a.records)))
  }
}

// The same inside a directory that comes as one link, on a strict apply and on a rollback.
pred AttackOriginInside {
  some a, q: Path, x: Digest {
    q.parent = a and q.live = x and Now = TakeOver and a in comingExact
    and after (Shows[a] and q.covered = x and Now = TakeOver and q in comingExact
    and after (Shows[q] and q.origin = x and Now = Rollback and a in comingExact
    and after (Shows[q] and Now = Unmanage
    and after (q.live = x))))
  }
}

// Nobody consents to replace a file by naming what is below it (D-0133).
pred AttackTakeOverFromBelow {
  some a, q: Path, x: Digest {
    q.parent = a and a.live = x and Now = TakeOver and q in comingExact
    and after (a.live = x and no Current and no a.records)
  }
}

// A directory of the user's is taken over whole and returns.
pred AttackDirectory {
  some a, q: Path, x: Digest {
    q.parent = a and q.live = x and Now = Apply and a in comingExact
    and after (q.live = x and no Current and Now = TakeOver
    and after (Shows[a] and Now = Unmanage
    and after (q.live = x)))
  }
}

// The user removes a managed link, puts a directory there and lets the path go.
pred AttackDirectoryOverManaged {
  some a, q: Path, disj x, y: Digest {
    q.parent = a and a.live = x and Now = TakeOver and a in comingExact
    and after (Shows[a] and Now = Edit
    and after (no live and Now = Edit
    and after (q.live = y and Now = Unmanage
    and after (q.live = y and no a.live and x in a.records))))
  }
}

// Something appears where a path is kept absent, or its parent becomes a file.
pred AttackAbsent {
  some a, q: Path, disj x, y: Digest {
    q.parent = a and q.live = x and Now = TakeOver and q.(entering.mode) = Absent
    and after (Shows[q] and no live and Now = Edit
    and after (a.live = y and Now = Unmanage
    and after (a.live = y and x in q.records)))
  }
}

// An application rewrites its seed: no apply touches it, and it stays when its entry goes.
pred AttackSeed {
  some p: Path, disj v, w: Digest {
    no live and Now = Apply and p in sown
    and after (Seeded[p] and p.live = v and Now = Edit
    and after (p.live = w and Now = TakeOver and p in coming - comingExact
    and after (Seeded[p] and p.live = w and Now = Unmanage
    and after (p.live = w))))
  }
}

// A seed that was not touched goes; an equal file that was there first does not.
pred AttackEqualSeed {
  some disj p, q: Path, v: Digest {
    no p.live and q.live = v and Now = Apply and p + q in coming - comingExact
    and after (p.live = v and q.live = v and q.(Current.target) = v and Now = Unmanage
    and after (no p.live and q.live = v))
  }
}

// Upstream withdraws what is locked: `lock` keeps the pin, `update` of another tool as well.
pred AttackUpstream {
  some plat: Platform, disj s, other: Spec, disj a, b: Pin {
    Now = Lock and plat.upstream[s] = a
    and after (plat.pins[s] = a and plat.upstream[s] = b and plat.upstream[other] = b and Now = Lock
    and after (plat.pins[s] = a and plat.upstream[s] = b and Now = Update and Named = other
    and after (plat.pins[s] = a and plat.upstream[s] = b and Now = Update and Named = s
    and after (plat.pins[s] = b))))
  }
}

// gc runs while a process holds a tree, and again when it has let go.
pred AttackCollection {
  some h: Holder, disj d, part, junk: Digest {
    d.refs = part and junk in Store and no live and Now = Hold
    and after (h.leases = d and Now = Gc
    and after (d + part in Store and junk not in Store and Now = Drop
    and after (no Holder.leases and d in Store and Now = Gc
    and after (no Store))))
  }
}

// gc between two generations: the one left behind keeps what a rollback to it needs.
pred AttackCollectionBeforeRollback {
  some p: Path, disj x, v, w: Digest {
    p.live = x and Now = TakeOver
    and after (p.live = v and Now = Apply
    and after (p.live = w and w != v and Now = Gc
    and after (v + x in Store and Now = Rollback and p in comingExact
    and after (p.live = v))))
  }
}

// ============================================================================
// 8. Commands
// ============================================================================

check OriginReturns for 3 but 2 Path, 2 Gen, 4 Digest, 1 Platform, 1 Spec, 1 Pin, 7 steps expect 0
check WithoutInvariantAcrossSwitches for 3 but 2 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 7 steps expect 0
check NothingLost for 3 but 2 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 7 steps expect 0
check StrictAndRollbackHonorConsent for 3 but 2 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 6 steps expect 0
check AllOrNothing for 3 but 2 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 7 steps expect 0
check SeedNeverOverwritesAppEdit for 3 but 2 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 6 steps expect 0
check TreePathNoFileUnderFile for 3 but 3 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 6 steps expect 0
check PinsMoveOnlyByUpdate for 3 but 1 Path, 1 Gen, 1 Digest, 2 Platform, 2 Spec, 3 Pin, 7 steps expect 0
check CollectionRespectsLeases for 3 but 2 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 7 steps expect 0

run AttackStaleOrigin for 3 but 2 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 8 steps expect 1
run AttackSecondTakeOver for 3 but 2 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 6 steps expect 1
run AttackStrictApply for 3 but 2 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 6 steps expect 1
run AttackEqualBytes for 3 but 2 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 4 steps expect 1
run AttackRollback for 3 but 2 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 8 steps expect 1
run AttackRollbackOverEdit for 3 but 2 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 6 steps expect 1
run AttackOriginInTheWay for 3 but 2 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 5 steps expect 1
run AttackOriginInside for 3 but 2 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 6 steps expect 1
run AttackTakeOverFromBelow for 3 but 2 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 3 steps expect 1
run AttackDirectory for 3 but 2 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 5 steps expect 1
run AttackDirectoryOverManaged for 3 but 2 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 6 steps expect 1
run AttackAbsent for 3 but 2 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 5 steps expect 1
run AttackSeed for 3 but 2 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 6 steps expect 1
run AttackEqualSeed for 3 but 2 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 4 steps expect 1
run AttackUpstream for 3 but 1 Path, 1 Gen, 1 Digest, 1 Platform, 2 Spec, 2 Pin, 6 steps expect 1
run AttackCollection for 3 but 2 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 6 steps expect 1
run AttackCollectionBeforeRollback for 3 but 2 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 6 steps expect 1
