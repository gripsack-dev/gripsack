------------------------------- MODULE Launch -------------------------------
(* The lock and launch protocol of Gripsack 1.0, checked by TLC under every
   interleaving. Spec: docs/spec/env.md ("Launch protocol"), docs/spec/gc.md
   ("Protocol"), docs/spec/architecture.md ("Locks and concurrency"), D-0010.

   Processes: two launchers (`grip run`, `grip shell`), one `sync`, one `apply`,
   one `gc`, one `repair` and one activated shell (`grip env` / `grip hook`,
   #326). Every lock is a flock (A6): it is released when its holder
   dies, so a crash is a step that drops everything the process holds.

   What is abstracted:
   - An object is a store digest. Publishing needs no lock and is one step.
   - A root file is named after its launcher. A launcher that starts again
     writes a new root; its previous, dead root pins nothing and is forgotten.
   - `apply` keeps one generation; the generation it replaces is not retained.
   - `plan`, `status` and `generations` (lifecycle shared) only read and are
     left out.

   `Bug` plants one defect; "none" is the protocol. The configurations under
   models/mutants/ must each be rejected by TLC. *)
EXTENDS Naturals, FiniteSets, TLC

CONSTANTS Launchers, Objects, Bug

ASSUME Bug \in {"none", "gc_without_store_lock", "apply_store_before_lifecycle", "repair_ignores_root", "gc_ignores_env_root"}

Procs == Launchers \cup {"sync", "apply", "gc", "repair"}

OptSet(x) == IF x = "none" THEN {} ELSE {x}

\* The order of architecture.md: 1 workspace, 2 lifecycle, 3 store.
Rank == [workspace |-> 1, lifecycle |-> 2, store |-> 3]

VARIABLES
    pc,         \* where each process is
    store,      \* objects present in the store
    need,       \* launcher -> the objects its environment names
    rootFile,   \* launchers whose roots/processes/ID exists
    pinned,     \* launchers that hold the flock on their root
    got,        \* objects sync has published under its lock
    proj,       \* prepared environment object named by `roots/projects/HASH`, or "none"
    envNeed,    \* prepared environment object on an activated shell's PATH (`/proc/*/environ`), or "none"
    staged,     \* objects apply has published for the generation it writes
    gen,        \* objects the current generation names
    doomed,     \* gc's plan: what is left to delete
    wsX,        \* holder of the workspace lock, or "none"
    lifeX,      \* holder of the lifecycle lock, exclusive, or "none"
    storeX,     \* holder of the store lock, exclusive, or "none"
    storeS      \* holders of the store lock, shared

vars == <<pc, store, need, rootFile, pinned, got, proj, envNeed, staged, gen, doomed, wsX, lifeX, storeX, storeS>>

Init ==
    /\ pc = [p \in Procs |-> "idle"]
    /\ store = {} /\ gen = {} /\ staged = {} /\ got = {} /\ doomed = {}
    /\ proj = "none" /\ envNeed = "none"
    /\ need = [l \in Launchers |-> {}]
    /\ rootFile = {} /\ pinned = {}
    /\ wsX = "none" /\ lifeX = "none" /\ storeX = "none" /\ storeS = {}

CanShareStore == storeX = "none"
CanOwnStore == storeX = "none" /\ storeS = {}

---------------------------------------------------------------------------
(* Launcher: env.md steps 2 to 5. *)

LStart(l) ==          \* step 2: take the store lock, shared
    /\ pc[l] = "idle" /\ CanShareStore
    /\ storeS' = storeS \cup {l}
    /\ rootFile' = rootFile \ {l}
    /\ pc' = [pc EXCEPT ![l] = "locked"]
    /\ UNCHANGED <<store, need, pinned, got, proj, envNeed, staged, gen, doomed, wsX, lifeX, storeX>>

LPrepare(l) ==        \* step 2: fetch what is missing
    /\ pc[l] = "locked"
    /\ \E objs \in SUBSET Objects \ {{}} :
        /\ need' = [need EXCEPT ![l] = objs]
        /\ store' = store \cup objs
    /\ pc' = [pc EXCEPT ![l] = "prepared"]
    /\ UNCHANGED <<rootFile, pinned, got, proj, envNeed, staged, gen, doomed, wsX, lifeX, storeX, storeS>>

LWriteRoot(l) ==      \* step 3: create the root file
    /\ pc[l] = "prepared"
    /\ rootFile' = rootFile \cup {l}
    /\ pc' = [pc EXCEPT ![l] = "rooted"]
    /\ UNCHANGED <<store, need, pinned, got, proj, envNeed, staged, gen, doomed, wsX, lifeX, storeX, storeS>>

LPin(l) ==            \* step 3: flock it. The file may be gone: the flock is on the descriptor
    /\ pc[l] = "rooted"
    /\ pinned' = pinned \cup {l}
    /\ pc' = [pc EXCEPT ![l] = "pinned"]
    /\ UNCHANGED <<store, need, rootFile, got, proj, envNeed, staged, gen, doomed, wsX, lifeX, storeX, storeS>>

LExec(l) ==           \* step 4: release the store lock, exec
    /\ pc[l] = "pinned"
    /\ storeS' = storeS \ {l}
    /\ pc' = [pc EXCEPT ![l] = "running"]
    /\ UNCHANGED <<store, need, rootFile, pinned, got, proj, envNeed, staged, gen, doomed, wsX, lifeX, storeX>>

LDie(l) ==            \* step 5, or a crash at any earlier step: the kernel releases every flock
    /\ pc[l] # "idle"
    /\ storeS' = storeS \ {l}
    /\ pinned' = pinned \ {l}
    /\ need' = [need EXCEPT ![l] = {}]
    /\ pc' = [pc EXCEPT ![l] = "idle"]
    /\ UNCHANGED <<store, rootFile, got, proj, envNeed, staged, gen, doomed, wsX, lifeX, storeX>>

---------------------------------------------------------------------------
(* Sync: publish under the shared store lock and update the project root. *)

SStart ==
    /\ pc["sync"] = "idle" /\ CanShareStore
    /\ storeS' = storeS \cup {"sync"}
    /\ pc' = [pc EXCEPT !["sync"] = "locked"]
    /\ UNCHANGED <<store, need, rootFile, pinned, got, proj, envNeed, staged, gen, doomed, wsX, lifeX, storeX>>

SPublish ==
    /\ pc["sync"] = "locked"
    /\ \E o \in Objects \ got :
        /\ got' = got \cup {o}
        /\ store' = store \cup {o}
    /\ UNCHANGED <<pc, need, rootFile, pinned, proj, envNeed, staged, gen, doomed, wsX, lifeX, storeX, storeS>>

SCommit ==            \* write roots/projects/HASH while still holding the shared store lock
    /\ pc["sync"] = "locked"
    /\ \E o \in got : proj' = o
    /\ storeS' = storeS \ {"sync"}
    /\ got' = {}
    /\ pc' = [pc EXCEPT !["sync"] = "idle"]
    /\ UNCHANGED <<store, need, rootFile, pinned, envNeed, staged, gen, doomed, wsX, lifeX, storeX>>

SDie ==               \* died before writing the project root
    /\ pc["sync"] = "locked"
    /\ storeS' = storeS \ {"sync"}
    /\ got' = {}
    /\ pc' = [pc EXCEPT !["sync"] = "idle"]
    /\ UNCHANGED <<store, need, rootFile, pinned, proj, envNeed, staged, gen, doomed, wsX, lifeX, storeX>>

---------------------------------------------------------------------------
(* Activated shell (`grip env` / `grip hook`, #326): read-only, lock-free.
   Activates a prepared project environment (`proj`) and keeps its view live
   via `/proc/*/environ` (or `roots/environments/`) even after `sync` updates
   `proj` to a newer environment, until the shell leaves or exits. *)

ShellActivate ==
    /\ envNeed = "none"
    /\ proj # "none"
    /\ envNeed' = proj
    /\ UNCHANGED <<pc, store, need, rootFile, pinned, got, proj, staged, gen, doomed, wsX, lifeX, storeX, storeS>>

ShellDeactivate ==
    /\ envNeed # "none"
    /\ envNeed' = "none"
    /\ UNCHANGED <<pc, store, need, rootFile, pinned, got, proj, staged, gen, doomed, wsX, lifeX, storeX, storeS>>

---------------------------------------------------------------------------
(* Apply: workspace, then lifecycle, then store shared. *)

StoreFirst == Bug = "apply_store_before_lifecycle"

AWorkspace ==
    /\ pc["apply"] = "idle" /\ wsX = "none"
    /\ wsX' = "apply"
    /\ pc' = [pc EXCEPT !["apply"] = "second"]
    /\ UNCHANGED <<store, need, rootFile, pinned, got, proj, envNeed, staged, gen, doomed, lifeX, storeX, storeS>>

ALifecycle ==
    /\ pc["apply"] = IF StoreFirst THEN "third" ELSE "second"
    /\ lifeX = "none"
    /\ lifeX' = "apply"
    /\ pc' = [pc EXCEPT !["apply"] = IF StoreFirst THEN "locked" ELSE "third"]
    /\ UNCHANGED <<store, need, rootFile, pinned, got, proj, envNeed, staged, gen, doomed, wsX, storeX, storeS>>

AStore ==
    /\ pc["apply"] = IF StoreFirst THEN "second" ELSE "third"
    /\ CanShareStore
    /\ storeS' = storeS \cup {"apply"}
    /\ pc' = [pc EXCEPT !["apply"] = IF StoreFirst THEN "third" ELSE "locked"]
    /\ UNCHANGED <<store, need, rootFile, pinned, got, proj, envNeed, staged, gen, doomed, wsX, lifeX, storeX>>

AStage ==             \* fill the store
    /\ pc["apply"] = "locked"
    /\ \E objs \in SUBSET Objects :
        /\ staged' = objs
        /\ store' = store \cup objs
    /\ pc' = [pc EXCEPT !["apply"] = "staged"]
    /\ UNCHANGED <<need, rootFile, pinned, got, proj, envNeed, gen, doomed, wsX, lifeX, storeX, storeS>>

ACommit ==            \* the generation now names them
    /\ pc["apply"] = "staged"
    /\ gen' = staged
    /\ staged' = {}
    /\ pc' = [pc EXCEPT !["apply"] = "committed"]
    /\ UNCHANGED <<store, need, rootFile, pinned, got, proj, envNeed, doomed, wsX, lifeX, storeX, storeS>>

ADone ==              \* finished, or died at any step
    /\ pc["apply"] # "idle"
    /\ wsX' = "none"
    /\ lifeX' = IF lifeX = "apply" THEN "none" ELSE lifeX
    /\ storeS' = storeS \ {"apply"}
    /\ staged' = {}
    /\ pc' = [pc EXCEPT !["apply"] = "idle"]
    /\ UNCHANGED <<store, need, rootFile, pinned, got, proj, envNeed, gen, doomed, storeX>>

---------------------------------------------------------------------------
(* Gc: gc.md steps 1 to 5. *)

NoStoreLock == Bug = "gc_without_store_lock"
IgnoreEnvRoot == Bug = "gc_ignores_env_root"

GLifecycle ==         \* step 1
    /\ pc["gc"] = "idle" /\ lifeX = "none"
    /\ lifeX' = "gc"
    /\ pc' = [pc EXCEPT !["gc"] = IF NoStoreLock THEN "reading" ELSE "second"]
    /\ UNCHANGED <<store, need, rootFile, pinned, got, proj, envNeed, staged, gen, doomed, wsX, storeX, storeS>>

GStore ==             \* step 2: the store lock, exclusive
    /\ pc["gc"] = "second" /\ CanOwnStore
    /\ storeX' = "gc"
    /\ pc' = [pc EXCEPT !["gc"] = "reading"]
    /\ UNCHANGED <<store, need, rootFile, pinned, got, proj, envNeed, staged, gen, doomed, wsX, lifeX, storeS>>

GPlan ==              \* steps 2 and 3: drop the roots whose lock can be taken, then plan
    /\ pc["gc"] = "reading"
    /\ rootFile' = rootFile \cap pinned
    /\ doomed' = store \ (gen \cup OptSet(proj)
                          \cup (IF IgnoreEnvRoot THEN {} ELSE OptSet(envNeed))
                          \cup UNION {need[l] : l \in rootFile \cap pinned})
    /\ pc' = [pc EXCEPT !["gc"] = "deleting"]
    /\ UNCHANGED <<store, need, pinned, got, proj, envNeed, staged, gen, wsX, lifeX, storeX, storeS>>

GDelete ==            \* step 4, one object at a time
    /\ pc["gc"] = "deleting"
    /\ \E o \in doomed :
        /\ store' = store \ {o}
        /\ doomed' = doomed \ {o}
    /\ UNCHANGED <<pc, need, rootFile, pinned, got, proj, envNeed, staged, gen, wsX, lifeX, storeX, storeS>>

GDone ==              \* step 5, or died at any step
    /\ pc["gc"] # "idle"
    /\ lifeX' = "none"
    /\ storeX' = IF storeX = "gc" THEN "none" ELSE storeX
    /\ doomed' = {}
    /\ pc' = [pc EXCEPT !["gc"] = "idle"]
    /\ UNCHANGED <<store, need, rootFile, pinned, got, proj, envNeed, staged, gen, wsX, storeS>>

---------------------------------------------------------------------------
(* Repair: doctor --repair (#790) under exclusive (lifecycle, store) lock order. *)

RepairIgnoresRoot == Bug = "repair_ignores_root"

RLifecycle ==
    /\ pc["repair"] = "idle" /\ lifeX = "none"
    /\ lifeX' = "repair"
    /\ pc' = [pc EXCEPT !["repair"] = "second"]
    /\ UNCHANGED <<store, need, rootFile, pinned, got, proj, envNeed, staged, gen, doomed, wsX, storeX, storeS>>

RStore ==
    /\ pc["repair"] = "second" /\ CanOwnStore
    /\ storeX' = "repair"
    /\ pc' = [pc EXCEPT !["repair"] = "scanning"]
    /\ UNCHANGED <<store, need, rootFile, pinned, got, proj, envNeed, staged, gen, doomed, wsX, lifeX, storeS>>

RScan ==
    /\ pc["repair"] = "scanning"
    /\ doomed' = IF RepairIgnoresRoot
                 THEN store \ gen
                 ELSE store \ (gen \cup OptSet(proj) \cup OptSet(envNeed) \cup UNION {need[l] : l \in rootFile \cap pinned})
    /\ pc' = [pc EXCEPT !["repair"] = "retiring"]
    /\ UNCHANGED <<store, need, rootFile, pinned, got, proj, envNeed, staged, gen, wsX, lifeX, storeX, storeS>>

RRetire ==
    /\ pc["repair"] = "retiring"
    /\ \E o \in doomed :
        /\ store' = store \ {o}
        /\ doomed' = doomed \ {o}
    /\ UNCHANGED <<pc, need, rootFile, pinned, got, proj, envNeed, staged, gen, wsX, lifeX, storeX, storeS>>

RDone ==
    /\ pc["repair"] # "idle"
    /\ lifeX' = IF lifeX = "repair" THEN "none" ELSE lifeX
    /\ storeX' = IF storeX = "repair" THEN "none" ELSE storeX
    /\ doomed' = {}
    /\ pc' = [pc EXCEPT !["repair"] = "idle"]
    /\ UNCHANGED <<store, need, rootFile, pinned, got, proj, envNeed, staged, gen, wsX, storeS>>

---------------------------------------------------------------------------

Next ==
    \/ \E l \in Launchers : LStart(l) \/ LPrepare(l) \/ LWriteRoot(l) \/ LPin(l) \/ LExec(l) \/ LDie(l)
    \/ SStart \/ SPublish \/ SCommit \/ SDie
    \/ ShellActivate \/ ShellDeactivate
    \/ AWorkspace \/ ALifecycle \/ AStore \/ AStage \/ ACommit \/ ADone
    \/ GLifecycle \/ GStore \/ GPlan \/ GDelete \/ GDone
    \/ RLifecycle \/ RStore \/ RScan \/ RRetire \/ RDone

Spec == Init /\ [][Next]_vars

---------------------------------------------------------------------------
(* Properties. *)

TypeOK ==
    /\ store \subseteq Objects /\ gen \subseteq Objects /\ staged \subseteq Objects
    /\ got \subseteq Objects /\ doomed \subseteq Objects
    /\ proj \in Objects \cup {"none"} /\ envNeed \in Objects \cup {"none"}
    /\ need \in [Launchers -> SUBSET Objects]
    /\ rootFile \subseteq Launchers /\ pinned \subseteq Launchers
    /\ wsX \in {"none", "apply"} /\ lifeX \in {"none", "apply", "gc", "repair"} /\ storeX \in {"none", "gc", "repair"}
    /\ storeS \subseteq Launchers \cup {"sync", "apply"}

\* A launcher uses its objects from the end of `prepare` until it exits: first
\* under the shared store lock, then under its root.
Using(l) == pc[l] \in {"prepared", "rooted", "pinned", "running"}

(* claim: ENV-4 *)
NoUseAfterFree ==
    /\ \A l \in Launchers : Using(l) => need[l] \subseteq store
    /\ got \subseteq store                \* sync, while it holds the lock
    /\ OptSet(proj) \subseteq store       \* the prepared project root
    /\ OptSet(envNeed) \subseteq store    \* the activated shell's live PATH view (#326)
    /\ staged \subseteq store             \* apply, before the generation names them
    /\ gen \subseteq store                \* the retained generation

Held(p) ==
    (IF wsX = p THEN {"workspace"} ELSE {})
    \cup (IF lifeX = p THEN {"lifecycle"} ELSE {})
    \cup (IF storeX = p \/ p \in storeS THEN {"store"} ELSE {})

\* The lock a process asks for next, as a set of at most one.
Wants(p) ==
    CASE p \in Launchers /\ pc[p] = "idle" -> {"store"}
      [] p = "sync" /\ pc[p] = "idle" -> {"store"}
      [] p = "apply" /\ pc[p] = "idle" -> {"workspace"}
      [] p = "apply" /\ pc[p] = "second" -> IF StoreFirst THEN {"store"} ELSE {"lifecycle"}
      [] p = "apply" /\ pc[p] = "third" -> IF StoreFirst THEN {"lifecycle"} ELSE {"store"}
      [] p = "gc" /\ pc[p] = "idle" -> {"lifecycle"}
      [] p = "gc" /\ pc[p] = "second" -> {"store"}
      [] p = "repair" /\ pc[p] = "idle" -> {"lifecycle"}
      [] p = "repair" /\ pc[p] = "second" -> {"store"}
      [] OTHER -> {}

\* Locks are always taken in the order of the table.
LockOrder == \A p \in Procs : \A h \in Held(p) : \A w \in Wants(p) : Rank[h] < Rank[w]

\* `p` cannot have what it wants while `q` keeps what it holds.
Blocks(q, p) ==
    /\ p # q
    /\ \/ "workspace" \in Wants(p) /\ wsX = q
       \/ "lifecycle" \in Wants(p) /\ lifeX = q
       \/ "store" \in Wants(p) /\ storeX = q
       \/ "store" \in Wants(p) /\ p \in {"gc", "repair"} /\ q \in storeS

\* The processes `p` waits for, directly or through others: at most Cardinality(Procs) hops.
RECURSIVE Reach(_, _)
Reach(set, n) ==
    IF n = 0 THEN set
    ELSE Reach(set \cup {q \in Procs : \E p \in set : Blocks(q, p)}, n - 1)
WaitsFor(p) == Reach({q \in Procs : Blocks(q, p)}, Cardinality(Procs))

(* claim: ENV-5 *)
\* No process waits for itself. TLC's own deadlock check sees only a state in
\* which nothing at all can move; this also sees two stuck beside a third.
NoWaitCycle == \A p \in Procs : p \notin WaitsFor(p)

Symmetry == Permutations(Launchers) \cup Permutations(Objects)
=============================================================================
