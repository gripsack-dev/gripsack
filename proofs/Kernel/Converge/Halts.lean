import Extracted.GripsackKernel.Converge
import Extracted.GripsackKernel.Converge.Types
import Extracted.GripsackKernel.Deploy
import Extracted.GripsackKernel.Ids
import Kernel.Converge.Basic

/-!
# The converge machine: every run halts (docs/spec/deploy.md, DEP-51)

From `start`, every run halts within `39 · n + 4` events for a work list of `n`
destinations, whatever the events are (`run_halts`). A destination is observed
again after `Exists`, `Missing` or a temporary at most `RETRIES` (three) times,
and its record is written at most once, so its turn is bounded; past the last
destination come at most `Sync`, `ForgetHooks`, `Announce` and `ClearPending`.

`Fuel` is the bound: `step_fuel` shows that each call of `step` on a machine
that has not halted lowers it, and that a halted machine stays halted. The
in-turn part, `InTurn`, counts the destinations still to come (39 each), the
observations still allowed at this one (8 each: three retries and the record)
and the depth of the phase within one observation.

`step_visits_each` keeps the work list, and moves to a destination only from
the one before it, with `Observe` of it as its first command: a destination is
never skipped.
-/

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Kernel.Converge

open Gripsack.Kernel.Deploy

/-! ## The bound -/

/-- What follows an acknowledgement adds one step when it is another observation. -/
def Then.depth : converge.Then → Nat
  | .Next => 0
  | .Again => 1

/-- The most steps a phase takes before the destination is observed again or left. -/
def Depth (s : converge.Converge) : Nat :=
  match s.phase with
  | .Observing => 7
  | .Recording => if s.recorded then 8 else 1
  | .Creating => 3
  | .Taking => 4
  | .Splicing => 6
  | .Reverting _ => 5
  | .Discarding t => 2 + Then.depth t
  | .Keeping t => 3 + Then.depth t
  | .Reporting t => 2 + Then.depth t
  | .Syncing => 0
  | .Forgetting => 0
  | .Announcing => 0
  | .Clearing => 0
  | .Halted _ => 0

/-- The observations of this destination still allowed: the retries left, and
one more while the record is not written. -/
def Rounds (s : converge.Converge) : Nat :=
  (3 - min s.retries.val 3) + (if s.recorded then 0 else 1)

/-- The bound within a turn, for a phase of depth `d`. -/
def InTurn (s : converge.Converge) (d : Nat) : Nat :=
  (s.work.val.length - s.next.val - 1) * 39 + 8 * Rounds s + d + 4

/-- How many more steps the machine can take before it halts. -/
def Fuel (s : converge.Converge) : Nat :=
  match s.phase with
  | .Halted _ => 0
  | .Syncing => 4
  | .Forgetting => 3
  | .Announcing => 2
  | .Clearing => 1
  | .Observing | .Recording | .Creating | .Taking | .Splicing | .Reverting _
  | .Discarding _ | .Keeping _ | .Reporting _ =>
    if s.next.val < s.work.val.length then InTurn s (Depth s) else 1

theorem fuel_zero (s : converge.Converge) : Fuel s = 0 ↔ ∃ en, s.phase = .Halted en := by
  constructor
  · intro hz
    unfold Fuel at hz
    cases h : s.phase with
    | Halted en => exact ⟨en, rfl⟩
    | _ =>
      rw [h] at hz
      simp only at hz
      first
        | omega
        | (split_ifs at hz; simp [InTurn] at hz)
  · rintro ⟨en, h⟩
    unfold Fuel
    rw [h]

set_option hygiene false in
/-- `converge_walk`, closing what is left of each path by arithmetic over the bound. -/
local macro "fuel_walk" "[" fs:ident,* "]" : tactic =>
  `(tactic|
    (unfold $fs*
     step*
     all_goals
       (converge_forget
        simp_all [Fuel, InTurn, Rounds, Depth, Then.depth]
        try (first | omega | (split_ifs <;> omega)))))

/-- `enter` keeps the work list and the turn, and starts the turn with the
whole of its bound. -/
theorem enter_fuel (s : converge.Converge) :
    converge.enter s ⦃ r => r.1.work = s.work ∧ r.1.next = s.next ∧
      Fuel r.1 ≤ (s.work.val.length - s.next.val) * 39 + 4 ⦄ := by
  unfold converge.enter
  step*
  all_goals simp_all [Fuel, InTurn, Rounds, Depth]
  all_goals (split_ifs <;> omega)

set_option maxHeartbeats 4000000 in
/-- Every call of `step` on a machine that has not halted lowers `Fuel`; a
halted machine stays halted. -/
theorem step_fuel (s : converge.Converge) (e : converge.Event) :
    converge.step s e ⦃ r => Fuel r.1 < Fuel s ∨ (Fuel s = 0 ∧ Fuel r.1 = 0) ⦄ := by
  have advance_ : ∀ (s : converge.Converge), s.next.val < s.work.val.length →
      converge.advance s ⦃ r => Fuel r.1 ≤ (s.work.val.length - s.next.val - 1) * 39 + 4 ⦄ := by
    intro s hn
    have enter_ := enter_fuel
    unfold converge.advance
    step*
    all_goals
      (converge_forget
       simp_all [Fuel]
       try omega)
  have leave_ : ∀ (s : converge.Converge) (turn : converge.Turn), s.next.val < s.work.val.length →
      converge.leave s turn ⦃ r => Fuel r.1 ≤ InTurn s 1 ⦄ := by
    intro s turn hn
    fuel_walk [converge.leave]
  have again_ : ∀ (s : converge.Converge) (turn : converge.Turn), s.next.val < s.work.val.length →
      converge.again s turn ⦃ r => Fuel r.1 ≤ InTurn s 2 ⦄ := by
    intro s turn hn
    fuel_walk [converge.again, converge.RETRIES]
  have follow_ : ∀ (s : converge.Converge) (turn : converge.Turn) (t : converge.Then),
      s.next.val < s.work.val.length →
      converge.follow s turn t ⦃ r => Fuel r.1 ≤ InTurn s (1 + Then.depth t) ⦄ := by
    intro s turn t hn
    fuel_walk [converge.follow]
  have examine_ : ∀ (s : converge.Converge) (turn : converge.Turn) (out : deploy.Live)
      (t : converge.Then), s.next.val < s.work.val.length →
      converge.examine s turn out t ⦃ r => Fuel r.1 ≤ InTurn s (3 + Then.depth t) ⦄ := by
    intro s turn out t hn
    fuel_walk [converge.examine]
  have install_ : ∀ (s : converge.Converge) (d : ids.DestId) (t : deploy.Entry) (live : deploy.Live),
      s.next.val < s.work.val.length →
      converge.install s d t live ⦃ r => Fuel r.1 ≤ InTurn s 6 ⦄ := by
    intro s d t live hn
    fuel_walk [converge.install, converge.put]
  have act_ : ∀ (s : converge.Converge) (turn : converge.Turn) (live : deploy.Live),
      s.next.val < s.work.val.length →
      converge.act s turn live ⦃ r => Fuel r.1 ≤ InTurn s 6 ⦄ := by
    intro s turn live hn
    fuel_walk [converge.act, converge.perform, converge.put]
  have observed_ : ∀ (s : converge.Converge) (turn : converge.Turn) (ev : converge.Event),
      s.next.val < s.work.val.length →
      converge.observed s turn ev ⦃ r => Fuel r.1 < InTurn s 7 ⦄ := by
    intro s turn ev hn
    fuel_walk [converge.observed]
  have recorded_ : ∀ (s : converge.Converge) (turn : converge.Turn) (ev : converge.Event),
      s.next.val < s.work.val.length →
      converge.recorded s turn ev ⦃ r => Fuel r.1 < InTurn s (if s.recorded then 8 else 1) ⦄ := by
    intro s turn ev hn
    cases hrec : s.recorded <;> fuel_walk [converge.recorded]
  have created_ : ∀ (s : converge.Converge) (turn : converge.Turn) (ev : converge.Event),
      s.next.val < s.work.val.length →
      converge.created s turn ev ⦃ r => Fuel r.1 < InTurn s 3 ⦄ := by
    intro s turn ev hn
    fuel_walk [converge.created]
  have took_ : ∀ (s : converge.Converge) (turn : converge.Turn) (ev : converge.Event),
      s.next.val < s.work.val.length →
      converge.took s turn ev ⦃ r => Fuel r.1 < InTurn s 4 ⦄ := by
    intro s turn ev hn
    fuel_walk [converge.took]
  have spliced_ : ∀ (s : converge.Converge) (turn : converge.Turn) (ev : converge.Event),
      s.next.val < s.work.val.length →
      converge.spliced s turn ev ⦃ r => Fuel r.1 < InTurn s 6 ⦄ := by
    intro s turn ev hn
    fuel_walk [converge.spliced]
  have reverted_ : ∀ (s : converge.Converge) (turn : converge.Turn) (wrote : deploy.Kept)
      (ev : converge.Event), s.next.val < s.work.val.length →
      converge.reverted s turn wrote ev ⦃ r => Fuel r.1 < InTurn s 5 ⦄ := by
    intro s turn wrote ev hn
    fuel_walk [converge.reverted]
  have acknowledged_ : ∀ (s : converge.Converge) (turn : converge.Turn) (t : converge.Then)
      (ev : converge.Event), s.next.val < s.work.val.length →
      converge.acknowledged s turn t ev ⦃ r => Fuel r.1 < InTurn s (2 + Then.depth t) ⦄ := by
    intro s turn t ev hn
    fuel_walk [converge.acknowledged]
  have kept_ : ∀ (s : converge.Converge) (turn : converge.Turn) (t : converge.Then)
      (ev : converge.Event), s.next.val < s.work.val.length →
      converge.kept s turn t ev ⦃ r => Fuel r.1 < InTurn s (3 + Then.depth t) ⦄ := by
    intro s turn t ev hn
    fuel_walk [converge.kept]
  have finish_ : ∀ (s : converge.Converge) (ev : converge.Event),
      converge.ending.finish s ev ⦃ r => (∀ en, s.phase ≠ .Halted en) → Fuel r.1 < Fuel s ⦄ := by
    intro s ev
    unfold converge.ending.finish
    step*
    all_goals
      (converge_forget
       try intro hh
       simp_all [Fuel, InTurn, Rounds, Depth, Then.depth]
       try (first | omega | (split_ifs <;> omega)))
  have visit_ : ∀ (s : converge.Converge) (turn : converge.Turn) (ev : converge.Event),
      s.next.val < s.work.val.length →
      converge.visit s turn ev ⦃ r => (∀ en, s.phase ≠ .Halted en) → Fuel r.1 < Fuel s ⦄ := by
    intro s turn ev hn
    unfold converge.visit
    step*
    all_goals
      (converge_forget
       try intro hh
       simp_all [Fuel, InTurn, Rounds, Depth, Then.depth]
       try (first | omega | (split_ifs <;> omega)))
  unfold converge.step
  step as ⟨ o, ho ⟩
  cases o with
  | some en =>
    simp only
    step as ⟨ r, hr ⟩
    have hs : s.phase = .Halted en := (ho en).mp rfl
    right
    simp_all [Fuel]
  | none =>
    have hh : ∀ en, s.phase ≠ .Halted en := fun en h => by simpa using (ho en).mpr h
    have hpos : 0 < Fuel s := by
      rcases Nat.eq_zero_or_pos (Fuel s) with h | h
      · obtain ⟨en, hen⟩ := (fuel_zero s).mp h
        exact absurd hen (hh en)
      · exact h
    simp only
    step as ⟨ b, hb ⟩
    split_ifs with hfail hlt
    · step as ⟨ r, hr ⟩
      left
      simp_all [Fuel]
    · have hlt' : s.next.val < s.work.val.length := by scalar_tac
      step as ⟨ turn, hturn ⟩
      step with visit_ as ⟨ r, hr ⟩
      exact Or.inl (hr hh)
    · step with finish_ as ⟨ r, hr ⟩
      exact Or.inl (hr hh)

/-! ## Runs -/

/-- The machine after it is given `es`, one event at a time. -/
def Run (s : converge.Converge) : List converge.Event → Result converge.Converge
  | [] => ok s
  | e :: es => do
    let r ← converge.step s e
    Run r.1 es

/-- A machine with no more fuel than events halts, whatever the events are. -/
theorem run_fuel (s : converge.Converge) (es : List converge.Event) (h : Fuel s ≤ es.length) :
    Run s es ⦃ r => ∃ en, r.phase = .Halted en ⦄ := by
  induction es generalizing s with
  | nil =>
    simp only [Run, WP.spec_ok]
    exact (fuel_zero s).mp (by simp at h; omega)
  | cons e es ih =>
    simp only [Run]
    apply WP.spec_bind (step_fuel s e)
    rintro r (hr | ⟨-, hr⟩)
    · exact ih r.1 (by simp at h; omega)
    · exact ih r.1 (by omega)

/-- `DEP-27`: every run of the machine halts. `start` over any two manifests
gives a machine with a work list of `n` destinations, and any `39 · n + 4`
events or more leave it halted: each destination is observed again at most
`RETRIES` (three) times after `Exists`, `Missing` or a temporary, and has its
record written at most once, whatever the events are. -/
theorem run_halts (f t : deploy.Manifest) (r : converge.Converge × converge.Command)
    (h : converge.start f t = ok r) (es : List converge.Event)
    (hes : 39 * r.1.work.val.length + 4 ≤ es.length) :
    Run r.1 es ⦃ s => ∃ en, s.phase = .Halted en ⦄ := by
  apply run_fuel
  unfold converge.start at h
  cases hv : converge.list.turns f t with
  | ret v =>
    simp only [hv, deploy.Manifest.is_vacant, bind_ok] at h
    obtain ⟨r', hr', hw, -, hf⟩ := spec_exists_ok (enter_fuel
      { work := v, next := 0#usize, retries := 0#u8, recorded := false, forget := f.vacant,
        phase := .Observing })
    rw [hr', Result.ok.injEq] at h
    subst h
    simp only at hw hf
    rw [hw] at hes
    simp at hf
    omega
  | _ => simp [hv] at h

/-! ## Every destination -/

/-- The machine stays at its destination, or moves to the next one and
observes it first. -/
def Visits (s : converge.Converge) (r : converge.Converge × converge.Command) : Prop :=
  r.1.work = s.work ∧
    (r.1.next = s.next ∨
      (r.1.next.val = s.next.val + 1 ∧ ∀ t, Current r.1 = some t → r.2 = .Observe t.dest))

set_option hygiene false in
/-- `converge_walk` for `Visits`. -/
local macro "visit_walk" "[" fs:ident,* "]" : tactic =>
  `(tactic|
    (unfold $fs*
     step*
     all_goals
       (converge_forget
        simp_all [Visits, Current])))

set_option maxHeartbeats 4000000 in
/-- `DEP-28`: one call of `step` keeps the work list and either stays at the
destination it is at or moves to the next one, whose first command is its
`Observe`. A run therefore observes every destination of the work list, in
order, before it can reach `Sync` (`step_clears_after_sync`). -/
theorem step_visits_each (s : converge.Converge) (e : converge.Event) :
    converge.step s e ⦃ r => Visits s r ⦄ := by
  have enter_ : ∀ (s : converge.Converge), converge.enter s ⦃ r =>
      r.1.work = s.work ∧ r.1.next = s.next ∧ ∀ t, Current r.1 = some t → r.2 = .Observe t.dest ⦄ := by
    intro s
    unfold converge.enter
    step*
    all_goals simp_all [Current]
    all_goals
      (intro t ht
       have hl : s.next.val < s.work.val.length := by scalar_tac
       rw [List.getElem?_eq_getElem hl] at ht
       simp only [Option.some.injEq] at ht
       rw [ht])
  have advance_ : ∀ (s : converge.Converge), converge.advance s ⦃ r => Visits s r ⦄ := by
    intro s
    unfold converge.advance
    step*
    all_goals simp_all [Visits]
  have leave_ : ∀ (s : converge.Converge) (turn : converge.Turn),
      converge.leave s turn ⦃ r => Visits s r ⦄ := by
    intro s turn
    visit_walk [converge.leave]
  have again_ : ∀ (s : converge.Converge) (turn : converge.Turn),
      converge.again s turn ⦃ r => Visits s r ⦄ := by
    intro s turn
    visit_walk [converge.again]
  have follow_ : ∀ (s : converge.Converge) (turn : converge.Turn) (t : converge.Then),
      converge.follow s turn t ⦃ r => Visits s r ⦄ := by
    intro s turn t
    visit_walk [converge.follow]
  have examine_ : ∀ (s : converge.Converge) (turn : converge.Turn) (out : deploy.Live)
      (t : converge.Then), converge.examine s turn out t ⦃ r => Visits s r ⦄ := by
    intro s turn out t
    visit_walk [converge.examine]
  have install_ : ∀ (s : converge.Converge) (d : ids.DestId) (t : deploy.Entry) (live : deploy.Live),
      converge.install s d t live ⦃ r => Visits s r ⦄ := by
    intro s d t live
    visit_walk [converge.install, converge.put]
  have act_ : ∀ (s : converge.Converge) (turn : converge.Turn) (live : deploy.Live),
      converge.act s turn live ⦃ r => Visits s r ⦄ := by
    intro s turn live
    visit_walk [converge.act, converge.perform, converge.put]
  have observed_ : ∀ (s : converge.Converge) (turn : converge.Turn) (ev : converge.Event),
      converge.observed s turn ev ⦃ r => Visits s r ⦄ := by
    intro s turn ev
    visit_walk [converge.observed]
  have recorded_ : ∀ (s : converge.Converge) (turn : converge.Turn) (ev : converge.Event),
      converge.recorded s turn ev ⦃ r => Visits s r ⦄ := by
    intro s turn ev
    visit_walk [converge.recorded]
  have created_ : ∀ (s : converge.Converge) (turn : converge.Turn) (ev : converge.Event),
      converge.created s turn ev ⦃ r => Visits s r ⦄ := by
    intro s turn ev
    visit_walk [converge.created]
  have took_ : ∀ (s : converge.Converge) (turn : converge.Turn) (ev : converge.Event),
      converge.took s turn ev ⦃ r => Visits s r ⦄ := by
    intro s turn ev
    visit_walk [converge.took]
  have spliced_ : ∀ (s : converge.Converge) (turn : converge.Turn) (ev : converge.Event),
      converge.spliced s turn ev ⦃ r => Visits s r ⦄ := by
    intro s turn ev
    visit_walk [converge.spliced]
  have reverted_ : ∀ (s : converge.Converge) (turn : converge.Turn) (wrote : deploy.Kept)
      (ev : converge.Event), converge.reverted s turn wrote ev ⦃ r => Visits s r ⦄ := by
    intro s turn wrote ev
    visit_walk [converge.reverted]
  have acknowledged_ : ∀ (s : converge.Converge) (turn : converge.Turn) (t : converge.Then)
      (ev : converge.Event), converge.acknowledged s turn t ev ⦃ r => Visits s r ⦄ := by
    intro s turn t ev
    visit_walk [converge.acknowledged]
  have kept_ : ∀ (s : converge.Converge) (turn : converge.Turn) (t : converge.Then)
      (ev : converge.Event), converge.kept s turn t ev ⦃ r => Visits s r ⦄ := by
    intro s turn t ev
    visit_walk [converge.kept]
  have finish_ : ∀ (s : converge.Converge) (ev : converge.Event),
      converge.ending.finish s ev ⦃ r => Visits s r ⦄ := by
    intro s ev
    visit_walk [converge.ending.finish]
  have visit_ : ∀ (s : converge.Converge) (turn : converge.Turn) (ev : converge.Event),
      converge.visit s turn ev ⦃ r => Visits s r ⦄ := by
    intro s turn ev
    visit_walk [converge.visit]
  unfold converge.step
  step*
  all_goals simp_all [Visits]

end Gripsack.Kernel.Converge
