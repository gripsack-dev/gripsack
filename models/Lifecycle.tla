----------------------------- MODULE Lifecycle -----------------------------
(* Stage, commit, converge of Gripsack 1.0 against a world that crashes, loses
   power and has a user editing the home. Spec: docs/spec/deploy.md
   ("Lifecycle transitions", "The converge machine", "Durability"). A
   counterexample finder for T1 to T3 until they are Lean theorems (D-0014);
   it is deleted then.

   The state on disk is `gens`, `current`, `pending`, `kept`, `pruned`, `home`,
   `limbo`, `aside`, `receipts` and `slotted`; everything a process remembers
   is lost by `Crash`.

   What is abstracted:
   - An entry is a `Copy` or a `Link`. A destination holds nothing, a node, or
     `Stable`: the link through `current`, which is Gripsack's by its target
     whoever made it. What a stable link resolves to follows `current` (T4)
     and is not modelled. `Block` is models/Splice.tla.
   - A node is <<bytes, bits>>: an object and its permission bits. "std"
     stands for 0644 or 0755, "grp" for other bits that leave the file open
     to group or others (0664 under umask 002), "prv" for bits that give them
     nothing (0600). Identity is the bytes and the one bit `private`
     (D-0037): `Is` forgets the rest, so "std" and "grp" are the same file
     and "prv" is another. What was displaced is a node, with all its bits,
     because a restore puts back what stood there. The name is the
     destination's; the executable bit is part of the object, and what
     `landing` does to it is proved in Lean (DEP-9), not modelled.
   - The store is not a variable: it holds what a manifest or a record names
     (stage and `Keep` publish before they name, T5 and GC-5 keep it). What
     is checked here is that a name exists: `gens[g].disp` in a generation
     gc retains, or a record in `kept` (roots/displaced/, D-0043).
   - `home` is what is visible and `disk` is what survives a power loss.
     `Sync` makes the whole home durable; a crash keeps or reverts each
     destination on its own (A2). An exchange reverts as one step (A1).
   - `current` and `pending` are visible; `onDisk` is what a power loss
     leaves of the two names. The protocol syncs the state directory in the
     step that writes it, so the two differ only under a planted defect.
     `gens` and `kept` are durable when written (the "Durability" table).
   - `limbo[d]` is the temporary beside `d` (D-0031): what an exchange or a
     withdraw took out and the machine has not yet discarded or kept. It
     survives a crash, and the destination's next turn examines it. The
     temporary on its way in is not modelled.
   - Working names (D-0107). `slotted` is the destinations whose working name
     the switch planned in `pending`: set by the commit that writes `pending`
     (a rollback or a repair plans none, so the commit may plan all or none),
     gone with it. `receipts` is the destinations whose temporary has a
     receipt under captures/. A temporary taken under a planned name is
     recorded by `pending`; one taken under any other name writes its receipt
     in that step. A crash leaves a temporary under a planned name where
     nobody examines it again (its name is known to nobody but `pending`):
     it moves from `limbo` to `aside`. `Sync` writes a receipt for every
     destination that still has one and removes the others, before
     `ClearPending`. A planned name that something occupies is never used
     (`converge::slot`, DEP-42): `aside[d]` occupied means a fresh name.
   - `Prune` is gc at its harshest: every generation but `current` goes.
   - Stage observes and writes in one step, and never restages an equal
     manifest (the repair row and T7 are tested, not modelled).
   - Consent is what stage records as displaced (D-0045); nothing in memory.
   - Crashes and edits are bounded, so that "eventually" means something.

   Ghosts. `mine[d]`: TRUE while Gripsack put what `d` holds, FALSE once the
   user wrote it or a displaced file was put back. `owed`: the nodes Gripsack
   took out of the home that were neither `own` nor `same`, until it puts
   them back. `was` in a manifest: the node that really stood there, whatever
   the manifest recorded. `exact`: every node put back so far is that node.
   `reported`: the records a command has told the user about. `quiet`: no
   edit since this pass over the work list began.

   Lifecycle.cfg checks everything, the temporal property included, on one
   destination. Three more check the invariants under symmetry, which TLC
   cannot combine with a temporal property: Lifecycle-safety.cfg on two
   destinations, Lifecycle-generations.cfg through three generations and
   Lifecycle-edits.cfg with two edits. `Bug` plants one defect; "none" is the
   protocol. The configurations under models/mutants/ must each be rejected
   by TLC. *)
EXTENDS Naturals, Sequences, FiniteSets, TLC

CONSTANTS Dests, Objects, No, Stable, MaxGen, MaxCrash, MaxEdit, Bug

ASSUME Bug \in {"none", "clear_before_sync", "exchange_unexamined", "recovery_drops_temporaries", "drift_waits",
                "examine_ignores_bits", "install_keeps_bits", "restore_default_bits", "displaced_two_bits",
                "withdraw_then_create", "keep_without_record", "forsake_unrecorded", "consent_in_memory",
                "restored_unrecognized", "report_from_memory", "clear_unsynced", "switch_unsynced",
                "worklist_skips_links", "slot_unrecorded", "clear_before_retain"}

\* `No` is nothing: an absent file, an unmanaged destination, nothing displaced.
NoGen == MaxGen + 1            \* `pending` is absent
\* Destinations and objects are interchangeable; only the safety run uses it.
Symmetry == Permutations(Dests) \cup Permutations(Objects)
Bits == {"std", "grp", "prv"}
Nodes == Objects \X Bits
Content == Nodes \cup {No, Stable}
IsNode(x) == x # No /\ x # Stable
Private(n) == n[2] = "prv"
\* An entry is <<"copy", object, private>> or <<"link", object>>: a link is never private.
\* A node *is* an entry: the entry's object and its private bit (deploy.md, "The decision").
Is(e, x) ==
    /\ e # No /\ IsNode(x) /\ x[1] = e[2]
    /\ Private(x) = (IF e[1] = "link" THEN FALSE ELSE e[3])
Met(t, x) == IF t[1] = "link" THEN x = Stable ELSE Is(t, x)
Fits(e, x) == IF e = No THEN x = No ELSE Met(e, x)
\* deploy::written into absence: the stable link, or the bits of the identity.
Landed(t) == IF t[1] = "link" THEN Stable ELSE <<t[2], IF t[3] THEN "prv" ELSE "std">>
\* deploy::written over a file: its bits when they have the private bit asked
\* for (a 0664 stays 0664), the bits of the identity otherwise.
Land(t, standing) ==
    IF t[1] = "copy" /\ IsNode(standing) /\ Private(standing) = t[3] THEN <<t[2], standing[2]>> ELSE Landed(t)
Empty == [obj |-> [d \in Dests |-> No], disp |-> [d \in Dests |-> No], was |-> [d \in Dests |-> No]]

VARIABLES
    gens,       \* generations/N/manifest: obj is the entry, disp the node it displaced
    current,    \* the generation `current` names; 0 is none
    pending,    \* the generation being left, or NoGen
    onDisk,     \* `current` and `pending` as a power loss would leave them
    pruned,     \* the generations gc removed
    kept,       \* roots/displaced/: <<destination, node, generation>>
    home,       \* destination -> what it holds
    disk,       \* the same, as a power loss would leave it
    limbo,      \* destination -> what its temporary holds
    aside,      \* destination -> what a temporary a crash left under a planned name holds
    receipts,   \* destinations whose temporary has a receipt under captures/
    slotted,    \* destinations named by the nonce in `pending`, while it is there
    pc,         \* in memory: "idle", "staged", "switching", "converging"
    target,     \* in memory: the generation a commit switches to
    todo,       \* in memory: the work list that is left
    cur,        \* in memory: the destination being converged
    seen,       \* in memory: what Observe saw there
    step,       \* in memory: "observe", "stale", "act", "examine", "restore", "clear", "sync"
    consent,    \* in memory, and only under "consent_in_memory": --take-over was given
    unsaid,     \* in memory, and only under "report_from_memory": what this process kept
    mine, diskMine, owed, exact, reported, quiet, crashes, edits      \* ghosts and bounds

memory == <<pc, target, todo, cur, seen, step, consent, unsaid>>
vars == <<gens, current, pending, onDisk, pruned, kept, home, disk, limbo, aside, receipts, slotted, pc, target, todo, cur, seen, step,
          consent, unsaid, mine, diskMine, owed, exact, reported, quiet, crashes, edits>>

Manifest(g) == IF g = 0 THEN Empty ELSE gens[g]
FromGen == IF pending = NoGen THEN current ELSE pending
From == Manifest(FromGen)
To == Manifest(current)

\* deploy::worklist: every destination either manifest has (D-0046).
Work(from, to) ==
    {d \in Dests : from.obj[d] # No \/ to.obj[d] # No}
        \ (IF Bug = "worklist_skips_links"
           THEN {d \in Dests : from.obj[d] # No /\ to.obj[d] # No /\ from.obj[d][1] = "link" /\ to.obj[d][1] = "link"}
           ELSE {})

\* deploy::decide: the table of deploy.md. `f` and `t` are the entries, `fd`
\* and `td` what each displaced, `x` the live object.
Decide(f, t, fd, td, x) ==
    IF t # No THEN
        IF Met(t, x) THEN "nothing"
        ELSE IF x = No THEN "create"                               \* Install into Absent
        ELSE IF x = Stable \/ Is(f, x) \/ Is(t, x) THEN "exchange" \* Install over own or same
        ELSE IF x = td THEN "displace"                             \* exactly what stage recorded
        ELSE "drift"
    ELSE IF f = No THEN "nothing"
    ELSE IF fd # No THEN
        IF x = fd THEN "nothing"                                   \* it is back
        ELSE IF x = No THEN "putback"                              \* Restore into Absent
        ELSE IF x = Stable \/ Is(f, x) THEN "swapback"             \* Restore over own
        ELSE "forsake"                                             \* Unrestored: leave it, record what is owed
    ELSE IF x = Stable \/ Is(f, x) THEN "remove"
    ELSE "nothing"

\* What the machine decides: the table, or the table with one defect.
Machine(f, t, fd, td, x) ==
    LET a == Decide(f, t, fd, IF Bug = "consent_in_memory" THEN (IF consent THEN x ELSE No) ELSE td, x)
    IN  IF Bug = "withdraw_then_create" /\ a = "putback" THEN "nothing"
        ELSE IF Bug = "restored_unrecognized" /\ t = No /\ fd # No /\ x = fd
             THEN (IF Is(f, x) THEN "swapback" ELSE "forsake")
        ELSE a

Has(d, n) == \E r \in kept : r[1] = d /\ r[2] = n
\* A record is named by its destination and its node: writing it again changes nothing.
Add(K, d, n) == IF \E r \in K : r[1] = d /\ r[2] = n THEN K ELSE K \cup {<<d, n, current>>}

Forget ==
    /\ pc' = "idle" /\ target' = 0 /\ consent' = FALSE /\ unsaid' = {}
    /\ todo' = {} /\ cur' = No /\ seen' = No /\ step' = "observe"

Init ==
    /\ gens = <<>> /\ current = 0 /\ pending = NoGen /\ onDisk = [current |-> 0, pending |-> NoGen]
    /\ pruned = {} /\ kept = {}
    /\ home = [d \in Dests |-> No] /\ disk = [d \in Dests |-> No] /\ limbo = [d \in Dests |-> No]
    /\ aside = [d \in Dests |-> No] /\ receipts = {} /\ slotted = {}
    /\ pc = "idle" /\ target = 0 /\ consent = FALSE /\ unsaid = {}
    /\ todo = {} /\ cur = No /\ seen = No /\ step = "observe"
    /\ mine = [d \in Dests |-> TRUE] /\ diskMine = [d \in Dests |-> TRUE]
    /\ owed = {} /\ exact = TRUE /\ reported = {} /\ quiet = TRUE /\ crashes = 0 /\ edits = 0

---------------------------------------------------------------------------
(* Settled: stage or rollback, then commit. *)

Stage ==
    /\ pc = "idle" /\ pending = NoGen /\ Len(gens) < MaxGen
    /\ \E b \in [Dests -> ({"copy", "link"} \X Objects) \cup {No}], ok \in BOOLEAN :
        LET f == Manifest(current)
            \* A copy is private exactly when the file it may replace is: never wider.
            private == [d \in Dests |->
                /\ IsNode(home[d])
                /\ (Is(f.obj[d], home[d]) \/ (b[d] # No /\ home[d][1] = b[d][2]) \/ ok)
                /\ Private(home[d])]
            m == [d \in Dests |->
                IF b[d] = No \/ b[d][1] = "link" THEN b[d] ELSE <<"copy", b[d][2], private[d]>>]
            Carried(d, what) == IF m[d] # No /\ f.obj[d] # No THEN what[d] ELSE No     \* deploy::carry
            \* What stands is foreign, and is not what the path already displaced once.
            drift == {d \in Dests : Decide(f.obj[d], m[d], No, Carried(d, f.disp), home[d]) = "drift"}
            TwoBits(n) == <<n[1], IF Private(n) THEN "prv" ELSE "std">>
            entry == [obj |-> m,
                      disp |-> [d \in Dests |->
                          IF d \in drift
                          THEN (IF Bug = "displaced_two_bits" THEN TwoBits(home[d]) ELSE home[d])
                          ELSE Carried(d, f.disp)],
                      was |-> [d \in Dests |-> IF d \in drift THEN home[d] ELSE Carried(d, f.was)]]
        IN  /\ ok = (drift # {})                 \* refused without consent
            /\ <<entry.obj, entry.disp>> # <<f.obj, f.disp>>
            /\ gens' = Append(gens, entry)
            /\ target' = Len(gens) + 1
            /\ consent' = (Bug = "consent_in_memory" /\ ok)
    /\ pc' = "staged"
    /\ UNCHANGED <<current, pending, onDisk, pruned, kept, home, disk, limbo, aside, receipts, slotted, todo, cur, seen, step, unsaid,
                   mine, diskMine, owed, exact, reported, quiet, crashes, edits>>

Rollback ==
    /\ pc = "idle" /\ pending = NoGen
    /\ \E k \in 1..Len(gens) : k # current /\ k \notin pruned /\ target' = k
    /\ pc' = "staged"
    /\ UNCHANGED <<gens, current, pending, onDisk, pruned, kept, home, disk, limbo, aside, receipts, slotted, todo, cur, seen, step,
                   consent, unsaid, mine, diskMine, owed, exact, reported, quiet, crashes, edits>>

CommitPending ==      \* write `pending`, sync the state directory
    /\ pc = "staged"
    /\ pending' = current /\ onDisk' = [current |-> current, pending |-> current]
    \* An apply plans the working name of every destination in `pending`; a rollback or a repair plans none.
    /\ \E planned \in {Dests, {}} : slotted' = planned
    /\ pc' = "switching"
    /\ UNCHANGED <<gens, current, pruned, kept, home, disk, limbo, aside, receipts, target, todo, cur, seen, step, consent, unsaid,
                   mine, diskMine, owed, exact, reported, quiet, crashes, edits>>

CommitSwitch ==       \* rename `current`, sync the state directory
    /\ pc = "switching"
    /\ current' = target
    /\ onDisk' = IF Bug = "switch_unsynced" THEN onDisk ELSE [onDisk EXCEPT !.current = target]
    /\ todo' = Work(Manifest(pending), Manifest(target))
    /\ pc' = "converging" /\ step' = "observe" /\ cur' = No /\ seen' = No /\ quiet' = TRUE
    /\ UNCHANGED <<gens, pending, pruned, kept, home, disk, limbo, aside, receipts, slotted, target, consent, unsaid,
                   mine, diskMine, owed, exact, reported, crashes, edits>>

\* What the next command that takes the lifecycle lock does first: the same
\* work list. A temporary a crash left is examined on its destination's turn.
Recover ==
    /\ pc = "idle" /\ pending # NoGen
    /\ limbo' = IF Bug = "recovery_drops_temporaries" THEN [d \in Dests |-> No] ELSE limbo
    /\ todo' = Work(From, To)
    /\ pc' = "converging" /\ step' = "observe" /\ cur' = No /\ seen' = No /\ quiet' = TRUE
    /\ consent' = FALSE /\ unsaid' = {} /\ target' = 0
    /\ UNCHANGED <<gens, current, pending, onDisk, pruned, kept, home, disk, aside, receipts, slotted,
                   mine, diskMine, owed, exact, reported, crashes, edits>>

\* gc after `recover`: it needs Settled, which this process read from the visible names.
Prune ==
    /\ pc = "idle" /\ pending = NoGen
    /\ pruned' = (1..Len(gens)) \ {current} /\ pruned' # pruned
    /\ UNCHANGED <<gens, current, pending, onDisk, kept, home, disk, limbo, aside, receipts, slotted, memory,
                   mine, diskMine, owed, exact, reported, quiet, crashes, edits>>

---------------------------------------------------------------------------
(* Converging: one command at a time. *)

Observe(d) ==         \* the destination and its temporary's name
    /\ pc = "converging" /\ step = "observe" /\ d \in todo
    /\ cur' = d /\ seen' = home[d] /\ step' = (IF limbo[d] # No THEN "stale" ELSE "act")
    /\ UNCHANGED <<gens, current, pending, onDisk, pruned, kept, home, disk, limbo, aside, receipts, slotted, pc, target, todo, consent, unsaid,
                   mine, diskMine, owed, exact, reported, quiet, crashes, edits>>

Next_(d) == todo' = todo \ {d} /\ cur' = No /\ seen' = No /\ step' = "observe"
Again == todo' = todo /\ cur' = No /\ seen' = No /\ step' = "observe"

Act ==
    /\ pc = "converging" /\ step = "act"
    /\ LET d == cur
           f == From.obj[d]
           t == To.obj[d]
           fd == From.disp[d]
           td == To.disp[d]
           a == Machine(f, t, fd, td, seen)
           out == home[d]
           \* Neither own nor same: Gripsack owes it to the user from here on.
           theirs == IF IsNode(out) /\ ~Is(f, out) /\ ~Is(t, out) THEN {<<d, out>>} ELSE {}
           \* What `from` displaced is neither carried by `to` nor put back: Record(d).
           forsaken == fd # No /\ fd # td /\ (t # No \/ a = "forsake") /\ Bug # "forsake_unrecorded"
           back == IF Bug = "restore_default_bits" THEN <<fd[1], "std">> ELSE fd
           Take(new) ==       \* Exchange(d) or Withdraw(d): what stood there is now the temporary
               /\ limbo' = [limbo EXCEPT ![d] = out]
               /\ home' = [home EXCEPT ![d] = new]
               /\ todo' = todo /\ cur' = cur /\ seen' = seen /\ step' = "examine"
           Stay == UNCHANGED <<home, mine, limbo, owed, exact>>
           \* A temporary comes out only where something stood. Under a planned name that nothing
           \* occupies, `pending` records it; under any other, the receipt is written in this step.
           takes == a \in {"exchange", "displace", "remove", "swapback"} /\ out # No
           recorded == d \in slotted /\ aside[d] = No
       IN  /\ receipts' = IF takes /\ ~recorded /\ Bug # "slot_unrecorded" THEN receipts \cup {d} ELSE receipts
           /\ kept' = IF forsaken THEN Add(kept, d, fd) ELSE kept
           /\ unsaid' = IF forsaken /\ Bug = "report_from_memory" THEN unsaid \cup {<<d, fd>>} ELSE unsaid
           /\ CASE a \in {"nothing", "drift", "forsake"} ->       \* Report(d, Drift), Report(d, Unrestored)
                    /\ IF a = "drift" /\ Bug = "drift_waits" THEN Again ELSE Next_(d)
                    \* What stands is exactly what was displaced: it is back, and the user's,
                    \* also when it is the copy Gripsack wrote with those bytes and bits.
                    /\ IF t = No /\ fd # No /\ seen = fd
                       THEN owed' = owed \ {<<d, fd>>} /\ mine' = [mine EXCEPT ![d] = FALSE]
                       ELSE UNCHANGED <<owed, mine>>
                    /\ UNCHANGED <<home, limbo, exact>>
             [] a = "create" ->                                    \* Create(d): rename_noreplace
                    IF out = No
                    THEN /\ home' = [home EXCEPT ![d] = Landed(t)] /\ mine' = [mine EXCEPT ![d] = TRUE]
                         /\ Next_(d) /\ UNCHANGED <<limbo, owed, exact>>
                    ELSE Again /\ Stay                             \* Exists: observe again
             [] a = "putback" ->                                   \* Create(d) of what was displaced
                    IF out = No
                    THEN /\ home' = [home EXCEPT ![d] = back] /\ mine' = [mine EXCEPT ![d] = FALSE]
                         /\ owed' = owed \ {<<d, back>>} /\ exact' = (exact /\ back = From.was[d])
                         /\ Next_(d) /\ UNCHANGED limbo
                    ELSE Again /\ Stay
             [] a \in {"exchange", "displace"} ->                  \* Exchange(d)
                    IF out = No
                    THEN Again /\ Stay                             \* nothing to exchange with
                    ELSE /\ Take(IF Bug = "install_keeps_bits" /\ t[1] = "copy" /\ IsNode(out)
                                 THEN <<t[2], out[2]>> ELSE Land(t, seen))
                         /\ mine' = [mine EXCEPT ![d] = TRUE]
                         /\ owed' = owed \cup theirs /\ UNCHANGED exact
             [] a = "remove" ->                                    \* Withdraw(d)
                    IF out = No
                    THEN Again /\ Stay
                    ELSE /\ Take(No) /\ mine' = [mine EXCEPT ![d] = TRUE]
                         /\ owed' = owed \cup theirs /\ UNCHANGED exact
             [] a = "swapback" ->                                  \* Exchange(d) with what was displaced
                    IF out = No
                    THEN Again /\ Stay
                    ELSE IF Bug = "withdraw_then_create"           \* the order #521 found: Withdraw, then Create
                    THEN /\ Take(No) /\ mine' = [mine EXCEPT ![d] = TRUE]
                         /\ owed' = owed \cup theirs /\ UNCHANGED exact
                    ELSE /\ Take(back) /\ mine' = [mine EXCEPT ![d] = FALSE]
                         /\ owed' = (owed \cup theirs) \ {<<d, back>>} /\ exact' = (exact /\ back = From.was[d])
    /\ UNCHANGED <<gens, current, pending, onDisk, pruned, disk, aside, slotted, pc, target, consent,
                   diskMine, reported, quiet, crashes, edits>>

\* What the temporary holds, after an exchange or a withdraw or left by a
\* crash: discard only what is own or same, by bytes and the private bit, or
\* exactly what a manifest of this convergence records as displaced; keep
\* everything else, with all its bits, under a record.
Known(d, n) ==
    LET f == From.obj[d]
        t == To.obj[d]
        fd == From.disp[d]
        td == To.disp[d]
    IN  CASE Bug = "exchange_unexamined" -> TRUE
          [] Bug = "examine_ignores_bits" ->
                \/ n = Stable
                \/ IsNode(n) /\ \/ f # No /\ n[1] = f[2]
                                \/ t # No /\ n[1] = t[2]
                                \/ fd # No /\ n[1] = fd[1]
                                \/ td # No /\ n[1] = td[1]
          [] OTHER -> n = Stable \/ Is(f, n) \/ Is(t, n) \/ n = fd \/ n = td

Examine ==
    /\ pc = "converging" /\ step \in {"stale", "examine"}
    /\ LET d == cur
           out == limbo[d]
       IN  /\ IF Known(d, out)
              THEN UNCHANGED <<kept, unsaid>>                                    \* Discard
              ELSE /\ kept' = IF Bug = "keep_without_record" THEN kept ELSE Add(kept, d, out)   \* Keep(out)
                   /\ unsaid' = IF Bug = "report_from_memory" THEN unsaid \cup {<<d, out>>} ELSE unsaid
           /\ limbo' = [limbo EXCEPT ![d] = No]
           /\ IF step = "stale"
              THEN todo' = todo /\ cur' = cur /\ seen' = seen /\ step' = "act"
              ELSE IF Bug = "withdraw_then_create" /\ To.obj[d] = No /\ From.disp[d] # No
              THEN todo' = todo /\ cur' = cur /\ seen' = seen /\ step' = "restore"
              ELSE Next_(d)
    /\ UNCHANGED <<gens, current, pending, onDisk, pruned, home, disk, aside, receipts, slotted, pc, target, consent,
                   mine, diskMine, owed, exact, reported, quiet, crashes, edits>>

Restore ==            \* only under "withdraw_then_create": Create(d) after the withdraw
    /\ pc = "converging" /\ step = "restore"
    /\ IF home[cur] = No
       THEN /\ home' = [home EXCEPT ![cur] = From.disp[cur]] /\ mine' = [mine EXCEPT ![cur] = FALSE]
            /\ owed' = owed \ {<<cur, From.disp[cur]>>}
       ELSE UNCHANGED <<home, mine, owed>>
    /\ Next_(cur)
    /\ UNCHANGED <<gens, current, pending, onDisk, pruned, kept, disk, limbo, aside, receipts, slotted, pc, target, consent, unsaid,
                   diskMine, exact, reported, quiet, crashes, edits>>

AtEnd == pc = "converging" /\ step = "observe" /\ todo = {}
Early == Bug = "clear_before_sync"

\* Sync the home, then say what this convergence kept: read from the records,
\* so that a crash between `Keep` and here loses no warning.
Sync ==
    /\ IF Early THEN pc = "converging" /\ step = "sync" ELSE AtEnd
    /\ disk' = home /\ diskMine' = mine
    \* A receipt for every temporary that is still there, before `pending` goes; the others are dropped.
    /\ receipts' = IF Bug = "clear_before_retain" THEN receipts
                   ELSE {d \in Dests : limbo[d] # No \/ aside[d] # No}
    /\ reported' = reported \cup
            (IF Bug = "report_from_memory"
             THEN {r \in kept : <<r[1], r[2]>> \in unsaid}
             ELSE {r \in kept : r[3] = current})
    /\ IF Early THEN Forget ELSE step' = "clear" /\ UNCHANGED <<pc, target, todo, cur, seen, consent, unsaid>>
    /\ UNCHANGED <<gens, current, pending, onDisk, pruned, kept, home, limbo, aside, slotted, mine, owed, exact, quiet, crashes, edits>>

ClearPending ==       \* remove `pending`, sync the state directory
    /\ IF Early THEN AtEnd ELSE pc = "converging" /\ step = "clear"
    /\ pending' = NoGen /\ slotted' = {}
    /\ onDisk' = IF Bug = "clear_unsynced" THEN onDisk ELSE [current |-> current, pending |-> NoGen]
    /\ IF Early THEN step' = "sync" /\ UNCHANGED <<pc, target, todo, cur, seen, consent, unsaid>> ELSE Forget
    /\ UNCHANGED <<gens, current, pruned, kept, limbo, aside, receipts, home, disk, mine, diskMine, owed, exact, reported, quiet,
                   crashes, edits>>

---------------------------------------------------------------------------
(* The world. *)

\* The user writes or removes a file; the write may or may not be durable yet.
Edit(d, o) ==
    /\ edits < MaxEdit /\ o # home[d]
    /\ home' = [home EXCEPT ![d] = o] /\ mine' = [mine EXCEPT ![d] = FALSE]
    /\ \/ UNCHANGED <<disk, diskMine>>
       \/ disk' = [disk EXCEPT ![d] = o] /\ diskMine' = [diskMine EXCEPT ![d] = FALSE]
    /\ edits' = edits + 1 /\ quiet' = FALSE
    /\ UNCHANGED <<gens, current, pending, onDisk, pruned, kept, limbo, aside, receipts, slotted, memory, owed, exact, reported, crashes>>

\* A kill keeps everything visible; a power loss reverts any destinations to
\* the disk, and each of the two names to what was synced.
Crash ==
    /\ crashes < MaxCrash
    /\ \E stay \in SUBSET Dests :
        /\ home' = [d \in Dests |-> IF d \in stay THEN home[d] ELSE disk[d]]
        /\ mine' = [d \in Dests |-> IF d \in stay THEN mine[d] ELSE diskMine[d]]
    /\ \E c \in {current, onDisk.current}, p \in {pending, onDisk.pending} :
        /\ current' = c /\ pending' = p /\ onDisk' = [current |-> c, pending |-> p]
        /\ slotted' = IF p = NoGen THEN {} ELSE slotted
    \* What a planned name holds is known to `pending` alone: no later turn examines it.
    /\ LET moved == {d \in slotted : limbo[d] # No /\ aside[d] = No}
       IN  /\ aside' = [d \in Dests |-> IF d \in moved THEN limbo[d] ELSE aside[d]]
           /\ limbo' = [d \in Dests |-> IF d \in moved THEN No ELSE limbo[d]]
    /\ Forget
    /\ crashes' = crashes + 1
    /\ UNCHANGED <<gens, pruned, kept, disk, receipts, diskMine, owed, exact, reported, quiet, edits>>

\* Nothing obliges a settled home to do anything more.
Rest == pc = "idle" /\ pending = NoGen /\ UNCHANGED vars

Progress ==
    CommitSwitch \/ Recover \/ (\E d \in Dests : Observe(d)) \/ Act \/ Examine \/ Restore \/ Sync \/ ClearPending

Next ==
    \/ Stage \/ Rollback \/ CommitPending \/ Progress \/ Prune \/ Rest
    \/ \E d \in Dests, o \in Content : Edit(d, o)
    \/ Crash

\* Whoever holds the lifecycle lock keeps going; nothing obliges a new apply.
Spec == Init /\ [][Next]_vars /\ WF_vars(Progress)

---------------------------------------------------------------------------
(* Properties. *)

TypeOK ==
    /\ Len(gens) <= MaxGen
    /\ current \in 0..Len(gens) /\ pending \in (0..Len(gens)) \cup {NoGen}
    /\ pruned \subseteq 1..Len(gens)
    /\ kept \subseteq Dests \X Nodes \X (1..MaxGen)
    /\ home \in [Dests -> Content] /\ disk \in [Dests -> Content] /\ limbo \in [Dests -> Content]
    /\ aside \in [Dests -> Content] /\ receipts \subseteq Dests /\ slotted \subseteq Dests
    /\ pending = NoGen => slotted = {}
    /\ pc \in {"idle", "staged", "switching", "converging"}
    /\ todo \subseteq Dests /\ cur \in Dests \cup {No} /\ seen \in Content
    /\ owed \subseteq Dests \X Nodes /\ reported \subseteq kept

(* claim: T1 *)
\* What Gripsack put at a destination is what `from` or `to` asks for there:
\* nothing, the stable link, or a copy by its bytes and its private bit.
\* Anything else is the user's.
OldOrNew == \A d \in Dests : mine[d] => Fits(From.obj[d], home[d]) \/ Fits(To.obj[d], home[d])

(* claim: T3 *)
\* Whatever Gripsack took out of the home and has not put back still has a
\* name, with all its bits: its temporary, what a manifest gc retains records
\* as displaced there, or a record of roots/displaced/.
NothingLost ==
    \A w \in owed :
        \/ limbo[w[1]] = w[2]
        \/ aside[w[1]] = w[2]
        \/ Has(w[1], w[2])
        \/ To.disp[w[1]] = w[2]
        \/ pending # NoGen /\ From.disp[w[1]] = w[2]

(* claim: T3 *)
\* A settled home has been told about every record: a crash between `Keep`
\* and the end of converge does not lose the warning.
Reported == (pc = "idle" /\ pending = NoGen) => kept \subseteq reported

(* claim: DEP-43 *)
\* A temporary that is on disk is named by a durable record: the working name
\* `pending` plans for the destination, or a receipt under captures/. A name
\* the switch did not plan is recorded in the step that takes it, and a planned
\* name that is still occupied has its receipt before `pending` is removed.
TemporariesRecorded ==
    \A d \in Dests :
        (limbo[d] # No \/ aside[d] # No) => d \in receipts \/ (pending # NoGen /\ d \in slotted)

(* claim: DEP-14 *)
\* What was put back is the node that stood there, with the bytes and every
\* bit it had: a 0664 file does not return as 0644, though the two are the
\* same file to `decide`.
RestoredExact == exact

(* claim: DEP-19 *)
\* gc never removed a generation that `current` or `pending` names: a power
\* loss cannot bring back a `pending` that gc has already believed gone.
Retained == current \notin pruned /\ pending \notin pruned

\* Deciding again would write nothing: nothing to do, a report, or a record
\* that is already there.
Still(a, d) == a \in {"nothing", "drift"} \/ (a = "forsake" /\ Has(d, From.disp[d]))
Done(d) ==
    LET f == From.obj[d]
        t == To.obj[d]
        fd == From.disp[d]
        td == To.disp[d]
    IN  /\ limbo[d] = No
        /\ Still(Decide(f, t, fd, td, home[d]), d)
        /\ Still(Machine(f, t, fd, td, home[d]), d)
        /\ (t # No /\ fd # No /\ fd # td) => Has(d, fd)

(* claim: T2 *)
\* A pass over the work list that no edit disturbed leaves every destination,
\* in the list or not, met or drifted with no temporary, so a second pass
\* changes nothing.
RepeatChangesNothing == (AtEnd /\ quiet) => \A d \in Dests : Done(d)

Settled == pending = NoGen /\ \A d \in Dests : mine[d] => Fits(To.obj[d], home[d])

(* claim: T2 *)
\* An unfinished converge finishes, and then every destination holds what the
\* current generation asks for or what the user put there.
RecoveryConverges == (pending # NoGen) ~> Settled
=============================================================================
