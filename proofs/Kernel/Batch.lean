import Extracted.GripsackKernel

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Kernel.Batch

/-- This is the complete command table, including inconsistent observations. -/
theorem next_spec (trees names roots durable : Bool) :
    batch.next trees names roots durable ⦃ c =>
      (c = .FlushTrees ↔ trees = false) ∧
      (c = .PublishNames ↔ trees = true ∧ names = false) ∧
      (c = .CloseRoots ↔ trees = true ∧ names = true ∧ roots = false) ∧
      (c = .FlushNamesAndModes ↔ trees = true ∧ names = true ∧ roots = true ∧ durable = false) ∧
      (c = .WriteGeneration ↔ trees = true ∧ names = true ∧ roots = true ∧ durable = true) ⦄ := by
  cases trees <;> cases names <;> cases roots <;> cases durable <;> simp [batch.next]

end Gripsack.Kernel.Batch
