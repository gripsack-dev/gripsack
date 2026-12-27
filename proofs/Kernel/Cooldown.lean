import Extracted.GripsackKernel.Cooldown

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Kernel.Cooldown

/-- The host observes whether each reset is known, and compares its monotonic
    instants only when both resets are known. The most restrictive observation
    survives either arrival order. Unknown is greater than every finite end. -/
theorem replace_spec (oldKnown newKnown later : Bool) :
    cooldown.replace oldKnown newKnown later ⦃ pick =>
      (pick = true ↔ oldKnown = true ∧ (newKnown = false ∨ later = true)) ∧
      (oldKnown = false → pick = false) ∧
      (oldKnown = true → newKnown = true → later = false → pick = false) ⦄ := by
  cases oldKnown <;> cases newKnown <;> cases later <;> simp [cooldown.replace]

end Gripsack.Kernel.Cooldown
