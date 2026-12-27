import Extracted.GripsackKernel.Converge
import Kernel.Converge.Basic

/-!
# The converge machine: working names (docs/spec/deploy.md)

`DEP-42`: the name a switch planned for a destination's temporary is used
exactly when the switch planned one and nothing stands under it.
-/

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Kernel.Converge

/-- `DEP-42`: `Planned` exactly when a name was planned and it is vacant; an
occupied name, and a switch that planned none, take a fresh name. -/
theorem slot_spec (planned vacant : Bool) :
    converge.slot planned vacant ⦃ s =>
      (s = .Planned ↔ planned = true ∧ vacant = true) ∧
      (s = .Fresh ↔ ¬ (planned = true ∧ vacant = true)) ⦄ := by
  cases planned <;> cases vacant <;> simp [converge.slot]

end Gripsack.Kernel.Converge
