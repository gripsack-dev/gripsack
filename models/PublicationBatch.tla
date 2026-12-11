-------------------------- MODULE PublicationBatch --------------------------
(*
  The admission of a generation's home objects before the generation is
  written (RFC 2026-12-11-apply-barriers, step 3; #649). It refines the
  object-name precondition of Lifecycle.Stage. An object is a tree digest;
  "data" is its complete bytes and descendant modes on disk, "closed" its
  root at 0555.

  A missing object is sealed beside the root it will be named in: its data
  and its closed root are synced together (Seal), then it is named by one
  rename within that root, with no barrier (Name). An object another
  publisher already named (Hits) may have a name that is not durable and a
  root a crash left open; `present` closes it (Close). One barrier of the
  root then makes every name durable (Barrier), and only then is the
  generation written. The filesystem may persist any name at any time
  (Writeback). A kill keeps the live filesystem; a power loss keeps what
  is durable.
*)
EXTENDS Naturals, FiniteSets
CONSTANTS Objects, Hits, MaxCrash, Bug
ASSUME Objects # {} /\ IsFiniteSet(Objects) /\ Hits \subseteq Objects
VARIABLES data, closed, diskClosed, names, diskNames, generation, diskGen, crashes
vars == <<data, closed, diskClosed, names, diskNames, generation, diskGen, crashes>>

\* Another publisher's objects: complete on disk (sealed before named), named
\* but not durably, roots possibly open.
Init == /\ data = Hits /\ closed = {} /\ diskClosed = {}
        /\ names = Hits /\ diskNames = {}
        /\ generation = FALSE /\ diskGen = FALSE /\ crashes = 0

Seal(o) == /\ o \notin names /\ o \notin data
           /\ data' = data \cup {o}
           /\ closed' = closed \cup {o} /\ diskClosed' = diskClosed \cup {o}
           /\ UNCHANGED <<names, diskNames, generation, diskGen, crashes>>
Name(o) == /\ o \notin names
           /\ (o \in data \/ Bug = "rename_unsealed")
           /\ names' = names \cup {o}
           /\ UNCHANGED <<data, closed, diskClosed, diskNames, generation, diskGen, crashes>>
Close(o) == /\ o \in names /\ o \notin closed
            /\ closed' = closed \cup {o} /\ diskClosed' = diskClosed \cup {o}
            /\ UNCHANGED <<data, names, diskNames, generation, diskGen, crashes>>
Barrier == /\ diskNames # names /\ diskNames' = names
           /\ UNCHANGED <<data, closed, diskClosed, names, generation, diskGen, crashes>>
WriteGeneration ==
    /\ ~generation /\ names = Objects
    /\ (closed = Objects \/ Bug = "hit_unclosed")
    /\ (diskNames = Objects \/ Bug = "early_generation")
    /\ generation' = TRUE
    /\ UNCHANGED <<data, closed, diskClosed, names, diskNames, diskGen, crashes>>
FlushGeneration == /\ generation /\ ~diskGen /\ diskGen' = TRUE
                   /\ UNCHANGED <<data, closed, diskClosed, names, diskNames, generation, crashes>>
Writeback == /\ \E n \in SUBSET names : diskNames' = diskNames \cup n
             /\ diskGen' \in {diskGen, generation}
             /\ UNCHANGED <<data, closed, diskClosed, names, generation, crashes>>
Crash == /\ crashes < MaxCrash /\ crashes' = crashes + 1
         /\ \/ UNCHANGED <<data, closed, diskClosed, names, diskNames, generation, diskGen>>
            \/ /\ names' = diskNames /\ closed' = diskClosed /\ generation' = diskGen
               /\ UNCHANGED <<data, diskClosed, diskNames, diskGen>>
Progress == \/ \E o \in Objects : Seal(o) \/ Name(o) \/ Close(o)
            \/ Barrier \/ WriteGeneration \/ FlushGeneration
Spec == Init /\ [][Progress \/ Writeback \/ Crash]_vars /\ WF_vars(Progress)

\* A name, live or durable, is a complete object.
CompleteOrAbsent == names \subseteq data /\ diskNames \subseteq data
\* A generation, live or durable, names only objects whose names and closed
\* roots are durable.
PublishedBeforeReference ==
    /\ generation => (diskNames = Objects /\ diskClosed = Objects)
    /\ diskGen => (diskNames = Objects /\ diskClosed = Objects)
Settled == diskGen /\ diskNames = Objects /\ diskClosed = Objects
Recovery == <>[]Settled
=============================================================================
