import Extracted.GripsackKernel.Ids
import Extracted.GripsackKernel.Repair
import Kernel.Ids

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Kernel.Repair

attribute [local step] Digest.same_spec

/-- STORE-15: no candidate, or even a sealed candidate with one wrong
    digest byte, cannot authorize replacing a deployed name. -/
theorem decide_spec (expected : ids.Digest) (candidate : Option ids.Digest) :
    repair.decide expected candidate ⦃ cmd =>
      (cmd = .Exchange ↔ candidate = some expected) ∧
      (cmd = .Unavailable ↔ candidate = none) ∧
      (cmd = .WrongTree ↔ ∃ tree, candidate = some tree ∧ expected ≠ tree) ⦄ := by
  cases candidate with
  | none => simp [repair.decide]
  | some tree =>
    unfold repair.decide
    step as ⟨ b, hb ⟩
    cases b <;> simp_all [eq_comm]

end Gripsack.Kernel.Repair
