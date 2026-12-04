----------------------------- MODULE Lifecycle -----------------------------
(* Stage, commit, converge of Gripsack 1.0 against a world that crashes, loses
   power and has a user editing the home. Spec: docs/spec/deploy.md
   ("Lifecycle transitions", "The converge machine"). A counterexample finder
   for T1 to T3 until they are Lean theorems (D-0014); it is deleted then.

   The state on disk is `store`, `gens`, `current`, `pending`, `home` and
   `limbo`; everything a process remembers is lost by `Crash`.

   What is abstracted:
   - Every entry is a `Copy`: a destination holds an object or nothing. `Link`
     (switched by the rename of `current`, T4) and `Block` (T6) are left out.
   - `home` is what is visible and `disk` is what survives a power loss.
     `Sync` makes the whole home durable; a crash keeps or reverts each
     destination on its own (A2). An exchange reverts as one step (A1).
   - The store and the state directory (`generations/`, `current`, `pending`)
     are durable when written: stage and commit sync them.
   - `limbo` is `staging/`: what an exchange or a withdraw took out of the home
     and the machine has not yet discarded or kept. It survives a crash, and
     recovery keeps it.
   - Stage observes and writes in one step, and never restages an equal
     manifest (the repair row and T7 are tested, not modelled).
   - Consent is all or nothing and is forgotten by a crash.
   - Crashes and edits are bounded, so that "eventually" means something.
   - `mine[d]` is a ghost: TRUE while Gripsack put what `d` holds, FALSE once
     the user wrote it or a displaced file was restored. `lost` is a ghost:
     Gripsack deleted bytes that the store does not hold.

   Not modelled: that a displaced file is reported (the report is in memory
   and T3 leaves open what a crash does to it), and that converging twice
   changes nothing (DEP-2).

   Lifecycle.cfg checks everything, the temporal property included, on two
   objects and one edit. Lifecycle-safety.cfg checks the invariants again on
   three objects and two edits, under symmetry, which TLC cannot combine with
   a temporal property. `Bug` plants one defect; "none" is the protocol. The
   configurations under models/mutants/ must each be rejected by TLC. *)
EXTENDS Naturals, Sequences, FiniteSets, TLC

CONSTANTS Dests, Objects, No, MaxGen, MaxCrash, MaxEdit, Bug

ASSUME Bug \in {"none", "clear_before_sync", "exchange_unexamined", "recovery_empties_staging", "drift_waits"}

\* `No` is no object: an absent file, an unmanaged destination.
NoGen == MaxGen + 1            \* `pending` is absent
\* Destinations and objects are interchangeable; only the safety run uses it.
Symmetry == Permutations(Dests) \cup Permutations(Objects)
Content == Objects \cup {No}
Empty == [obj |-> [d \in Dests |-> No], disp |-> [d \in Dests |-> No]]

VARIABLES
    store,      \* objects in the store
    gens,       \* generations/N/manifest: obj is the entry, disp what it displaced
    current,    \* the generation `current` names; 0 is none
    pending,    \* the generation being left, or NoGen
    home,       \* destination -> what it holds
    disk,       \* the same, as a power loss would leave it
    limbo,      \* staging/: taken out of the home, not yet discarded or kept
    pc,         \* in memory: "idle", "staged", "switching", "converging"
    target,     \* in memory: the generation a commit switches to
    consent,    \* in memory: --take-over was given
    todo,       \* in memory: the work list that is left
    cur,        \* in memory: the destination being converged
    seen,       \* in memory: what Observe saw there
    step,       \* in memory: "observe", "act", "examine", "restore", "clear", "sync"
    mine, diskMine, lost, crashes, edits      \* ghosts and bounds

durable == <<store, gens, current, pending, limbo>>
memory == <<pc, target, consent, todo, cur, seen, step>>
vars == <<store, gens, current, pending, home, disk, limbo, pc, target, consent, todo, cur, seen, step,
          mine, diskMine, lost, crashes, edits>>

Manifest(g) == IF g = 0 THEN Empty ELSE gens[g]
FromGen == IF pending = NoGen THEN current ELSE pending
From == Manifest(FromGen)
To == Manifest(current)

\* deploy::worklist, with every entry a Copy.
Work(from, to) == {d \in Dests : from.obj[d] # No \/ to.obj[d] # No}

\* deploy::decide: the table of deploy.md over (from, to, live, consent).
Decide(f, t, live, ok) ==
    IF t # No THEN
        IF live = t THEN "nothing"               \* met
        ELSE IF live = No THEN "create"          \* Install into Absent
        ELSE IF live = f THEN "exchange"         \* Install over own
        ELSE IF ok THEN "displace"
        ELSE "drift"
    ELSE IF f # No /\ live = f THEN "remove"
    ELSE "nothing"

Forget ==
    /\ pc' = "idle" /\ target' = 0 /\ consent' = FALSE
    /\ todo' = {} /\ cur' = No /\ seen' = No /\ step' = "observe"

Init ==
    /\ store = {} /\ gens = <<>> /\ current = 0 /\ pending = NoGen
    /\ home = [d \in Dests |-> No] /\ disk = [d \in Dests |-> No] /\ limbo = No
    /\ pc = "idle" /\ target = 0 /\ consent = FALSE
    /\ todo = {} /\ cur = No /\ seen = No /\ step = "observe"
    /\ mine = [d \in Dests |-> TRUE] /\ diskMine = [d \in Dests |-> TRUE]
    /\ lost = FALSE /\ crashes = 0 /\ edits = 0

---------------------------------------------------------------------------
(* Settled: stage or rollback, then commit. *)

Stage ==
    /\ pc = "idle" /\ pending = NoGen /\ Len(gens) < MaxGen
    /\ \E m \in [Dests -> Content], ok \in BOOLEAN :
        LET f == Manifest(current)
            drift == {d \in Dests : Decide(f.obj[d], m[d], home[d], FALSE) = "drift"}
            entry == [obj |-> m,
                      disp |-> [d \in Dests |->
                          IF d \in drift THEN home[d]
                          ELSE IF m[d] # No /\ f.obj[d] # No THEN f.disp[d]      \* deploy::carry
                          ELSE No]]
        IN  /\ m # f.obj
            /\ drift = {} \/ ok                  \* refused without consent
            /\ store' = store \cup ({m[d] : d \in Dests} \ {No}) \cup {home[d] : d \in drift}
            /\ gens' = Append(gens, entry)
            /\ target' = Len(gens) + 1
            /\ consent' = ok
    /\ pc' = "staged"
    /\ UNCHANGED <<current, pending, home, disk, limbo, todo, cur, seen, step, mine, diskMine, lost, crashes, edits>>

Rollback ==
    /\ pc = "idle" /\ pending = NoGen
    /\ \E k \in 1..Len(gens) : k # current /\ target' = k
    /\ consent' = FALSE
    /\ pc' = "staged"
    /\ UNCHANGED <<durable, home, disk, todo, cur, seen, step, mine, diskMine, lost, crashes, edits>>

CommitPending ==      \* write `pending`, sync
    /\ pc = "staged"
    /\ pending' = current
    /\ pc' = "switching"
    /\ UNCHANGED <<store, gens, current, home, disk, limbo, target, consent, todo, cur, seen, step,
                   mine, diskMine, lost, crashes, edits>>

CommitSwitch ==       \* rename `current`, sync
    /\ pc = "switching"
    /\ current' = target
    /\ todo' = Work(Manifest(pending), Manifest(target))
    /\ pc' = "converging" /\ step' = "observe" /\ cur' = No /\ seen' = No
    /\ UNCHANGED <<store, gens, pending, home, disk, limbo, target, consent, mine, diskMine, lost, crashes, edits>>

\* What the next command that takes the lifecycle lock does first. What a
\* crash left in staging/ came out of the home: it is kept.
Recover ==
    /\ pc = "idle" /\ pending # NoGen
    /\ IF Bug = "recovery_empties_staging"
       THEN store' = store /\ lost' = (lost \/ (limbo # No /\ limbo \notin store))
       ELSE store' = store \cup ({limbo} \ {No}) /\ lost' = lost
    /\ limbo' = No
    /\ todo' = Work(From, To)
    /\ pc' = "converging" /\ step' = "observe" /\ cur' = No /\ seen' = No
    /\ consent' = FALSE /\ target' = 0
    /\ UNCHANGED <<gens, current, pending, home, disk, mine, diskMine, crashes, edits>>

---------------------------------------------------------------------------
(* Converging: one command at a time. *)

Observe(d) ==
    /\ pc = "converging" /\ step = "observe" /\ d \in todo
    /\ cur' = d /\ seen' = home[d] /\ step' = "act"
    /\ UNCHANGED <<durable, home, disk, pc, target, consent, todo, mine, diskMine, lost, crashes, edits>>

Next_(d) == todo' = todo \ {d} /\ cur' = No /\ seen' = No /\ step' = "observe"
Again == todo' = todo /\ cur' = No /\ seen' = No /\ step' = "observe"

Act ==
    /\ pc = "converging" /\ step = "act"
    /\ LET d == cur
           t == To.obj[d]
           action == Decide(From.obj[d], t, seen, consent)
       IN  CASE action = "nothing" ->
                    Next_(d) /\ UNCHANGED <<home, mine, limbo>>
             [] action = "drift" ->                       \* Report(d, Drift)
                    /\ IF Bug = "drift_waits" THEN Again ELSE Next_(d)
                    /\ UNCHANGED <<home, mine, limbo>>
             [] action = "create" ->                      \* rename_noreplace
                    IF home[d] = No
                    THEN /\ home' = [home EXCEPT ![d] = t] /\ mine' = [mine EXCEPT ![d] = TRUE]
                         /\ Next_(d) /\ UNCHANGED limbo
                    ELSE Again /\ UNCHANGED <<home, mine, limbo>>      \* Exists: observe again
             [] action \in {"exchange", "displace", "remove"} ->
                    IF home[d] = No
                    THEN Again /\ UNCHANGED <<home, mine, limbo>>      \* nothing to exchange with
                    ELSE /\ limbo' = home[d]              \* Exchange(d), or Withdraw(d) for a remove
                         /\ home' = [home EXCEPT ![d] = t] /\ mine' = [mine EXCEPT ![d] = TRUE]
                         /\ todo' = todo /\ cur' = cur /\ seen' = seen /\ step' = "examine"
    /\ UNCHANGED <<store, gens, current, pending, disk, pc, target, consent, diskMine, lost, crashes, edits>>

\* Exchanged(out) or Withdrawn(out): discard only what was observed and is own
\* or same; keep everything else.
Examine ==
    /\ pc = "converging" /\ step = "examine"
    /\ LET d == cur
           f == From.obj[d]
           t == To.obj[d]
           known == limbo = seen /\ limbo \in {f, t}
       IN  /\ IF known \/ Bug = "exchange_unexamined"
              THEN store' = store /\ lost' = (lost \/ limbo \notin store)        \* Discard
              ELSE store' = store \cup {limbo} /\ lost' = lost                   \* Keep(out)
           /\ IF t = No /\ From.disp[d] # No
              THEN todo' = todo /\ cur' = cur /\ seen' = seen /\ step' = "restore"
              ELSE Next_(d)
    /\ limbo' = No
    /\ UNCHANGED <<gens, current, pending, home, disk, pc, target, consent, mine, diskMine, crashes, edits>>

Restore ==            \* Create(d) from the blob `from` displaced; the user may have been faster
    /\ pc = "converging" /\ step = "restore"
    /\ IF home[cur] = No
       THEN home' = [home EXCEPT ![cur] = From.disp[cur]] /\ mine' = [mine EXCEPT ![cur] = FALSE]
       ELSE UNCHANGED <<home, mine>>
    /\ Next_(cur)
    /\ UNCHANGED <<durable, disk, pc, target, consent, diskMine, lost, crashes, edits>>

AtEnd == pc = "converging" /\ step = "observe" /\ todo = {}
Early == Bug = "clear_before_sync"

Sync ==
    /\ IF Early THEN pc = "converging" /\ step = "sync" ELSE AtEnd
    /\ disk' = home /\ diskMine' = mine
    /\ IF Early THEN Forget ELSE step' = "clear" /\ UNCHANGED <<pc, target, consent, todo, cur, seen>>
    /\ UNCHANGED <<durable, home, mine, lost, crashes, edits>>

ClearPending ==
    /\ IF Early THEN AtEnd ELSE pc = "converging" /\ step = "clear"
    /\ pending' = NoGen
    /\ IF Early THEN step' = "sync" /\ UNCHANGED <<pc, target, consent, todo, cur, seen>> ELSE Forget
    /\ UNCHANGED <<store, gens, current, limbo, home, disk, mine, diskMine, lost, crashes, edits>>

---------------------------------------------------------------------------
(* The world. *)

\* The user writes or removes a file; the write may or may not be durable yet.
Edit(d, o) ==
    /\ edits < MaxEdit /\ o # home[d]
    /\ home' = [home EXCEPT ![d] = o] /\ mine' = [mine EXCEPT ![d] = FALSE]
    /\ \/ UNCHANGED <<disk, diskMine>>
       \/ disk' = [disk EXCEPT ![d] = o] /\ diskMine' = [diskMine EXCEPT ![d] = FALSE]
    /\ edits' = edits + 1
    /\ UNCHANGED <<durable, memory, lost, crashes>>

\* A kill keeps the home; a power loss reverts any destinations to the disk.
Crash ==
    /\ crashes < MaxCrash
    /\ \E kept \in SUBSET Dests :
        /\ home' = [d \in Dests |-> IF d \in kept THEN home[d] ELSE disk[d]]
        /\ mine' = [d \in Dests |-> IF d \in kept THEN mine[d] ELSE diskMine[d]]
    /\ Forget
    /\ crashes' = crashes + 1
    /\ UNCHANGED <<durable, disk, diskMine, lost, edits>>

Progress ==
    CommitSwitch \/ Recover \/ (\E d \in Dests : Observe(d)) \/ Act \/ Examine \/ Restore \/ Sync \/ ClearPending

Next ==
    \/ Stage \/ Rollback \/ CommitPending \/ Progress
    \/ \E d \in Dests, o \in Content : Edit(d, o)
    \/ Crash

\* Whoever holds the lifecycle lock keeps going; nothing obliges a new apply.
Spec == Init /\ [][Next]_vars /\ WF_vars(Progress)

---------------------------------------------------------------------------
(* Properties. *)

TypeOK ==
    /\ store \subseteq Objects
    /\ Len(gens) <= MaxGen
    /\ current \in 0..Len(gens) /\ pending \in (0..Len(gens)) \cup {NoGen}
    /\ home \in [Dests -> Content] /\ disk \in [Dests -> Content] /\ limbo \in Content
    /\ pc \in {"idle", "staged", "switching", "converging"}
    /\ todo \subseteq Dests /\ cur \in Dests \cup {No} /\ seen \in Content

(* claim: T1 *)
\* What Gripsack put at a destination is what `from` or `to` asks for there.
\* Anything else is the user's.
OldOrNew == \A d \in Dests : mine[d] => home[d] \in {From.obj[d], To.obj[d]}

(* claim: T3 *)
\* Gripsack never deleted bytes the store does not hold.
NothingLost == ~lost

Settled == pending = NoGen /\ \A d \in Dests : mine[d] => home[d] = To.obj[d]

(* claim: T2 *)
\* An unfinished converge finishes, and then every destination holds what the
\* current generation asks for or what the user put there.
RecoveryConverges == (pending # NoGen) ~> Settled
=============================================================================
