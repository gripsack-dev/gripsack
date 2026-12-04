import Extracted.GripsackKernel
import Kernel.Ids

/-!
# Loop shapes shared by the inference rules (docs/spec/select.md)

The kernel loops of `select.rs` and `tree.rs` have two shapes: a search that
stops at the first index with some property, and a collection of the indexes
with some property, ascending. Each shape is proved once here, for any loop
body that takes one step of that shape.
-/

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Kernel

/-- The value a total computation returns. -/
noncomputable def out {α : Type} [Inhabited α] (x : Result α) : α :=
  Classical.epsilon (fun a => x = ok a)

theorem out_ok {α : Type} [Inhabited α] (a : α) : out (ok a) = a := by
  have h : ∃ b, (ok a : Result α) = ok b := ⟨a, rfl⟩
  have := Classical.epsilon_spec h
  unfold out
  exact (Result.ok.injEq.mp this).symm

theorem out_eq {α : Type} [Inhabited α] {x : Result α} {a : α} (h : x = ok a) : out x = a := by
  rw [h, out_ok]

/-- A computation with a total-correctness spec returns `out` of itself. -/
theorem eq_ok_out {α : Type} [Inhabited α] {x : Result α} {P : α → Prop}
    (h : x ⦃ r => P r ⦄) : x = ok (out x) ∧ P (out x) := by
  obtain ⟨a, ha, hp⟩ := spec_exists_ok h
  subst ha
  rw [out_ok]
  exact ⟨rfl, hp⟩

/-- A search over `[start, n)`: the body returns `hit` at the first index
with `Q` and moves on otherwise; past the end it returns `!hit`. -/
theorem scan_spec (n : Nat) (hit : Bool) (Q : Nat → Prop)
    (body : Usize → Result (ControlFlow Usize Bool)) (start : Usize)
    (hbody : ∀ i : Usize, start.val ≤ i.val → body i ⦃ r =>
      (n ≤ i.val ∧ r = .done (!hit)) ∨
      (i.val < n ∧ ((Q i.val ∧ r = .done hit) ∨
        (¬ Q i.val ∧ ∃ i' : Usize, r = .cont i' ∧ i'.val = i.val + 1))) ⦄) :
    loop body start ⦃ r => r = hit ↔ ∃ j, start.val ≤ j ∧ j < n ∧ Q j ⦄ := by
  apply loop.spec_decr_nat (fun i : Usize => n - i.val)
    (fun i : Usize => start.val ≤ i.val ∧ ∀ j, start.val ≤ j → j < i.val → ¬ Q j)
  · intro i ⟨hi, hprefix⟩
    refine WP.spec_mono (hbody i hi) ?_
    rintro r (⟨hn, rfl⟩ | ⟨hn, ⟨hq, rfl⟩ | ⟨hq, i', rfl, hi'⟩⟩)
    · constructor
      · intro h; cases hit <;> simp at h
      · rintro ⟨j, hj, hjn, hqj⟩
        exact absurd hqj (hprefix j hj (by omega))
    · simp only [true_iff]
      exact ⟨i.val, hi, hn, hq⟩
    · refine ⟨⟨by omega, ?_⟩, by omega⟩
      intro j hj hji
      by_cases hlt : j < i.val
      · exact hprefix j hj hlt
      · have : j = i.val := by omega
        subst this
        exact hq
  · exact ⟨le_refl _, fun j hj hji => by omega⟩

/-- A collection over `[0, n)`: the body appends the index when `P` holds
and moves on; past the end it returns what it collected. -/
theorem collect_spec (n : Nat) (P : Nat → Bool)
    (body : alloc.vec.Vec Usize × Usize →
      Result (ControlFlow (alloc.vec.Vec Usize × Usize) (alloc.vec.Vec Usize)))
    (hbody : ∀ (acc : alloc.vec.Vec Usize) (i : Usize), acc.val.length ≤ i.val →
      body (acc, i) ⦃ r =>
        (n ≤ i.val ∧ r = .done acc) ∨
        (i.val < n ∧ ∃ (acc' : alloc.vec.Vec Usize) (i' : Usize), r = .cont (acc', i') ∧
          i'.val = i.val + 1 ∧ acc'.val = if P i.val then acc.val ++ [i] else acc.val) ⦄) :
    loop body (alloc.vec.Vec.new Usize, 0#usize) ⦃ r =>
      r.val.map (·.val) = (List.range n).filter P ⦄ := by
  apply loop.spec_decr_nat (fun s : alloc.vec.Vec Usize × Usize => n - s.2.val)
    (fun s : alloc.vec.Vec Usize × Usize => s.1.val.length ≤ s.2.val ∧ s.2.val ≤ n ∧
      s.1.val.map (·.val) = (List.range s.2.val).filter P)
  · rintro ⟨acc, i⟩ ⟨hlen, hin, hacc⟩
    dsimp only at hlen hin hacc
    refine WP.spec_mono (hbody acc i hlen) ?_
    rintro r (⟨hn, rfl⟩ | ⟨hn, acc', i', rfl, hi', hacc'⟩)
    · have : i.val = n := by omega
      dsimp only
      rw [← this]
      exact hacc
    · dsimp only
      refine ⟨⟨?_, by omega, ?_⟩, by omega⟩
      · rw [hacc']
        split_ifs <;> (try simp) <;> omega
      · rw [hacc', hi', List.range_succ, List.filter_append]
        by_cases hp : P i.val <;> simp [hp, hacc]
  · simp

end Gripsack.Kernel
