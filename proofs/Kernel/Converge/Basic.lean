import Extracted.GripsackKernel.Converge
import Extracted.GripsackKernel.Converge.Types
import Extracted.GripsackKernel.Deploy
import Extracted.GripsackKernel.Ids
import Kernel.Ids
import Kernel.Deploy

/-!
# The converge machine: its parts (docs/spec/deploy.md)

Specifications of the functions of `gripsack_kernel::converge` that build a
result and decide nothing, and the tactic the theorems about `step` share.
-/

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Kernel.Converge

open Gripsack.Kernel.Deploy

set_option hygiene false in
/-- Drop the facts about the machine's functions that a theorem has collected:
what is left of a path is closed from the facts about that path alone. -/
macro "converge_forget" : tactic =>
  `(tactic|
    (try clear visit_
     try clear finish_
     try clear kept_
     try clear acknowledged_
     try clear reverted_
     try clear spliced_
     try clear took_
     try clear created_
     try clear recorded_
     try clear observed_
     try clear act_
     try clear install_
     try clear examine_
     try clear follow_
     try clear again_
     try clear leave_
     try clear owed_))

/-- Unfold functions of the machine, walk every path through them with the
specifications in scope, and close what is left of each by simplification. A
theorem about `step` proves what it needs of every function this way, so a
change to a function is rejected by the theorem whose statement it breaks. -/
macro "converge_walk" "[" fs:ident,* "]" : tactic =>
  `(tactic| (unfold $fs*; step*; all_goals (converge_forget; simp_all)))

/-- `converge_walk` with definitions for the simplifier to unfold in what is left. -/
macro "converge_walk" "[" fs:ident,* "]" "using" "[" ls:Lean.Parser.Tactic.simpLemma,* "]" :
    tactic =>
  `(tactic|
    (unfold $fs*
     step*
     all_goals
       (converge_forget
        simp_all +contextual [$ls,*])))

/-! ## The functions that only build a result -/

@[step]
theorem asked_spec (e : Option deploy.Entry) : converge.asked e ⦃ r => r = e ⦄ := by
  unfold converge.asked
  cases e <;> simp

@[step]
theorem held_spec (e : Option deploy.Entry) : converge.held e ⦃ r => r = e ⦄ := by
  unfold converge.held
  cases e <;> simp

@[step]
theorem set_spec (s : converge.Converge) (p : converge.Phase) :
    converge.set s p ⦃ r => r = { s with phase := p } ⦄ := by
  unfold converge.set
  simp

@[step]
theorem halt_spec (s : converge.Converge) (e : converge.End) :
    converge.halt s e ⦃ r => r = ({ s with phase := .Halted e }, .Halt e) ⦄ := by
  converge_walk [converge.halt]

@[step]
theorem record_spec (s : converge.Converge) (d : ids.DestId) (k : deploy.Kept) :
    converge.record s d k ⦃ r => r = ({ s with phase := .Recording }, .Record d k) ⦄ := by
  converge_walk [converge.record]

@[step]
theorem report_spec (s : converge.Converge) (d : ids.DestId) (n : converge.Note)
    (t : converge.Then) :
    converge.report s d n t ⦃ r => r = ({ s with phase := .Reporting t }, .Report d n) ⦄ := by
  converge_walk [converge.report]

@[step]
theorem splice_spec (s : converge.Converge) (d : ids.DestId) (c : converge.Cut) :
    converge.splice s d c ⦃ r => r = ({ s with phase := .Splicing }, .Splice d c) ⦄ := by
  converge_walk [converge.splice]

/-- The turn the machine is at, if the list is not finished. -/
def Current (s : converge.Converge) : Option converge.Turn := s.work.val[s.next.val]?

@[step]
theorem ended_spec (s : converge.Converge) :
    converge.ended s ⦃ r => ∀ e, r = some e ↔ s.phase = .Halted e ⦄ := by
  unfold converge.ended
  cases s.phase <;> simp

@[step]
theorem failed_spec (e : converge.Event) :
    converge.failed e ⦃ b => b = true ↔ e = .Failed ⦄ := by
  unfold converge.failed
  cases e <;> simp

@[step]
theorem done_spec (e : converge.Event) : converge.ending.done e ⦃ b => b = true ↔ e = .Done ⦄ := by
  unfold converge.ending.done
  cases e <;> simp

@[step]
theorem synced_spec (e : converge.Event) : converge.ending.synced e ⦃ b => b = true ↔ e = .Synced ⦄ := by
  unfold converge.ending.synced
  cases e <;> simp

/-- `written` returns, and what it returns has the entry's two bits. -/
@[step]
theorem written_spec (e : deploy.Entry) (standing : Option U16) :
    deploy.written e standing ⦃ r =>
      deploy.written e standing = ok r ∧ (Private r ↔ e.private = true) ⦄ := by
  obtain ⟨r, hr, _, hp, _⟩ := spec_exists_ok (written_is_the_entry e standing)
  rw [hr]
  exact (WP.spec_ok _).mpr ⟨rfl, hp⟩

/-- `decide` returns. A Restore or an Unrestored names what `from` displaced,
at a destination `to` does not have; a Remove is of an entry that displaced
nothing, at a destination `to` does not have. -/
@[step]
theorem decide_spec (f t : Option deploy.Entry) (l : deploy.Live) :
    deploy.decide f t l ⦃ a =>
      deploy.decide f t l = ok a ∧
      (∀ k, a = .Restore k ∨ a = .Unrestored k →
        t = none ∧ ∃ e, f = some e ∧ e.displaced = some k) ∧
      (a = .Remove → t = none ∧ ∀ e k, f = some e → e.displaced ≠ some k) ⦄ := by
  have h : deploy.decide f t l ⦃ a =>
      (∀ k, a = .Restore k ∨ a = .Unrestored k →
        t = none ∧ ∃ e, f = some e ∧ e.displaced = some k) ∧
      (a = .Remove → t = none ∧ ∀ e k, f = some e → e.displaced ≠ some k) ⦄ := by
    unfold deploy.decide
    cases t with
    | none =>
      cases f with
      | none => simp
      | some old =>
        simp only
        cases hk : old.displaced <;> simp only <;> step*
        simp_all
        intro e k he
        subst he
        simp [hk]
    | some e =>
      simp only
      step*
  obtain ⟨a, ha, hp⟩ := spec_exists_ok h
  rw [ha]
  exact (WP.spec_ok _).mpr ⟨rfl, hp⟩

@[step]
theorem switch_action_spec (f t : Option deploy.Entry) (l : deploy.Live) :
    deploy.switch_action f t l ⦃ a =>
      deploy.switch_action f t l = ok a ∧
      (∀ k, a = .Restore k ∨ a = .Unrestored k →
        t = none ∧ ∃ e, f = some e ∧ e.displaced = some k) ∧
      (a = .Remove → t = none ∧ ∀ e k, f = some e → e.displaced ≠ some k) ∧
      ((∃ e, t = some e ∧ e.admitting = true ∧ Taken e l) → a = .Displace) ∧
      (¬ (∃ e, t = some e ∧ e.admitting = true ∧ Taken e l) → deploy.decide f t l = ok a) ⦄ := by
  have h : deploy.switch_action f t l ⦃ a =>
      (∀ k, a = .Restore k ∨ a = .Unrestored k →
        t = none ∧ ∃ e, f = some e ∧ e.displaced = some k) ∧
      (a = .Remove → t = none ∧ ∀ e k, f = some e → e.displaced ≠ some k) ∧
      ((∃ e, t = some e ∧ e.admitting = true ∧ Taken e l) → a = .Displace) ∧
      (¬ (∃ e, t = some e ∧ e.admitting = true ∧ Taken e l) → deploy.decide f t l = ok a) ⦄ := by
    unfold deploy.switch_action
    cases t with
    | none => step* <;> simp_all
    | some e => cases h : e.admitting <;> simp [h] <;> step* <;> simp_all
  obtain ⟨a, ha, hp⟩ := spec_exists_ok h
  rw [ha]
  exact (WP.spec_ok _).mpr ⟨rfl, hp⟩

/-- The permission bits of the file that stands at the destination. -/
def Standing : deploy.Live → Option U16
  | .Node _ p => some p
  | .Absent => none
  | .Stable => none
  | .Span _ => none
  | .Other => none

@[step]
theorem standing_spec (l : deploy.Live) : converge.standing l ⦃ r => r = Standing l ⦄ := by
  unfold converge.standing
  cases l <;> simp [Standing]

/-- A file stands where `from` is a block: the file is the user's. -/
def Occupied (turn : converge.Turn) (l : deploy.Live) : Prop := IsBlock turn.from ∧ l ≠ .Absent

@[step]
theorem occupied_spec (turn : converge.Turn) (l : deploy.Live) :
    converge.occupied turn l ⦃ b => b = true ↔ Occupied turn l ⦄ := by
  unfold converge.occupied Occupied IsBlock
  cases turn.from with
  | none => simp
  | some f =>
    simp only [Option.some.injEq, exists_eq_left']
    cases hm : f.mode <;> simp only [reduceCtorEq, false_and, WP.spec_ok, Bool.false_eq_true]
    step as ⟨ b, hb ⟩
    cases l <;> simp_all

/-- What is still owed a record is what is owed, until the turn has its record. -/
@[step]
theorem outstanding_spec (s : converge.Converge) (o : Option deploy.Kept) :
    converge.outstanding s o ⦃ r =>
      (∀ k, r = some k → s.recorded = false ∧ o = some k) ∧
      (r = none → s.recorded = true ∨ o = none) ⦄ := by
  unfold converge.outstanding
  split_ifs <;> simp_all

/-- What a turn forsakes when it gives up: what `to` dropped, or what `from`
displaced at a destination `to` does not have. -/
def Forsaken (turn : converge.Turn) (k : deploy.Kept) : Prop :=
  Dropped turn.from turn.to k ∨ (turn.to = none ∧ ∃ f, turn.from = some f ∧ f.displaced = some k)

theorem forsaken_iff (turn : converge.Turn) :
    converge.forsaken turn ⦃ r => ∀ k, r = some k ↔ Forsaken turn k ⦄ := by
  unfold converge.forsaken Forsaken
  cases ht : turn.to with
  | none =>
    cases hf : turn.from with
    | none => simp [Dropped]
    | some f => simp [Dropped]
  | some t =>
    simp only
    step as ⟨ o, ho ⟩
    step as ⟨ o1, ho1 ⟩
    step with dropped_iff as ⟨ r, hr ⟩
    simp_all

/-- `forsaken` returns what the turn forsakes, and nothing exactly when it
forsakes nothing. -/
@[step]
theorem forsaken_spec (turn : converge.Turn) :
    converge.forsaken turn ⦃ r =>
      (∀ k, r = some k → Forsaken turn k) ∧ (r = none → ∀ k, ¬ Forsaken turn k) ⦄ := by
  refine WP.spec_mono (forsaken_iff turn) ?_
  intro r h
  exact ⟨fun k hk => (h k).mp hk, fun hn k hd => by simpa [hn] using (h k).mpr hd⟩

/-- What is forsaken is what `from` displaced. -/
theorem forsaken_displaced {turn : converge.Turn} {k : deploy.Kept} (h : Forsaken turn k) :
    ∃ f, turn.from = some f ∧ f.displaced = some k := by
  rcases h with ⟨x, y, hx, hk, -, -⟩ | ⟨-, h⟩
  · exact ⟨x, hx, hk⟩
  · exact h

/-- What an action owes a record is forsaken by the turn. -/
@[step]
theorem owed_spec (turn : converge.Turn) (a : deploy.Action) (l : deploy.Live) :
    converge.owed turn a l ⦃ r => ∀ k, r = some k → Forsaken turn k ⦄ := by
  unfold converge.owed
  cases a <;> simp only <;> step* <;> simp_all [Forsaken]

end Gripsack.Kernel.Converge
