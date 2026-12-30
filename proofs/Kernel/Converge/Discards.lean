import Extracted.GripsackKernel.Converge
import Extracted.GripsackKernel.Converge.Types
import Extracted.GripsackKernel.Deploy
import Extracted.GripsackKernel.Ids
import Kernel.Converge.Basic

/-!
# The converge machine: what it discards (docs/spec/deploy.md)

`DEP-7`, first sentence: one call of `step` returns `Discard` only for an
object it has a reason to take for Gripsack's own.
-/

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Kernel.Converge

open Gripsack.Kernel.Deploy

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
  have leave_ : ∀ (s : converge.Converge) (turn : converge.Turn), converge.leave s turn ⦃ r =>
      Quiet r ⦄ := by
    intro s turn
    converge_walk [converge.leave, converge.advance, converge.enter]
  have again_ : ∀ (s : converge.Converge) (turn : converge.Turn), converge.again s turn ⦃ r =>
      Quiet r ⦄ := by
    intro s turn
    converge_walk [converge.again]
  have follow_ : ∀ (s : converge.Converge) (turn : converge.Turn) (t : converge.Then),
      converge.follow s turn t ⦃ r =>
      Quiet r ⦄ := by
    intro s turn t
    converge_walk [converge.follow]
  have examine_ : ∀ (s : converge.Converge) (turn : converge.Turn) (out : deploy.Live) (t : converge.Then),
      converge.examine s turn out t ⦃ r =>
      ∀ d, r.2 = .Discard d → d = turn.dest ∧ Known turn.from turn.to out ⦄ := by
    intro s turn out t
    converge_walk [converge.examine]
  have install_ : ∀ (s : converge.Converge) (d : ids.DestId) (t : deploy.Entry) (live : deploy.Live),
      converge.install s d t live ⦃ r =>
      Quiet r ⦄ := by
    intro s d t live
    converge_walk [converge.install, converge.put]
  have act_ : ∀ (s : converge.Converge) (turn : converge.Turn) (live : deploy.Live),
      converge.act s turn live ⦃ r =>
      Quiet r ⦄ := by
    intro s turn live
    converge_walk [converge.act, converge.perform, converge.put]
  have observed_ : ∀ (s : converge.Converge) (turn : converge.Turn) (ev : converge.Event),
      converge.observed s turn ev ⦃ r =>
      ∀ d, r.2 = .Discard d → d = turn.dest ∧ Justified .Observing turn ev ⦄ := by
    intro s turn ev
    converge_walk [converge.observed]
  have recorded_ : ∀ (s : converge.Converge) (turn : converge.Turn) (ev : converge.Event),
      converge.recorded s turn ev ⦃ r =>
      Quiet r ⦄ := by
    intro s turn ev
    converge_walk [converge.recorded]
  have created_ : ∀ (s : converge.Converge) (turn : converge.Turn) (ev : converge.Event),
      converge.created s turn ev ⦃ r =>
      Quiet r ⦄ := by
    intro s turn ev
    converge_walk [converge.created]
  have took_ : ∀ (s : converge.Converge) (turn : converge.Turn) (ev : converge.Event),
      converge.took s turn ev ⦃ r =>
      ∀ d, r.2 = .Discard d → d = turn.dest ∧ Justified .Taking turn ev ⦄ := by
    intro s turn ev
    converge_walk [converge.took]
  have spliced_ : ∀ (s : converge.Converge) (turn : converge.Turn) (ev : converge.Event),
      converge.spliced s turn ev ⦃ r =>
      ∀ d, r.2 = .Discard d → d = turn.dest ∧ Justified .Splicing turn ev ⦄ := by
    intro s turn ev
    converge_walk [converge.spliced]
  have reverted_ : ∀ (s : converge.Converge) (turn : converge.Turn) (wrote : deploy.Kept) (ev : converge.Event),
      converge.reverted s turn wrote ev ⦃ r =>
      ∀ d, r.2 = .Discard d → d = turn.dest ∧ Justified (.Reverting wrote) turn ev ⦄ := by
    intro s turn wrote ev
    converge_walk [converge.reverted]
  have acknowledged_ : ∀ (s : converge.Converge) (turn : converge.Turn) (t : converge.Then) (ev : converge.Event),
      converge.acknowledged s turn t ev ⦃ r =>
      Quiet r ⦄ := by
    intro s turn t ev
    converge_walk [converge.acknowledged]
  have kept_ : ∀ (s : converge.Converge) (turn : converge.Turn) (t : converge.Then) (ev : converge.Event),
      converge.kept s turn t ev ⦃ r =>
      Quiet r ⦄ := by
    intro s turn t ev
    converge_walk [converge.kept]
  have finish_ : ∀ (s : converge.Converge) (ev : converge.Event), converge.ending.finish s ev ⦃ r =>
      Quiet r ⦄ := by
    intro s ev
    converge_walk [converge.ending.finish]
  have visit_ : ∀ (s : converge.Converge) (turn : converge.Turn) (ev : converge.Event),
      converge.visit s turn ev ⦃ r =>
      ∀ d, r.2 = .Discard d → d = turn.dest ∧ Justified s.phase turn ev ⦄ := by
    intro s turn ev
    converge_walk [converge.visit]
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
    · have hnone : Current s = none := by
        unfold Current
        rw [List.getElem?_eq_none_iff]
        scalar_tac
      step with finish_ as ⟨ r, hr ⟩
      rename_i d hd
      exact absurd hd (hr d)

end Gripsack.Kernel.Converge
