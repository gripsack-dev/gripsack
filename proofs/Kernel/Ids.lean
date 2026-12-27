import Extracted.GripsackKernel.Ids

/-!
# Identities

`Digest::same` is byte-exact equality. The managed-block proofs
(`Kernel/Block.lean`) decide over digests with it.
-/

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Kernel

/-! ## Identities -/

/-- The byte loop of `Digest::same`, from position `i`. -/
theorem Digest.same_loop_spec (a b : ids.Digest) (i : Usize)
    (hi : i.val ≤ 32)
    (hprefix : ∀ j, j < i.val → a.bytes.val[j]? = b.bytes.val[j]?) :
    ids.Digest.same_loop a b i ⦃ r => r ↔ a = b ⦄ := by
  unfold ids.Digest.same_loop
  apply loop.spec_decr_nat (fun i : Usize => 32 - i.val)
    (fun i : Usize => i.val ≤ 32 ∧ ∀ j, j < i.val → a.bytes.val[j]? = b.bytes.val[j]?)
  · intro i ⟨hi, hprefix⟩
    unfold ids.Digest.same_loop.body
    have hbytes : ids.DIGEST_BYTES = 32#usize := by
      simp [ids.DIGEST_BYTES]
    rw [hbytes]
    have ha : a.bytes.val.length = 32 := by simp
    have hb : b.bytes.val.length = 32 := by simp
    split_ifs with hlt
    · step as ⟨ x, hx ⟩
      step as ⟨ y, hy ⟩
      split_ifs with hne
      · simp only [WP.spec_ok, Bool.false_eq_true, false_iff]
        intro heq
        subst heq
        have hxy : x = y := by rw [hx, hy]
        rw [bne_iff_ne] at hne
        exact hne hxy
      · rw [bne_iff_ne, not_not] at hne
        apply WP.spec_bind (Usize.add_spec (by scalar_tac))
        intro i' hi'
        simp only [WP.spec_ok]
        and_intros
        all_goals try scalar_tac
        intro j hj
        by_cases hji : j < i.val
        · exact hprefix j hji
        · have : j = i.val := by scalar_tac
          subst this
          rw [List.getElem?_eq_getElem (by scalar_tac), List.getElem?_eq_getElem (by scalar_tac),
            ← hx, ← hy, hne]
    · simp only [WP.spec_ok, true_iff]
      have h32 : i.val = 32 := by scalar_tac
      obtain ⟨abytes⟩ := a
      obtain ⟨bbytes⟩ := b
      congr
      apply Aeneas.Std.Array.ext
      apply List.ext_getElem?
      intro j
      by_cases hj : j < 32
      · exact hprefix j (by omega)
      · simp_all
  · exact ⟨hi, hprefix⟩

/-- `Digest::same` is byte-exact equality. -/
theorem Digest.same_spec (a b : ids.Digest) :
    ids.Digest.same a b ⦃ r => r ↔ a = b ⦄ := by
  unfold ids.Digest.same
  apply Digest.same_loop_spec
  · simp
  · intro j hj; simp at hj

/-- A total-correctness spec yields the value the call returns. -/
theorem spec_exists_ok {α : Type} {x : Result α} {P : α → Prop}
    (h : x ⦃ r => P r ⦄) : ∃ a, x = ok a ∧ P a := by
  cases x with
  | ret a => exact ⟨a, rfl, (WP.spec_ok a).mp h⟩
  | vis e k => exact absurd h (by simp [WP.spec_vis])
  | div => exact absurd h (by simp [WP.spec_div])


end Gripsack.Kernel
