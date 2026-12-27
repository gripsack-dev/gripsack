import Extracted.GripsackKernel.Layer
import Kernel.Layer

/-! Equivalence of the home-plan scan and `winners` for a key-sorted
permutation of the input. No restriction on the layers or on duplicates. -/
open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Kernel.Layer

private theorem placed_after (c : layer.Claim) (before tail : List layer.Claim)
    (small : ∀ b ∈ before, b.key.val < c.key.val) :
    placed c (before ++ tail) = before ++ placed c tail := by
  induction before with
  | nil => rfl
  | cons h t ih =>
    have lt : h.key < c.key := by have := small h List.mem_cons_self; scalar_tac
    simp [placed, lt, ih (fun b hb => small b (List.mem_cons_of_mem h hb))]

/-- Only the current group's winner is pending. Completed keys are smaller. -/
private def Scan (seen done : List layer.Claim) (held : Option layer.Claim) : Prop :=
  done ++ held.toList = folded seen ∧
  (held = none → done = []) ∧
  ∀ h, held = some h → ∀ d ∈ done, d.key.val < h.key.val

private theorem fold_snoc (seen : List layer.Claim) (c : layer.Claim) :
    folded (seen ++ [c]) = placed c (folded seen) := by simp [folded]

private theorem scan_first {seen done : List layer.Claim} (inv : Scan seen done none)
    (c : layer.Claim) : Scan (seen ++ [c]) done (some c) := by
  have empty := inv.2.1 rfl
  subst done
  have won : folded seen = [] := by simpa using inv.1.symm
  simp [Scan, fold_snoc, won, placed]

private theorem scan_same {seen done : List layer.Claim} {h c : layer.Claim}
    (inv : Scan seen done (some h)) (eq : h.key = c.key) :
    Scan (seen ++ [c]) done (some (laterOf h c)) := by
  have small := inv.2.2 h rfl
  have hsmall : ∀ d ∈ done, d.key.val < c.key.val := eq ▸ small
  have key := laterOf_key eq
  refine ⟨?_, by simp, ?_⟩
  · rw [fold_snoc, ← inv.1, placed_after _ _ _ hsmall]
    simp [placed, eq]
  · intro w hw d hd
    cases hw
    rw [key, ← eq]
    exact small d hd

private theorem scan_boundary {seen done : List layer.Claim} {h c : layer.Claim}
    (inv : Scan seen done (some h)) (lt : h.key.val < c.key.val) :
    Scan (seen ++ [c]) (done ++ [h]) (some c) := by
  have small : ∀ d ∈ done ++ [h], d.key.val < c.key.val := by
    intro d hd
    rcases List.mem_append.mp hd with hd | hd
    · exact lt_trans (inv.2.2 h rfl d hd) lt
    · simpa [List.mem_singleton.mp hd] using lt
  refine ⟨?_, by simp, ?_⟩
  · rw [fold_snoc]
    have won : folded seen = (done ++ [h]) ++ [] := by simpa using inv.1.symm
    rw [won, placed_after c (done ++ [h]) [] small, placed]
    rfl
  · intro w hw
    cases hw
    exact small

/-- Completed groups and the one pending claim, before the final flush. -/
private def advance (s : List layer.Claim × Option layer.Claim) (c : layer.Claim) :
    List layer.Claim × Option layer.Claim :=
  match s.2 with
  | none => (s.1, some c)
  | some h => if h.key = c.key then (s.1, some (laterOf h c)) else (s.1 ++ [h], some c)

private def summary (cs : List layer.Claim) := cs.foldl advance ([], none)

private theorem summary_snoc (cs : List layer.Claim) (c : layer.Claim) :
    summary (cs ++ [c]) = advance (summary cs) c := by simp [summary]

private theorem summary_size (cs : List layer.Claim) :
    (summary cs).1.length + (summary cs).2.toList.length ≤ cs.length := by
  induction cs using List.reverseRecOn with
  | nil => simp [summary]
  | append_singleton l c ih =>
    rw [summary_snoc]
    cases e : summary l with
    | mk done held =>
      rw [e] at ih
      cases held <;> simp_all [advance]
      split <;> simp_all <;> omega

private theorem summary_correct (cs : List layer.Claim)
    (sorted : cs.Pairwise (fun a b => a.key.val ≤ b.key.val)) :
    Scan cs (summary cs).1 (summary cs).2 := by
  induction cs using List.reverseRecOn with
  | nil => simp [Scan, summary, folded]
  | append_singleton l c ih =>
    obtain ⟨hl, _, bound⟩ := List.pairwise_append.mp sorted
    have prev := ih hl
    rw [summary_snoc]
    cases e : summary l with
    | mk done held =>
      rw [e] at prev
      cases held with
      | none => exact scan_first prev c
      | some h =>
        by_cases eq : h.key = c.key
        · simpa [advance, eq] using scan_same prev eq
        · have member : h ∈ folded l := by rw [← prev.1]; simp
          have le := bound h ((latest_folded l).2.1 h member).1 c List.mem_cons_self
          have lt : h.key.val < c.key.val := by scalar_tac
          simpa [advance, eq] using scan_boundary prev lt

theorem grouped_loop_spec (cs : Slice layer.Claim) (i : Usize)
    (done : alloc.vec.Vec layer.Claim) (held : Option layer.Claim)
    (hi : i.val ≤ cs.val.length) (hstate : (done.val, held) = summary (cs.val.take i.val)) :
    layer.grouped_loop i cs done held ⦃ r => (r.1.val, r.2) = summary cs.val ⦄ := by
  unfold layer.grouped_loop
  apply loop.spec_decr_nat
    (fun s : Usize × alloc.vec.Vec layer.Claim × Option layer.Claim => cs.val.length - s.1.val)
    (fun s => s.1.val ≤ cs.val.length ∧ (s.2.1.val, s.2.2) = summary (cs.val.take s.1.val))
  · rintro ⟨i, done, held⟩ ⟨hi, hs⟩
    dsimp only at hi hs
    unfold layer.grouped_loop.body
    simp only [core.slice.Slice.get, core.slice.index.Usize.get, Slice.getElem?_Usize_eq]
    by_cases h : i.val < cs.val.length
    · let c := cs.val[i.val]
      rw [List.getElem?_eq_getElem h]
      have inc : (core.num.Usize.saturating_add i 1#usize).val = i.val + 1 := by
        have bound := cs.property
        have room : i.val + 1 ≤ Usize.max := by scalar_tac
        change (BitVec.ofNat UScalarTy.Usize.numBits (min (UScalar.max .Usize) (i.val + (1#usize).val))).toNat = _
        rw [UScalar.max_USize_eq]
        simp only [UScalar.ofNatCore_val_eq] at *
        rw [min_eq_right room, BitVec.toNat_ofNat, Nat.mod_eq_of_lt]
        rw [← UScalar.max_USize_eq, UScalar.max] at room
        omega
      have stepEq : summary (cs.val.take (i.val + 1)) = advance (done.val, held) c := by
        rw [List.take_add_one, List.getElem?_eq_getElem h]
        change summary (cs.val.take i.val ++ [c]) = _
        rw [summary_snoc, ← hs]
      have size := summary_size (cs.val.take i.val)
      rw [← hs] at size
      simp only [List.length_take, min_eq_left hi] at size
      cases held with
      | none => simp [lift, inc, stepEq, advance, c, h]; omega
      | some last =>
        by_cases eq : last.key = c.key
        · obtain ⟨w, run, hw⟩ := spec_exists_ok (later_spec last c)
          dsimp [c] at eq run hw
          simp [eq, run, hw, lift, inc, stepEq, advance, c, h]; omega
        · have room : done.val.length < Usize.max := by
            have bound := cs.property
            simp at size
            scalar_tac
          obtain ⟨out, run, hout⟩ := spec_exists_ok (alloc.vec.Vec.push_spec done last room)
          dsimp [c] at eq
          simp [eq, run, lift, inc, stepEq, advance, hout, c, h]; omega
    · have he : i.val = cs.val.length := by omega
      simp [he, hs] at *
  · exact ⟨hi, hstate⟩

/-- Total even for unsorted input: the translation completes every group. -/
theorem grouped_spec (cs : Slice layer.Claim) : layer.grouped cs ⦃ r =>
    r.val = (summary cs.val).1 ++ (summary cs.val).2.toList ⦄ := by
  unfold layer.grouped
  apply WP.spec_bind (grouped_loop_spec cs 0#usize _ none (by simp) (by simp [summary]))
  rintro ⟨done, held⟩ hs
  dsimp only at hs
  have size := summary_size cs.val
  rw [← hs] at size ⊢
  cases held with
  | none => simp
  | some last =>
    have bound := cs.property
    simp at size
    apply WP.spec_mono (alloc.vec.Vec.push_spec done last (by scalar_tac))
    simp

/-- The grouped scan on *any* key-sorted permutation returns precisely the
same vector as the unrestricted fold on the original sequence. MACH-1..3
therefore apply without assumptions about duplicates, layer order or ties. -/
theorem grouped_eq_winners (claims sorted : Slice layer.Claim)
    (hp : sorted.val.Perm claims.val)
    (hk : sorted.val.Pairwise (fun a b => a.key.val ≤ b.key.val)) :
    layer.grouped sorted = layer.winners claims := by
  obtain ⟨x, hx, vx⟩ := spec_exists_ok (grouped_spec sorted)
  obtain ⟨y, hy, vy⟩ := spec_exists_ok (winners_spec claims)
  have eq : x = y := by
    apply alloc.vec.Vec.ext
    rw [vx, vy, (summary_correct sorted.val hk).1]
    exact latest_unique hp (latest_folded _) (latest_folded _)
  rw [hx, hy, eq]

end Gripsack.Kernel.Layer
