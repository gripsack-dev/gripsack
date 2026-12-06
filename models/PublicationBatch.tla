-------------------------- MODULE PublicationBatch --------------------------
(*
  Refines the object-name precondition of Lifecycle.Stage for one generation.
  A digest denotes the already verified bytes and descendant modes. "data"
  includes all required tree metadata, but not the separately repairable root
  mode. The filesystem may independently persist any dirty data or name.
  A process kill keeps the live filesystem. Power loss restores durable state.
  The unchanged downstream Lifecycle starts only at the generation boundary.
*)
EXTENDS Naturals, FiniteSets
CONSTANTS Objects, MaxCrash, Bug
ASSUME Objects # {} /\ IsFiniteSet(Objects)
VARIABLES staged, data, names, diskNames, closed, diskClosed,
          generation, diskGen, crashes
vars == <<staged,data,names,diskNames,closed,diskClosed,generation,diskGen,crashes>>

Init == /\ staged = {} /\ data = {} /\ names = {} /\ diskNames = {}
        /\ closed = {} /\ diskClosed = {}
        /\ generation = FALSE /\ diskGen = FALSE /\ crashes = 0

Prepare == /\ staged # Objects /\ staged' = Objects
           /\ UNCHANGED <<data,names,diskNames,closed,diskClosed,generation,diskGen,crashes>>
FlushTrees == /\ data # staged /\ data' = staged
              /\ UNCHANGED <<staged,names,diskNames,closed,diskClosed,generation,diskGen,crashes>>
Rename == \E o \in staged \ names :
           /\ (o \in data \/ Bug = "rename_unsealed")
           /\ names' = names \cup {o}
           /\ UNCHANGED <<staged,data,diskNames,closed,diskClosed,generation,diskGen,crashes>>
CloseRoots == /\ closed # names /\ closed' = names
              /\ UNCHANGED <<staged,data,names,diskNames,diskClosed,generation,diskGen,crashes>>
FlushNamesAndModes == /\ (diskNames # names \/ diskClosed # closed)
                      /\ diskNames' = names /\ diskClosed' = closed
                      /\ UNCHANGED <<staged,data,names,closed,generation,diskGen,crashes>>
WriteGeneration == /\ ~generation /\ closed = Objects
                   /\ ((diskNames = Objects /\ diskClosed = Objects) \/ Bug = "early_generation")
                   /\ generation' = TRUE
                   /\ UNCHANGED <<staged,data,names,diskNames,closed,diskClosed,diskGen,crashes>>
FlushGeneration == /\ generation /\ ~diskGen /\ diskGen' = TRUE
                   /\ UNCHANGED <<staged,data,names,diskNames,closed,diskClosed,generation,crashes>>
Writeback == /\ \E d \in SUBSET staged, n \in SUBSET names, c \in SUBSET closed :
                  /\ data' = data \cup d /\ diskNames' = diskNames \cup n
                  /\ diskClosed' = diskClosed \cup c
             /\ diskGen' \in {diskGen,generation}
             /\ UNCHANGED <<staged,names,closed,generation,crashes>>
Crash == /\ crashes < MaxCrash /\ crashes' = crashes + 1
         /\ \/ /\ staged' = names /\ data' = data \cap names
               /\ UNCHANGED <<names,diskNames,closed,diskClosed,generation,diskGen>>
            \/ /\ staged' = diskNames /\ names' = diskNames
               /\ data' = data \cap diskNames /\ closed' = diskClosed \cap diskNames
               /\ diskClosed' = diskClosed \cap diskNames /\ generation' = diskGen
               /\ UNCHANGED <<diskNames,diskGen>>
Progress == Prepare \/ FlushTrees \/ Rename \/ CloseRoots \/ FlushNamesAndModes
            \/ WriteGeneration \/ FlushGeneration
Spec == Init /\ [][Progress \/ Writeback \/ Crash]_vars /\ WF_vars(Progress)
(*
  A durable name is legal even if the operation that made it has not
  returned. A surviving generation also requires the durable root modes.
*)
CompleteOrAbsent == names \subseteq data /\ diskNames \subseteq data
PublishedBeforeReference == (generation => (names = Objects /\ closed = Objects))
                            /\ (diskGen => (diskNames = Objects /\ diskClosed = Objects))
LegacySettled == diskGen /\ diskNames = Objects /\ diskClosed = Objects
Recovery == <>[]LegacySettled
=============================================================================
