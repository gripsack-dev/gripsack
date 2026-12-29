import Extracted.GripsackKernel.View

/-!
# Project tool-view transition (docs/spec/env.md, #687, VIEW-1)

Theorems over the Aeneas translation of `gripsack_kernel::view::decide`:

* `decide_spec`: `decide` is total (`Tauten.Total`) and equals the transition
  table over `(ownership, same_identity, has_old, phase)`.
* `decide_conflict_refuses`: an unowned/conflicting path always returns
  `RefuseConflict` and never authorizes any write.
* `decide_equal_noop`: an owned view with equal identity at `Start` returns
  `NoOp` (zero writes).
* `decide_publish_requires_union_root`: switching the state pointer requires
  non-conflict ownership and durable `UnionRooted`.
* `decide_narrow_requires_pointer_synced`: narrowing old-only pins requires
  non-conflict ownership, `has_old = true`, and durable `PointerSynced`.
-/

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Kernel.View

/-- Full transition specification of `view::decide` (`VIEW-1`). -/
theorem decide_spec (obs : view.Observation) :
    view.decide obs ⦃ r =>
      match obs.ownership with
      | .Conflict => r = .RefuseConflict
      | .Owned =>
          match obs.phase with
          | .Start => r = if obs.same_identity then .NoOp else .RootUnion
          | .UnionRooted => r = .PublishPointer
          | .PointerSynced => r = if obs.has_old then .NarrowRoot else .Done
      | .Absent =>
          match obs.phase with
          | .Start => r = .RootUnion
          | .UnionRooted => r = .PublishPointer
          | .PointerSynced => r = if obs.has_old then .NarrowRoot else .Done ⦄ := by
  unfold view.decide
  cases hown : obs.ownership <;> cases hph : obs.phase <;>
    cases hsame : obs.same_identity <;> cases hold : obs.has_old <;>
    simp [WP.spec_ok]

/-- A conflict never authorizes replacement or publication (`VIEW-1`). -/
theorem decide_conflict_refuses (obs : view.Observation)
    (h : obs.ownership = .Conflict) :
    view.decide obs ⦃ r => r = .RefuseConflict ⦄ := by
  refine WP.spec_mono (decide_spec obs) ?_
  intro r hr
  simp [h] at hr
  exact hr

/-- An already-owned view with equal identity needs no write (`VIEW-1`). -/
theorem decide_equal_noop (obs : view.Observation)
    (hown : obs.ownership = .Owned)
    (hsame : obs.same_identity = true)
    (hph : obs.phase = .Start) :
    view.decide obs ⦃ r => r = .NoOp ⦄ := by
  refine WP.spec_mono (decide_spec obs) ?_
  intro r hr
  simp [hown, hsame, hph] at hr
  exact hr

/-- Publishing/switching the state pointer requires non-conflict ownership
    and a durably rooted union (`VIEW-1`). -/
theorem decide_publish_requires_union_root (obs : view.Observation) :
    view.decide obs ⦃ r =>
      r = .PublishPointer →
        obs.ownership ≠ .Conflict ∧ obs.phase = .UnionRooted ⦄ := by
  refine WP.spec_mono (decide_spec obs) ?_
  intro r hr hpub
  cases hown : obs.ownership <;> cases hph : obs.phase <;>
    cases hsame : obs.same_identity <;> cases hold : obs.has_old <;>
    simp_all

/-- Releasing old-only pins requires non-conflict ownership, an old closure,
    and a durably synced pointer (`VIEW-1`). -/
theorem decide_narrow_requires_pointer_synced (obs : view.Observation) :
    view.decide obs ⦃ r =>
      r = .NarrowRoot →
        obs.ownership ≠ .Conflict ∧ obs.phase = .PointerSynced ∧ obs.has_old = true ⦄ := by
  refine WP.spec_mono (decide_spec obs) ?_
  intro r hr hnarrow
  cases hown : obs.ownership <;> cases hph : obs.phase <;>
    cases hsame : obs.same_identity <;> cases hold : obs.has_old <;>
    simp_all

end Gripsack.Kernel.View
