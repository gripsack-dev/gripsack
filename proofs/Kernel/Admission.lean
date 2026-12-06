import Extracted.GripsackKernel

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Kernel.Admission

def Reliable : admission.Identity → Prop
  | .Unobserved => False
  | .Hashed => True
  | .Indexed same racy => same = true ∧ racy = false

/-- A possibly racy or mismatched cached identity cannot authorize a hit. -/
theorem decide_spec (identity : admission.Identity) (present : Bool) :
    admission.decide identity present ⦃ c =>
      (c = .Reuse ↔ Reliable identity ∧ present = true) ∧
      (c = .Stage ↔ Reliable identity ∧ present = false) ∧
      (c = .HashSource ↔ ¬ Reliable identity) ⦄ := by
  cases identity with
  | Unobserved => cases present <;> simp [admission.decide, Reliable]
  | Hashed => cases present <;> simp [admission.decide, Reliable]
  | Indexed same racy =>
    cases same <;> cases racy <;> cases present <;> simp [admission.decide, Reliable]

/-- The values include the entry name, kind, payload or target, and execute bit.
    A fresh digest binds the source snapshot. A clean metadata observation
    binds that snapshot only to the *previously observed* value. Independently,
    the saved index and the area-specific store lookup must bind their keys.
    Collision resistance and the filesystem metadata contract are assumptions. -/
theorem reuse_matches_source {α : Type} (source saved key object : α)
    (identity : admission.Identity) (present : Bool)
    (fresh : identity = .Hashed → source = key)
    (metadata : identity = .Indexed true false → source = saved)
    (indexEntry : identity = .Indexed true false → saved = key)
    (storeEntry : present = true → key = object) :
    admission.decide identity present ⦃ c => c = .Reuse → source = object ⦄ := by
  cases identity with
  | Unobserved => cases present <;> simp [admission.decide]
  | Hashed => cases present <;> simp_all [admission.decide]
  | Indexed same racy =>
    cases same <;> cases racy <;> cases present <;> simp_all [admission.decide]

end Gripsack.Kernel.Admission
