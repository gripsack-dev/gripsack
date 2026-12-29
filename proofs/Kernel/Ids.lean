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

/-- Lexicographic strict order on 32-byte digests: `a` and `b` agree on all
    bytes before some position `k < 32` where `a[k] < b[k]`. -/
def DigestLt (a b : ids.Digest) : Prop :=
  ∃ k, ∃ hk : k < 32,
    (∀ j, j < k → a.bytes.val[j]? = b.bytes.val[j]?) ∧
    (∀ (ha : k < a.bytes.val.length) (hb : k < b.bytes.val.length),
      a.bytes.val[k].val < b.bytes.val[k].val)

/-- Non-strict lexicographic order on 32-byte digests. -/
def DigestLe (a b : ids.Digest) : Prop := DigestLt a b ∨ a = b

theorem digestLt_irrefl (a : ids.Digest) : ¬ DigestLt a a := by
  rintro ⟨k, hk, _, hlt⟩
  have ha : k < a.bytes.val.length := by simp; omega
  exact Nat.lt_irrefl _ (hlt ha ha)

theorem digestLt_asymm {a b : ids.Digest} (h1 : DigestLt a b) : ¬ DigestLt b a := by
  intro h2
  obtain ⟨k1, hk1, hp1, hlt1⟩ := h1
  obtain ⟨k2, hk2, hp2, hlt2⟩ := h2
  have ha1 : k1 < a.bytes.val.length := by simp; omega
  have hb1 : k1 < b.bytes.val.length := by simp; omega
  have ha2 : k2 < a.bytes.val.length := by simp; omega
  have hb2 : k2 < b.bytes.val.length := by simp; omega
  rcases Nat.lt_trichotomy k1 k2 with hlt | rfl | hgt
  · have heq := hp2 k1 hlt
    rw [List.getElem?_eq_getElem hb1, List.getElem?_eq_getElem ha1] at heq
    have hbyte := Option.some.inj heq
    have hlt' := hlt1 ha1 hb1
    rw [hbyte] at hlt'
    exact Nat.lt_irrefl _ hlt'
  · exact Nat.lt_asymm (hlt1 ha1 hb1) (hlt2 hb2 ha2)
  · have heq := hp1 k2 hgt
    rw [List.getElem?_eq_getElem ha2, List.getElem?_eq_getElem hb2] at heq
    have hbyte := Option.some.inj heq
    have hlt' := hlt2 hb2 ha2
    rw [← hbyte] at hlt'
    exact Nat.lt_irrefl _ hlt'

theorem digestLt_trans {a b c : ids.Digest} (h1 : DigestLt a b) (h2 : DigestLt b c) :
    DigestLt a c := by
  obtain ⟨k1, hk1, hp1, hlt1⟩ := h1
  obtain ⟨k2, hk2, hp2, hlt2⟩ := h2
  have ha1 : k1 < a.bytes.val.length := by simp; omega
  have hb1 : k1 < b.bytes.val.length := by simp; omega
  have hc1 : k1 < c.bytes.val.length := by simp; omega
  have ha2 : k2 < a.bytes.val.length := by simp; omega
  have hb2 : k2 < b.bytes.val.length := by simp; omega
  have hc2 : k2 < c.bytes.val.length := by simp; omega
  rcases Nat.lt_trichotomy k1 k2 with hlt | rfl | hgt
  · refine ⟨k1, hk1, fun j hj => (hp1 j hj).trans (hp2 j (Nat.lt_trans hj hlt)), fun ha hc => ?_⟩
    have heq := hp2 k1 hlt
    rw [List.getElem?_eq_getElem hb1, List.getElem?_eq_getElem hc1] at heq
    have hbyte := Option.some.inj heq
    rw [← hbyte]
    exact hlt1 ha1 hb1
  · refine ⟨k1, hk1, fun j hj => (hp1 j hj).trans (hp2 j hj), fun ha hc => ?_⟩
    exact Nat.lt_trans (hlt1 ha1 hb1) (hlt2 hb1 hc1)
  · refine ⟨k2, hk2, fun j hj => (hp1 j (Nat.lt_trans hj hgt)).trans (hp2 j hj), fun ha hc => ?_⟩
    have heq := hp1 k2 hgt
    rw [List.getElem?_eq_getElem ha2, List.getElem?_eq_getElem hb2] at heq
    have hbyte := Option.some.inj heq
    rw [hbyte]
    exact hlt2 hb2 hc2

theorem digestLe_refl (a : ids.Digest) : DigestLe a a := Or.inr rfl

theorem digestLe_trans {a b c : ids.Digest} (h1 : DigestLe a b) (h2 : DigestLe b c) :
    DigestLe a c := by
  rcases h1 with h1 | rfl
  · rcases h2 with h2 | rfl
    · exact Or.inl (digestLt_trans h1 h2)
    · exact Or.inl h1
  · exact h2

theorem digestLt_of_le_of_lt {a b c : ids.Digest} (h1 : DigestLe a b) (h2 : DigestLt b c) :
    DigestLt a c := by
  rcases h1 with h1 | rfl
  · exact digestLt_trans h1 h2
  · exact h2

theorem digestLt_of_lt_of_le {a b c : ids.Digest} (h1 : DigestLt a b) (h2 : DigestLe b c) :
    DigestLt a c := by
  rcases h2 with h2 | rfl
  · exact digestLt_trans h1 h2
  · exact h1

/-- The byte loop of `Digest::lt`, from position `i`. -/
theorem Digest.lt_loop_spec (a b : ids.Digest) (i : Usize)
    (hi : i.val ≤ 32)
    (hprefix : ∀ j, j < i.val → a.bytes.val[j]? = b.bytes.val[j]?) :
    ids.Digest.lt_loop a b i ⦃ r => r ↔ DigestLt a b ⦄ := by
  unfold ids.Digest.lt_loop
  apply loop.spec_decr_nat (fun i : Usize => 32 - i.val)
    (fun i : Usize => i.val ≤ 32 ∧ ∀ j, j < i.val → a.bytes.val[j]? = b.bytes.val[j]?)
  · intro i ⟨hi, hprefix⟩
    unfold ids.Digest.lt_loop.body
    have hbytes : ids.DIGEST_BYTES = 32#usize := by
      simp [ids.DIGEST_BYTES]
    rw [hbytes]
    have ha : a.bytes.val.length = 32 := by simp
    have hb : b.bytes.val.length = 32 := by simp
    split_ifs with hlt
    · step as ⟨ x, hx ⟩
      step as ⟨ y, hy ⟩
      split_ifs with hne
      · simp only [WP.spec_ok]
        rw [bne_iff_ne] at hne
        have ha' : i.val < a.bytes.val.length := by scalar_tac
        have hb' : i.val < b.bytes.val.length := by scalar_tac
        constructor
        · intro hxy
          refine ⟨i.val, by scalar_tac, hprefix, fun _ _ => ?_⟩
          rw [← hx, ← hy]
          scalar_tac
        · rintro ⟨k, hk, hpk, hltk⟩
          have hki : k = i.val := by
            rcases Nat.lt_trichotomy k i.val with h1 | h2 | h3
            · have heq := hprefix k h1
              have hak : k < a.bytes.val.length := by omega
              have hbk : k < b.bytes.val.length := by omega
              rw [List.getElem?_eq_getElem hak, List.getElem?_eq_getElem hbk] at heq
              have hbyte := Option.some.inj heq
              have hlt' := hltk hak hbk
              rw [hbyte] at hlt'
              exact absurd hlt' (Nat.lt_irrefl _)
            · exact h2
            · have heq := hpk i.val h3
              rw [List.getElem?_eq_getElem ha', List.getElem?_eq_getElem hb', ← hx, ← hy] at heq
              exact absurd (Option.some.inj heq) hne
          subst hki
          have := hltk ha' hb'
          rw [← hx, ← hy] at this
          scalar_tac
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
    · simp only [WP.spec_ok, Bool.false_eq_true, false_iff]
      have h32 : i.val = 32 := by scalar_tac
      rintro ⟨k, hk, _, hltk⟩
      have heq := hprefix k (by omega)
      have hak : k < a.bytes.val.length := by omega
      have hbk : k < b.bytes.val.length := by omega
      rw [List.getElem?_eq_getElem hak, List.getElem?_eq_getElem hbk] at heq
      have hbyte := Option.some.inj heq
      have hlt' := hltk hak hbk
      rw [hbyte] at hlt'
      exact Nat.lt_irrefl _ hlt'
  · exact ⟨hi, hprefix⟩

/-- `Digest::lt` decides `DigestLt`. -/
theorem Digest.lt_spec (a b : ids.Digest) :
    ids.Digest.lt a b ⦃ r => r ↔ DigestLt a b ⦄ := by
  unfold ids.Digest.lt
  apply Digest.lt_loop_spec
  · simp
  · intro j hj; simp at hj

/-- Trichotomy for `DigestLt` via the first differing byte. -/
theorem digestLt_trichotomy (a b : ids.Digest) :
    DigestLt a b ∨ a = b ∨ DigestLt b a := by
  by_cases h : ∀ j, j < 32 → a.bytes.val[j]? = b.bytes.val[j]?
  · right; left
    obtain ⟨abytes⟩ := a
    obtain ⟨bbytes⟩ := b
    congr
    apply Aeneas.Std.Array.ext
    apply List.ext_getElem?
    intro j
    by_cases hj : j < 32
    · exact h j hj
    · simp_all
  · have hex : ∃ k, k < 32 ∧ a.bytes.val[k]? ≠ b.bytes.val[k]? := by
      simpa [not_forall] using h
    classical
    let k := Nat.find hex
    have hk_spec : k < 32 ∧ a.bytes.val[k]? ≠ b.bytes.val[k]? := Nat.find_spec hex
    have hk_min : ∀ j, j < k → a.bytes.val[j]? = b.bytes.val[j]? := by
      intro j hj
      by_contra hne
      exact Nat.find_min hex hj ⟨Nat.lt_trans hj hk_spec.1, hne⟩
    have ha : k < a.bytes.val.length := by simp; omega
    have hb : k < b.bytes.val.length := by simp; omega
    have hne : a.bytes.val[k].val ≠ b.bytes.val[k].val := by
      intro heq
      apply hk_spec.2
      rw [List.getElem?_eq_getElem ha, List.getElem?_eq_getElem hb]
      exact congrArg some (UScalar.eq_of_val_eq heq)
    rcases Nat.lt_or_gt_of_ne hne with hlt | hgt
    · left
      exact ⟨k, hk_spec.1, hk_min, fun _ _ => hlt⟩
    · right; right
      exact ⟨k, hk_spec.1, fun j hj => (hk_min j hj).symm, fun _ _ => hgt⟩

theorem digestLe_of_not_lt {a b : ids.Digest} (h : ¬ DigestLt b a) : DigestLe a b := by
  rcases digestLt_trichotomy a b with h1 | h2 | h3
  · exact Or.inl h1
  · exact Or.inr h2
  · exact absurd h3 h

/-- A total-correctness spec yields the value the call returns. -/
theorem spec_exists_ok {α : Type} {x : Result α} {P : α → Prop}
    (h : x ⦃ r => P r ⦄) : ∃ a, x = ok a ∧ P a := by
  cases x with
  | ret a => exact ⟨a, rfl, (WP.spec_ok a).mp h⟩
  | vis e k => exact absurd h (by simp [WP.spec_vis])
  | div => exact absurd h (by simp [WP.spec_div])


end Gripsack.Kernel
