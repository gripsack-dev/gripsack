import Extracted.GripsackKernel.Generation

/-!
# Generation identity (K6)

Theorems over the Aeneas translation of `gripsack_kernel::generation`:
`GenerationId::same` is equality.
-/

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Kernel

/-- `GenerationId::same` is equality. -/
theorem GenerationId.same_spec (a b : generation.GenerationId) :
    generation.GenerationId.same a b ⦃ r => r ↔ a = b ⦄ := by
  obtain ⟨a⟩ := a
  obtain ⟨b⟩ := b
  simp [generation.GenerationId.same]

end Gripsack.Kernel
