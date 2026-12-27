import Extracted.GripsackKernel.Admission
import Extracted.GripsackKernel.Ids
import Kernel.Ids

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Kernel.Admission

attribute [local step] Digest.same_spec

/-- STORE-20: a home object is reused, not staged, exactly when the lookup
    found an object of the wanted area under the wanted digest. An object
    of the other area, or one digest byte apart, is staged. -/
theorem decide_spec (priv : Bool) (digest : ids.Digest) (found : admission.Lookup) :
    admission.decide priv digest found ⦃ a =>
      (a = .Reuse ↔ found = .Held priv digest) ∧
      (a = .Stage ↔ found ≠ .Held priv digest) ⦄ := by
  cases found with
  | Miss => simp [admission.decide]
  | Held held tree =>
    unfold admission.decide
    by_cases h : held = priv
    · simp only [h, ite_true]
      step as ⟨ b, hb ⟩
      cases b <;> simp_all [eq_comm]
    · simp [h]

end Gripsack.Kernel.Admission
