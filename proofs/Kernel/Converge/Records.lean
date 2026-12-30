import Extracted.GripsackKernel.Converge
import Extracted.GripsackKernel.Converge.Types
import Extracted.GripsackKernel.Deploy
import Extracted.GripsackKernel.Ids
import Kernel.Converge.Basic

/-!
# The converge machine: what it records (docs/spec/deploy.md)

`DEP-7`, second sentence: one call of `step` leaves no destination before
the record of what `to` dropped there, and gives up on none before the record
of what it forsakes.
-/

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Kernel.Converge

open Gripsack.Kernel.Deploy

/-- One result of a turn, as far as records go. The machine stays at the
destination or moves to the next one, and moves only when `to` dropped nothing
or its record is acknowledged; at the next one nothing counts as recorded. It
reports Unrestored only after the record, and a lost race only after the
record of what the turn forsakes. It cuts a block out only after that record
too: where `from` is a block that displaced a file and the user has a file
there again, what was displaced is not put back. A `Record` is of what the
turn forsakes, not yet recorded, and it is the only way into the phase that
waits for its acknowledgement. -/
def Careful (s : converge.Converge) (turn : converge.Turn)
    (r : converge.Converge × converge.Command) : Prop :=
  (r.1.next ≠ s.next → r.1.next.val = s.next.val + 1 ∧
    ∀ k, Dropped turn.from turn.to k → s.recorded = true) ∧
  (r.1.next ≠ s.next → r.1.phase = .Observing → r.1.recorded = false) ∧
  (∀ d, r.2 = .Report d .Unrestored → s.recorded = true) ∧
  (∀ d, r.2 = .Report d .Raced → s.recorded = true ∨ ∀ k, ¬ Forsaken turn k) ∧
  (∀ d, r.2 = .Splice d .Remove → s.recorded = true ∨ ∀ k, ¬ Forsaken turn k) ∧
  (∀ d k, r.2 = .Record d k → r.1.phase = .Recording ∧ s.recorded = false ∧ d = turn.dest ∧
    Forsaken turn k) ∧
  (r.1.phase = .Recording → ∃ k, r.2 = .Record turn.dest k)

set_option maxHeartbeats 4000000 in
/-- `DEP-7`: the machine leaves no destination before the record of what `to`
dropped there, and neither reports Unrestored or a lost race nor cuts a block
out before the record of what the turn forsakes. The record counts only once its `Record` is
acknowledged, and every `Record` is of what `from` displaced at the
destination the machine is at (`forsaken_displaced`). -/
theorem step_records_before_leaving (s : converge.Converge) (e : converge.Event) :
    converge.step s e ⦃ r =>
      (∀ turn, Current s = some turn → Careful s turn r) ∧
      (Current s = none → r.1.next = s.next ∧ (∀ d k, r.2 ≠ .Record d k) ∧
        ∀ d n, r.2 ≠ .Report d n) ∧
      (r.1.recorded = true → s.recorded = true ∨ (s.phase = .Recording ∧ e = .Stored)) ⦄ := by
  have owed_ : ∀ (turn : converge.Turn) (a : deploy.Action) (live : deploy.Live),
      converge.owed turn a live ⦃ r =>
      (∀ k, r = some k → Forsaken turn k) ∧
      (r = none → (∀ k, ¬ Dropped turn.from turn.to k) ∧
        ((∃ k, a = .Unrestored k) → ∀ k, ¬ Forsaken turn k) ∧
        ((∃ k, a = .Restore k) → Occupied turn live → ∀ k, ¬ Forsaken turn k)) ⦄ := by
    intro turn a live
    unfold converge.owed
    cases a <;> simp only <;> step* <;> simp_all [Forsaken]
  have leave_ : ∀ (s : converge.Converge) (turn : converge.Turn), converge.leave s turn ⦃ r =>
      Careful s turn r ∧ (r.1.recorded = true → s.recorded = true) ⦄ := by
    intro s turn
    unfold converge.leave converge.advance converge.enter
    step*
    all_goals (converge_forget; cases hrec : s.recorded <;> simp_all [Careful, Forsaken])
  have again_ : ∀ (s : converge.Converge) (turn : converge.Turn), converge.again s turn ⦃ r =>
      Careful s turn r ∧ (r.1.recorded = true → s.recorded = true) ⦄ := by
    intro s turn
    unfold converge.again
    step*
    all_goals (converge_forget; cases hrec : s.recorded <;> simp_all [Careful, Forsaken])
  have follow_ : ∀ (s : converge.Converge) (turn : converge.Turn) (t : converge.Then),
      converge.follow s turn t ⦃ r =>
      Careful s turn r ∧ (r.1.recorded = true → s.recorded = true) ⦄ := by
    intro s turn t
    converge_walk [converge.follow] using [Careful, Forsaken]
  have examine_ : ∀ (s : converge.Converge) (turn : converge.Turn) (out : deploy.Live) (t : converge.Then),
      converge.examine s turn out t ⦃ r =>
      Careful s turn r ∧ (r.1.recorded = true → s.recorded = true) ⦄ := by
    intro s turn out t
    converge_walk [converge.examine] using [Careful, Forsaken]
  have install_ : ∀ (s : converge.Converge) (d : ids.DestId) (t : deploy.Entry) (live : deploy.Live),
      converge.install s d t live ⦃ r =>
      r.1.next = s.next ∧ r.1.recorded = s.recorded ∧ r.1.phase ≠ .Recording ∧
      (∀ d n, r.2 ≠ .Report d n) ∧ (∀ d k, r.2 ≠ .Record d k) ∧
      ∀ d, r.2 ≠ .Splice d .Remove ⦄ := by
    intro s d t live
    converge_walk [converge.install, converge.put] using [Careful, Forsaken]
  have act_ : ∀ (s : converge.Converge) (turn : converge.Turn) (live : deploy.Live),
      converge.act s turn live ⦃ r =>
      Careful s turn r ∧ (r.1.recorded = true → s.recorded = true) ⦄ := by
    intro s turn live
    unfold converge.act converge.perform converge.put
    step*
    all_goals
      (converge_forget
       cases hrec : s.recorded <;>
         try first
           | (simp_all [Careful, Forsaken]; done)
           | (simp_all [Careful, Forsaken, Dropped]; done))
    -- What is left: Unrestored is to be reported and nothing is recorded. The
    -- turn then forsakes what `from` displaced, so a record was owed.
    have hnone : o3 = none := by assumption
    obtain ⟨k, hk⟩ : ∃ k, action = .Unrestored k := ⟨_, by assumption⟩
    obtain ⟨hto, e, hfrom, hdis⟩ := action_post1 k (Or.inr hk)
    have ho2 : o2 = none := by
      cases o3_post1 hnone with
      | inl h => rw [hrec] at h; cases h
      | inr h => exact h
    have hforsaken : Forsaken turn k :=
      Or.inr ⟨by rw [← o1_post]; exact hto, e, by rw [← o_post]; exact hfrom, hdis⟩
    exact absurd hforsaken ((o2_post1 ho2).2.1 k hk k)
  have observed_ : ∀ (s : converge.Converge) (turn : converge.Turn) (ev : converge.Event),
      converge.observed s turn ev ⦃ r =>
      Careful s turn r ∧ (r.1.recorded = true → s.recorded = true) ⦄ := by
    intro s turn ev
    converge_walk [converge.observed] using [Careful, Forsaken]
  have recorded_ : ∀ (s : converge.Converge) (turn : converge.Turn) (ev : converge.Event),
      converge.recorded s turn ev ⦃ r =>
      Careful s turn r ∧ (r.1.recorded = true → s.recorded = true ∨ ev = .Stored) ⦄ := by
    intro s turn ev
    converge_walk [converge.recorded] using [Careful, Forsaken]
  have created_ : ∀ (s : converge.Converge) (turn : converge.Turn) (ev : converge.Event),
      converge.created s turn ev ⦃ r =>
      Careful s turn r ∧ (r.1.recorded = true → s.recorded = true) ⦄ := by
    intro s turn ev
    converge_walk [converge.created] using [Careful, Forsaken]
  have took_ : ∀ (s : converge.Converge) (turn : converge.Turn) (ev : converge.Event),
      converge.took s turn ev ⦃ r =>
      Careful s turn r ∧ (r.1.recorded = true → s.recorded = true) ⦄ := by
    intro s turn ev
    converge_walk [converge.took] using [Careful, Forsaken]
  have spliced_ : ∀ (s : converge.Converge) (turn : converge.Turn) (ev : converge.Event),
      converge.spliced s turn ev ⦃ r =>
      Careful s turn r ∧ (r.1.recorded = true → s.recorded = true) ⦄ := by
    intro s turn ev
    converge_walk [converge.spliced] using [Careful, Forsaken]
  have reverted_ : ∀ (s : converge.Converge) (turn : converge.Turn) (wrote : deploy.Kept) (ev : converge.Event),
      converge.reverted s turn wrote ev ⦃ r =>
      Careful s turn r ∧ (r.1.recorded = true → s.recorded = true) ⦄ := by
    intro s turn wrote ev
    converge_walk [converge.reverted] using [Careful, Forsaken]
  have acknowledged_ : ∀ (s : converge.Converge) (turn : converge.Turn) (t : converge.Then) (ev : converge.Event),
      converge.acknowledged s turn t ev ⦃ r =>
      Careful s turn r ∧ (r.1.recorded = true → s.recorded = true) ⦄ := by
    intro s turn t ev
    converge_walk [converge.acknowledged] using [Careful, Forsaken]
  have kept_ : ∀ (s : converge.Converge) (turn : converge.Turn) (t : converge.Then) (ev : converge.Event),
      converge.kept s turn t ev ⦃ r =>
      Careful s turn r ∧ (r.1.recorded = true → s.recorded = true) ⦄ := by
    intro s turn t ev
    converge_walk [converge.kept] using [Careful, Forsaken]
  have finish_ : ∀ (s : converge.Converge) (ev : converge.Event), converge.ending.finish s ev ⦃ r =>
      r.1.next = s.next ∧ r.1.recorded = s.recorded ∧ r.1.phase ≠ .Recording ∧
      (∀ d n, r.2 ≠ .Report d n) ∧ (∀ d k, r.2 ≠ .Record d k) ∧
      ∀ d, r.2 ≠ .Splice d .Remove ⦄ := by
    intro s ev
    converge_walk [converge.ending.finish] using [Careful, Forsaken]
  have visit_ : ∀ (s : converge.Converge) (turn : converge.Turn) (ev : converge.Event),
      converge.visit s turn ev ⦃ r =>
      Careful s turn r ∧
        (r.1.recorded = true → s.recorded = true ∨ (s.phase = .Recording ∧ ev = .Stored)) ⦄ := by
    intro s turn ev
    converge_walk [converge.visit] using [Careful, Forsaken]
  unfold converge.step
  step as ⟨ o, ho ⟩
  cases o with
  | some en =>
    simp only
    step as ⟨ r, hr ⟩
    simp_all [Careful]
  | none =>
    simp only
    step as ⟨ b, hb ⟩
    split_ifs with hfail hlt
    · step as ⟨ r, hr ⟩
      simp_all [Careful]
    · have hlt' : s.next.val < s.work.val.length := by scalar_tac
      step as ⟨ turn, hturn ⟩
      have hcur : Current s = some turn := by
        unfold Current
        rw [List.getElem?_eq_getElem hlt', hturn]
      step with visit_ as ⟨ r, hc, hrec ⟩
      refine ⟨fun turn' h' => ?_, fun h' => ?_, hrec⟩
      · rw [hcur] at h'
        cases h'
        exact hc
      · rw [hcur] at h'
        cases h'
    · have hnone : Current s = none := by
        unfold Current
        rw [List.getElem?_eq_none_iff]
        scalar_tac
      step with finish_ as ⟨ r, hr ⟩
      simp_all

end Gripsack.Kernel.Converge
