------------------------------- MODULE Splice -------------------------------
(* One `Block` destination of Gripsack 1.0 under converge, against a user who
   writes the same file and a process that is killed. Spec:
   docs/spec/deploy.md ("The converge machine", the `Splice` row; D-0048).
   Lifecycle.tla has the generations, the copies and the links; this module
   has what a block adds: the file is the user's, and Gripsack owns only the
   span between its markers. A counterexample finder until T6 is stated over
   the machine in Lean (D-0014); it is deleted then.

   A file is <<outside, span, bits>>: the bytes outside the markers, the
   content between them (`No`: no marked block) and the permission bits.
   `Old` and `New` are what `from` and `to` ask for, `No` for no entry; any
   other span is one the user edited.

   What is abstracted:
   - One destination and one convergence: `Old` and `New` are chosen at the
     start and do not change. Generations, `pending` and consent are
     Lifecycle.tla's; a span the user edited is Drift and is left.
   - `block::upsert` and `block::remove` are `<<outside, New, bits>>`: that
     they leave the outside bytes alone is T6, proved in Lean.
   - `temp` is the temporary beside the destination. It survives a kill; a
     power loss is Lifecycle.tla's.
   - `kept` is roots/displaced/ (D-0043): the nodes `Keep` recorded.

   Ghosts. `last`: the file as the user last wrote it, `No` when the user has
   none. `quiet`: no edit since this turn began. *)
EXTENDS Naturals, FiniteSets, TLC

CONSTANTS Outsides, Spans, No, MaxTries, MaxCrash, MaxEdit, Bug

ASSUME Bug \in {"none", "splice_compares_bytes", "back_unexamined", "back_by_value",
                "stale_dropped"}

Bits == {"std", "prv"}
Files == Outsides \X (Spans \cup {No}) \X Bits

VARIABLES
    old, new,   \* the spans `from` and `to` ask for; No is no entry
    file,       \* what the destination holds: a file or No
    temp,       \* what its temporary holds
    kept,       \* roots/displaced/
    pc,         \* in memory: "read", "act", "examine", "back", "done"
    read,       \* in memory: what was read
    wrote,      \* in memory: what this splice put into the temporary
    ours,       \* where the very file this splice wrote is while nobody has written it: "file", "temp", "none"
    tries,      \* in memory: how often this destination was observed
    last, quiet, crashes, edits

vars == <<old, new, file, temp, kept, pc, read, wrote, ours, tries, last, quiet, crashes, edits>>

\* deploy::decide for a block: a file with no marked block is Absent.
Decide(x) ==
    LET span == IF x = No THEN No ELSE x[2]
    IN  IF new # No THEN
            IF span = new THEN "nothing"                       \* met
            ELSE IF span = No \/ span = old THEN "install"     \* Absent or own
            ELSE "drift"                                       \* the user edited the block
        ELSE IF old # No /\ span = old THEN "remove"
        ELSE "nothing"

Init ==
    /\ old \in Spans \cup {No} /\ new \in Spans \cup {No} /\ old # new
    /\ file \in {No} \cup {f \in Files : f[2] = old}       \* settled on `from`
    /\ temp = No /\ kept = {}
    /\ pc = "read" /\ read = No /\ wrote = No /\ ours = "none" /\ tries = 0
    /\ last = file /\ quiet = TRUE /\ crashes = 0 /\ edits = 0

\* Observe(d): the file, and the temporary a kill left, which is kept: a
\* block's file is the user's, so it is never own or same.
Read ==
    /\ pc = "read"
    /\ IF temp # No /\ Bug # "stale_dropped" THEN kept' = kept \cup {temp} ELSE kept' = kept
    /\ temp' = No /\ ours' = "none"
    /\ read' = file /\ tries' = tries + 1
    /\ pc' = IF Decide(file) \in {"nothing", "drift"} \/ tries >= MaxTries THEN "done" ELSE "act"
    /\ UNCHANGED <<old, new, file, wrote, last, quiet, crashes, edits>>

\* Splice(d): the block into what was read, with the bits that were read;
\* 0644 for a file it creates. Then Create(d) or Exchange(d).
Act ==
    /\ pc = "act"
    /\ LET spliced == IF read = No THEN <<CHOOSE u \in Outsides : TRUE, new, "std">> ELSE <<read[1], new, read[3]>>
       IN  /\ wrote' = spliced
           /\ IF read = No
              THEN IF file = No
                   THEN file' = spliced /\ pc' = "done" /\ UNCHANGED <<temp, ours>>              \* Created
                   ELSE pc' = "read" /\ UNCHANGED <<file, temp, ours>>                           \* Exists: observe again
              ELSE IF file = No
                   THEN pc' = "read" /\ UNCHANGED <<file, temp, ours>>                           \* nothing to exchange with
                   ELSE temp' = file /\ file' = spliced /\ ours' = "file" /\ pc' = "examine"    \* Exchanged(out)
    /\ UNCHANGED <<old, new, kept, read, tries, last, quiet, crashes, edits>>

\* Exchanged(out): `out` is what was read, bytes and all its bits, or the
\* file was written meanwhile and goes back where it was.
Examine ==
    /\ pc = "examine"
    /\ LET same == IF Bug = "splice_compares_bytes"
                   THEN <<temp[1], temp[2]>> = <<read[1], read[2]>>
                   ELSE temp = read
       IN  IF same
           THEN temp' = No /\ pc' = "done" /\ UNCHANGED <<file, kept, ours>>                       \* Discard
           ELSE IF file = No
           THEN kept' = kept \cup {temp} /\ temp' = No /\ pc' = "read" /\ UNCHANGED <<file, ours>>   \* no way back: Keep(out)
           ELSE /\ temp' = file /\ file' = temp /\ pc' = "back" /\ UNCHANGED kept                    \* exchange back
                /\ ours' = IF ours = "file" THEN "temp" ELSE "none"
    /\ UNCHANGED <<old, new, read, wrote, tries, last, quiet, crashes, edits>>

\* What the exchange back returned is the very file this splice wrote, as it
\* was written, or the destination was written a second time: that one is
\* kept. A file that only equals what the splice wrote is the user's.
Back ==
    /\ pc = "back"
    /\ IF \/ ours = "temp"
          \/ Bug = "back_unexamined"
          \/ Bug = "back_by_value" /\ temp = wrote
       THEN UNCHANGED kept                                                        \* Discard
       ELSE kept' = kept \cup {temp}                                              \* Keep(out)
    /\ temp' = No /\ ours' = "none" /\ pc' = "read"
    /\ UNCHANGED <<old, new, file, read, wrote, tries, last, quiet, crashes, edits>>

\* The user, an editor or a shell writes, chmods or removes the file.
Edit(f) ==
    /\ edits < MaxEdit /\ f # file
    /\ file' = f /\ last' = f /\ quiet' = FALSE /\ edits' = edits + 1
    /\ ours' = IF ours = "file" THEN "none" ELSE ours
    /\ UNCHANGED <<old, new, temp, kept, pc, read, wrote, tries, crashes>>

\* A kill: recovery starts the destination's turn again.
Crash ==
    /\ crashes < MaxCrash /\ pc # "done"
    /\ pc' = "read" /\ read' = No /\ wrote' = No /\ ours' = "none" /\ tries' = 0
    /\ crashes' = crashes + 1 /\ quiet' = TRUE
    /\ UNCHANGED <<old, new, file, temp, kept, last, edits>>

Rest == pc = "done" /\ UNCHANGED vars

Progress == Read \/ Act \/ Examine \/ Back
Next == Progress \/ (\E f \in Files \cup {No} : Edit(f)) \/ Crash \/ Rest
Spec == Init /\ [][Next]_vars /\ WF_vars(Progress)

---------------------------------------------------------------------------
TypeOK ==
    /\ file \in Files \cup {No} /\ temp \in Files \cup {No} /\ kept \subseteq Files
    /\ pc \in {"read", "act", "examine", "back", "done"}

(* claim: DEP-21 *)
\* The file as the user last wrote it is still there: at the destination,
\* in the temporary or under a record; or the destination differs from it
\* only between the markers, where the user had no block or Gripsack's.
UserBytesStand ==
    \/ last = No \/ file = last \/ temp = last \/ last \in kept
    \/ /\ file # No /\ file[1] = last[1] /\ file[3] = last[3]
       /\ last[2] \in {No, old, new}

(* claim: DEP-21 *)
\* A turn that no write disturbed ends with the block met or drifted and no
\* temporary: repeating it changes nothing.
Settles == (pc = "done" /\ quiet) => (temp = No /\ Decide(file) \in {"nothing", "drift"})

(* claim: DEP-21 *)
\* The turn ends, however the file is written meanwhile.
Finishes == <>(pc = "done")
=============================================================================
