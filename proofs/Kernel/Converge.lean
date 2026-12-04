import Extracted.GripsackKernel
import Kernel.Ids
import Kernel.Deploy

/-!
# The converge machine (docs/spec/deploy.md)

Theorems over the Aeneas translation of `gripsack_kernel::converge`. Each is
about one call of `step`: what the command it returns implies about the state
and the event it was given.
-/

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Kernel.Converge

open Gripsack.Kernel.Deploy

set_option hygiene false in
/-- Drop the facts about the machine's functions that a theorem has collected:
what is left of a path is closed from the facts about that path alone. -/
local macro "forget_functions" : tactic =>
  `(tactic| (try clear visit_; try clear finish_; try clear kept_; try clear acknowledged_; try clear reverted_; try clear spliced_; try clear took_; try clear created_; try clear recorded_; try clear observed_; try clear act_; try clear install_; try clear examine_; try clear follow_; try clear again_; try clear leave_; try clear owed_))

/-- Unfold functions of the machine, walk every path through them with the
specifications in scope, and close what is left by simplification. -/
local macro "walk" "[" fs:ident,* "]" : tactic =>
  `(tactic| (unfold $fs*; step*; all_goals (forget_functions; simp_all)))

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
  walk [converge.halt]

@[step]
theorem record_spec (s : converge.Converge) (d : ids.DestId) (k : deploy.Kept) :
    converge.record s d k ⦃ r => r = ({ s with phase := .Recording }, .Record d k) ⦄ := by
  walk [converge.record]

@[step]
theorem report_spec (s : converge.Converge) (d : ids.DestId) (n : converge.Note)
    (t : converge.Then) :
    converge.report s d n t ⦃ r => r = ({ s with phase := .Reporting t }, .Report d n) ⦄ := by
  walk [converge.report]

@[step]
theorem splice_spec (s : converge.Converge) (d : ids.DestId) (c : converge.Cut) :
    converge.splice s d c ⦃ r => r = ({ s with phase := .Splicing }, .Splice d c) ⦄ := by
  walk [converge.splice]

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
theorem done_spec (e : converge.Event) : converge.done e ⦃ b => b = true ↔ e = .Done ⦄ := by
  unfold converge.done
  cases e <;> simp

@[step]
theorem synced_spec (e : converge.Event) : converge.synced e ⦃ b => b = true ↔ e = .Synced ⦄ := by
  unfold converge.synced
  cases e <;> simp

/-- `written` returns, and what it returns has the entry's two bits. -/
@[step]
theorem written_spec (e : deploy.Entry) (standing : Option U16) :
    deploy.written e standing ⦃ r =>
      deploy.written e standing = ok r ∧ (Private r ↔ e.private = true) ⦄ := by
  obtain ⟨r, hr, _, hp, _⟩ := spec_exists_ok (written_is_the_entry e standing)
  rw [hr]
  exact (WP.spec_ok _).mpr ⟨rfl, hp⟩

/-- `decide` returns, and a Restore or an Unrestored names what `from`
displaced, at a destination `to` does not have. -/
@[step]
theorem decide_spec (f t : Option deploy.Entry) (l : deploy.Live) :
    deploy.decide f t l ⦃ a =>
      deploy.decide f t l = ok a ∧
      ∀ k, a = .Restore k ∨ a = .Unrestored k →
        t = none ∧ ∃ e, f = some e ∧ e.displaced = some k ⦄ := by
  have h : deploy.decide f t l ⦃ a => ∀ k, a = .Restore k ∨ a = .Unrestored k →
      t = none ∧ ∃ e, f = some e ∧ e.displaced = some k ⦄ := by
    unfold deploy.decide
    cases t with
    | none =>
      cases f with
      | none => simp
      | some old =>
        simp only
        cases hk : old.displaced <;> simp only <;> step* <;> simp_all
    | some e =>
      simp only
      step* <;> simp_all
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
    cases hm : f.mode <;> cases l <;> simp

/-- What a turn forsakes when it gives up: what `to` dropped, or what `from`
displaced at a destination `to` does not have. -/
def Forsaken (turn : converge.Turn) (k : deploy.Kept) : Prop :=
  Dropped turn.from turn.to k ∨ (turn.to = none ∧ ∃ f, turn.from = some f ∧ f.displaced = some k)

@[step]
theorem forsaken_spec (turn : converge.Turn) :
    converge.forsaken turn ⦃ r => ∀ k, r = some k ↔ Forsaken turn k ⦄ := by
  unfold converge.forsaken Forsaken
  cases ht : turn.to with
  | none =>
    cases hf : turn.from with
    | none => simp [Dropped]
    | some f => simp [Dropped]
  | some t =>
    simp only
    step*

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

/-! ## `DEP-7`: what is discarded -/

/-- Why the machine may discard the object in a temporary: it came out of the
destination and is `known`, or it is the file a splice read, by its bytes and
all twelve bits, or it is the file the splice itself wrote, returned by the
exchange that took it back. -/
@[simp]
def Justified (phase : converge.Phase) (turn : converge.Turn) (e : converge.Event) : Prop :=
  (phase = .Observing ∧ ∃ live stale, e = .Observed live (some stale) ∧
    Known turn.from turn.to stale) ∨
  (phase = .Taking ∧ ∃ out, (e = .Exchanged out ∨ e = .Withdrawn out) ∧
    Known turn.from turn.to out) ∨
  (phase = .Splicing ∧ ∃ read wrote out, e = .Spliced read wrote out ∧ Exactly read out) ∨
  (∃ wrote out, phase = .Reverting wrote ∧ e = .Reverted out true ∧ Exactly wrote out)

/-- The result does not discard. -/
@[simp]
def Quiet (r : converge.Converge × converge.Command) : Prop := ∀ d, ¬ r.2 = .Discard d

set_option maxHeartbeats 4000000 in
/-- `DEP-7`: the machine emits `Discard` only for the destination it is at,
and only for an object that is `known`, that a splice read, or that the splice
wrote. An object that came out of a destination and is none of these is kept. -/
theorem step_discards_only_known (s : converge.Converge) (e : converge.Event) :
    converge.step s e ⦃ r => ∀ d, r.2 = .Discard d →
      ∃ turn, Current s = some turn ∧ d = turn.dest ∧ Justified s.phase turn e ⦄ := by
  have leave_ : ∀ s turn, converge.leave s turn ⦃ r => Quiet r ⦄ := by
    intro s turn
    walk [converge.leave, converge.enter]
  have again_ : ∀ s turn, converge.again s turn ⦃ r => Quiet r ⦄ := by
    intro s turn
    walk [converge.again]
  have follow_ : ∀ s turn t, converge.follow s turn t ⦃ r => Quiet r ⦄ := by
    intro s turn t
    walk [converge.follow]
  have examine_ : ∀ s turn out t, converge.examine s turn out t ⦃ r =>
      ∀ d, r.2 = .Discard d → d = turn.dest ∧ Known turn.from turn.to out ⦄ := by
    intro s turn out t
    walk [converge.examine]
  have install_ : ∀ s d t live, converge.install s d t live ⦃ r => Quiet r ⦄ := by
    intro s d t live
    walk [converge.install, converge.put]
  have act_ : ∀ s turn live, converge.act s turn live ⦃ r => Quiet r ⦄ := by
    intro s turn live
    walk [converge.act, converge.put]
  have observed_ : ∀ s turn ev, converge.observed s turn ev ⦃ r =>
      ∀ d, r.2 = .Discard d → d = turn.dest ∧ Justified .Observing turn ev ⦄ := by
    intro s turn ev
    walk [converge.observed]
  have recorded_ : ∀ s turn ev, converge.recorded s turn ev ⦃ r => Quiet r ⦄ := by
    intro s turn ev
    walk [converge.recorded]
  have created_ : ∀ s turn ev, converge.created s turn ev ⦃ r => Quiet r ⦄ := by
    intro s turn ev
    walk [converge.created]
  have took_ : ∀ s turn ev, converge.took s turn ev ⦃ r =>
      ∀ d, r.2 = .Discard d → d = turn.dest ∧ Justified .Taking turn ev ⦄ := by
    intro s turn ev
    walk [converge.took]
  have spliced_ : ∀ s turn ev, converge.spliced s turn ev ⦃ r =>
      ∀ d, r.2 = .Discard d → d = turn.dest ∧ Justified .Splicing turn ev ⦄ := by
    intro s turn ev
    walk [converge.spliced]
  have reverted_ : ∀ s turn wrote ev, converge.reverted s turn wrote ev ⦃ r =>
      ∀ d, r.2 = .Discard d → d = turn.dest ∧ Justified (.Reverting wrote) turn ev ⦄ := by
    intro s turn wrote ev
    walk [converge.reverted]
  have acknowledged_ : ∀ s turn t ev, converge.acknowledged s turn t ev ⦃ r => Quiet r ⦄ := by
    intro s turn t ev
    walk [converge.acknowledged]
  have kept_ : ∀ s turn t ev, converge.kept s turn t ev ⦃ r => Quiet r ⦄ := by
    intro s turn t ev
    walk [converge.kept]
  have finish_ : ∀ s ev, converge.finish s ev ⦃ r => Quiet r ⦄ := by
    intro s ev
    walk [converge.finish]
  have visit_ : ∀ (s : converge.Converge) (turn : converge.Turn) (ev : converge.Event),
      converge.visit s turn ev ⦃ r =>
      ∀ d, r.2 = .Discard d → d = turn.dest ∧ Justified s.phase turn ev ⦄ := by
    intro s turn ev
    walk [converge.visit]
  unfold converge.step
  step as ⟨ o, ho ⟩
  cases o with
  | some en =>
    simp only
    step as ⟨ r, hr ⟩
    simp_all
  | none =>
    simp only
    step as ⟨ b, hb ⟩
    split_ifs with hfail hlt
    · step as ⟨ r, hr ⟩
      simp_all
    · have hlt' : s.next.val < s.work.val.length := by scalar_tac
      step as ⟨ turn, hturn ⟩
      have hcur : Current s = some turn := by
        unfold Current
        rw [List.getElem?_eq_getElem hlt', hturn]
      step with visit_ as ⟨ r, hr ⟩
      rename_i d hd
      exact ⟨turn, hcur, hr d hd⟩
    · step with finish_ as ⟨ r, hr ⟩
      rename_i d hd
      exact absurd hd (hr d)

end Gripsack.Kernel.Converge
