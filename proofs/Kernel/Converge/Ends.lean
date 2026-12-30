import Extracted.GripsackKernel.Converge
import Extracted.GripsackKernel.Converge.Types
import Extracted.GripsackKernel.Deploy
import Extracted.GripsackKernel.Ids
import Kernel.Converge.Basic

/-!
# The converge machine: the end of the list (docs/spec/deploy.md)

`DEP-7`, third sentence: `ClearPending` comes only after `Sync` and
`Announce`, one call of `step` at a time.
-/

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Kernel.Converge

open Gripsack.Kernel.Deploy

/-- A result of a turn: it is no command of the end of the list, it enters no
phase of the end but `Syncing`, and it enters that one exactly with `Sync`,
past the last destination. -/
def Plain (r : converge.Converge × converge.Command) : Prop :=
  r.2 ≠ .ClearPending ∧ r.2 ≠ .Announce ∧ r.2 ≠ .ForgetHooks ∧ r.2 ≠ .Halt .Settled ∧
  r.1.phase ≠ .Forgetting ∧ r.1.phase ≠ .Announcing ∧ r.1.phase ≠ .Clearing ∧
  (r.1.phase = .Syncing → r.2 = .Sync ∧ Current r.1 = none) ∧
  (r.2 = .Sync → r.1.phase = .Syncing)

/-- The order of the end of the list, one step of it: each command answers
the acknowledgement of the one before, and each phase is entered only with
its command. -/
def Ordered (s : converge.Converge) (e : converge.Event)
    (r : converge.Converge × converge.Command) : Prop :=
  (r.2 = .ClearPending → s.phase = .Announcing ∧ e = .Done) ∧
  (r.2 = .Announce → (s.phase = .Syncing ∧ e = .Synced ∧ s.forget = false) ∨
    (s.phase = .Forgetting ∧ e = .Done)) ∧
  (r.2 = .ForgetHooks → s.phase = .Syncing ∧ e = .Synced ∧ s.forget = true) ∧
  (r.2 = .Halt .Settled → (s.phase = .Clearing ∧ e = .Done) ∨ s.phase = .Halted .Settled) ∧
  (r.1.phase = .Syncing → r.2 = .Sync ∧ Current r.1 = none) ∧
  (r.1.phase = .Forgetting → r.2 = .ForgetHooks) ∧
  (r.1.phase = .Announcing → r.2 = .Announce) ∧
  (r.1.phase = .Clearing → r.2 = .ClearPending) ∧
  (r.2 = .Sync → r.1.phase = .Syncing)

set_option maxHeartbeats 4000000 in
/-- `DEP-7`: the machine emits `ClearPending` only in answer to the
acknowledgement of `Announce`, `Announce` only in answer to `Synced` or to the
acknowledgement of `ForgetHooks`, `ForgetHooks` only in answer to `Synced` when
it started from no generation, and `Sync` only past the last destination. It
halts as settled only in answer to the acknowledgement of `ClearPending`. -/
theorem step_clears_after_sync (s : converge.Converge) (e : converge.Event) :
    converge.step s e ⦃ r => Ordered s e r ⦄ := by
  have leave_ : ∀ (s : converge.Converge) (turn : converge.Turn), converge.leave s turn ⦃ r =>
      Plain r ⦄ := by
    intro s turn
    converge_walk [converge.leave, converge.advance, converge.enter] using [Plain, Ordered, Current]
  have again_ : ∀ (s : converge.Converge) (turn : converge.Turn), converge.again s turn ⦃ r =>
      Plain r ⦄ := by
    intro s turn
    converge_walk [converge.again] using [Plain, Ordered, Current]
  have follow_ : ∀ (s : converge.Converge) (turn : converge.Turn) (t : converge.Then),
      converge.follow s turn t ⦃ r =>
      Plain r ⦄ := by
    intro s turn t
    converge_walk [converge.follow] using [Plain, Ordered, Current]
  have examine_ : ∀ (s : converge.Converge) (turn : converge.Turn) (out : deploy.Live) (t : converge.Then),
      converge.examine s turn out t ⦃ r =>
      Plain r ⦄ := by
    intro s turn out t
    converge_walk [converge.examine] using [Plain, Ordered, Current]
  have install_ : ∀ (s : converge.Converge) (d : ids.DestId) (t : deploy.Entry) (live : deploy.Live),
      converge.install s d t live ⦃ r =>
      Plain r ⦄ := by
    intro s d t live
    converge_walk [converge.install, converge.put] using [Plain, Ordered, Current]
  have act_ : ∀ (s : converge.Converge) (turn : converge.Turn) (live : deploy.Live),
      converge.act s turn live ⦃ r =>
      Plain r ⦄ := by
    intro s turn live
    converge_walk [converge.act, converge.perform, converge.put] using [Plain, Ordered, Current]
  have observed_ : ∀ (s : converge.Converge) (turn : converge.Turn) (ev : converge.Event),
      converge.observed s turn ev ⦃ r =>
      Plain r ⦄ := by
    intro s turn ev
    converge_walk [converge.observed] using [Plain, Ordered, Current]
  have recorded_ : ∀ (s : converge.Converge) (turn : converge.Turn) (ev : converge.Event),
      converge.recorded s turn ev ⦃ r =>
      Plain r ⦄ := by
    intro s turn ev
    converge_walk [converge.recorded] using [Plain, Ordered, Current]
  have created_ : ∀ (s : converge.Converge) (turn : converge.Turn) (ev : converge.Event),
      converge.created s turn ev ⦃ r =>
      Plain r ⦄ := by
    intro s turn ev
    converge_walk [converge.created] using [Plain, Ordered, Current]
  have took_ : ∀ (s : converge.Converge) (turn : converge.Turn) (ev : converge.Event),
      converge.took s turn ev ⦃ r =>
      Plain r ⦄ := by
    intro s turn ev
    converge_walk [converge.took] using [Plain, Ordered, Current]
  have spliced_ : ∀ (s : converge.Converge) (turn : converge.Turn) (ev : converge.Event),
      converge.spliced s turn ev ⦃ r =>
      Plain r ⦄ := by
    intro s turn ev
    converge_walk [converge.spliced] using [Plain, Ordered, Current]
  have reverted_ : ∀ (s : converge.Converge) (turn : converge.Turn) (wrote : deploy.Kept) (ev : converge.Event),
      converge.reverted s turn wrote ev ⦃ r =>
      Plain r ⦄ := by
    intro s turn wrote ev
    converge_walk [converge.reverted] using [Plain, Ordered, Current]
  have acknowledged_ : ∀ (s : converge.Converge) (turn : converge.Turn) (t : converge.Then) (ev : converge.Event),
      converge.acknowledged s turn t ev ⦃ r =>
      Plain r ⦄ := by
    intro s turn t ev
    converge_walk [converge.acknowledged] using [Plain, Ordered, Current]
  have kept_ : ∀ (s : converge.Converge) (turn : converge.Turn) (t : converge.Then) (ev : converge.Event),
      converge.kept s turn t ev ⦃ r =>
      Plain r ⦄ := by
    intro s turn t ev
    converge_walk [converge.kept] using [Plain, Ordered, Current]
  have finish_ : ∀ (s : converge.Converge) (ev : converge.Event), converge.ending.finish s ev ⦃ r =>
      Ordered s ev r ⦄ := by
    intro s ev
    converge_walk [converge.ending.finish] using [Plain, Ordered, Current]
  have visit_ : ∀ (s : converge.Converge) (turn : converge.Turn) (ev : converge.Event),
      converge.visit s turn ev ⦃ r =>
      Ordered s ev r ⦄ := by
    intro s turn ev
    converge_walk [converge.visit] using [Plain, Ordered, Current]
  unfold converge.step
  step as ⟨ o, ho ⟩
  cases o with
  | some en =>
    simp only
    step as ⟨ r, hr ⟩
    simp_all [Ordered]
  | none =>
    simp only
    step as ⟨ b, hb ⟩
    split_ifs with hfail hlt
    · step as ⟨ r, hr ⟩
      simp_all [Ordered]
    · have hlt' : s.next.val < s.work.val.length := by scalar_tac
      step as ⟨ turn, hturn ⟩
      have hcur : Current s = some turn := by
        unfold Current
        rw [List.getElem?_eq_getElem hlt', hturn]
      step with visit_ as ⟨ r, hr ⟩
      exact hr
    · have hnone : Current s = none := by
        unfold Current
        rw [List.getElem?_eq_none_iff]
        scalar_tac
      step with finish_ as ⟨ r, hr ⟩
      exact hr

end Gripsack.Kernel.Converge
