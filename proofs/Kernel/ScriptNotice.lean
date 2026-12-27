import Extracted.GripsackKernel.ScriptNotice
import Extracted.GripsackKernel.ScriptNotice.Types

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Kernel.ScriptNotice

/-- The only reason for silence is positive evidence of sameness for a
    dependency. A changed pin without a comparison calls for comparison,
    not silence; an unavailable comparison is reportable evidence. -/
theorem decide_spec (named : Bool) (prior : script_notice.Evidence) :
    script_notice.decide named prior ⦃ cmd =>
      (cmd = .Quiet ↔ named = false ∧ prior = .Identical) ∧
      (cmd = .Compare ↔ named = false ∧ prior = .ChangedArchive) ∧
      (cmd = .Report ↔ named = true ∨ prior = .OtherOrUnknown) ⦄ := by
  cases named <;> cases prior <;> simp [script_notice.decide]

end Gripsack.Kernel.ScriptNotice
