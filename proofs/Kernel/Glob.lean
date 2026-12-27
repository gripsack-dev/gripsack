import Extracted.GripsackKernel.Glob

/-!
# The `asset` glob (docs/spec/select.md)

`glob::matches` is total: it returns on every pattern and every name. The
star may backtrack, so termination is not by one counter: each round either
moves the star's mark forward, or keeps it and consumes pattern or name.
What it returns is checked against a reference matcher by the differential
test `SEL-10`; the proof that it equals its specification is #510.
-/

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Kernel.Glob

/-- The order on a loop's counter is `<`. -/
theorem nat_rel {a b : Nat} (h : a < b) : WellFoundedRelation.rel a b := h

/-- A step that is not `Stuck` found a pattern byte at `p`. -/
theorem step_spec (pattern : Slice U8) (p : Usize) (byte : U8) :
    glob.step pattern p byte ⦃ s => s ≠ .Stuck → p.val < pattern.val.length ⦄ := by
  unfold glob.step
  dsimp only
  split_ifs with hlt
  · step as ⟨ wanted, hw ⟩
    split_ifs <;> simp only [WP.spec_ok] <;> intro _ <;> scalar_tac
  · simp

/-- The trailing-stars check returns from any position. -/
theorem only_stars_total (pattern : Slice U8) (p : Usize) :
    glob.only_stars pattern p ⦃ _ => True ⦄ := by
  unfold glob.only_stars glob.only_stars_loop
  apply loop.spec_decr_nat (fun p : Usize => pattern.val.length - p.val) (fun _ => True)
  · intro p _
    unfold glob.only_stars_loop.body
    dsimp only
    split_ifs with hlt
    · have hlt' : p.val < pattern.val.length := by scalar_tac
      step as ⟨ x, hx ⟩
      split_ifs
      · simp only [WP.spec_ok]
      · step as ⟨ p1, hp1 ⟩
        scalar_tac
    · simp only [WP.spec_ok]
  · trivial

/-- `matches` returns on every pattern and every name. -/
theorem matches_total (pattern nm : Slice U8) :
    glob.matches pattern nm ⦃ _ => True ⦄ := by
  unfold glob.matches glob.matches_loop
  apply loop.spec
    (fun s : Usize × Usize × Usize × Usize =>
      (nm.val.length - s.2.2.2.val,
        (nm.val.length - s.2.1.val) + (pattern.val.length - s.1.val)))
    (fun s : Usize × Usize × Usize × Usize => s.2.2.2.val ≤ s.2.1.val)
  · rintro ⟨p, n, resume, mark⟩ hinv
    dsimp only at hinv
    unfold glob.matches_loop.body
    dsimp only
    by_cases hlt : n < nm.len
    · simp only [hlt, ↓reduceIte]
      have hlt' : n.val < nm.val.length := by scalar_tac
      step as ⟨ byte, hbyte ⟩
      step with step_spec as ⟨ s, hs ⟩
      cases s with
      | Star =>
        have hp := hs (by simp)
        dsimp only
        step as ⟨ p1, hp1 ⟩
        simp only [le_refl, true_and]
        by_cases hmn : mark.val = n.val
        · rw [hmn]
          apply Prod.Lex.right
          apply nat_rel
          scalar_tac
        · apply Prod.Lex.left
          apply nat_rel
          scalar_tac
      | Byte =>
        have hp := hs (by simp)
        dsimp only
        step as ⟨ p1, hp1 ⟩
        step as ⟨ n1, hn1 ⟩
        refine ⟨by scalar_tac, ?_⟩
        apply Prod.Lex.right
        apply nat_rel
        scalar_tac
      | Stuck =>
        dsimp only
        split_ifs
        · simp only [WP.spec_ok]
        · step as ⟨ mark1, hmark1 ⟩
          simp only [le_refl, true_and]
          apply Prod.Lex.left
          apply nat_rel
          scalar_tac
    · simp only [hlt, ↓reduceIte]
      step with only_stars_total as ⟨ b ⟩
  · simp

end Gripsack.Kernel.Glob
