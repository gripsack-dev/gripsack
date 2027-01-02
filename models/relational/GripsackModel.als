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
 *   L2           PinsMoveOnlyByUpdate             a held pin stays, and was offered when it was taken
 *   L6           WithoutInvariantAcrossSwitches   the `without` part, over the exact-undo modes
 *   L7, DEP-20   StrictAndRollbackHonorConsent    what may be replaced without `--take-over`
 *   L7           AllOrNothing                     an apply that is not refused enters every path
 *   L8           OriginReturns                    the file that stood there first comes back
 *   L9           NothingLost                      between whole commands
 *   L12          SeedNeverOverwritesAppEdit       when a seed is written and when it goes
 *   L13, L14     CollectionRespectsLeases         gc, and the objects a rollback needs
 *   #946         TreePathNoFileUnderFile          no step of a switch assumes it; the user's step and
 *                                                 the first state do
 *
 * The adversary is a user or a program that creates, replaces or removes one file at a time,
 * wherever the filesystem lets it, between any two commands, and an upstream that offers anything
 * at any moment. Each run `Attack*` shows that one scenario can be reached. Where the scenario is
 * an attempt that succeeds, the run asks for its result; where it is an attempt that is refused,
 * the run asks that nothing but the guard it is about stands in the way.
 *
 * Not modelled:
 *   - L1, layers and `-e L1,L2`: proved in Lean over the kernel (MACH-14, MACH-15, OVR-2 to
 *     OVR-8). An earlier version of this model assumed the order that it asserted.
 *   - L6: `put-get`, `get-put`, `put-put` and `undo` as laws of their own.
 *   - L9: a crash, a power loss, or an edit while a switch runs. A switch is one step here
 *     (proofs/Model/, Splice.tla, deploy_crash.rs). Nor is it checked that what is kept is
 *     reported.
 *   - L2: a settled lock needs no network, and lock bytes do not depend on the host. Every spec
 *     here stays declared: the lock drops the pin of a declaration that left the file.
 *   - L12: everything but `seed`.
 *   - A re-apply of an unchanged manifest (deploy.md, settle == Repair), the most common command:
 *     `Apply` here always writes a new generation. The repair puts back what it displaced before
 *     without asking, so the laws of consent would not hold of it as they stand. Open question
 *     #988.
 *   - `--take-over PATH`: consent here is to all that comes, or to nothing.
 *   - `block`, `patch`, `release`, permission bits, two spellings of a path, an empty directory,
 *     a socket or a device, and the directories Gripsack made.
 *   - Pruned generations (`gc --keep`, and the pruning that `apply` does), the locks of processes
 *     (Launch.tla), and `E0508`: no object is damaged or removed but by `gc`.
 *   - L3, L4, L5, L10, L11, L15.
 *
 * Where the code does something else:
 *   - A file that is exactly the origin of its path, put back by hand at a managed path, is an edit
 *     here, as D-0132 says: a strict apply refuses it and a rollback leaves it. The code replaces
 *     it in both cases, without `--take-over`. The owner decides which is right: #988.
 *
 * Where the contracts leave room:
 *   - A tree named by the lock alone is no root of gc (gc.md has no such root): `sync` fetches
 *     it again, under the digest of the pin. So nothing here links pins to the store.
 *   - A file of the user's above an `absent` path. deploy.md does not say whether it is in the way.
 *     The code accepts the entry and writes nothing, and so does the model. The owner is asked to
 *     confirm it.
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

// The paths that leave, and those that are put back as they were: `own` or absent (the decision
// table).
fun leaving: set Path { managed - coming }
fun undone: set Path { { p: leaving | Untouched[p] } }

// The home once they are.
fun between: Path -> Digest {
  (Path - undone) <: live + undone <: origin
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
  // E0518: a path that leaves and would still be there, above what comes. Only an origin that
  // returns gives way, and only to `--take-over`.
  all x: leaving & above[coming] | some x.between => Now = TakeOver and x in undone
  // E0518: a file of the user's where a directory has to be. Nothing is made for an absent path.
  no (above[coming - entering.mode.Absent] - leaving).between
  // E0518: a path that leaves and would still be there, or the user's directory in its place,
  // inside what comes.
  Now != TakeOver => no (inside + below[inside]).between
  // E0501, E0506: drift and foreign files.
  Now = Apply => comingExact in entered
}

// What the switch writes, and the paths it had in the ledger and still has.
fun written: set Path { entered + sown }
fun kept: set Path { Had & coming }
// Managed, never Gripsack's, and now the entry's bytes: as good as its own.
fun adopted: set Path { { p: entered & managed - Had | some p.between and p.between in p.wrote } }

// Leaves from inside a destination that comes.
fun inside: set Path { leaving & below[coming] }
// Put back, and in the way of what is below it.
fun yielding: set Path { undone & above[coming] }

pred Switch {
  Current' = entering
  Committed' = Committed + entering
  Now in Apply + TakeOver => displaced' = displaced + entering -> origin'
  Now in Rollback + Unmanage => displaced' = displaced
  live' = (Path - written - below[entered] - yielding) <: between + written <: entering.target
  Had' = kept + sown + (entered - adopted)
  origin' = kept <: origin + (entered - adopted - kept) <: between
  seeded' = sown <: entering.target + ((kept & entering.mode.Seed) - sown) <: wrote
  records' = records
    // could not be put back
    + ((leaving - undone) <: origin - live)
    // an origin that gave way to what is below it
    + yielding <: between
    // an edit that a second take-over evicts
    + (entered & kept) <: (between - wrote - entering.target - origin)
    // what was in a directory that is taken over: it is kept aside and does not return (D-0088)
    + below[entered] <: between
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

fun ledger: set Digest { Path.(origin + records) }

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
    // what the lock lacks is resolved, by `update` of another tool as well
    Now in Lock + Update and no plat.pins[s] => plat.pins'[s] in plat.upstream[s]
    // what is found takes the place of the pin; nothing found changes nothing
    Now = Update and s in Named and some plat.pins[s]
      => plat.pins'[s] = plat.pins[s] or some plat.pins'[s] & plat.upstream[s]
    not (Now in Lock + Update and no plat.pins[s]) and not (Now = Update and s in Named)
      => plat.pins'[s] = plat.pins[s]
  }
}

fact Traces {
  // Nothing is deployed, held or locked yet. The home and the store are any.
  Tree[live]
  no Current
  no Committed
  no Had
  no origin + seeded + records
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

// L8. A path that Gripsack took, and that then showed its entry, shows when it is let go what stood
// there when it was taken, whatever was updated, edited, taken over again or rolled back in between.
// The checked scope has two generations, so at most two applies. Taken is the first switch after
// which the path shows its entry: a rollback may have left a file there before.
// A directory is not covered. What was in one that is taken over goes to a record and does not
// return (deploy.md, D-0088): NothingLost has it.
fun taken: set Path {
  { q: Path | Now in switching and after Shows[q]
      and ((q in exact and q.live != q.(Current.target)) since Users[q]) }
}

assert OriginReturns {
  always all p: Path |
    (Shows[p] and after (Users[p] and no below[p] & managed) and (p in exact since p in taken))
      => all x: Digest |
        (after x in p.live) iff (p in exact since (p in taken and x in p.live))
  // what Gripsack wrote is never taken for what was there before it (DEP-59)
  always all p: Path | no p.(origin' - origin) & p.wrote
}

// L6. What the files of the home would be without Gripsack: the constant complement of the
// exact-undo modes. Not a law of consent, nor of a directory that is taken over.
fun without: Path -> Digest {
  (Path - Had - below[Had]) <: live + Had <: origin
}

assert WithoutInvariantAcrossSwitches {
  always (Now in switching => all p: Path {
    // an edit at a path that leaves stays, in place of the origin (NothingLost has the origin)
    (no x: (p + above[p]) & managed - managed' | not Untouched[x])
    // with consent, an origin gives way to what comes below it, and a directory to what comes
    // over it
    and not (Now = TakeOver and p in above[managed'] + below[managed'])
    // a path Gripsack never had, where the user wrote the entry's own bytes
    and not (p in exact - Had and some p.live and p.live in p.wrote)
      => p.without' = p.without
  })
}

// L9. Whatever a command removes or replaces was Gripsack's own or survives: in the home, as an
// origin or in a record. Bytes equal to the entry count as Gripsack's, also at a path that a
// rollback left alone and where the user wrote them: such a file goes without a record (#989).
// That what the ledger names can be read is CollectionRespectsLeases.
assert NothingLost {
  always all p: Path {
    p.(origin + records) in p.(live' + origin' + records')
    Now != Edit => p.live - p.wrote in p.(live' + origin' + records')
    // and a record is of the user's, and of nothing that is an origin or in its place again
    p.(records' - records) in p.(live - wrote + origin) - p.origin' - (p - managed').live'
  }
}

// L7, DEP-20. Without `--take-over` nothing of the user's is replaced, but for the very file
// that the generation of a rollback displaced when it was written. So for an apply of a new
// generation and a rollback, in the model. The code also replaces an origin that the user put back
// by hand (#988).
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
    Now in switching - TakeOver and Untouched[p] => p.live' = p.origin
  // nothing that is let go stays above what comes, nor inside it, where the user may have made a
  // directory of it (E0518)
  always all p: managed - managed' | Now in switching - TakeOver and some p.live' => no below[p] & managed'
  always all p: (managed - managed') & below[managed'] | Now in switching - TakeOver => no (p + below[p]).live'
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

// L7. An apply is refused and changes nothing, or the whole home is the generation's: every path
// shows its entry, but for a seed that found something and an absent path below a file of the
// user's, where nothing can be. Paths that are let go are not in it.
// The first half is how a refusal is written in this model (`HomeStays`); the second is the law.
assert AllOrNothing {
  always (Now in Apply + TakeOver and Current' = Current
    => live' = live and origin' = origin and records' = records)
  always (Now in Apply + TakeOver and Current' != Current
    => all p: managed' | (after Shows[p])
         or (p not in exact' and some (p + below[p]).live')
         or (p.(Current'.mode) = Absent and no (p + below[p]).live'))
}

// L12. A seed is written where nothing is, or over Gripsack's own link, and only there. When its
// path is let go it goes if Gripsack made the file and it is as it was made; one that was changed
// and one that was found stay.
pred Seeded[p: Path] { p.(Current.mode) = Seed }

assert SeedNeverOverwritesAppEdit {
  always all p: Path |
    Now in switching and (after Seeded[p]) and some p.live and not (p.(Current.mode) = Link and p.live in p.wrote)
      => p.live' = p.live
  // nothing is there, the user removed the seed, or Gripsack's own link was there
  always all p: Path |
    Now in switching and Current' != Current and (after Seeded[p])
    and (no p.live or (p.(Current.mode) = Link and p.live in p.wrote))
      => p.live' = p.(Current'.target) or some below[p].live'
  // Gripsack made the file, and it is as it was made
  always all p: Path, x: Digest |
    ((Seeded[p] and x in p.live) since (Users[p] and no p.live and after (Seeded[p] and x in p.live)))
    and after (Users[p] and no below[p] & managed) and Now in switching
      => no p.live'
  // Gripsack made the file, and it is not as it was made
  always all p: Path, x: p.live, y: Digest - x |
    ((Seeded[p] and not (Now in switching and no p.live and after some p.live))
      since (Now in switching and no p.live and after (Seeded[p] and y in p.live)))
    and after (Users[p] and no below[p] & managed) and Now in switching
      => p.live' = x
  // Gripsack found a file, equal to the seed or not
  always all p: Path |
    ((Seeded[p] and some p.live) since (Users[p] and some p.live and after Seeded[p]))
    and after (Users[p] and no below[p] & managed) and Now in switching
      => p.live' = p.live
}

// #946. Nothing is ever below a file: in the home, and when what leaves is gone and nothing has
// come yet. No step of a switch assumes it; `EditStep` and the first state do, as the filesystem
// does.
assert TreePathNoFileUnderFile {
  always Tree[live]
  always (Now in switching and Current' != Current => Tree[between])
}

// L2. A held pin is what upstream offered when the lock first had the spec, or when an update that
// named it last changed it, whatever upstream offers since. And no command drops a pin. Together:
// no command but an `update` that names a spec changes its pin.
assert PinsMoveOnlyByUpdate {
  always all plat: Platform, s: Spec, x: plat.pins[s] |
    before ((not (Now = Update and s in Named and plat.pins'[s] != plat.pins[s]))
      since (x in plat.upstream[s]
             and ((Now in Lock + Update and no plat.pins[s]) or (Now = Update and s in Named))))
  always all plat: Platform, s: Spec | (once some plat.pins[s]) => some plat.pins[s]
}

// L13, L14. The store has everything that a lease, a file kept for the user or a generation
// reaches, whatever was collected: a rollback finds every object of its generation, and gc alone
// does not bring about E0508.
assert CollectionRespectsLeases {
  always all h: Holder | h.leases.*refs in Store
  always all g: Committed | Path.(g.target + g.displaced).*refs in Store
  always Path.(origin + records).*refs in Store
}

// ============================================================================
// 7. Attacks
//
// Each run shows that one scenario can be reached. An attempt that succeeds is seen by its result,
// and one that is refused by the state it is made in, where only the guard it is about refuses.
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

// A strict apply over a file of the user's, and over an edit of a managed one. Both generations
// are new and nothing else is in the way.
pred AttackStrictApply {
  some p: Path, disj x, y: Digest {
    live = p -> x and Now = Apply and Arg not in Committed and p = coming and p in comingExact and x not in p.(entering.target)
    and after (p.live = x and no Current and Now = TakeOver
    and after (Shows[p] and Now = Edit
    and after (live = p -> y and y not in p.wrote and Now = Apply and Arg not in Committed and p = coming and p in comingExact and y not in p.(entering.target)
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
  some disj p, q: Path, y: Digest, old: Gen {
    no live and Now = Apply and Arg = old
    and after (Current = old and Shows[p] and Now = Apply
    and after (Current != old and Shows[p] and Shows[q] and Now = Edit
    and after (p.live = y and y not in p.wrote and Now = Rollback and Arg = old
      and p + q in comingExact and y not in p.(old.target) and q.wrote != q.(old.target)
    and after (Current = old and p.live = y and Shows[q]))))
  }
}

// The origin of a path that leaves would stand where a directory has to be. A strict apply of a
// new generation that could enter everything else is refused; with consent the origin gets a record.
pred AttackOriginInTheWay {
  some a, q: Path, x: Digest {
    q.parent = a and live = a -> x and Now = TakeOver and a in comingExact
    and after (Shows[a] and Now = Apply and Arg not in Committed and q = coming and q in entered
    and after (Shows[a] and Now = TakeOver and q in comingExact
    and after (Shows[q] and no a.live and x in a.records)))
  }
}

// The same inside a directory that comes as one link, on a rollback to a generation that was
// written, and with nothing else there.
pred AttackOriginInside {
  some a, q: Path, x: Digest {
    q.parent = a and no live and Now = Apply and a in comingExact
    and after (Shows[a] and Now = Unmanage
    and after (no live and Now = Edit
    and after (live = q -> x and Now = TakeOver and q in comingExact
    and after (Shows[q] and q.origin = x and Now = Rollback and Arg in Committed and a = coming
    and after (Shows[q] and no a & managed and Now = Unmanage
    and after (q.live = x))))))
  }
}

// Nobody consents to replace a file by naming what is below it (D-0133).
pred AttackTakeOverFromBelow {
  some a, q: Path, x: Digest {
    q.parent = a and live = a -> x and Now = TakeOver and q = coming and q in comingExact and q.(entering.mode) != Absent
    and after (a.live = x and no Current and no a.records)
  }
}

// A directory of the user's: a strict apply of a new generation leaves it, a take-over moves it
// aside, and it does not return when its path is let go (D-0088).
pred AttackDirectory {
  some a, q: Path, x: Digest {
    q.parent = a and live = q -> x and Now = Apply and Arg not in Committed and a = coming and a in comingExact
    and after (q.live = x and no Current and Now = TakeOver
    and after (Shows[a] and x in q.records and Now = Unmanage
    and after (no live and no Current and x in q.records)))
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

// The parent of a path that is kept absent becomes a file.
pred AttackAbsent {
  some a, q: Path, disj x, y: Digest {
    q.parent = a and q.live = x and Now = TakeOver and q.(entering.mode) = Absent
    and after (Shows[q] and no live and Now = Edit
    and after (a.live = y and Now = Unmanage
    and after (a.live = y and no Current and x in q.records)))
  }
}

// The user makes a directory of a path that both generations have: it is drift, and the rollback
// goes on and leaves it.
pred AttackDirectoryOnRollback {
  some a, q: Path, old: Gen {
    q.parent = a and Now = Apply and Arg = old
    and after (Current = old and Shows[a] and Now = Apply
    and after (Current != old and Shows[a] and Now = Edit
    and after (no live and Now = Edit
    and after (some q.live and Now = Rollback and Arg = old and a in comingExact
    and after (Current = old and some q.live)))))
  }
}

// Something appears at a path that is kept absent: a strict apply of a new generation leaves it, a
// take-over moves it to a record, and what stood there first returns.
pred AttackAbsentAppears {
  some q: Path, disj x, y: Digest, disj first, second: Gen {
    live = q -> x and Now = TakeOver and Arg = first and q.(first.mode) = Absent
    and after (Shows[q] and Now = Edit
    and after (live = q -> y and Now = Apply and Arg = second and q = coming and q.(second.mode) = Absent
    and after (q.live = y and Current = first and Now = TakeOver and Arg = second
    and after (Shows[q] and Current = second and y in q.records and Now = Unmanage
    and after (q.live = x)))))
  }
}

// A path is to be absent and the user has a file above it: accepted, and the file stays.
pred AttackAbsentBelowFile {
  some a, q: Path, x: Digest {
    q.parent = a and a.live = x and Now = Apply and q.(entering.mode) = Absent
    and after (a.live = x and some Current and no records and Now = Unmanage
    and after (a.live = x and no Current))
  }
}

// An application rewrites its seed: a take-over of a generation whose seed is another file goes
// through and leaves it, and it stays when its entry goes.
pred AttackSeed {
  some p: Path, disj v, w: Digest, other: Gen {
    no live and Now = Apply and p in sown
    and after (Seeded[p] and p.live = v and Current != other and Now = Edit
    and after (p.live = w and Now = TakeOver and Arg = other and p.(other.mode) = Seed and p.(other.target) != w
    and after (Current = other and p.live = w and Now = Unmanage
    and after (no Current and p.live = w))))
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

// gc between two generations: the one left behind keeps what a rollback to it needs. No object
// refers to another and the new generation does not use the old file, so nothing keeps it by chance.
pred AttackCollectionBeforeRollback {
  some p: Path, disj x, v, w: Digest, old: Gen {
    no refs and live = p -> x and Now = TakeOver and Arg = old
    and after (Current = old and p.live = v and Now = Apply
    and after (Current != old and p.live = w and v not in Path.(Current.target) and Now = Gc
    and after (v + x in Store and Now = Rollback and Arg = old
    and after (Current = old and p.live = v))))
  }
}

// ============================================================================
// 8. Commands
// ============================================================================

check OriginReturns for 3 but 3 Path, 2 Gen, 4 Digest, 1 Platform, 1 Spec, 1 Pin, 7 steps expect 0
check WithoutInvariantAcrossSwitches for 3 but 3 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 7 steps expect 0
check NothingLost for 3 but 3 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 7 steps expect 0
check StrictAndRollbackHonorConsent for 3 but 3 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 6 steps expect 0
check AllOrNothing for 3 but 3 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 7 steps expect 0
check SeedNeverOverwritesAppEdit for 3 but 3 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 6 steps expect 0
check TreePathNoFileUnderFile for 3 but 3 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 6 steps expect 0
check PinsMoveOnlyByUpdate for 3 but 1 Path, 1 Gen, 1 Digest, 2 Platform, 2 Spec, 3 Pin, 7 steps expect 0
check CollectionRespectsLeases for 3 but 3 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 7 steps expect 0

run AttackStaleOrigin for 3 but 2 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 8 steps expect 1
run AttackSecondTakeOver for 3 but 2 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 6 steps expect 1
run AttackStrictApply for 3 but 2 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 6 steps expect 1
run AttackEqualBytes for 3 but 2 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 4 steps expect 1
run AttackRollback for 3 but 2 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 8 steps expect 1
run AttackRollbackOverEdit for 3 but 2 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 6 steps expect 1
run AttackOriginInTheWay for 3 but 2 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 5 steps expect 1
run AttackOriginInside for 3 but 2 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 7 steps expect 1
run AttackTakeOverFromBelow for 3 but 2 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 3 steps expect 1
run AttackDirectory for 3 but 2 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 5 steps expect 1
run AttackDirectoryOverManaged for 3 but 2 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 6 steps expect 1
run AttackDirectoryOnRollback for 3 but 2 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 6 steps expect 1
run AttackAbsent for 3 but 2 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 5 steps expect 1
run AttackAbsentAppears for 3 but 2 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 6 steps expect 1
run AttackAbsentBelowFile for 3 but 2 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 3 steps expect 1
run AttackSeed for 3 but 2 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 6 steps expect 1
run AttackEqualSeed for 3 but 2 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 4 steps expect 1
run AttackUpstream for 3 but 1 Path, 1 Gen, 1 Digest, 1 Platform, 2 Spec, 2 Pin, 6 steps expect 1
run AttackCollection for 3 but 2 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 6 steps expect 1
run AttackCollectionBeforeRollback for 3 but 2 Path, 2 Gen, 3 Digest, 1 Platform, 1 Spec, 1 Pin, 6 steps expect 1
