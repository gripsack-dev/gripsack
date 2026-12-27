import Extracted.GripsackKernel.Capture
import Extracted.GripsackKernel.Types

/-!
# Authority of visible directory capture (DEP-27)

Over the extracted Rust decision, not a model of `rename`. `IntentSynced` is
an uninterrupted acknowledgement, not a phase reconstructed from a receipt.
It is the interpreter's obligation to establish that fact, bind the two names
to the consent and plan, and implement `RenameNoReplace` atomically. Neither
this theorem nor a durable archive establishes identity of a public occupant.
-/

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Kernel.Capture

/-- Closed allowlist: none of these commands has a public namespace effect
in the capture protocol. `Done` hands the observation back; it is not consent. -/
def NoPublicWrite (cmd : capture.Command) : Prop :=
  cmd = .ArchiveAndPlan ∨ cmd = .RecordRetained ∨ cmd = .StopAndReport ∨ cmd = .Done

/-- The complete public write authority: exactly one form (never overwrite or
unlink), only with consent and a just-synced intent. The positive direction
also excludes implementing safety by refusing the ordinary consented move. -/
theorem step_authority (consented : Bool) (p : capture.Phase) :
    capture.step consented p ⦃ cmd =>
      (cmd = .RenameNoReplace ↔ consented = true ∧ p = .IntentSynced) ∧
      (NoPublicWrite cmd ∨ (cmd = .RenameNoReplace ∧ consented = true ∧ p = .IntentSynced)) ⦄ := by
  cases p <;> cases consented <;> simp_all [capture.step, NoPublicWrite] <;>
    rename_i b <;> cases b <;> simp

/-- No new plan (not just no immediate rename) after collision, ambiguous
restart, or durable retention. Only the vacant/settled cases hand back the
observation; an occupied ambiguous source is not handed to ordinary exchange. -/
theorem step_spent (consented : Bool) (p : capture.Phase) :
    capture.step consented p ⦃ cmd =>
      ((p = .Collision ∨ p = .RecoveredIntent ∨ p = .Retained false) → cmd = .StopAndReport) ∧
      ((p = .RecoveredVacant ∨ p = .Retained true) → cmd = .Done) ⦄ := by
  cases p <;> cases consented <;> simp_all [capture.step] <;>
    rename_i b <;> cases b <;> simp

end Gripsack.Kernel.Capture
