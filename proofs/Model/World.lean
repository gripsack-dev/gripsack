import TautenMachine.Machine
import Extracted.GripsackKernel.Converge
import Extracted.GripsackKernel.Converge.Types
import Extracted.GripsackKernel.Deploy
import Extracted.GripsackKernel.Deploy.Types
import Extracted.GripsackKernel.Generation
import Extracted.GripsackKernel.Ids
import Extracted.GripsackKernel.Publication
import Extracted.GripsackKernel.Retention
import Kernel.Converge
import Kernel.Deploy
import Kernel.Publication
import Kernel.Retention

/-!
# Closed deployment model (docs/spec/deploy.md, #490)

The deployment protocol composed over the Aeneas-extracted kernel functions
(`converge::start`, `converge::step`, `converge::slot`, `deploy::decide`,
`deploy::same`, `deploy::settle`, `publication::allocate`, `retention::plan`)
as a `Tauten.Machine.RMachine` against an adversarial world with concurrent
user edits, crashes, and partial power-loss writebacks.

## Host assumptions (docs/spec/architecture.md)

* **A1**: `rename`, `renameat2(NOREPLACE)`, `renameat2(EXCHANGE)`, and
  exclusive `linkat`/`symlinkat` are atomic within one filesystem.
* **A2**: Data and directory entries are durable after `fsync` of the file
  and its parent directory.
* **A3**: One lifecycle writer holds `Locks::exclusive(Lifecycle)` at a time.
* **A4**: SHA-256 has no collisions.
* **A5**: Only Gripsack writes under the state directory (`$GRIPSACK_HOME`).
* **A6**: `flock` excludes as documented and releases when its last holder
  exits.
-/

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Model

open Classical
open Gripsack.Kernel.Deploy
open Gripsack.Kernel.Converge

/-- Inductive invariant rule for `Tauten.Machine.RSysReachable`. -/
theorem rsys_inv_of_step {S E C W : Type}
    (m : Tauten.Machine.RMachine S E C) (w : Tauten.Machine.World E C W)
    (init : S × W → Prop) (Inv : S × W → Prop)
    (h0 : ∀ x, init x → Inv x)
    (hstep : ∀ s s' c v v' e, Inv (s, v) → w.deliver v e → m.step s e = ok (s', c) →
      w.interpret v c v' → Inv (s', v'))
    (hadv : ∀ s v v', Inv (s, v) → w.adversary v v' → Inv (s, v')) :
    ∀ x, Tauten.Machine.RSysReachable m w init x → Inv x := by
  intro x h
  induction h with
  | init x hx => exact h0 x hx
  | step s s' c v v' e _ hd hok hi ih => exact hstep s s' c v v' e ih hd hok hi
  | adversary s v v' _ ha ih => exact hadv s v v' ih ha

/-! ## Predicates over manifests and destinations -/

/-- The entry of destination `d` in manifest `m`, computed by the extracted
    `deploy.Manifest.entry`. -/
noncomputable def EntryOf (m : deploy.Manifest) (d : ids.DestId) : Option deploy.Entry :=
  (Kernel.spec_exists_ok (Kernel.Deploy.Manifest.entry_spec m d)).choose

theorem entryOf_eq (m : deploy.Manifest) (d : ids.DestId) :
    deploy.Manifest.entry m d = ok (EntryOf m d) :=
  (Kernel.spec_exists_ok (Kernel.Deploy.Manifest.entry_spec m d)).choose_spec.1

theorem entryOf_none_iff (m : deploy.Manifest) (d : ids.DestId) :
    EntryOf m d = none ↔ d ∉ Dests m :=
  (Kernel.spec_exists_ok (Kernel.Deploy.Manifest.entry_spec m d)).choose_spec.2.1

/-- A well-formed manifest has unique destination slots and fits in memory. -/
def ValidManifest (m : deploy.Manifest) : Prop :=
  (Dests m).Nodup ∧ m.slots.val.length * 2 ≤ Usize.max

/-- A live object matches an optional manifest entry (`none` means absent). -/
def Fits : Option deploy.Entry → deploy.Live → Prop
  | none, l => l = .Absent
  | some e, l => Met e l

/-- What a switch comes from still stands: as the entry wants it, and nothing
    but what Gripsack wrote or nothing at all. -/
def Stands (f : Option deploy.Entry) (l : deploy.Live) : Prop :=
  Fits f l ∧ (l = .Absent ∨ Own f l)

/-- A seed that no longer holds what Gripsack wrote there is the user's file
    (`DEP-66`): the next switch does not count it as Gripsack's. -/
def LetGo (e : Option deploy.Entry) (l : deploy.Live) : Prop :=
  ∃ x, e = some x ∧ x.mode = .Seed ∧ ¬ Own e l

/-- A live object is the file of an optional entry (bytes + `private` bit). -/
def IsOpt (e : Option deploy.Entry) (l : deploy.Live) : Prop :=
  ∃ x, e = some x ∧ Is x l

/-- `k` stood at the destination before Gripsack (bytes + all 12 bits). -/
def Originated (e : Option deploy.Entry) (k : deploy.Kept) : Prop :=
  ∃ x, e = some x ∧ x.origin = some k

/-- What does not depend on the switch: the entry without its origin, which
    the ledger holds, and without what the switch takes over. -/
def fixed (s : deploy.Slot) : ids.DestId × deploy.Mode × ids.Digest × Bool × Bool :=
  (s.dest, s.entry.mode, s.entry.object, s.entry.exec, s.entry.private)

/-- `m'` is the stored manifest `m`, read again for a switch: its origins come
    from the ledger as it is now, and the consent is this switch's. -/
def Rejoined (m m' : deploy.Manifest) : Prop :=
  m'.slots.val.map fixed = m.slots.val.map fixed ∧ m'.rest = m.rest ∧ m'.vacant = m.vacant

/-- The ledger law (`DEP-4`, `origin_immutable_while_managed`): a destination
    both manifests have is managed all along, so both read one origin. -/
def SameOrigins (f t : deploy.Manifest) : Prop :=
  ∀ d x y, EntryOf f d = some x → EntryOf t d = some y → x.origin = y.origin

/-- The live object produced by `converge.Fill`. -/
def fillLive : converge.Fill → deploy.Live
  | .Link => .Stable
  | .Node obj perm => .Node obj perm

/-- A durable record under `roots/displaced/`. -/
structure KeepRecord where
  dest : ids.DestId
  kept : deploy.Kept
  gen : Nat

/-- The destination a command acts on, if any. -/
def cmdDest : converge.Command → Option ids.DestId
  | .Observe d | .Record d _ | .Report d _ | .Create d _ | .Exchange d _
  | .Withdraw d | .Splice d _ | .Revert d | .Discard d | .Keep d => some d
  | .Sync | .ForgetHooks | .Announce | .ClearPending | .Halt _ => none

/-! ## The extracted deployment machine -/

/-- In-memory lifecycle state: `none` when settled/crashed, `some st` while converging. -/
abbrev MachineState := Option converge.Converge

/-- Events delivered to the extracted kernel machine. -/
inductive Event where
  | stage (m : deploy.Manifest) (obs : publication.Allocation)
  | equalApply (cur cand : deploy.Manifest) (actions : Slice deploy.Action) (missing : Bool)
  | rollback (g : Nat)
  | commit (fromM toM : deploy.Manifest)
  | recover (fromM toM : deploy.Manifest)
  | converge (ev : converge.Event)
  | prune (inv : retention.Inventory) (keep : Usize)
  | crash

/-- Commands emitted by the extracted kernel machine. -/
inductive Cmd where
  | staged (g : Option generation.GenerationId) (m : deploy.Manifest)
  | equalApplied (same : Bool) (how : deploy.Settle)
  | rolledBack (g : Nat)
  | committed (toM : deploy.Manifest) (cmd : converge.Command)
  | recovered (cmd : converge.Command)
  | converged (cmd : converge.Command)
  | pruned (plan : retention.Plan)
  | crashed

/-- The closed deployment `RMachine`: every decision executes the Aeneas-extracted
    Rust function directly. -/
def deployMachine : Tauten.Machine.RMachine MachineState Event Cmd where
  step s e :=
    match s, e with
    | none, .stage m obs => do
      let g ← publication.allocate obs
      ok (none, .staged g m)
    | none, .equalApply cur cand actions missing => do
      let eq ← deploy.same cur cand
      let how ← deploy.settle actions missing
      ok (none, .equalApplied eq how)
    | none, .rollback g =>
      ok (none, .rolledBack g)
    | none, .commit fromM toM => do
      let (st, cmd) ← converge.start fromM toM
      ok (some st, .committed toM cmd)
    | none, .recover fromM toM => do
      let (st, cmd) ← converge.start fromM toM
      ok (some st, .recovered cmd)
    | some st, .converge ev => do
      let (st', cmd) ← converge.step st ev
      ok (some st', .converged cmd)
    | none, .prune inv keep => do
      let plan ← retention.plan inv keep
      ok (none, .pruned plan)
    | some _, .crash =>
      ok (none, .crashed)
    | _, _ => fail .panic

/-! ## The filesystem and state-directory world -/

/-- Persistent and volatile world state under assumptions A1–A6. -/
structure WorldState where
  gens : Nat → deploy.Manifest
  highest : Nat
  staged : Option Nat
  current : Nat
  pending : Option Nat
  onDiskCurrent : Nat
  onDiskPending : Option Nat
  pruned : Nat → Prop
  kept : KeepRecord → Prop
  reported : KeepRecord → Prop
  home : ids.DestId → deploy.Live
  disk : ids.DestId → deploy.Live
  limbo : ids.DestId → Option deploy.Live
  aside : ids.DestId → Option deploy.Live
  receipts : ids.DestId → Prop
  slotted : ids.DestId → Prop
  mine : ids.DestId → Prop
  diskMine : ids.DestId → Prop
  owed : ids.DestId → deploy.Kept → Prop
  restoredExact : Prop
  quiet : Prop
  synced : Prop
  announced : Prop
  focus : Option ids.DestId

/-- The `from` generation of the current phase (`pending` when converging, else `current`). -/
def fromGen (w : WorldState) : Nat :=
  match w.pending with
  | none => w.current
  | some p => p

noncomputable def fromEntry (w : WorldState) (d : ids.DestId) : Option deploy.Entry :=
  EntryOf (w.gens (fromGen w)) d

noncomputable def toEntry (w : WorldState) (d : ids.DestId) : Option deploy.Entry :=
  EntryOf (w.gens w.current) d

def HasKept (w : WorldState) (d : ids.DestId) (k : deploy.Kept) : Prop :=
  ∃ g, w.kept ⟨d, k, g⟩

/-- Update a function at one destination. -/
noncomputable def upd {α : Type} (f : ids.DestId → α) (d : ids.DestId) (x : α) :
    ids.DestId → α :=
  fun d' => @ite _ (d' = d) (Classical.propDecidable _) x (f d')

/-- Whether an evicted live object is foreign (neither `Own` nor `Is` of `to`). -/
def Foreign (w : WorldState) (d : ids.DestId) (l : deploy.Live) : Prop :=
  ¬ Own (fromEntry w d) l ∧ ¬ IsOpt (toEntry w d) l

/-- Working-slot receipt update governed by the extracted `converge.slot` (`DEP-42`, `DEP-43`). -/
def SlotRecorded (w : WorldState) (d : ids.DestId) (receipts' : ids.DestId → Prop) : Prop :=
  ∃ planned vacant sl,
    (planned = true ↔ w.slotted d) ∧
    (vacant = true ↔ w.aside d = none) ∧
    converge.slot planned vacant = ok sl ∧
    receipts' = (match sl with
      | .Planned => w.receipts
      | .Fresh => fun d' => w.receipts d' ∨ d' = d)

/-- Taking out `out = w.home d` into `limbo d` and placing `newLive` at `d`. -/
def TakeStep (w w' : WorldState) (d : ids.DestId) (newLive : deploy.Live)
    (newMine : Bool) (restored : Option deploy.Kept) : Prop :=
  let out := w.home d
  out ≠ .Absent ∧
  w'.gens = w.gens ∧ w'.highest = w.highest ∧ w'.staged = w.staged ∧
  w'.current = w.current ∧ w'.pending = w.pending ∧
  w'.onDiskCurrent = w.onDiskCurrent ∧ w'.onDiskPending = w.onDiskPending ∧
  w'.pruned = w.pruned ∧ w'.kept = w.kept ∧ w'.reported = w.reported ∧
  w'.disk = w.disk ∧ w'.diskMine = w.diskMine ∧
  w'.aside = w.aside ∧ w'.slotted = w.slotted ∧
  w'.quiet = w.quiet ∧ w'.synced = w.synced ∧ w'.announced = w.announced ∧
  w'.focus = some d ∧
  w'.home = upd w.home d newLive ∧
  w'.mine = upd w.mine d (newMine = true) ∧
  w'.limbo = upd w.limbo d (some out) ∧
  SlotRecorded w d w'.receipts ∧
  (∀ d' k, w'.owed d' k ↔
    if d' = d then
      (w.owed d k ∨ (out = .Node k.object k.perm ∧ Foreign w d out)) ∧ restored ≠ some k
    else
      w.owed d' k) ∧
  (w'.restoredExact ↔ w.restoredExact ∧
    (∀ k, restored = some k → Originated (fromEntry w d) k))

/-- Event delivery constraints: the driver observes the real world faithfully (A3, A5). -/
def deliver (w : WorldState) : Event → Prop
  | .stage m obs =>
      w.pending = none ∧ w.staged = none ∧ ValidManifest m ∧
      (∀ c, obs.current = some c → c.number.val = w.current) ∧
      (∀ n, obs.newest = some n → n.number.val = w.highest) ∧
      (∀ f, obs.floor = some f → w.highest ≤ f.number.val) ∧
      (obs.current = none → w.current = 0) ∧
      (obs.newest = none → w.highest = 0)
  | .equalApply cur _ _ _ =>
      w.pending = none ∧ cur = w.gens w.current
  | .rollback g =>
      w.pending = none ∧ w.staged = none ∧ g ≤ w.highest ∧ ¬ w.pruned g
  | .commit fromM toM =>
      w.pending = none ∧ (∃ tgt, w.staged = some tgt ∧
        fromM = w.gens w.current ∧ Rejoined (w.gens tgt) toM ∧ SameOrigins fromM toM ∧
        (tgt = w.current → toM = w.gens tgt))
  | .recover fromM toM =>
      ∃ p, w.pending = some p ∧ fromM = w.gens p ∧ toM = w.gens w.current
  | .converge ev =>
      match ev with
      | .Observed live tmp => w.pending ≠ none ∧ ∃ d, w.focus = some d ∧ live = w.home d ∧ tmp = w.limbo d
      | .Exchanged out => w.pending ≠ none ∧ ∃ d, w.focus = some d ∧ w.limbo d = some out
      | .Withdrawn out => w.pending ≠ none ∧ ∃ d, w.focus = some d ∧ w.limbo d = some out
      | .Exists => w.pending ≠ none ∧ ∃ d, w.focus = some d ∧ w.home d ≠ .Absent ∧ ¬ w.mine d
      | .Missing => w.pending ≠ none ∧ ∃ d, w.focus = some d ∧ w.home d = .Absent ∧ w.limbo d = none ∧ ¬ w.mine d
      | .Spliced _ _ _ => w.pending ≠ none ∧ ∃ d, w.focus = some d ∧ w.limbo d = none
      | .Reverted _ _ => w.pending ≠ none ∧ ∃ d, w.focus = some d ∧ w.limbo d = none
      | _ => True
  | .prune inv _ =>
      w.pending = none ∧ w.staged = none ∧
      (∀ c, inv.current = some c → c.number.val = w.current) ∧
      (inv.current = none → w.current = 0) ∧
      inv.pending = none ∧
      (∀ g ∈ inv.generations.ids.val, 0 < g.number.val ∧ g.number.val ≤ w.highest) ∧
      (∀ g ∈ inv.generations.ids.val, g.number.val = w.current → inv.current = some g)
  | .crash => True

/-- Command interpretation on the filesystem and state directory (A1, A2, A5). -/
def interpret (w : WorldState) (c : Cmd) (w' : WorldState) : Prop :=
  match c with
  | .staged (some g) m =>
      w.pending = none ∧ w.highest < g.number.val ∧
      w' = { w with
        gens := fun n => if n = g.number.val then m else w.gens n
        highest := g.number.val
        staged := some g.number.val }
  | .staged none _ => w' = w
  | .equalApplied eq how =>
      -- Equal manifest never allocates a generation (`T7`).
      w'.gens = w.gens ∧ w'.highest = w.highest ∧ w'.staged = w.staged ∧
      w'.pruned = w.pruned ∧ w'.kept = w.kept ∧ w'.reported = w.reported ∧
      w'.home = w.home ∧ w'.disk = w.disk ∧ w'.limbo = w.limbo ∧ w'.aside = w.aside ∧
      w'.receipts = w.receipts ∧ w'.mine = w.mine ∧ w'.diskMine = w.diskMine ∧
      w'.owed = w.owed ∧ w'.restoredExact = w.restoredExact ∧ w'.quiet = w.quiet ∧
      w'.synced = w.synced ∧ w'.announced = w.announced ∧ w'.focus = w.focus ∧
      w'.current = w.current ∧ w'.onDiskCurrent = w.onDiskCurrent ∧
      (eq = true ∧ how = .Unchanged → w' = w) ∧
      (eq = true ∧ how = .Drifted → w' = w) ∧
      (eq = true ∧ how = .Repair →
        w'.pending = some 0 ∧ w'.onDiskPending = some 0 ∧ w'.slotted = (fun _ => False)) ∧
      (eq = false → w' = w)
  | .rolledBack g =>
      w.pending = none ∧ ¬ w.pruned g ∧ w' = { w with staged := some g }
  | .committed toM cmd =>
      ∃ tgt planned,
        w.staged = some tgt ∧ ¬ w.pruned tgt ∧
        w' = { w with
          gens := fun n => if n = tgt then toM else w.gens n
          staged := none
          pending := some w.current
          onDiskPending := some w.current
          current := tgt
          onDiskCurrent := tgt
          slotted := planned
          mine := fun d => w.mine d ∧ ¬ LetGo (toEntry w d) (w.home d)
          disk := if cmd = .Sync then w.home else w.disk
          diskMine := if cmd = .Sync then (fun d => w.mine d ∧ ¬ LetGo (toEntry w d) (w.home d))
            else (fun d => w.diskMine d ∧ ¬ LetGo (toEntry w d) (w.disk d))
          receipts := if cmd = .Sync then (fun d => w.limbo d ≠ none ∨ w.aside d ≠ none) else w.receipts
          quiet := True
          synced := (cmd = .Sync)
          announced := False
          focus := cmdDest cmd }
  | .recovered cmd =>
      w.pending ≠ none ∧
      w' = { w with
        disk := if cmd = .Sync then w.home else w.disk
        diskMine := if cmd = .Sync then w.mine else w.diskMine
        receipts := if cmd = .Sync then (fun d => w.limbo d ≠ none ∨ w.aside d ≠ none) else w.receipts
        quiet := True
        synced := (cmd = .Sync)
        announced := False
        focus := cmdDest cmd }
  | .pruned plan =>
      w.pending = none ∧
      w' = { w with pruned := fun g => w.pruned g ∨ ∃ id ∈ plan.prune.val, id.number.val = g }
  | .crashed =>
      ∃ stay : ids.DestId → Prop,
      ∃ cVis pVis,
        (cVis = w.current ∨ cVis = w.onDiskCurrent) ∧
        (pVis = w.pending ∨ pVis = w.onDiskPending) ∧
        w'.gens = w.gens ∧ w'.highest = w.highest ∧ w'.staged = none ∧
        w'.current = cVis ∧ w'.pending = pVis ∧
        w'.onDiskCurrent = cVis ∧ w'.onDiskPending = pVis ∧
        w'.pruned = w.pruned ∧ w'.kept = w.kept ∧ w'.reported = w.reported ∧
        w'.disk = w.disk ∧ w'.diskMine = w.diskMine ∧
        w'.receipts = w.receipts ∧
        w'.slotted = (if pVis = none then (fun _ => False) else w.slotted) ∧
        w'.home = (fun d => @ite _ (stay d) (Classical.propDecidable _) (w.home d) (w.disk d)) ∧
        w'.mine = (fun d => @ite _ (stay d) (Classical.propDecidable _) (w.mine d) (w.diskMine d)) ∧
        (∀ d, (w.slotted d ∧ w.limbo d ≠ none ∧ w.aside d = none) →
          w'.aside d = w.limbo d ∧ w'.limbo d = none) ∧
        (∀ d, ¬ (w.slotted d ∧ w.limbo d ≠ none ∧ w.aside d = none) →
          w'.aside d = w.aside d ∧ w'.limbo d = w.limbo d) ∧
        w'.owed = w.owed ∧ w'.restoredExact = w.restoredExact ∧
        w'.quiet = w.quiet ∧ w'.synced = False ∧ w'.announced = False ∧ w'.focus = none
  | .converged cmd =>
      match cmd with
      | .Observe d =>
          -- When moving on after recognizing a restored origin at the previous focus,
          -- mark that restored file as the user's (`Lifecycle.tla` line 233).
          if ∃ prev k, w.focus = some prev ∧ prev ≠ d ∧ toEntry w prev = none ∧
              Originated (fromEntry w prev) k ∧ w.home prev = .Node k.object k.perm then
            ∃ prev k, w.focus = some prev ∧ prev ≠ d ∧ toEntry w prev = none ∧
              Originated (fromEntry w prev) k ∧ w.home prev = .Node k.object k.perm ∧
              w' = { w with
                mine := upd w.mine prev False
                owed := fun d' k' => w.owed d' k' ∧ ¬ (d' = prev ∧ k' = k)
                focus := some d }
          else
            w' = { w with focus := some d }
      | .Report d _ | .Revert d =>
          w' = { w with focus := some d }
      | .ForgetHooks | .Halt _ =>
          w' = { w with focus := none }
      | .Record d k =>
          w' = { w with
            kept := fun r => w.kept r ∨ r = ⟨d, k, w.current⟩
            focus := some d }
      | .Create d fill =>
          (w.home d = .Absent ∧
            match toEntry w d with
            | some _ =>
                w' = { w with
                  home := upd w.home d (fillLive fill)
                  mine := upd w.mine d True
                  focus := some d }
            | none =>
                match fill with
                | .Node obj perm =>
                    w' = { w with
                      home := upd w.home d (.Node obj perm)
                      mine := upd w.mine d False
                      owed := fun d' k => w.owed d' k ∧ ¬ (d' = d ∧ k = ⟨obj, perm⟩)
                      restoredExact := w.restoredExact ∧ Originated (fromEntry w d) ⟨obj, perm⟩
                      focus := some d }
                | .Link => False) ∨
          (w.home d ≠ .Absent ∧ ¬ w.mine d ∧ w' = { w with focus := some d })
      | .Exchange d fill =>
          (match toEntry w d with
            | some _ => TakeStep w w' d (fillLive fill) true none
            | none =>
                match fill with
                | .Node obj perm => TakeStep w w' d (.Node obj perm) false (some ⟨obj, perm⟩)
                | .Link => False) ∨
          (w.home d = .Absent ∧ ¬ w.mine d ∧ w' = { w with focus := some d })
      | .Withdraw d =>
          TakeStep w w' d .Absent true none ∨
          (w.home d = .Absent ∧ ¬ w.mine d ∧ w' = { w with focus := some d })
      | .Splice d .Upsert =>
          ∃ t, toEntry w d = some t ∧ t.mode = .Block ∧
          w' = { w with
            home := upd w.home d (.Span t.object)
            mine := upd w.mine d True
            focus := some d }
      | .Splice d .Remove =>
          w' = { w with
            home := upd w.home d .Absent
            mine := upd w.mine d True
            focus := some d }
      | .Discard d =>
          w' = { w with limbo := upd w.limbo d none, focus := some d }
      | .Keep d =>
          w' = { w with
            limbo := upd w.limbo d none
            kept := fun r => w.kept r ∨
              ∃ obj perm, w.limbo d = some (.Node obj perm) ∧ r = ⟨d, ⟨obj, perm⟩, w.current⟩
            focus := some d }
      | .Sync =>
          if ∃ prev k, w.focus = some prev ∧ toEntry w prev = none ∧
              Originated (fromEntry w prev) k ∧ w.home prev = .Node k.object k.perm then
            ∃ prev k, w.focus = some prev ∧ toEntry w prev = none ∧
              Originated (fromEntry w prev) k ∧ w.home prev = .Node k.object k.perm ∧
              w' = { w with
                mine := upd w.mine prev False
                disk := w.home
                diskMine := upd w.mine prev False
                owed := fun d' k' => w.owed d' k' ∧ ¬ (d' = prev ∧ k' = k)
                receipts := fun d => w.limbo d ≠ none ∨ w.aside d ≠ none
                synced := True
                focus := none }
          else
            w' = { w with
              disk := w.home
              diskMine := w.mine
              receipts := fun d => w.limbo d ≠ none ∨ w.aside d ≠ none
              synced := True
              focus := none }
      | .Announce =>
          w' = { w with
            reported := fun r => w.reported r ∨ w.kept r
            announced := True
            focus := none }
      | .ClearPending =>
          w.synced ∧ w.announced ∧
          w' = { w with
            pending := none
            onDiskPending := none
            slotted := fun _ => False
            focus := none }

/-- Adversary steps: concurrent user edits at any destination, durable or volatile. -/
def adversary (w w' : WorldState) : Prop :=
  ∃ (d : ids.DestId) (o : deploy.Live) (durable : Bool),
    w' = { w with
      home := upd w.home d o
      mine := upd w.mine d False
      disk := if durable then upd w.disk d o else w.disk
      diskMine := if durable then upd w.diskMine d False else w.diskMine
      quiet := False }

/-- The deployment world paired with `deployMachine`. -/
def deployWorld : Tauten.Machine.World Event Cmd WorldState where
  deliver := deliver
  interpret := interpret
  adversary := adversary

/-- Empty manifest at generation 0. -/
def emptyManifest (zero : ids.Digest) : deploy.Manifest :=
  { slots := alloc.vec.Vec.new deploy.Slot, rest := zero, vacant := true }

/-- Initial settled state before any generation is applied. -/
def Init (x : MachineState × WorldState) : Prop :=
  let (s, w) := x
  s = none ∧
  (∃ z, ∀ g, w.gens g = emptyManifest z) ∧
  w.highest = 0 ∧ w.staged = none ∧
  w.current = 0 ∧ w.pending = none ∧
  w.onDiskCurrent = 0 ∧ w.onDiskPending = none ∧
  (∀ g, ¬ w.pruned g) ∧
  (∀ r, ¬ w.kept r) ∧ (∀ r, ¬ w.reported r) ∧
  (∀ d, w.home d = .Absent) ∧ (∀ d, w.disk d = .Absent) ∧
  (∀ d, w.limbo d = none) ∧ (∀ d, w.aside d = none) ∧
  (∀ d, ¬ w.receipts d) ∧ (∀ d, ¬ w.slotted d) ∧
  (∀ d, w.mine d) ∧ (∀ d, w.diskMine d) ∧
  (∀ d k, ¬ w.owed d k) ∧
  w.restoredExact ∧ w.quiet ∧ ¬ w.synced ∧ ¬ w.announced ∧ w.focus = none

/-- Every reachable `(MachineState, WorldState)` configuration. -/
abbrev Reachable := Tauten.Machine.RSysReachable deployMachine deployWorld Init

end Gripsack.Model
