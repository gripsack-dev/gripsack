import Extracted.GripsackKernel.Inputs
import Kernel.Glob

/-!
# Generalized hook inputs algebra (docs/spec/deploy.md, RFC 2026-12-27, #795, #813)

Proves:
- `HOOK-3` (`select_paths_spec`): total, exact, strictly ascending, order/duplication-invariant.
- `HOOK-5` (`canonicalize_spec`): total, strictly ascending by `(kind, key)`, idempotent,
  and permutation/duplication-invariant under consistent digests.
- `HOOK-6` (`diff_atoms_empty_iff_eq`): total, empty iff equal.
- `HOOK-7` (`schedule_hooks_spec`): total, topological permutation with min-ID tie-breaking
  (reducing to `[0..n)` when edgeless), and returns `Err` iff no topological ordering exists.
- `HOOK-8` (`decide_due_spec`): total, failed-predecessor blocking (even on repair), and
  exact classification of repair, unrecorded, up-to-date, and non-empty changed diffs.
-/

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Kernel.Inputs

@[simp]
private theorem deref_val {α : Type} (v : alloc.vec.Vec α) :
    (alloc.vec.Vec.deref v).val = v.val := by
  simp [alloc.vec.Vec.deref]

private theorem listN_toList_length {α : Type} :
    ∀ {n : Nat} (a : Data.ListN.ListN α n), a.toList.length = n
  | 0, .nil => rfl
  | _ + 1, .cons _ xs => congrArg Nat.succ (listN_toList_length xs)

private theorem listN_eq_of_toList {α : Type} :
    ∀ {n : Nat} {a b : Data.ListN.ListN α n}, a.toList = b.toList → a = b
  | 0, .nil, .nil, _ => rfl
  | _ + 1, .cons _ xs, .cons _ ys, h => by
    simp only [Data.ListN.ListN.toList, List.cons.injEq] at h
    rcases h with ⟨rfl, htail⟩
    rw [listN_eq_of_toList htail]

private theorem vec_eq_of_val {α : Type} {v1 v2 : alloc.vec.Vec α}
    (h : v1.val = v2.val) : v1 = v2 := by
  cases v1 with | mk s1 => cases v2 with | mk s2 =>
    cases s1 with | mk n1 l1 b1 => cases s2 with | mk n2 l2 b2 =>
      have htl : l1.toList = l2.toList := h
      have hn : n1 = n2 := by
        rw [← listN_toList_length l1, ← listN_toList_length l2, htl]
      subst hn
      congr 1; congr 1
      exact listN_eq_of_toList htl

private theorem array_eq_of_val {α : Type} {n : Usize} {a1 a2 : Array α n}
    (h : a1.val = a2.val) : a1 = a2 := by
  cases a1 with | mk l1 => cases a2 with | mk l2 =>
    congr 1
    exact listN_eq_of_toList h

/-! ## Ordering & equality helpers -/

/-- Canonical numeric discriminant for `InputKind`. -/
def kindTag : inputs.InputKind → Nat
  | .Script => 0
  | .Interpreter => 1
  | .CommandDir => 2
  | .HookEnv => 3
  | .Destination => 4
  | .Variable => 5
  | .Tool => 6
  | .Hook => 7
  | .WorkspaceFile => 8

theorem kindTag_inj {a b : inputs.InputKind} (h : kindTag a = kindTag b) : a = b := by
  cases a <;> cases b <;> simp [kindTag] at h ⊢

theorem kind_tag_spec (k : inputs.InputKind) :
    inputs.kind_tag k ⦃ t => t.val = kindTag k ⦄ := by
  cases k <;> simp [inputs.kind_tag, kindTag, WP.spec_ok]

theorem copy_kind_spec (k : inputs.InputKind) :
    inputs.copy_kind k ⦃ k' => k' = k ⦄ := by
  cases k <;> simp [inputs.copy_kind, WP.spec_ok]

theorem clone_bytes_spec (src : Slice U8) :
    inputs.clone_bytes src ⦃ v => v.val = src.val ⦄ := by
  unfold inputs.clone_bytes inputs.clone_bytes_loop
  apply loop.spec_decr_nat
    (fun s : (alloc.vec.Vec U8) × Usize => src.val.length - s.2.val)
    (fun s : (alloc.vec.Vec U8) × Usize =>
      s.2.val ≤ src.val.length ∧ s.1.val = src.val.take s.2.val)
  · rintro ⟨out, i⟩ ⟨hi_le, hout⟩
    unfold inputs.clone_bytes_loop.body
    dsimp only
    split_ifs with hlt
    · have hlt' : i.val < src.val.length := by scalar_tac
      have hout_len : out.val.length < Usize.max := by
        rw [hout, List.length_take]; scalar_tac
      step as ⟨ b, hb ⟩
      step as ⟨ out1, hout1 ⟩
      step as ⟨ i3, hi3 ⟩
      have hi3v : i3.val = i.val + 1 := by scalar_tac
      refine ⟨by omega, ?_, by scalar_tac⟩
      rw [hout1, hout, hi3v, List.take_succ_eq_append_getElem hlt', hb]
    · simp only [WP.spec_ok]
      have hi_eq : i.val = src.val.length := by scalar_tac
      rw [hout, hi_eq, List.take_length]
  · exact ⟨Nat.zero_le _, by simp⟩

theorem clone_atom_spec (atom : inputs.AtomDigest) :
    inputs.clone_atom atom ⦃ a => a = atom ⦄ := by
  unfold inputs.clone_atom
  step with copy_kind_spec as ⟨ ik, hik ⟩
  step with clone_bytes_spec as ⟨ v, hv ⟩
  simp only [deref_val] at hv
  cases atom
  simp only at hik hv
  subst hik
  congr 1
  exact vec_eq_of_val hv

theorem make_diff_spec (atom : inputs.AtomDigest) (op : inputs.DiffOp) :
    inputs.make_diff atom op ⦃ d => d.kind = atom.kind ∧ d.key.val = atom.key.val ∧ d.op = op ⦄ := by
  unfold inputs.make_diff
  step with copy_kind_spec as ⟨ ik, hik ⟩
  step with clone_bytes_spec as ⟨ v, hv ⟩
  simp only [deref_val] at hv
  simp only [hik, hv, and_self]

/-- Strict lexicographic order on byte lists. -/
def BytesLt : List U8 → List U8 → Prop
  | [], [] => False
  | [], _ :: _ => True
  | _ :: _, [] => False
  | a :: xs, b :: ys => a.val < b.val ∨ (a = b ∧ BytesLt xs ys)

theorem bytesLt_irrefl : ∀ xs, ¬ BytesLt xs xs
  | [] => fun h => h
  | a :: xs => by
    rintro (hlt | ⟨_, hrest⟩)
    · omega
    · exact bytesLt_irrefl xs hrest

theorem bytesLt_asymm : ∀ {xs ys}, BytesLt xs ys → ¬ BytesLt ys xs
  | [], [], h => h.elim
  | [], _ :: _, _ => fun h => h
  | _ :: _, [], h => absurd h id
  | a :: xs, b :: ys, h => by
    rintro (h1 | ⟨heq, h2⟩)
    · rcases h with hlt | ⟨rfl, _⟩ <;> omega
    · subst heq
      rcases h with hlt | ⟨_, hlt⟩
      · omega
      · exact bytesLt_asymm hlt h2

theorem bytesLt_trans : ∀ {xs ys zs}, BytesLt xs ys → BytesLt ys zs → BytesLt xs zs
  | [], _ :: _, _ :: _, _, _ => trivial
  | [], _ :: _, [], _, h => absurd h id
  | [], [], _, h, _ => absurd h id
  | _ :: _, [], _, h, _ => absurd h id
  | _ :: _, _ :: _, [], _, h => absurd h id
  | a :: xs, b :: ys, c :: zs, h1, h2 => by
    rcases h1 with hlt1 | ⟨rfl, hr1⟩
    · rcases h2 with hlt2 | ⟨rfl, _⟩
      · exact Or.inl (Nat.lt_trans hlt1 hlt2)
      · exact Or.inl hlt1
    · rcases h2 with hlt2 | ⟨rfl, hr2⟩
      · exact Or.inl hlt2
      · exact Or.inr ⟨rfl, bytesLt_trans hr1 hr2⟩

theorem bytesLt_trichotomy : ∀ xs ys, BytesLt xs ys ∨ xs = ys ∨ BytesLt ys xs
  | [], [] => Or.inr (Or.inl rfl)
  | [], _ :: _ => Or.inl trivial
  | _ :: _, [] => Or.inr (Or.inr trivial)
  | a :: xs, b :: ys => by
    by_cases hab : a.val < b.val
    · exact Or.inl (Or.inl hab)
    · by_cases hba : b.val < a.val
      · exact Or.inr (Or.inr (Or.inl hba))
      · have heq : a = b := by scalar_tac
        subst heq
        rcases bytesLt_trichotomy xs ys with h | rfl | h
        · exact Or.inl (Or.inr ⟨rfl, h⟩)
        · exact Or.inr (Or.inl rfl)
        · exact Or.inr (Or.inr (Or.inr ⟨rfl, h⟩))

theorem bytesLt_iff_drop (xs ys : List U8) (i : Nat)
    (hi_x : i ≤ xs.length) (hi_y : i ≤ ys.length)
    (heq : ∀ j (hj : j < i),
      xs[j]'(Nat.lt_of_lt_of_le hj hi_x) = ys[j]'(Nat.lt_of_lt_of_le hj hi_y)) :
    BytesLt xs ys ↔ BytesLt (xs.drop i) (ys.drop i) := by
  induction i generalizing xs ys with
  | zero => simp
  | succ k ih =>
    cases xs with
    | nil => simp at hi_x
    | cons a xs =>
      cases ys with
      | nil => simp at hi_y
      | cons b ys =>
        have hab : a = b := heq 0 (Nat.zero_lt_succ k)
        subst hab
        simp only [List.drop_succ_cons, BytesLt]
        have hlt_false : ¬ (a.val < a.val) := Nat.lt_irrefl _
        simp only [hlt_false, false_or, true_and]
        exact ih xs ys (Nat.le_of_succ_le_succ hi_x) (Nat.le_of_succ_le_succ hi_y)
          (fun j hj => heq (j + 1) (Nat.succ_lt_succ hj))

theorem bytes_same_spec (a b : Slice U8) :
    inputs.bytes_same a b ⦃ r => r = true ↔ a.val = b.val ⦄ := by
  unfold inputs.bytes_same
  dsimp only
  split_ifs with hne
  · simp only [WP.spec_ok]
    constructor
    · intro h; cases h
    · intro heq
      have hlen : a.val.length = b.val.length := by rw [heq]
      have : a.len = b.len := by scalar_tac
      simp [this] at hne
  · simp only [bne_iff_ne, ne_eq, not_not] at hne
    have hlen : a.val.length = b.val.length := by scalar_tac
    unfold inputs.bytes_same_loop
    apply loop.spec_decr_nat
      (fun i : Usize => a.val.length - i.val)
      (fun i : Usize =>
        ∃ hi : i.val ≤ a.val.length,
        ∀ j (hj : j < i.val),
          a.val[j]'(Nat.lt_of_lt_of_le hj hi) =
          b.val[j]'(by rw [← hlen]; exact Nat.lt_of_lt_of_le hj hi))
    · intro i ⟨hi_le, hprev⟩
      unfold inputs.bytes_same_loop.body
      dsimp only
      split_ifs with hlt
      · have hlt' : i.val < a.val.length := by scalar_tac
        step as ⟨ x, hx ⟩
        step as ⟨ y, hy ⟩
        split_ifs with hxy
        · simp only [WP.spec_ok]
          constructor
          · intro h; cases h
          · intro heq
            have : x = y := by rw [hx, hy]; simp [heq]
            simp [this] at hxy
        · simp only [bne_iff_ne, ne_eq, not_not] at hxy
          step as ⟨ i4, hi4 ⟩
          have hi4v : i4.val = i.val + 1 := by scalar_tac
          refine ⟨⟨by omega, ?_⟩, by scalar_tac⟩
          intro j hj
          by_cases hji : j < i.val
          · exact hprev j hji
          · have hjeq : j = i.val := by omega
            subst hjeq
            rw [← hx, ← hy, hxy]
      · simp only [WP.spec_ok]
        have hi_eq : i.val = a.val.length := by scalar_tac
        constructor
        · intro _
          exact List.ext_getElem hlen (fun j hj _ => hprev j (by omega))
        · intro _; trivial
    · exact ⟨Nat.zero_le _, fun _ hj => by scalar_tac⟩

theorem bytes_lt_spec (a b : Slice U8) :
    inputs.bytes_lt a b ⦃ r => r = true ↔ BytesLt a.val b.val ⦄ := by
  unfold inputs.bytes_lt inputs.bytes_lt_loop
  apply loop.spec_decr_nat
    (fun i : Usize => a.val.length - i.val)
    (fun i : Usize =>
      ∃ hi_a : i.val ≤ a.val.length, ∃ hi_b : i.val ≤ b.val.length,
      ∀ j (hj : j < i.val),
        a.val[j]'(Nat.lt_of_lt_of_le hj hi_a) =
        b.val[j]'(Nat.lt_of_lt_of_le hj hi_b))
  · intro i ⟨hi_a, hi_b, hprev⟩
    unfold inputs.bytes_lt_loop.body
    dsimp only
    by_cases hlt_a : i < a.len
    · simp only [hlt_a, ↓reduceIte]
      have hlt_a' : i.val < a.val.length := by scalar_tac
      by_cases hlt_b : i < b.len
      · simp only [hlt_b, ↓reduceIte]
        have hlt_b' : i.val < b.val.length := by scalar_tac
        step as ⟨ x, hx ⟩
        step as ⟨ y, hy ⟩
        split_ifs with hxy
        · simp only [WP.spec_ok, decide_eq_true_eq]
          rw [bytesLt_iff_drop a.val b.val i.val hi_a hi_b hprev]
          rw [List.drop_eq_getElem_cons hlt_a', List.drop_eq_getElem_cons hlt_b', hx, hy]
          simp only [BytesLt]
          have hne : x ≠ y := bne_iff_ne.mp hxy
          constructor
          · intro h; left; scalar_tac
          · rintro (h | ⟨heq, _⟩)
            · scalar_tac
            · rw [← hx, ← hy] at heq; exact absurd heq hne
        · simp only [bne_iff_ne, ne_eq, not_not] at hxy
          step as ⟨ i5, hi5 ⟩
          have hi5v : i5.val = i.val + 1 := by scalar_tac
          refine ⟨⟨by omega, by omega, ?_⟩, by scalar_tac⟩
          intro j hj
          by_cases hji : j < i.val
          · exact hprev j hji
          · have hjeq : j = i.val := by omega
            subst hjeq
            rw [← hx, ← hy, hxy]
      · simp only [hlt_b, ↓reduceIte, WP.spec_ok, decide_eq_true_eq]
        have hi_eq : i.val = b.val.length := by scalar_tac
        rw [bytesLt_iff_drop a.val b.val i.val hi_a hi_b hprev]
        have hdnil : b.val.drop i.val = [] := by rw [hi_eq, List.drop_length]
        rw [List.drop_eq_getElem_cons hlt_a', hdnil]
        simp only [BytesLt]
        constructor
        · intro h; scalar_tac
        · intro h; cases h
    · simp only [hlt_a, ↓reduceIte, WP.spec_ok, decide_eq_true_eq]
      have hi_eq : i.val = a.val.length := by scalar_tac
      rw [bytesLt_iff_drop a.val b.val i.val hi_a hi_b hprev]
      rw [hi_eq, List.drop_length]
      by_cases hlt_b : a.val.length < b.val.length
      · rw [List.drop_eq_getElem_cons hlt_b]
        simp only [BytesLt]
        constructor
        · intro _; trivial
        · intro _; scalar_tac
      · have hge : b.val.length ≤ a.val.length := by omega
        rw [List.drop_eq_nil_of_le hge]
        simp only [BytesLt]
        constructor
        · intro h; scalar_tac
        · intro h; cases h
  · exact ⟨Nat.zero_le _, Nat.zero_le _, fun _ hj => by scalar_tac⟩

theorem digest_same_spec (a b : Array U8 32#usize) :
    inputs.digest_same a b ⦃ r => r = true ↔ a = b ⦄ := by
  have ha32 : a.val.length = 32 := by have := a.property; scalar_tac
  have hb32 : b.val.length = 32 := by have := b.property; scalar_tac
  unfold inputs.digest_same inputs.digest_same_loop
  apply loop.spec_decr_nat
    (fun i : Usize => 32 - i.val)
    (fun i : Usize =>
      ∃ hi : i.val ≤ 32,
      ∀ j (hj : j < i.val),
        a.val[j]'(by omega) = b.val[j]'(by omega))
  · intro i ⟨hi_le, hprev⟩
    unfold inputs.digest_same_loop.body
    split_ifs with hlt
    · have hlt' : i.val < 32 := by scalar_tac
      step as ⟨ x, hx ⟩
      step as ⟨ y, hy ⟩
      split_ifs with hxy
      · simp only [WP.spec_ok]
        constructor
        · intro h; cases h
        · intro heq
          subst heq
          have : x = y := by rw [hx, hy]
          simp [this] at hxy
      · simp only [bne_iff_ne, ne_eq, not_not] at hxy
        step as ⟨ i3, hi3 ⟩
        have hi3v : i3.val = i.val + 1 := by scalar_tac
        refine ⟨⟨by omega, ?_⟩, by scalar_tac⟩
        intro j hj
        by_cases hji : j < i.val
        · exact hprev j hji
        · have hjeq : j = i.val := by omega
          subst hjeq
          rw [← hx, ← hy, hxy]
    · simp only [WP.spec_ok]
      have hi_eq : i.val = 32 := by scalar_tac
      constructor
      · intro _
        apply array_eq_of_val
        exact List.ext_getElem (by omega) (fun j hj _ => hprev j (by omega))
      · intro _; trivial
  · exact ⟨Nat.zero_le _, fun _ hj => by scalar_tac⟩

/-- Strict total order on `(kind, key)` of `AtomDigest`. -/
def AtomKeyLt (a b : inputs.AtomDigest) : Prop :=
  kindTag a.kind < kindTag b.kind ∨
    (a.kind = b.kind ∧ BytesLt a.key.val b.key.val)

/-- Equality on `(kind, key)` of `AtomDigest`. -/
def AtomKeyEq (a b : inputs.AtomDigest) : Prop :=
  a.kind = b.kind ∧ a.key.val = b.key.val

theorem atomKeyLt_irrefl (a : inputs.AtomDigest) : ¬ AtomKeyLt a a := by
  rintro (h | ⟨_, h⟩)
  · omega
  · exact bytesLt_irrefl _ h

theorem atomKeyLt_asymm {a b : inputs.AtomDigest} (h : AtomKeyLt a b) : ¬ AtomKeyLt b a := by
  rintro (h1 | ⟨hk, hb⟩)
  · rcases h with h2 | ⟨hk2, _⟩
    · omega
    · rw [hk2] at h1; omega
  · rcases h with h2 | ⟨_, hb2⟩
    · rw [hk] at h2; omega
    · exact bytesLt_asymm hb2 hb

theorem atomKeyLt_trans {a b c : inputs.AtomDigest}
    (h1 : AtomKeyLt a b) (h2 : AtomKeyLt b c) : AtomKeyLt a c := by
  rcases h1 with hk1 | ⟨heq1, hb1⟩
  · rcases h2 with hk2 | ⟨heq2, _⟩
    · exact Or.inl (Nat.lt_trans hk1 hk2)
    · exact Or.inl (by rw [← heq2]; exact hk1)
  · rcases h2 with hk2 | ⟨heq2, hb2⟩
    · exact Or.inl (by rw [heq1]; exact hk2)
    · exact Or.inr ⟨heq1.trans heq2, bytesLt_trans hb1 hb2⟩

theorem atomKey_trichotomy (a b : inputs.AtomDigest) :
    AtomKeyLt a b ∨ AtomKeyEq a b ∨ AtomKeyLt b a := by
  by_cases h1 : kindTag a.kind < kindTag b.kind
  · exact Or.inl (Or.inl h1)
  · by_cases h2 : kindTag b.kind < kindTag a.kind
    · exact Or.inr (Or.inr (Or.inl h2))
    · have hk : a.kind = b.kind := kindTag_inj (by omega)
      rcases bytesLt_trichotomy a.key.val b.key.val with hb | hbe | hb
      · exact Or.inl (Or.inr ⟨hk, hb⟩)
      · exact Or.inr (Or.inl ⟨hk, hbe⟩)
      · exact Or.inr (Or.inr (Or.inr ⟨hk.symm, hb⟩))

theorem key_lt_spec (ak : inputs.InputKind) (akey : Slice U8)
    (bk : inputs.InputKind) (bkey : Slice U8) :
    inputs.key_lt ak akey bk bkey ⦃ r =>
      r = true ↔ kindTag ak < kindTag bk ∨ (ak = bk ∧ BytesLt akey.val bkey.val) ⦄ := by
  unfold inputs.key_lt
  step with kind_tag_spec as ⟨ ka, hka ⟩
  step with kind_tag_spec as ⟨ kb, hkb ⟩
  split_ifs with hne
  · simp only [WP.spec_ok, decide_eq_true_eq]
    have hkne : kindTag ak ≠ kindTag bk := by
      intro heq
      have : ka = kb := by scalar_tac
      simp [this] at hne
    constructor
    · intro h; left; scalar_tac
    · rintro (h | ⟨rfl, _⟩)
      · scalar_tac
      · exact absurd rfl hkne
  · simp only [bne_iff_ne, ne_eq, not_not] at hne
    have hkeq : ak = bk := kindTag_inj (by scalar_tac)
    step with bytes_lt_spec as ⟨ rb, hrb ⟩
    rw [hrb]
    subst hkeq
    simp

theorem key_same_spec (ak : inputs.InputKind) (akey : Slice U8)
    (bk : inputs.InputKind) (bkey : Slice U8) :
    inputs.key_same ak akey bk bkey ⦃ r => r = true ↔ ak = bk ∧ akey.val = bkey.val ⦄ := by
  unfold inputs.key_same
  step with kind_tag_spec as ⟨ ka, hka ⟩
  step with kind_tag_spec as ⟨ kb, hkb ⟩
  split_ifs with heq
  · have hkeq : ak = bk := kindTag_inj (by scalar_tac)
    step with bytes_same_spec as ⟨ rb, hrb ⟩
    rw [hrb, hkeq]
    simp
  · simp only [WP.spec_ok]
    constructor
    · intro h; cases h
    · rintro ⟨rfl, _⟩
      have : ka = kb := by scalar_tac
      exact False.elim (heq this)

theorem atom_key_lt_spec (a b : inputs.AtomDigest) :
    inputs.atom_key_lt a b ⦃ r => r = true ↔ AtomKeyLt a b ⦄ := by
  unfold inputs.atom_key_lt
  step with key_lt_spec as ⟨ r, hr ⟩
  simp only [deref_val] at hr
  exact hr

theorem atom_key_same_spec (a b : inputs.AtomDigest) :
    inputs.atom_key_same a b ⦃ r => r = true ↔ AtomKeyEq a b ⦄ := by
  unfold inputs.atom_key_same
  step with key_same_spec as ⟨ r, hr ⟩
  simp only [deref_val] at hr
  exact hr

/-- Canonical atom ordering: strictly ascending by `(kind, key)`. -/
def StrictlySortedAtoms (l : List inputs.AtomDigest) : Prop :=
  l.Pairwise AtomKeyLt

theorem strictlySorted_eq_of_mem_iff {l1 l2 : List inputs.AtomDigest}
    (h1 : StrictlySortedAtoms l1) (h2 : StrictlySortedAtoms l2)
    (hmem : ∀ a, a ∈ l1 ↔ a ∈ l2) : l1 = l2 := by
  induction l1 generalizing l2 with
  | nil =>
    cases l2 with
    | nil => rfl
    | cons b t2 => exact absurd ((hmem b).mpr (by simp)) (by simp)
  | cons a t1 ih =>
    cases l2 with
    | nil => exact absurd ((hmem a).mp (by simp)) (by simp)
    | cons b t2 =>
      rcases List.pairwise_cons.mp h1 with ⟨ha1, ht1⟩
      rcases List.pairwise_cons.mp h2 with ⟨hb2, ht2⟩
      have ha_in : a ∈ b :: t2 := (hmem a).mp (by simp)
      have hb_in : b ∈ a :: t1 := (hmem b).mpr (by simp)
      have hab : a = b := by
        rcases List.mem_cons.mp ha_in with rfl | ha_t2
        · rfl
        · rcases List.mem_cons.mp hb_in with rfl | hb_t1
          · rfl
          · exact absurd (hb2 a ha_t2) (atomKeyLt_asymm (ha1 b hb_t1))
      subst hab
      congr 1
      apply ih ht1 ht2
      intro x
      constructor
      · intro hx
        have hxa : x ≠ a := fun h => by subst h; exact atomKeyLt_irrefl x (ha1 x hx)
        have := (hmem x).mp (List.mem_cons_of_mem a hx)
        rcases List.mem_cons.mp this with rfl | hxt2
        · exact absurd rfl hxa
        · exact hxt2
      · intro hx
        have hxa : x ≠ a := fun h => by subst h; exact atomKeyLt_irrefl x (hb2 x hx)
        have := (hmem x).mpr (List.mem_cons_of_mem a hx)
        rcases List.mem_cons.mp this with rfl | hxt1
        · exact absurd rfl hxa
        · exact hxt1

/-! ## `select_paths` (`HOOK-3`) -/

theorem any_pattern_matches_spec
    (patterns : Slice (alloc.vec.Vec (alloc.vec.Vec U8)))
    (candidate : Slice (alloc.vec.Vec U8)) :
    inputs.any_pattern_matches patterns candidate ⦃ b =>
      b = true ↔ ∃ p ∈ patterns.val,
        Glob.PathMatch (p.val.map (fun v => v.val)) (Glob.pathBytes candidate) ⦄ := by
  unfold inputs.any_pattern_matches inputs.any_pattern_matches_loop
  apply loop.spec_decr_nat
    (fun j : Usize => patterns.val.length - j.val)
    (fun j : Usize =>
      ∃ hj : j.val ≤ patterns.val.length,
      ∀ k (hk : k < j.val),
        ¬ Glob.PathMatch
            ((patterns.val[k]'(Nat.lt_of_lt_of_le hk hj)).val.map (fun v => v.val))
            (Glob.pathBytes candidate))
  · intro j ⟨hj_le, hprev⟩
    unfold inputs.any_pattern_matches_loop.body
    dsimp only
    split_ifs with hlt
    · have hlt' : j.val < patterns.val.length := by scalar_tac
      step as ⟨ v, hv ⟩
      step with Glob.path_iff as ⟨ b, hb ⟩
      simp only [Glob.pathBytes, deref_val] at hb
      split_ifs with hm
      · simp only [WP.spec_ok]
        have hpm := hb.mp hm
        exact ⟨fun _ => ⟨v, hv ▸ List.getElem_mem hlt', hpm⟩, fun _ => trivial⟩
      · step as ⟨ j1, hj1 ⟩
        have hj1v : j1.val = j.val + 1 := by scalar_tac
        refine ⟨⟨by omega, ?_⟩, by scalar_tac⟩
        intro k hk
        by_cases hkj : k < j.val
        · exact hprev k hkj
        · have hkeq : k = j.val := by omega
          subst hkeq
          intro hpm
          apply hm
          apply hb.mpr
          rw [hv]
          exact hpm
    · simp only [WP.spec_ok]
      have hj_eq : j.val = patterns.val.length := by scalar_tac
      constructor
      · intro h; cases h
      · rintro ⟨p, hp, hpm⟩
        rcases List.getElem_of_mem hp with ⟨k, hk, rfl⟩
        exact False.elim (hprev k (by omega) hpm)
  · exact ⟨Nat.zero_le _, fun _ hk => by scalar_tac⟩

private theorem select_paths_core
    (patterns candidates : Slice (alloc.vec.Vec (alloc.vec.Vec U8))) :
    inputs.select_paths patterns candidates ⦃ out =>
      (∀ i : Usize, i ∈ out.val ↔
        ∃ (hi : i.val < candidates.val.length),
          ∃ p ∈ patterns.val,
            Glob.PathMatch (p.val.map (fun v => v.val))
              ((candidates.val[i.val]'hi).val.map (fun v => v.val))) ∧
      (∀ a b (ha : a < b) (hb : b < out.val.length),
        (out.val[a]'(Nat.lt_trans ha hb)).val < (out.val[b]'hb).val) ⦄ := by
  unfold inputs.select_paths inputs.select_paths_loop
  apply loop.spec_decr_nat
    (fun s : (alloc.vec.Vec Usize) × Usize => candidates.val.length - s.2.val)
    (fun s : (alloc.vec.Vec Usize) × Usize =>
      ∃ hi_le : s.2.val ≤ candidates.val.length,
      s.1.val.length ≤ s.2.val ∧
      (∀ idx : Usize, idx ∈ s.1.val ↔
        ∃ (hi : idx.val < s.2.val),
          ∃ p ∈ patterns.val,
            Glob.PathMatch (p.val.map (fun v => v.val))
              ((candidates.val[idx.val]'(Nat.lt_of_lt_of_le hi hi_le)).val.map (fun v => v.val))) ∧
      (∀ a b (ha : a < b) (hb : b < s.1.val.length),
        (s.1.val[a]'(Nat.lt_trans ha hb)).val < (s.1.val[b]'hb).val))
  · rintro ⟨out, i⟩ ⟨hi_le, hout_le, hmem, hasc⟩
    dsimp only at hi_le hout_le hmem hasc
    unfold inputs.select_paths_loop.body
    dsimp only
    split_ifs with hlt
    · have hlt' : i.val < candidates.val.length := by scalar_tac
      step as ⟨ v, hv ⟩
      step with any_pattern_matches_spec as ⟨ b, hb ⟩
      simp only [Glob.pathBytes, deref_val] at hb
      have hpm_iff : b = true ↔ ∃ p ∈ patterns.val,
          Glob.PathMatch (p.val.map (fun v => v.val))
            ((candidates.val[i.val]'hlt').val.map (fun v => v.val)) := by
        rw [hb, hv]
      have hout_room : out.val.length < Usize.max := by scalar_tac
      change (do
        let out1 ← if b then alloc.vec.Vec.push out i else ok out
        let i2 ← i + 1#usize
        ok (ControlFlow.cont (out1, i2))) ⦃ _ ⦄
      split_ifs with hmatch
      · step as ⟨ out1, hout1 ⟩
        step as ⟨ i2, hi2 ⟩
        have hi2v : i2.val = i.val + 1 := by scalar_tac
        refine ⟨⟨by omega, by rw [hout1, List.length_append]; simp; omega, ?_, ?_⟩, by scalar_tac⟩
        · intro idx
          rw [hout1, List.mem_append, List.mem_singleton, hmem]
          constructor
          · rintro (⟨hidx, hpat⟩ | rfl)
            · exact ⟨by omega, hpat⟩
            · exact ⟨by omega, hpm_iff.mp hmatch⟩
          · rintro ⟨hidx, hpat⟩
            by_cases hlt_i : idx.val < i.val
            · exact Or.inl ⟨hlt_i, hpat⟩
            · right; scalar_tac
        · intro a b' ha hb'
          rw [hout1, List.length_append, List.length_singleton] at hb'
          have ha_lt : a < out.val.length := by omega
          have hget_a : out1.val[a]'(by rw [hout1, List.length_append]; simp; omega) =
              out.val[a]'ha_lt := by
            simp only [hout1, List.getElem_append_left ha_lt]
          rw [hget_a]
          by_cases hb_lt : b' < out.val.length
          · have hget_b : out1.val[b']'(by rw [hout1, List.length_append]; simp; omega) =
                out.val[b']'hb_lt := by
              simp only [hout1, List.getElem_append_left hb_lt]
            rw [hget_b]
            exact hasc a b' ha hb_lt
          · have hbeq : b' = out.val.length := by omega
            subst hbeq
            have hget_b : out1.val[out.val.length]'(by rw [hout1, List.length_append]; simp) = i := by
              simp [hout1]
            rw [hget_b]
            have hmem_a : out.val[a]'ha_lt ∈ out.val := List.getElem_mem ha_lt
            rcases (hmem _).mp hmem_a with ⟨hlt_a, _⟩
            exact hlt_a
      · simp only [bind_ok]
        step as ⟨ i2, hi2 ⟩
        have hi2v : i2.val = i.val + 1 := by scalar_tac
        refine ⟨⟨by omega, by omega, ?_, hasc⟩, by scalar_tac⟩
        intro idx
        rw [hmem]
        constructor
        · rintro ⟨hidx, hpat⟩; exact ⟨by omega, hpat⟩
        · rintro ⟨hidx, hpat⟩
          by_cases hlt_i : idx.val < i.val
          · exact ⟨hlt_i, hpat⟩
          · have heq : idx.val = i.val := by omega
            have : idx = i := by scalar_tac
            subst this
            exact absurd (hpm_iff.mpr hpat) hmatch
    · simp only [WP.spec_ok]
      have hi_eq : i.val = candidates.val.length := by scalar_tac
      refine ⟨?_, hasc⟩
      intro idx
      rw [hmem]
      constructor
      · rintro ⟨h1, h2⟩; exact ⟨by omega, h2⟩
      · rintro ⟨h1, h2⟩; exact ⟨by omega, h2⟩
  · refine ⟨Nat.zero_le _, Nat.zero_le _, ?_, ?_⟩
    · intro _
      constructor
      · intro h; cases h
      · rintro ⟨h, _⟩; scalar_tac
    · intro _ _ _ hb; simp at hb

private theorem strictly_asc_usize_eq_of_mem_iff {l1 l2 : List Usize}
    (h1 : ∀ a b (ha : a < b) (hb : b < l1.length),
      (l1[a]'(Nat.lt_trans ha hb)).val < (l1[b]'hb).val)
    (h2 : ∀ a b (ha : a < b) (hb : b < l2.length),
      (l2[a]'(Nat.lt_trans ha hb)).val < (l2[b]'hb).val)
    (hmem : ∀ x, x ∈ l1 ↔ x ∈ l2) : l1 = l2 := by
  have to_pw : ∀ l : List Usize,
      (∀ a b (ha : a < b) (hb : b < l.length),
        (l[a]'(Nat.lt_trans ha hb)).val < (l[b]'hb).val) →
      l.Pairwise (fun x y => x.val < y.val) := by
    intro l hl
    rw [List.pairwise_iff_getElem]
    intro a b ha hb hab
    exact hl a b hab hb
  have pw1 := to_pw l1 h1
  have pw2 := to_pw l2 h2
  clear h1 h2 to_pw
  induction l1 generalizing l2 with
  | nil =>
    cases l2 with
    | nil => rfl
    | cons b t2 => exact absurd ((hmem b).mpr (by simp)) (by simp)
  | cons a t1 ih =>
    cases l2 with
    | nil => exact absurd ((hmem a).mp (by simp)) (by simp)
    | cons b t2 =>
      rcases List.pairwise_cons.mp pw1 with ⟨ha1, ht1⟩
      rcases List.pairwise_cons.mp pw2 with ⟨hb2, ht2⟩
      have hab : a = b := by
        rcases List.mem_cons.mp ((hmem a).mp (by simp)) with rfl | ha_t2
        · rfl
        · rcases List.mem_cons.mp ((hmem b).mpr (by simp)) with rfl | hb_t1
          · rfl
          · have hlt1 := ha1 b hb_t1
            have hlt2 := hb2 a ha_t2
            omega
      subst hab
      congr 1
      apply ih _ ht1 ht2
      intro x
      constructor
      · intro hx
        have hxa : x ≠ a := fun h => by subst h; have := ha1 x hx; omega
        rcases List.mem_cons.mp ((hmem x).mp (List.mem_cons_of_mem a hx)) with rfl | hxt2
        · exact absurd rfl hxa
        · exact hxt2
      · intro hx
        have hxa : x ≠ a := fun h => by subst h; have := hb2 x hx; omega
        rcases List.mem_cons.mp ((hmem x).mpr (List.mem_cons_of_mem a hx)) with rfl | hxt1
        · exact absurd rfl hxa
        · exact hxt1

/-- `select_paths` is total, exact, strictly ascending, and invariant under
    pattern permutation or duplication (`HOOK-3`). -/
theorem select_paths_spec
    (patterns candidates : Slice (alloc.vec.Vec (alloc.vec.Vec U8))) :
    inputs.select_paths patterns candidates ⦃ out =>
      (∀ i : Usize, i ∈ out.val ↔
        ∃ (hi : i.val < candidates.val.length),
          ∃ p ∈ patterns.val,
            Glob.PathMatch (p.val.map (fun v => v.val))
              ((candidates.val[i.val]'hi).val.map (fun v => v.val))) ∧
      (∀ a b (ha : a < b) (hb : b < out.val.length),
        (out.val[a]'(Nat.lt_trans ha hb)).val < (out.val[b]'hb).val) ∧
      (∀ patterns' : Slice (alloc.vec.Vec (alloc.vec.Vec U8)),
        (∀ p, p ∈ patterns.val ↔ p ∈ patterns'.val) →
        inputs.select_paths patterns' candidates ⦃ out' => out'.val = out.val ⦄) ⦄ := by
  step with select_paths_core as ⟨ out, hmem, hasc ⟩
  refine ⟨hmem, hasc, ?_⟩
  intro patterns' hpat_iff
  step with select_paths_core as ⟨ out', hmem', hasc' ⟩
  apply strictly_asc_usize_eq_of_mem_iff hasc' hasc
  intro idx
  rw [hmem', hmem]
  constructor
  · rintro ⟨hi, p, hp, hpm⟩; exact ⟨hi, p, (hpat_iff p).mpr hp, hpm⟩
  · rintro ⟨hi, p, hp, hpm⟩; exact ⟨hi, p, (hpat_iff p).mp hp, hpm⟩

/-! ## `canonicalize` (`HOOK-5`) -/

private theorem insert_atom_loop0_spec
    (sorted : Slice inputs.AtomDigest) (atom : inputs.AtomDigest) :
    inputs.insert_atom_loop0 sorted atom (alloc.vec.Vec.new inputs.AtomDigest) 0#usize ⦃ res =>
      res.2.val ≤ sorted.val.length ∧
      res.1.val = sorted.val.take res.2.val ∧
      (∀ x ∈ res.1.val, AtomKeyLt x atom) ∧
      (∀ (h : res.2.val < sorted.val.length), ¬ AtomKeyLt (sorted.val[res.2.val]'h) atom) ⦄ := by
  unfold inputs.insert_atom_loop0
  apply loop.spec_decr_nat
    (fun s : (alloc.vec.Vec inputs.AtomDigest) × Usize => sorted.val.length - s.2.val)
    (fun s : (alloc.vec.Vec inputs.AtomDigest) × Usize =>
      s.2.val ≤ sorted.val.length ∧
      s.1.val = sorted.val.take s.2.val ∧
      (∀ x ∈ s.1.val, AtomKeyLt x atom))
  · rintro ⟨out, i⟩ ⟨hi_le, hout, hlt_all⟩
    dsimp only at hi_le hout hlt_all
    unfold inputs.insert_atom_loop0.body
    dsimp only
    split_ifs with hlt
    · have hlt' : i.val < sorted.val.length := by scalar_tac
      step as ⟨ ad, had ⟩
      step with atom_key_lt_spec as ⟨ b, hb ⟩
      split_ifs with hkey
      · have hout_room : out.val.length < Usize.max := by
          rw [hout, List.length_take]; scalar_tac
        step with clone_atom_spec as ⟨ ad1, had1 ⟩
        step as ⟨ out1, hout1 ⟩
        step as ⟨ i2, hi2 ⟩
        have hi2v : i2.val = i.val + 1 := by scalar_tac
        refine ⟨by omega, ?_, ?_, by scalar_tac⟩
        · rw [hout1, hout, hi2v, List.take_succ_eq_append_getElem hlt', had1, had]
        · intro x hx
          rw [hout1, List.mem_append, List.mem_singleton] at hx
          rcases hx with hx | rfl
          · exact hlt_all x hx
          · rw [had1]; exact hb.mp hkey
      · simp only [WP.spec_ok]
        refine ⟨hi_le, hout, hlt_all, fun _ => ?_⟩
        rw [← had]
        intro h; exact hkey (hb.mpr h)
    · simp only [WP.spec_ok]
      have hi_eq : i.val = sorted.val.length := by scalar_tac
      exact ⟨hi_le, hout, hlt_all, fun h => by omega⟩
  · exact ⟨Nat.zero_le _, by simp, fun _ h => nomatch h⟩

private theorem insert_atom_loop1_spec
    (sorted : Slice inputs.AtomDigest) (out0 : alloc.vec.Vec inputs.AtomDigest) (i0 : Usize)
    (hi0 : i0.val ≤ sorted.val.length)
    (hroom : out0.val.length + (sorted.val.length - i0.val) ≤ Usize.max) :
    inputs.insert_atom_loop1 sorted out0 i0 ⦃ res =>
      res.val = out0.val ++ sorted.val.drop i0.val ⦄ := by
  unfold inputs.insert_atom_loop1
  apply loop.spec_decr_nat
    (fun s : (alloc.vec.Vec inputs.AtomDigest) × Usize => sorted.val.length - s.2.val)
    (fun s : (alloc.vec.Vec inputs.AtomDigest) × Usize =>
      i0.val ≤ s.2.val ∧ s.2.val ≤ sorted.val.length ∧
      s.1.val = out0.val ++ (sorted.val.drop i0.val).take (s.2.val - i0.val))
  · rintro ⟨out, i⟩ ⟨hi_ge, hi_le, hout⟩
    dsimp only at hi_ge hi_le hout
    unfold inputs.insert_atom_loop1.body
    dsimp only
    split_ifs with hlt
    · have hlt' : i.val < sorted.val.length := by scalar_tac
      have hout_room : out.val.length < Usize.max := by
        rw [hout, List.length_append, List.length_take, List.length_drop]
        omega
      step as ⟨ ad, had ⟩
      step with clone_atom_spec as ⟨ ad1, had1 ⟩
      step as ⟨ out1, hout1 ⟩
      step as ⟨ i2, hi2 ⟩
      have hi2v : i2.val = i.val + 1 := by scalar_tac
      refine ⟨by omega, by omega, ?_, by scalar_tac⟩
      rw [hout1, hout, hi2v, List.append_assoc]
      congr 1
      have hdiff_lt : i.val - i0.val < (sorted.val.drop i0.val).length := by
        rw [List.length_drop]; omega
      have hstep_eq : i.val + 1 - i0.val = (i.val - i0.val) + 1 := by omega
      rw [hstep_eq, List.take_succ_eq_append_getElem hdiff_lt]
      congr 1
      simp only [List.getElem_drop, had1, had]
      have hadd : i0.val + (i.val - i0.val) = i.val := by omega
      simp [hadd]
    · simp only [WP.spec_ok]
      have hi_eq : i.val = sorted.val.length := by scalar_tac
      rw [hout, hi_eq]
      have : sorted.val.length - i0.val = (sorted.val.drop i0.val).length := by
        rw [List.length_drop]
      rw [this, List.take_length]
  · exact ⟨le_refl _, hi0, by simp⟩

private theorem insert_atom_spec
    (sorted : Slice inputs.AtomDigest) (atom : inputs.AtomDigest)
    (hsorted : StrictlySortedAtoms sorted.val)
    (hroom : sorted.val.length < Usize.max) :
    inputs.insert_atom sorted atom ⦃ out =>
      StrictlySortedAtoms out.val ∧
      out.val.length ≤ sorted.val.length + 1 ∧
      (∀ a, a ∈ out.val ↔
        a ∈ sorted.val ∨ (a = atom ∧ ∀ s ∈ sorted.val, ¬ AtomKeyEq s atom)) ⦄ := by
  unfold inputs.insert_atom
  step with insert_atom_loop0_spec as ⟨ out0, i, hp_le, hp_take, hp_lt, hp_ge ⟩
  have htake_drop : sorted.val.take i.val ++ sorted.val.drop i.val = sorted.val :=
    List.take_append_drop i.val sorted.val
  have hpw_split := List.pairwise_append.mp (htake_drop ▸ hsorted)
  rcases hpw_split with ⟨hpw_take, hpw_drop, hpw_cross⟩
  by_cases hlt : i < sorted.len
  · simp only [hlt, ↓reduceIte]
    have hlt' : i.val < sorted.val.length := by scalar_tac
    step as ⟨ ad, had ⟩
    step with atom_key_same_spec as ⟨ dup, hdup ⟩
    have hdrop_cons : sorted.val.drop i.val = ad :: sorted.val.drop (i.val + 1) := by
      rw [List.drop_eq_getElem_cons hlt', had]
    split_ifs with hd
    · simp only [bind_ok]
      have hroom1 : out0.val.length + (sorted.val.length - i.val) ≤ Usize.max := by
        rw [hp_take, List.length_take]; omega
      step with insert_atom_loop1_spec sorted out0 i hp_le hroom1 as ⟨ out, hout ⟩
      have heq_sorted : out.val = sorted.val := by rw [hout, hp_take, htake_drop]
      rw [heq_sorted]
      refine ⟨hsorted, by omega, ?_⟩
      intro a
      constructor
      · intro h; exact Or.inl h
      · rintro (h | ⟨rfl, hno⟩)
        · exact h
        · have had_mem : ad ∈ sorted.val := had ▸ List.getElem_mem hlt'
          exact absurd (hdup.mp hd) (hno ad had_mem)
    · have hout0_room : out0.val.length < Usize.max := by
        rw [hp_take, List.length_take]; omega
      step with clone_atom_spec as ⟨ ad_c, had_c ⟩
      step as ⟨ out1, hout1 ⟩
      have hroom1 : out1.val.length + (sorted.val.length - i.val) ≤ Usize.max := by
        rw [hout1, List.length_append, List.length_singleton, hp_take, List.length_take]
        omega
      step with insert_atom_loop1_spec sorted out1 i hp_le hroom1 as ⟨ out, hout ⟩
      have hout_eq : out.val = sorted.val.take i.val ++ [atom] ++ sorted.val.drop i.val := by
        rw [hout, hout1, hp_take, had_c]
      have hatom_lt_ad : AtomKeyLt atom ad := by
        rcases atomKey_trichotomy ad atom with h1 | h2 | h3
        · exact absurd h1 (had ▸ hp_ge hlt')
        · exact absurd (hdup.mpr h2) hd
        · exact h3
      have hatom_lt_drop : ∀ y ∈ sorted.val.drop i.val, AtomKeyLt atom y := by
        intro y hy
        rw [hdrop_cons, List.mem_cons] at hy
        rcases hy with rfl | hy_tail
        · exact hatom_lt_ad
        · have hpw_ad := List.pairwise_cons.mp (hdrop_cons ▸ hpw_drop)
          exact atomKeyLt_trans hatom_lt_ad (hpw_ad.1 y hy_tail)
      have hno_dup : ∀ s ∈ sorted.val, ¬ AtomKeyEq s atom := by
        intro s hs hkeq
        rw [← htake_drop, List.mem_append] at hs
        rcases hs with hs_l | hs_r
        · have hlt_s := hp_lt s (hp_take ▸ hs_l)
          rcases hkeq with ⟨hk, hb⟩
          rcases hlt_s with hkt | ⟨_, hbl⟩
          · rw [hk] at hkt; omega
          · rw [hb] at hbl; exact bytesLt_irrefl _ hbl
        · have hlt_s := hatom_lt_drop s hs_r
          rcases hkeq with ⟨hk, hb⟩
          rcases hlt_s with hkt | ⟨_, hbl⟩
          · rw [hk] at hkt; omega
          · rw [hb] at hbl; exact bytesLt_irrefl _ hbl
      refine ⟨?_, ?_, ?_⟩
      · rw [hout_eq, List.append_assoc]
        apply List.pairwise_append.mpr
        refine ⟨hpw_take, List.pairwise_cons.mpr ⟨hatom_lt_drop, hpw_drop⟩, ?_⟩
        intro x hx y hy
        rcases List.mem_cons.mp hy with rfl | hy_r
        · exact hp_lt x (hp_take ▸ hx)
        · exact hpw_cross x hx y hy_r
      · rw [hout_eq, List.length_append, List.length_append, List.length_take,
            List.length_singleton, List.length_drop]
        omega
      · intro a
        rw [hout_eq, List.mem_append, List.mem_append, List.mem_singleton]
        constructor
        · rintro ((h | rfl) | h)
          · exact Or.inl (htake_drop ▸ List.mem_append_left _ h)
          · exact Or.inr ⟨rfl, hno_dup⟩
          · exact Or.inl (htake_drop ▸ List.mem_append_right _ h)
        · rintro (h | ⟨rfl, _⟩)
          · rw [← htake_drop, List.mem_append] at h
            rcases h with h | h
            · exact Or.inl (Or.inl h)
            · exact Or.inr h
          · exact Or.inl (Or.inr rfl)
  · simp only [hlt, ↓reduceIte, bind_ok, Bool.false_eq_true]
    have hi_eq : i.val = sorted.val.length := by scalar_tac
    have hout0_room : out0.val.length < Usize.max := by
      rw [hp_take, List.length_take]; omega
    step with clone_atom_spec as ⟨ ad_c, had_c ⟩
    step as ⟨ out1, hout1 ⟩
    have hroom1 : out1.val.length + (sorted.val.length - i.val) ≤ Usize.max := by
      rw [hout1, List.length_append, List.length_singleton, hp_take, List.length_take]
      omega
    step with insert_atom_loop1_spec sorted out1 i hp_le hroom1 as ⟨ out, hout ⟩
    have hout_eq : out.val = sorted.val ++ [atom] := by
      rw [hout, hout1, hp_take, hi_eq, List.take_length, List.drop_length, List.append_nil, had_c]
    have hall_lt : ∀ s ∈ sorted.val, AtomKeyLt s atom := by
      intro s hs
      exact hp_lt s (by rw [hp_take, hi_eq, List.take_length]; exact hs)
    have hno_dup : ∀ s ∈ sorted.val, ¬ AtomKeyEq s atom := by
      intro s hs ⟨hk, hb⟩
      rcases hall_lt s hs with hkt | ⟨_, hbl⟩
      · rw [hk] at hkt; omega
      · rw [hb] at hbl; exact bytesLt_irrefl _ hbl
    refine ⟨?_, ?_, ?_⟩
    · rw [hout_eq]
      apply List.pairwise_append.mpr
      exact ⟨hsorted, List.pairwise_singleton _ _, fun x hx y hy => by
        rw [List.mem_singleton] at hy; subst hy; exact hall_lt x hx⟩
    · rw [hout_eq, List.length_append, List.length_singleton]
    · intro a
      rw [hout_eq, List.mem_append, List.mem_singleton]
      constructor
      · rintro (h | rfl)
        · exact Or.inl h
        · exact Or.inr ⟨rfl, hno_dup⟩
      · rintro (h | ⟨rfl, _⟩)
        · exact Or.inl h
        · exact Or.inr rfl

private theorem canonicalize_core (atoms : Slice inputs.AtomDigest) :
    inputs.canonicalize atoms ⦃ out =>
      StrictlySortedAtoms out.val ∧
      out.val.length ≤ atoms.val.length ∧
      (∀ a ∈ out.val, a ∈ atoms.val) ∧
      (∀ a ∈ atoms.val, ∃ b ∈ out.val, AtomKeyEq b a) ⦄ := by
  unfold inputs.canonicalize inputs.canonicalize_loop
  apply loop.spec_decr_nat
    (fun s : (alloc.vec.Vec inputs.AtomDigest) × Usize => atoms.val.length - s.2.val)
    (fun s : (alloc.vec.Vec inputs.AtomDigest) × Usize =>
      s.2.val ≤ atoms.val.length ∧
      StrictlySortedAtoms s.1.val ∧
      s.1.val.length ≤ s.2.val ∧
      (∀ a ∈ s.1.val, a ∈ atoms.val.take s.2.val) ∧
      (∀ a ∈ atoms.val.take s.2.val, ∃ b ∈ s.1.val, AtomKeyEq b a))
  · rintro ⟨out, i⟩ ⟨hi_le, hsorted, hout_le, hsub, hcov⟩
    dsimp only at hi_le hsorted hout_le hsub hcov
    unfold inputs.canonicalize_loop.body
    dsimp only
    split_ifs with hlt
    · have hlt' : i.val < atoms.val.length := by scalar_tac
      step as ⟨ ad, had ⟩
      have hroom : (alloc.vec.Vec.deref out).val.length < Usize.max := by
        simp only [deref_val]; scalar_tac
      have hsorted_s : StrictlySortedAtoms (alloc.vec.Vec.deref out).val := by
        simp only [deref_val]; exact hsorted
      step with insert_atom_spec (alloc.vec.Vec.deref out) ad hsorted_s hroom as ⟨ out1, hsorted1, hlen1, hmem1 ⟩
      simp only [deref_val] at hlen1 hmem1
      step as ⟨ i2, hi2 ⟩
      have hi2v : i2.val = i.val + 1 := by scalar_tac
      have htake_succ : atoms.val.take i2.val = atoms.val.take i.val ++ [ad] := by
        rw [hi2v, List.take_succ_eq_append_getElem hlt', had]
      refine ⟨by omega, hsorted1, by omega, ?_, ?_, by scalar_tac⟩
      · intro a ha
        rw [htake_succ, List.mem_append, List.mem_singleton]
        rcases (hmem1 a).mp ha with ha_old | ⟨rfl, _⟩
        · exact Or.inl (hsub a ha_old)
        · exact Or.inr rfl
      · intro a ha
        rw [htake_succ, List.mem_append, List.mem_singleton] at ha
        rcases ha with ha_old | rfl
        · rcases hcov a ha_old with ⟨b, hb_out, hkeq⟩
          exact ⟨b, (hmem1 b).mpr (Or.inl hb_out), hkeq⟩
        · by_cases hex : ∃ b ∈ out.val, AtomKeyEq b a
          · rcases hex with ⟨b, hb_out, hkeq⟩
            exact ⟨b, (hmem1 b).mpr (Or.inl hb_out), hkeq⟩
          · push Not at hex
            exact ⟨a, (hmem1 a).mpr (Or.inr ⟨rfl, hex⟩), ⟨rfl, rfl⟩⟩
    · simp only [WP.spec_ok]
      have hi_eq : i.val = atoms.val.length := by scalar_tac
      rw [hi_eq, List.take_length] at hsub hcov
      exact ⟨hsorted, by omega, hsub, hcov⟩
  · refine ⟨Nat.zero_le _, List.Pairwise.nil, Nat.zero_le _, ?_, ?_⟩
    · intro _ h; exact nomatch h
    · intro _ h; simp at h

/-- `canonicalize` is total, strictly ascending by `(kind, key)`, idempotent,
    and permutation/duplication-invariant when equal keys carry equal digests (`HOOK-5`). -/
theorem canonicalize_spec (atoms : Slice inputs.AtomDigest) :
    inputs.canonicalize atoms ⦃ out =>
      StrictlySortedAtoms out.val ∧
      out.val.length ≤ atoms.val.length ∧
      (∀ a ∈ out.val, a ∈ atoms.val) ∧
      (∀ a ∈ atoms.val, ∃ b ∈ out.val, AtomKeyEq b a) ∧
      (inputs.canonicalize (alloc.vec.Vec.deref out) ⦃ out2 => out2.val = out.val ⦄) ∧
      (∀ atoms' : Slice inputs.AtomDigest,
        (∀ a ∈ atoms.val, ∀ b ∈ atoms'.val, AtomKeyEq a b → a = b) →
        (∀ a, a ∈ atoms.val ↔ a ∈ atoms'.val) →
        inputs.canonicalize atoms' ⦃ out' => out'.val = out.val ⦄) ⦄ := by
  step with canonicalize_core as ⟨ out, hsorted, hlen, hsub, hcov ⟩
  refine ⟨hsorted, hlen, hsub, hcov, ?_, ?_⟩
  · step with canonicalize_core as ⟨ out2, hsorted2, _, hsub2, hcov2 ⟩
    simp only [deref_val] at hsub2 hcov2
    apply strictlySorted_eq_of_mem_iff hsorted2 hsorted
    intro a
    constructor
    · exact hsub2 a
    · intro ha
      rcases hcov2 a ha with ⟨b, hb2, hkeq⟩
      have hb_out : b ∈ out.val := hsub2 b hb2
      have hba : b = a := by
        by_contra hne
        -- In a strictly sorted list, distinct elements have distinct keys.
        rcases List.getElem_of_mem ha with ⟨ia, hia, rfl⟩
        rcases List.getElem_of_mem hb_out with ⟨ib, hib, rfl⟩
        have hlt_or : ia < ib ∨ ib < ia := by
          by_contra h
          have : ia = ib := by omega
          subst this; exact hne rfl
        have hpw := List.pairwise_iff_getElem.mp hsorted
        rcases hlt_or with h1 | h2
        · have hlt := hpw ia ib hia hib h1
          rcases hkeq with ⟨hk, hkey⟩
          rcases hlt with hkt | ⟨_, hbl⟩
          · rw [hk] at hkt; omega
          · rw [hkey] at hbl; exact bytesLt_irrefl _ hbl
        · have hlt := hpw ib ia hib hia h2
          rcases hkeq with ⟨hk, hkey⟩
          rcases hlt with hkt | ⟨_, hbl⟩
          · rw [hk] at hkt; omega
          · rw [hkey] at hbl; exact bytesLt_irrefl _ hbl
      subst hba
      exact hb2
  · intro atoms' hconsist hmem_iff
    step with canonicalize_core as ⟨ out', hsorted', _, hsub', hcov' ⟩
    apply strictlySorted_eq_of_mem_iff hsorted' hsorted
    intro a
    constructor
    · intro ha'
      have ha_atoms' : a ∈ atoms'.val := hsub' a ha'
      have ha_atoms : a ∈ atoms.val := (hmem_iff a).mpr ha_atoms'
      rcases hcov a ha_atoms with ⟨b, hb_out, hkeq⟩
      have hba : b = a := hconsist b (hsub b hb_out) a ha_atoms' hkeq
      subst hba
      exact hb_out
    · intro ha
      have ha_atoms : a ∈ atoms.val := hsub a ha
      have ha_atoms' : a ∈ atoms'.val := (hmem_iff a).mp ha_atoms
      rcases hcov' a ha_atoms' with ⟨b, hb_out', hkeq⟩
      have hba : a = b := hconsist a ha_atoms b (hsub' b hb_out') ⟨hkeq.1.symm, hkeq.2.symm⟩
      subst hba
      exact hb_out'

/-! ## `diff_atoms` (`HOOK-6`) -/

private theorem diff_step_spec (prior tgt : inputs.AtomDigest) :
    inputs.diff_step prior tgt ⦃ ds =>
      match ds with
      | .Removed _ => AtomKeyLt prior tgt
      | .Added _ => AtomKeyLt tgt prior
      | .Modified _ => AtomKeyEq prior tgt ∧ prior.digest ≠ tgt.digest
      | .Same => prior = tgt ⦄ := by
  unfold inputs.diff_step
  step with atom_key_lt_spec as ⟨ b1, hb1 ⟩
  split_ifs with hlt1
  · step with make_diff_spec as ⟨ d, _ ⟩
    exact hb1.mp hlt1
  · step with atom_key_lt_spec as ⟨ b2, hb2 ⟩
    split_ifs with hlt2
    · step with make_diff_spec as ⟨ d, _ ⟩
      exact hb2.mp hlt2
    · have hkeq : AtomKeyEq prior tgt := by
        rcases atomKey_trichotomy prior tgt with h | h | h
        · exact absurd (hb1.mpr h) hlt1
        · exact h
        · exact absurd (hb2.mpr h) hlt2
      step with digest_same_spec as ⟨ b3, hb3 ⟩
      split_ifs with hdig
      · simp only [WP.spec_ok]
        have hd : prior.digest = tgt.digest := hb3.mp hdig
        cases prior; cases tgt
        rcases hkeq with ⟨hkind, hkey⟩
        simp only at hd hkind hkey
        subst hkind; subst hd
        congr 1
        exact vec_eq_of_val hkey
      · step with make_diff_spec as ⟨ d, _ ⟩
        exact ⟨hkeq, fun hd => hdig (hb3.mpr hd)⟩

private theorem diff_atoms_loop0_spec
    (recorded target : Slice inputs.AtomDigest)
    (hroom : recorded.val.length + target.val.length ≤ Usize.max) :
    inputs.diff_atoms_loop0 recorded target (alloc.vec.Vec.new inputs.AtomDiff) 0#usize 0#usize ⦃ res =>
      res.2.1.val ≤ recorded.val.length ∧
      res.2.2.val ≤ target.val.length ∧
      (res.2.1.val = recorded.val.length ∨ res.2.2.val = target.val.length) ∧
      res.1.val.length ≤ res.2.1.val + res.2.2.val ∧
      (res.1.val = [] → res.2.1.val = res.2.2.val ∧
        recorded.val.take res.2.1.val = target.val.take res.2.2.val) ∧
      (recorded.val = target.val → res.1.val = [] ∧ res.2.1.val = res.2.2.val) ⦄ := by
  unfold inputs.diff_atoms_loop0
  apply loop.spec_decr_nat
    (fun s : (alloc.vec.Vec inputs.AtomDiff) × Usize × Usize =>
      (recorded.val.length - s.2.1.val) + (target.val.length - s.2.2.val))
    (fun s : (alloc.vec.Vec inputs.AtomDiff) × Usize × Usize =>
      s.2.1.val ≤ recorded.val.length ∧
      s.2.2.val ≤ target.val.length ∧
      s.1.val.length ≤ s.2.1.val + s.2.2.val ∧
      (s.1.val = [] → s.2.1.val = s.2.2.val ∧
        recorded.val.take s.2.1.val = target.val.take s.2.2.val) ∧
      (recorded.val = target.val → s.1.val = [] ∧ s.2.1.val = s.2.2.val))
  · rintro ⟨out, i, j⟩ ⟨hi_le, hj_le, hout_le, hfwd, hbwd⟩
    dsimp only at hi_le hj_le hout_le hfwd hbwd
    unfold inputs.diff_atoms_loop0.body
    dsimp only
    by_cases hlt_i : i < recorded.len
    · simp only [hlt_i, ↓reduceIte]
      have hi_lt : i.val < recorded.val.length := by scalar_tac
      by_cases hlt_j : j < target.len
      · simp only [hlt_j, ↓reduceIte]
        have hj_lt : j.val < target.val.length := by scalar_tac
        have hout_room : out.val.length < Usize.max := by omega
        step as ⟨ ad, had ⟩
        step as ⟨ ad1, had1 ⟩
        step with diff_step_spec as ⟨ ds, hds ⟩
        cases ds with
        | Removed d =>
          step as ⟨ out1, hout1 ⟩
          step as ⟨ i3, hi3 ⟩
          have hi3v : i3.val = i.val + 1 := by scalar_tac
          refine ⟨by omega, hj_le, by rw [hout1, List.length_append]; simp; omega, ?_, ?_, by scalar_tac⟩
          · intro hemp; rw [hout1] at hemp; simp at hemp
          · intro heq
            have ⟨_, hij⟩ := hbwd heq
            have hsame : ad = ad1 := by rw [had, had1]; simp [heq, hij]
            rw [hsame] at hds
            exact absurd hds (atomKeyLt_irrefl ad1)
        | Added d =>
          step as ⟨ out1, hout1 ⟩
          step as ⟨ j1, hj1 ⟩
          have hj1v : j1.val = j.val + 1 := by scalar_tac
          refine ⟨hi_le, by omega, by rw [hout1, List.length_append]; simp; omega, ?_, ?_, by scalar_tac⟩
          · intro hemp; rw [hout1] at hemp; simp at hemp
          · intro heq
            have ⟨_, hij⟩ := hbwd heq
            have hsame : ad = ad1 := by rw [had, had1]; simp [heq, hij]
            rw [hsame] at hds
            exact absurd hds (atomKeyLt_irrefl ad1)
        | Modified d =>
          step as ⟨ out1, hout1 ⟩
          step as ⟨ i3, hi3 ⟩
          step as ⟨ j1, hj1 ⟩
          have hi3v : i3.val = i.val + 1 := by scalar_tac
          have hj1v : j1.val = j.val + 1 := by scalar_tac
          refine ⟨by omega, by omega, by rw [hout1, List.length_append]; simp; omega, ?_, ?_, by scalar_tac⟩
          · intro hemp; rw [hout1] at hemp; simp at hemp
          · intro heq
            have ⟨_, hij⟩ := hbwd heq
            have hsame : ad = ad1 := by rw [had, had1]; simp [heq, hij]
            rw [hsame] at hds
            exact absurd rfl hds.2
        | Same =>
          step as ⟨ i3, hi3 ⟩
          step as ⟨ j1, hj1 ⟩
          have hi3v : i3.val = i.val + 1 := by scalar_tac
          have hj1v : j1.val = j.val + 1 := by scalar_tac
          refine ⟨by omega, by omega, by omega, ?_, ?_, by scalar_tac⟩
          · intro hemp
            have ⟨hij, htake⟩ := hfwd hemp
            refine ⟨by omega, ?_⟩
            rw [hi3v, hj1v, List.take_succ_eq_append_getElem hi_lt,
                List.take_succ_eq_append_getElem hj_lt, htake, ← had, ← had1, hds]
          · intro heq
            have ⟨hemp, hij⟩ := hbwd heq
            exact ⟨hemp, by omega⟩
      · simp only [hlt_j, ↓reduceIte, WP.spec_ok]
        have hj_eq : j.val = target.val.length := by scalar_tac
        exact ⟨hi_le, hj_le, Or.inr hj_eq, hout_le, hfwd, hbwd⟩
    · simp only [hlt_i, ↓reduceIte, WP.spec_ok]
      have hi_eq : i.val = recorded.val.length := by scalar_tac
      exact ⟨hi_le, hj_le, Or.inl hi_eq, hout_le, hfwd, hbwd⟩
  · exact ⟨Nat.zero_le _, Nat.zero_le _, Nat.zero_le _, fun _ => ⟨rfl, by simp⟩, fun _ => ⟨rfl, rfl⟩⟩

private theorem diff_atoms_loop1_spec
    (recorded : Slice inputs.AtomDigest) (out0 : alloc.vec.Vec inputs.AtomDiff) (i0 : Usize)
    (hi0 : i0.val ≤ recorded.val.length)
    (hroom : out0.val.length + (recorded.val.length - i0.val) ≤ Usize.max) :
    inputs.diff_atoms_loop1 recorded out0 i0 ⦃ out =>
      out.val.length = out0.val.length + (recorded.val.length - i0.val) ∧
      (out.val = [] ↔ out0.val = [] ∧ i0.val = recorded.val.length) ⦄ := by
  unfold inputs.diff_atoms_loop1
  apply loop.spec_decr_nat
    (fun s : (alloc.vec.Vec inputs.AtomDiff) × Usize => recorded.val.length - s.2.val)
    (fun s : (alloc.vec.Vec inputs.AtomDiff) × Usize =>
      i0.val ≤ s.2.val ∧ s.2.val ≤ recorded.val.length ∧
      s.1.val.length = out0.val.length + (s.2.val - i0.val))
  · rintro ⟨out, i⟩ ⟨hi_ge, hi_le, hlen⟩
    dsimp only at hi_ge hi_le hlen
    unfold inputs.diff_atoms_loop1.body
    dsimp only
    split_ifs with hlt
    · have hlt' : i.val < recorded.val.length := by scalar_tac
      have hout_room : out.val.length < Usize.max := by omega
      step as ⟨ ad, _ ⟩
      step with make_diff_spec as ⟨ d, _ ⟩
      step as ⟨ out1, hout1 ⟩
      step as ⟨ i2, hi2 ⟩
      have hi2v : i2.val = i.val + 1 := by scalar_tac
      refine ⟨by omega, by omega, ?_, by scalar_tac⟩
      rw [hout1, List.length_append, List.length_singleton]; omega
    · simp only [WP.spec_ok]
      have hi_eq : i.val = recorded.val.length := by scalar_tac
      have hlen_f : out.val.length = out0.val.length + (recorded.val.length - i0.val) := by
        rw [← hi_eq]; exact hlen
      refine ⟨hlen_f, ?_⟩
      constructor
      · intro hemp
        have hz : out.val.length = 0 := by simp [hemp]
        have hz0 : out0.val.length = 0 := by omega
        exact ⟨List.eq_nil_of_length_eq_zero hz0, by omega⟩
      · rintro ⟨hemp0, heqi⟩
        have hz : out.val.length = 0 := by rw [hlen_f, hemp0, heqi]; simp
        exact List.eq_nil_of_length_eq_zero hz
  · exact ⟨le_refl _, hi0, by simp⟩

private theorem diff_atoms_loop2_spec
    (target : Slice inputs.AtomDigest) (out0 : alloc.vec.Vec inputs.AtomDiff) (j0 : Usize)
    (hj0 : j0.val ≤ target.val.length)
    (hroom : out0.val.length + (target.val.length - j0.val) ≤ Usize.max) :
    inputs.diff_atoms_loop2 target out0 j0 ⦃ out =>
      out.val.length = out0.val.length + (target.val.length - j0.val) ∧
      (out.val = [] ↔ out0.val = [] ∧ j0.val = target.val.length) ⦄ := by
  unfold inputs.diff_atoms_loop2
  apply loop.spec_decr_nat
    (fun s : (alloc.vec.Vec inputs.AtomDiff) × Usize => target.val.length - s.2.val)
    (fun s : (alloc.vec.Vec inputs.AtomDiff) × Usize =>
      j0.val ≤ s.2.val ∧ s.2.val ≤ target.val.length ∧
      s.1.val.length = out0.val.length + (s.2.val - j0.val))
  · rintro ⟨out, j⟩ ⟨hj_ge, hj_le, hlen⟩
    dsimp only at hj_ge hj_le hlen
    unfold inputs.diff_atoms_loop2.body
    dsimp only
    split_ifs with hlt
    · have hlt' : j.val < target.val.length := by scalar_tac
      have hout_room : out.val.length < Usize.max := by omega
      step as ⟨ ad, _ ⟩
      step with make_diff_spec as ⟨ d, _ ⟩
      step as ⟨ out1, hout1 ⟩
      step as ⟨ j1, hj1 ⟩
      have hj1v : j1.val = j.val + 1 := by scalar_tac
      refine ⟨by omega, by omega, ?_, by scalar_tac⟩
      rw [hout1, List.length_append, List.length_singleton]; omega
    · simp only [WP.spec_ok]
      have hj_eq : j.val = target.val.length := by scalar_tac
      have hlen_f : out.val.length = out0.val.length + (target.val.length - j0.val) := by
        rw [← hj_eq]; exact hlen
      refine ⟨hlen_f, ?_⟩
      constructor
      · intro hemp
        have hz : out.val.length = 0 := by simp [hemp]
        have hz0 : out0.val.length = 0 := by omega
        exact ⟨List.eq_nil_of_length_eq_zero hz0, by omega⟩
      · rintro ⟨hemp0, heqj⟩
        have hz : out.val.length = 0 := by rw [hlen_f, hemp0, heqj]; simp
        exact List.eq_nil_of_length_eq_zero hz
  · exact ⟨le_refl _, hj0, by simp⟩

/-- `diff_atoms` is total and returns empty iff `recorded` equals `target` (`HOOK-6`). -/
theorem diff_atoms_empty_iff_eq
    (recorded target : Slice inputs.AtomDigest)
    (hroom : recorded.val.length + target.val.length ≤ Usize.max) :
    inputs.diff_atoms recorded target ⦃ out =>
      out.val = [] ↔ recorded.val = target.val ⦄ := by
  unfold inputs.diff_atoms
  step with diff_atoms_loop0_spec recorded target hroom as ⟨ out0, i, j, hi_le, hj_le, hdone, hout_le, hfwd, hbwd ⟩
  have hroom1 : out0.val.length + (recorded.val.length - i.val) ≤ Usize.max := by omega
  step with diff_atoms_loop1_spec recorded out0 i hi_le hroom1 as ⟨ out1, hlen1, hemp1 ⟩
  have hroom2 : out1.val.length + (target.val.length - j.val) ≤ Usize.max := by omega
  step with diff_atoms_loop2_spec target out1 j hj_le hroom2 as ⟨ out2, _, hemp2 ⟩
  rw [hemp2, hemp1]
  constructor
  · rintro ⟨⟨hemp0, hi_eq⟩, hj_eq⟩
    have ⟨_, htake⟩ := hfwd hemp0
    rw [hi_eq, hj_eq, List.take_length, List.take_length] at htake
    exact htake
  · intro heq
    have ⟨hemp0, hij⟩ := hbwd heq
    have hlen_eq : recorded.val.length = target.val.length := by rw [heq]
    rcases hdone with hi_eq | hj_eq
    · exact ⟨⟨hemp0, hi_eq⟩, by omega⟩
    · exact ⟨⟨hemp0, by omega⟩, hj_eq⟩

/-! ## `schedule_hooks` (`HOOK-7`) -/

/-- A valid topological permutation of `0..n` respecting every edge `(u, v)`. -/
def ValidTopo (n : Nat) (edges : List (U32 × U32)) (ord : List U32) : Prop :=
  ord.length = n ∧
  ord.Nodup ∧
  (∀ x ∈ ord, x.val < n) ∧
  (∀ e ∈ edges, ∃ i j, ∃ hi : i < ord.length, ∃ hj : j < ord.length,
    i < j ∧ ord[i]'hi = e.1 ∧ ord[j]'hj = e.2)

theorem contains_u32_spec (items : Slice U32) (needle : U32) :
    inputs.contains_u32 items needle ⦃ b => b = true ↔ needle ∈ items.val ⦄ := by
  unfold inputs.contains_u32 inputs.contains_u32_loop
  apply loop.spec_decr_nat
    (fun i : Usize => items.val.length - i.val)
    (fun i : Usize =>
      ∃ hi : i.val ≤ items.val.length,
      ∀ k (hk : k < i.val), items.val[k]'(Nat.lt_of_lt_of_le hk hi) ≠ needle)
  · intro i ⟨hi_le, hprev⟩
    unfold inputs.contains_u32_loop.body
    dsimp only
    split_ifs with hlt
    · have hlt' : i.val < items.val.length := by scalar_tac
      step as ⟨ x, hx ⟩
      split_ifs with heq
      · simp only [WP.spec_ok]
        exact ⟨fun _ => heq ▸ hx ▸ List.getElem_mem hlt', fun _ => trivial⟩
      · step as ⟨ i3, hi3 ⟩
        have hi3v : i3.val = i.val + 1 := by scalar_tac
        refine ⟨⟨by omega, ?_⟩, by scalar_tac⟩
        intro k hk
        by_cases hki : k < i.val
        · exact hprev k hki
        · have hkeq : k = i.val := by omega
          subst hkeq; rwa [← hx]
    · simp only [WP.spec_ok]
      have hi_eq : i.val = items.val.length := by scalar_tac
      constructor
      · intro h; cases h
      · intro hmem
        rcases List.getElem_of_mem hmem with ⟨k, hk, heq⟩
        exact False.elim (hprev k (by omega) heq)
  · exact ⟨Nat.zero_le _, fun _ hk => by scalar_tac⟩

private theorem edges_in_range_spec (hook_count : Usize) (edges : Slice (U32 × U32)) :
    inputs.edges_in_range hook_count edges ⦃ b =>
      b = true ↔ ∀ e ∈ edges.val, e.1.val < hook_count.val ∧ e.2.val < hook_count.val ⦄ := by
  unfold inputs.edges_in_range inputs.edges_in_range_loop
  apply loop.spec_decr_nat
    (fun i : Usize => edges.val.length - i.val)
    (fun i : Usize =>
      ∃ hi : i.val ≤ edges.val.length,
      ∀ k (hk : k < i.val),
        let e := edges.val[k]'(Nat.lt_of_lt_of_le hk hi)
        e.1.val < hook_count.val ∧ e.2.val < hook_count.val)
  · intro i ⟨hi_le, hprev⟩
    unfold inputs.edges_in_range_loop.body
    dsimp only
    split_ifs with hlt
    · have hlt' : i.val < edges.val.length := by scalar_tac
      step as ⟨ p, hp ⟩
      rcases p with ⟨u, v⟩
      step as ⟨ u_us, hu_us ⟩
      split_ifs with hge1
      · simp only [WP.spec_ok]
        constructor
        · intro h; cases h
        · intro hall
          have ⟨h1, _⟩ := hall (u, v) (hp ▸ List.getElem_mem hlt')
          exact False.elim (by scalar_tac)
      · step as ⟨ v_us, hv_us ⟩
        split_ifs with hge2
        · simp only [WP.spec_ok]
          constructor
          · intro h; cases h
          · intro hall
            have ⟨_, h2⟩ := hall (u, v) (hp ▸ List.getElem_mem hlt')
            exact False.elim (by scalar_tac)
        · step as ⟨ i4, hi4 ⟩
          have hi4v : i4.val = i.val + 1 := by scalar_tac
          refine ⟨⟨by omega, ?_⟩, by scalar_tac⟩
          intro k hk
          by_cases hki : k < i.val
          · exact hprev k hki
          · have hkeq : k = i.val := by omega
            subst hkeq
            rw [← hp]
            exact ⟨by scalar_tac, by scalar_tac⟩
    · simp only [WP.spec_ok]
      have hi_eq : i.val = edges.val.length := by scalar_tac
      constructor
      · intro _ e he
        rcases List.getElem_of_mem he with ⟨k, hk, rfl⟩
        exact hprev k (by omega)
      · intro _; trivial
  · exact ⟨Nat.zero_le _, fun _ hk => by scalar_tac⟩

private theorem is_ready_spec (v : U32) (ord : Slice U32) (edges : Slice (U32 × U32)) :
    inputs.is_ready v ord edges ⦃ b =>
      b = true ↔ v ∉ ord.val ∧ ∀ e ∈ edges.val, e.2 = v → e.1 ∈ ord.val ⦄ := by
  unfold inputs.is_ready
  step with contains_u32_spec as ⟨ bin, hbin ⟩
  split_ifs with hin
  · simp only [WP.spec_ok]
    constructor
    · intro h; cases h
    · rintro ⟨hnot, _⟩; exact False.elim (hnot (hbin.mp hin))
  · have hv_not : v ∉ ord.val := fun h => hin (hbin.mpr h)
    unfold inputs.is_ready_loop
    apply loop.spec_decr_nat
      (fun i : Usize => edges.val.length - i.val)
      (fun i : Usize =>
        ∃ hi : i.val ≤ edges.val.length,
        ∀ k (hk : k < i.val),
          let e := edges.val[k]'(Nat.lt_of_lt_of_le hk hi)
          e.2 = v → e.1 ∈ ord.val)
    · intro i ⟨hi_le, hprev⟩
      unfold inputs.is_ready_loop.body
      dsimp only
      split_ifs with hlt
      · have hlt' : i.val < edges.val.length := by scalar_tac
        step as ⟨ p, hp ⟩
        rcases p with ⟨u, w⟩
        change (if w = v then do
          let b ← inputs.contains_u32 ord u
          if b then do let i2 ← i + 1#usize; ok (ControlFlow.cont i2) else ok (ControlFlow.done false)
        else do let i2 ← i + 1#usize; ok (ControlFlow.cont i2)) ⦃ _ ⦄
        split_ifs with hw
        · step with contains_u32_spec as ⟨ bu, hbu ⟩
          split_ifs with hu
          · step as ⟨ i2, hi2 ⟩
            have hi2v : i2.val = i.val + 1 := by scalar_tac
            refine ⟨⟨by omega, ?_⟩, by scalar_tac⟩
            intro k hk
            by_cases hki : k < i.val
            · exact hprev k hki
            · have hkeq : k = i.val := by omega
              subst hkeq; rw [← hp]; intro _; exact hbu.mp hu
          · simp only [WP.spec_ok]
            constructor
            · intro h; cases h
            · intro ⟨_, hall⟩
              have hmem := hall (u, w) (hp ▸ List.getElem_mem hlt') hw
              exact False.elim (hu (hbu.mpr hmem))
        · step as ⟨ i2, hi2 ⟩
          have hi2v : i2.val = i.val + 1 := by scalar_tac
          refine ⟨⟨by omega, ?_⟩, by scalar_tac⟩
          intro k hk
          by_cases hki : k < i.val
          · exact hprev k hki
          · have hkeq : k = i.val := by omega
            subst hkeq; rw [← hp]; intro h; exact absurd h hw
      · simp only [WP.spec_ok]
        have hi_eq : i.val = edges.val.length := by scalar_tac
        constructor
        · intro _
          refine ⟨hv_not, fun e he h2 => ?_⟩
          rcases List.getElem_of_mem he with ⟨k, hk, rfl⟩
          exact hprev k (by omega) h2
        · intro _; trivial
    · exact ⟨Nat.zero_le _, fun _ hk => by scalar_tac⟩

private theorem next_ready_spec (hook_count : Usize) (ord : Slice U32)
    (edges : Slice (U32 × U32)) (hbound : hook_count.val ≤ U32.max) :
    inputs.next_ready hook_count ord edges ⦃ opt =>
      match opt with
      | some v =>
        v.val < hook_count.val ∧
        v ∉ ord.val ∧
        (∀ e ∈ edges.val, e.2 = v → e.1 ∈ ord.val) ∧
        (∀ w : U32, w.val < v.val → w ∈ ord.val ∨ ∃ e ∈ edges.val, e.2 = w ∧ e.1 ∉ ord.val)
      | none =>
        ∀ w : U32, w.val < hook_count.val →
          w ∈ ord.val ∨ ∃ e ∈ edges.val, e.2 = w ∧ e.1 ∉ ord.val ⦄ := by
  unfold inputs.next_ready inputs.next_ready_loop
  apply loop.spec_decr_nat
    (fun v : Usize => hook_count.val - v.val)
    (fun v : Usize =>
      v.val ≤ hook_count.val ∧
      ∀ w : U32, w.val < v.val →
        w ∈ ord.val ∨ ∃ e ∈ edges.val, e.2 = w ∧ e.1 ∉ ord.val)
  · intro v ⟨hv_le, hprev⟩
    unfold inputs.next_ready_loop.body
    split_ifs with hlt
    · have hlt' : v.val < hook_count.val := by scalar_tac
      step as ⟨ vid, hvid ⟩
      have hvidv : vid.val = v.val := by scalar_tac
      step with is_ready_spec as ⟨ br, hbr ⟩
      split_ifs with hr
      · simp only [WP.spec_ok]
        have ⟨hnot, hall⟩ := hbr.mp hr
        refine ⟨by omega, hnot, hall, fun w hw => hprev w (by omega)⟩
      · step as ⟨ v1, hv1 ⟩
        have hv1v : v1.val = v.val + 1 := by scalar_tac
        refine ⟨by omega, ?_, by scalar_tac⟩
        intro w hw
        by_cases hlt_v : w.val < v.val
        · exact hprev w hlt_v
        · have hweq : w = vid := by scalar_tac
          subst hweq
          by_cases hin : w ∈ ord.val
          · exact Or.inl hin
          · right
            by_contra hno
            push Not at hno
            exact hr (hbr.mpr ⟨hin, hno⟩)
    · simp only [WP.spec_ok]
      have hv_eq : v.val = hook_count.val := by scalar_tac
      intro w hw
      exact hprev w (by omega)
  · exact ⟨Nat.zero_le _, fun _ hw => by scalar_tac⟩

private theorem collect_unscheduled_total (hook_count : Usize) (ord : Slice U32)
    (hbound : hook_count.val ≤ U32.max) :
    inputs.collect_unscheduled hook_count ord ⦃ _ => True ⦄ := by
  unfold inputs.collect_unscheduled inputs.collect_unscheduled_loop
  apply loop.spec_decr_nat
    (fun s : (alloc.vec.Vec U32) × Usize => hook_count.val - s.2.val)
    (fun s : (alloc.vec.Vec U32) × Usize =>
      s.2.val ≤ hook_count.val ∧ s.1.val.length ≤ s.2.val)
  · rintro ⟨missing, v⟩ ⟨hv_le, hm_le⟩
    dsimp only at hv_le hm_le
    unfold inputs.collect_unscheduled_loop.body
    dsimp only
    split_ifs with hlt
    · have hlt' : v.val < hook_count.val := by scalar_tac
      step as ⟨ id, hid ⟩
      step with contains_u32_spec as ⟨ b, _ ⟩
      have hm_room : missing.val.length < Usize.max := by scalar_tac
      change (do
        let missing1 ← if b then ok missing else alloc.vec.Vec.push missing id
        let v1 ← v + 1#usize
        ok (ControlFlow.cont (missing1, v1))) ⦃ _ ⦄
      split_ifs with hin
      · simp only [bind_ok]
        step as ⟨ v1, hv1 ⟩
        exact ⟨by scalar_tac, by scalar_tac, by scalar_tac⟩
      · step as ⟨ missing1, hm1 ⟩
        step as ⟨ v1, hv1 ⟩
        refine ⟨by scalar_tac, ?_, by scalar_tac⟩
        rw [hm1, List.length_append, List.length_singleton]; scalar_tac
    · simp only [WP.spec_ok]
  · exact ⟨Nat.zero_le _, Nat.zero_le _⟩

/-- If `ord.length < n` and no unplaced vertex in `0..n` is ready, no valid
    topological ordering of `0..n` exists. -/
private theorem no_valid_topo_of_stuck {n : Nat} {edges : List (U32 × U32)} {ord : List U32}
    (hlen_lt : ord.length < n)
    (hstuck : ∀ w : U32, w.val < n →
      w ∈ ord ∨ ∃ e ∈ edges, e.2 = w ∧ e.1 ∉ ord) :
    ¬ ∃ topo, ValidTopo n edges topo := by
  rintro ⟨topo, hlen, hnodup, hrange, hedges⟩
  have hex : ∃ idx, ∃ hi : idx < topo.length, topo[idx]'hi ∉ ord := by
    by_contra hall
    push Not at hall
    have hsub : topo ⊆ ord := by
      intro x hx
      rcases List.getElem_of_mem hx with ⟨k, hk, rfl⟩
      exact hall k hk
    have hle : ∀ (l1 l2 : List U32), l1.Nodup → (∀ x ∈ l1, x ∈ l2) → l1.length ≤ l2.length := by
      intro l1
      induction l1 with
      | nil => intro _ _ _; exact Nat.zero_le _
      | cons a t1 ih =>
        intro l2 hnd hs
        rcases List.nodup_cons.mp hnd with ⟨ha_not, ht1⟩
        have ha_in : a ∈ l2 := hs a (by simp)
        rcases List.append_of_mem ha_in with ⟨p1, p2, rfl⟩
        have hsub' : ∀ x ∈ t1, x ∈ p1 ++ p2 := by
          intro x hx
          have hne : x ≠ a := fun h => ha_not (h ▸ hx)
          have hmem := hs x (List.mem_cons_of_mem a hx)
          rw [List.mem_append, List.mem_cons] at hmem
          rcases hmem with h | rfl | h
          · exact List.mem_append_left _ h
          · exact absurd rfl hne
          · exact List.mem_append_right _ h
        have ih_le := ih (p1 ++ p2) ht1 hsub'
        simp only [List.length_cons, List.length_append] at ih_le ⊢
        omega
    have := hle topo ord hnodup hsub
    omega
  -- Pick the minimal index `k` in `topo` with `topo[k] ∉ ord`.
  have hmin : ∃ k, ∃ hk : k < topo.length,
      topo[k]'hk ∉ ord ∧ ∀ j (hj : j < k), topo[j]'(Nat.lt_trans hj hk) ∈ ord := by
    suffices ∀ m, (∃ k, k < m ∧ ∃ hk : k < topo.length, topo[k]'hk ∉ ord) →
        ∃ k, ∃ hk : k < topo.length,
          topo[k]'hk ∉ ord ∧ ∀ j (hj : j < k), topo[j]'(Nat.lt_trans hj hk) ∈ ord by
      rcases hex with ⟨k, hk, hnot⟩
      exact this topo.length ⟨k, hk, hk, hnot⟩
    intro m
    induction m with
    | zero => rintro ⟨_, hk, _⟩; omega
    | succ m ih =>
      rintro ⟨k, hk, hkt, hnot⟩
      by_cases hsm : ∃ k', k' < m ∧ ∃ hk' : k' < topo.length, topo[k']'hk' ∉ ord
      · exact ih hsm
      · push Not at hsm
        have hkeq : k = m := by
          by_contra hne
          have hkm : k < m := by omega
          exact hnot (hsm k hkm hkt)
        subst hkeq
        exact ⟨k, hkt, hnot, fun j hj => hsm j hj (Nat.lt_trans hj hkt)⟩
  rcases hmin with ⟨k, hk, hk_not, hk_min⟩
  set w := topo[k]'hk
  have hw_lt : w.val < n := hrange w (List.getElem_mem hk)
  rcases hstuck w hw_lt with hwin | ⟨e, he_in, he2, he1_not⟩
  · exact hk_not hwin
  · rcases hedges e he_in with ⟨i, j, hi, hj, hij, hei, hej⟩
    have hjk : j = k := by
      have heq_elem : topo[j]'hj = topo[k]'hk := hej.trans he2
      by_contra hne
      have hpw := List.pairwise_iff_getElem.mp hnodup
      rcases Nat.lt_or_gt_of_ne hne with h1 | h2
      · exact hpw j k hj hk h1 heq_elem
      · exact hpw k j hk hj h2 heq_elem.symm
    subst hjk
    have hi_in : topo[i]'hi ∈ ord := hk_min i hij
    rw [hei] at hi_in
    exact he1_not hi_in

/-- `schedule_hooks` is total, returns a valid topological permutation with
    min-ID tie-breaking (reducing to `[0..n)` when edgeless), and returns `Err`
    iff out of range or no valid topological ordering exists (`HOOK-7`). -/
theorem schedule_hooks_spec (hook_count : Usize) (edges : Slice (U32 × U32)) :
    inputs.schedule_hooks hook_count edges ⦃ res =>
      match res with
      | .Ok ord =>
        hook_count.val ≤ U32.max ∧
        (∀ e ∈ edges.val, e.1.val < hook_count.val ∧ e.2.val < hook_count.val) ∧
        ValidTopo hook_count.val edges.val ord.val ∧
        (edges.val = [] → ∀ k (hk : k < ord.val.length), (ord.val[k]'hk).val = k) ∧
        (∀ k (hk : k < ord.val.length) (w : U32), w.val < (ord.val[k]'hk).val →
          w ∈ ord.val.take k ∨ ∃ e ∈ edges.val, e.2 = w ∧ e.1 ∉ ord.val.take k)
      | .Err _ =>
        hook_count.val > U32.max ∨
        (∃ e ∈ edges.val, e.1.val ≥ hook_count.val ∨ e.2.val ≥ hook_count.val) ∨
        ¬ ∃ ord, ValidTopo hook_count.val edges.val ord ⦄ := by
  unfold inputs.schedule_hooks
  step as ⟨ u32m, hu32m ⟩
  have hu32m_val : u32m.val = U32.max := by
    unfold core.num.U32.MAX at hu32m
    have h1 : u32m.val = U32.rMax := by rw [hu32m]; scalar_tac
    simpa [U32.rMax, U32.max, U32.numBits] using h1
  split_ifs with hgt
  · simp only [WP.spec_ok]
    left; scalar_tac
  · have hbound : hook_count.val ≤ U32.max := by scalar_tac
    step with edges_in_range_spec as ⟨ binr, hbinr ⟩
    split_ifs with hinr
    · have hedges_ok := hbinr.mp hinr
      unfold inputs.schedule_hooks_loop
      apply loop.spec_decr_nat
        (fun ord : alloc.vec.Vec U32 => hook_count.val - ord.val.length)
        (fun ord : alloc.vec.Vec U32 =>
          ord.val.length ≤ hook_count.val ∧
          ord.val.Nodup ∧
          (∀ x ∈ ord.val, x.val < hook_count.val) ∧
          (∀ k (hk : k < ord.val.length) (e : U32 × U32), e ∈ edges.val →
            e.2 = ord.val[k]'hk → e.1 ∈ ord.val.take k) ∧
          (edges.val = [] → ∀ k (hk : k < ord.val.length), (ord.val[k]'hk).val = k) ∧
          (∀ k (hk : k < ord.val.length) (w : U32), w.val < (ord.val[k]'hk).val →
            w ∈ ord.val.take k ∨ ∃ e ∈ edges.val, e.2 = w ∧ e.1 ∉ ord.val.take k))
      · intro ord ⟨hlen_le, hnd, hrange, hpreds, hedgeless, htie⟩
        unfold inputs.schedule_hooks_loop.body
        dsimp only
        split_ifs with hlt
        · have hlt' : ord.val.length < hook_count.val := by scalar_tac
          step with next_ready_spec hook_count (alloc.vec.Vec.deref ord) edges hbound as ⟨ opt, hopt ⟩
          simp only [deref_val] at hopt
          cases opt with
          | none =>
            step with collect_unscheduled_total hook_count (alloc.vec.Vec.deref ord) hbound as ⟨ _ ⟩
            right; right
            exact no_valid_topo_of_stuck hlt' hopt
          | some v =>
            rcases hopt with ⟨hv_lt, hv_not, hv_preds, hv_tie⟩
            have hroom : ord.val.length < Usize.max := by scalar_tac
            step as ⟨ ord1, hord1 ⟩
            have hlen1 : ord1.val.length = ord.val.length + 1 := by
              rw [hord1, List.length_append, List.length_singleton]
            refine ⟨by omega, ?_, ?_, ?_, ?_, ?_, by omega⟩
            · rw [hord1]
              exact List.nodup_append.mpr
                ⟨hnd, List.nodup_singleton v, fun x hx y hy => by
                  rw [List.mem_singleton] at hy; subst hy; intro h; subst h; exact hv_not hx⟩
            · intro x hx
              rw [hord1, List.mem_append, List.mem_singleton] at hx
              rcases hx with hx | rfl
              · exact hrange x hx
              · exact hv_lt
            · intro k hk e he he2
              by_cases hko : k < ord.val.length
              · have hget : ord1.val[k]'hk = ord.val[k]'hko := by
                  simp [hord1, List.getElem_append_left hko]
                have htake : ord1.val.take k = ord.val.take k := by
                  rw [hord1, List.take_append_of_le_length (by omega)]
                rw [htake]; exact hpreds k hko e he (hget ▸ he2)
              · have hkeq : k = ord.val.length := by omega
                subst hkeq
                have hget : ord1.val[ord.val.length]'hk = v := by simp [hord1]
                have htake : ord1.val.take ord.val.length = ord.val := by
                  rw [hord1, List.take_append_of_le_length (le_refl _), List.take_length]
                rw [htake]; exact hv_preds e he (hget ▸ he2)
            · intro he_nil k hk
              by_cases hko : k < ord.val.length
              · have hget : ord1.val[k]'hk = ord.val[k]'hko := by
                  simp [hord1, List.getElem_append_left hko]
                rw [hget]; exact hedgeless he_nil k hko
              · have hkeq : k = ord.val.length := by omega
                subst hkeq
                have hget : ord1.val[ord.val.length]'hk = v := by simp [hord1]
                rw [hget]
                have hge : ord.val.length ≤ v.val := by
                  by_contra hltv
                  have hkv : v.val < ord.val.length := by omega
                  have hmem_v : ord.val[v.val]'hkv ∈ ord.val := List.getElem_mem hkv
                  have heq_v : ord.val[v.val]'hkv = v := by
                    have := hedgeless he_nil v.val hkv
                    scalar_tac
                  exact hv_not (heq_v ▸ hmem_v)
                have hle : v.val ≤ ord.val.length := by
                  by_contra hgtv
                  have hlt_u32 : ord.val.length ≤ U32.max := by omega
                  let w : U32 := UScalar.ofNatCore ord.val.length (by scalar_tac)
                  have hw_val : w.val = ord.val.length := by rfl
                  have hw_lt : w.val < v.val := by rw [hw_val]; omega
                  rcases hv_tie w hw_lt with hwin | ⟨e, he_in, _⟩
                  · rcases List.getElem_of_mem hwin with ⟨j, hj, hj_eq⟩
                    have := hedgeless he_nil j hj
                    rw [hj_eq, hw_val] at this
                    omega
                  · rw [he_nil] at he_in; cases he_in
                omega
            · intro k hk w hw
              by_cases hko : k < ord.val.length
              · have hget : ord1.val[k]'hk = ord.val[k]'hko := by
                  simp [hord1, List.getElem_append_left hko]
                have htake : ord1.val.take k = ord.val.take k := by
                  rw [hord1, List.take_append_of_le_length (by omega)]
                rw [htake]; exact htie k hko w (hget ▸ hw)
              · have hkeq : k = ord.val.length := by omega
                subst hkeq
                have hget : ord1.val[ord.val.length]'hk = v := by simp [hord1]
                have htake : ord1.val.take ord.val.length = ord.val := by
                  rw [hord1, List.take_append_of_le_length (le_refl _), List.take_length]
                rw [htake]; exact hv_tie w (hget ▸ hw)
        · simp only [WP.spec_ok]
          have hlen_eq : ord.val.length = hook_count.val := by scalar_tac
          refine ⟨hbound, hedges_ok, ⟨hlen_eq, hnd, hrange, ?_⟩, hedgeless, htie⟩
          intro e he
          have he2_lt : e.2.val < hook_count.val := (hedges_ok e he).2
          have hsurj : ∀ x : U32, x.val < hook_count.val → x ∈ ord.val := by
            intro x hx
            by_contra hx_not
            have hnodup_x : (x :: ord.val).Nodup := List.nodup_cons.mpr ⟨hx_not, hnd⟩
            have hrange_x : ∀ y ∈ x :: ord.val, y.val < hook_count.val := by
              intro y hy
              rcases List.mem_cons.mp hy with rfl | hy
              · exact hx
              · exact hrange y hy
            have hvals_nd : ((x :: ord.val).map (fun y => y.val)).Nodup := by
              refine List.Nodup.map (fun a b hab => by scalar_tac) hnodup_x
            have hsub : ∀ v ∈ (x :: ord.val).map (fun y => y.val), v ∈ List.range hook_count.val := by
              intro v hv
              rcases List.mem_map.mp hv with ⟨y, hy, rfl⟩
              exact List.mem_range.mpr (hrange_x y hy)
            have hle_len : ∀ (l1 l2 : List Nat), l1.Nodup → (∀ z ∈ l1, z ∈ l2) → l1.length ≤ l2.length := by
              intro l1
              induction l1 with
              | nil => intro _ _ _; exact Nat.zero_le _
              | cons a t1 ih =>
                intro l2 hnd' hs'
                rcases List.nodup_cons.mp hnd' with ⟨ha_not', ht1'⟩
                rcases List.append_of_mem (hs' a (by simp)) with ⟨p1, p2, rfl⟩
                have hsub' : ∀ z ∈ t1, z ∈ p1 ++ p2 := by
                  intro z hz
                  have hne : z ≠ a := fun h => ha_not' (h ▸ hz)
                  have hm := hs' z (List.mem_cons_of_mem a hz)
                  rw [List.mem_append, List.mem_cons] at hm
                  rcases hm with h | rfl | h
                  · exact List.mem_append_left _ h
                  · exact absurd rfl hne
                  · exact List.mem_append_right _ h
                have := ih (p1 ++ p2) ht1' hsub'
                simp only [List.length_cons, List.length_append] at this ⊢
                omega
            have := hle_len _ (List.range hook_count.val) hvals_nd hsub
            simp [hlen_eq] at this
          rcases List.getElem_of_mem (hsurj e.2 he2_lt) with ⟨j, hj, hej⟩
          have he1_take : e.1 ∈ ord.val.take j := hpreds j hj e he hej.symm
          rcases List.getElem_of_mem he1_take with ⟨i, hi_take, hei_take⟩
          have hi_lt_j : i < j := by rw [List.length_take] at hi_take; omega
          have hi_ord : i < ord.val.length := Nat.lt_trans hi_lt_j hj
          have hei : ord.val[i]'hi_ord = e.1 := by
            rw [List.getElem_take] at hei_take; exact hei_take
          exact ⟨i, j, hi_ord, hj, hi_lt_j, hei, hej⟩
      · refine ⟨Nat.zero_le _, List.nodup_nil, ?_, ?_, ?_, ?_⟩
        · intro _ h; exact nomatch h
        · intro _ hk; simp at hk
        · intro _ _ hk; simp at hk
        · intro _ hk; simp at hk
    · simp only [WP.spec_ok]
      right; left
      by_contra hno
      push Not at hno
      exact hinr (hbinr.mpr (fun e he => ⟨(hno e he).1, (hno e he).2⟩))

/-! ## `decide_due` (`HOOK-8`) -/

/-- `decide_due` is total, blocks whenever any required predecessor failed in the
    current run (even under `repair`), and otherwise classifies repair,
    unrecorded, up-to-date, or changed with non-empty diffs (`HOOK-8`). -/
theorem decide_due_spec
    (recorded : Option inputs.HookRecord) (target : inputs.HookRecord)
    (repair : Bool) (required_predecessors failed_in_run : Slice U32)
    (hroom : ∀ rec, recorded = some rec →
      rec.atoms.val.length + target.atoms.val.length ≤ Usize.max) :
    inputs.decide_due recorded target repair required_predecessors failed_in_run ⦃ disp =>
      (∀ p, disp = .Blocked p → p ∈ required_predecessors.val ∧ p ∈ failed_in_run.val) ∧
      ((∃ p ∈ required_predecessors.val, p ∈ failed_in_run.val) →
        ∃ p, disp = .Blocked p ∧ p ∈ required_predecessors.val ∧ p ∈ failed_in_run.val) ∧
      ((¬ ∃ p ∈ required_predecessors.val, p ∈ failed_in_run.val) →
        if repair then
          disp = .Due .Repair
        else
          match recorded with
          | none => disp = .Due .Unrecorded
          | some rec =>
            (rec.atoms.val ≠ target.atoms.val →
              ∃ diffs, disp = .Due (.Changed diffs) ∧ diffs.val ≠ []) ∧
            (rec.atoms.val = target.atoms.val ∧ rec.digest = target.digest →
              disp = .UpToDate) ∧
            (rec.atoms.val = target.atoms.val ∧ rec.digest ≠ target.digest →
              disp = .Due .Unrecorded)) ⦄ := by
  unfold inputs.decide_due inputs.decide_due_loop
  apply loop.spec_decr_nat
    (fun i : Usize => required_predecessors.val.length - i.val)
    (fun i : Usize =>
      ∃ hi : i.val ≤ required_predecessors.val.length,
      ∀ k (hk : k < i.val),
        required_predecessors.val[k]'(Nat.lt_of_lt_of_le hk hi) ∉ failed_in_run.val)
  · intro i ⟨hi_le, hprev⟩
    unfold inputs.decide_due_loop.body
    dsimp only
    by_cases hlt : i < required_predecessors.len
    · simp only [hlt, ↓reduceIte]
      have hlt' : i.val < required_predecessors.val.length := by scalar_tac
      step as ⟨ pred, hpred ⟩
      step with contains_u32_spec as ⟨ bf, hbf ⟩
      cases hbf_eq : bf with
      | true =>
        simp only [↓reduceIte, WP.spec_ok]
        have hmem_req : pred ∈ required_predecessors.val := hpred ▸ List.getElem_mem hlt'
        have hmem_fail : pred ∈ failed_in_run.val := hbf.mp hbf_eq
        refine ⟨fun p hp => by cases hp; exact ⟨hmem_req, hmem_fail⟩,
                fun _ _ _ => ⟨pred, rfl, hmem_req, hmem_fail⟩,
                fun hno => absurd ⟨pred, hmem_req, hmem_fail⟩ hno⟩
      | false =>
        simp only [Bool.false_eq_true, ↓reduceIte]
        step as ⟨ i2, hi2 ⟩
        have hi2v : i2.val = i.val + 1 := by scalar_tac
        refine ⟨⟨by omega, ?_⟩, by scalar_tac⟩
        intro k hk
        by_cases hki : k < i.val
        · exact hprev k hki
        · have hkeq : k = i.val := by omega
          subst hkeq; rw [← hpred]; intro hm
          have := hbf.mpr hm
          rw [hbf_eq] at this; cases this
    · simp only [hlt, ↓reduceIte]
      have hi_eq : i.val = required_predecessors.val.length := by scalar_tac
      have hno_fail : ¬ ∃ p ∈ required_predecessors.val, p ∈ failed_in_run.val := by
        rintro ⟨p, hp_req, hp_fail⟩
        rcases List.getElem_of_mem hp_req with ⟨k, hk, rfl⟩
        exact hprev k (by omega) hp_fail
      by_cases hrep : repair = true
      · simp only [hrep, ↓reduceIte, WP.spec_ok]
        refine ⟨(fun _ h => by cases h), fun h => absurd h hno_fail, fun _ => trivial⟩
      · have hrepf : repair = false := Bool.eq_false_iff.mpr hrep
        simp only [hrepf, Bool.false_eq_true, ↓reduceIte]
        revert hroom
        cases recorded with
        | none =>
          intro _
          simp only [WP.spec_ok]
          refine ⟨(fun _ h => by cases h), fun h => absurd h hno_fail, fun _ => trivial⟩
        | some prior =>
          intro hroom
          dsimp only
          have hroom_s : (alloc.vec.Vec.deref prior.atoms).val.length +
              (alloc.vec.Vec.deref target.atoms).val.length ≤ Usize.max := by
            simp only [deref_val]; exact hroom prior rfl
          step with diff_atoms_empty_iff_eq (alloc.vec.Vec.deref prior.atoms)
            (alloc.vec.Vec.deref target.atoms) hroom_s as ⟨ diffs, hdiffs ⟩
          simp only [deref_val] at hdiffs
          step as ⟨ bemp, hbemp ⟩
          have hemp_iff : bemp = true ↔ diffs.val = [] := by
            rw [hbemp]
            simp only [List.length_eq_zero_iff]
          cases he : bemp with
          | true =>
            simp only [↓reduceIte]
            have hnil : diffs.val = [] := hemp_iff.mp he
            have hatoms_eq : prior.atoms.val = target.atoms.val := hdiffs.mp hnil
            step with digest_same_spec as ⟨ bd, hbd ⟩
            cases hd : bd with
            | true =>
              simp only [↓reduceIte, WP.spec_ok]
              have hdig_eq : prior.digest = target.digest := hbd.mp hd
              refine ⟨(fun _ h => by cases h), fun p hp1 hp2 => absurd ⟨p, hp1, hp2⟩ hno_fail, fun _ => ?_⟩
              exact ⟨fun hne => absurd hatoms_eq hne, fun _ _ => trivial, fun _ h => absurd hdig_eq h⟩
            | false =>
              simp only [Bool.false_eq_true, ↓reduceIte, WP.spec_ok]
              have hdig_ne : prior.digest ≠ target.digest := fun h => by
                have := hbd.mpr h; rw [hd] at this; cases this
              refine ⟨(fun _ h => by cases h), fun p hp1 hp2 => absurd ⟨p, hp1, hp2⟩ hno_fail, fun _ => ?_⟩
              exact ⟨fun hne => absurd hatoms_eq hne, fun _ h => absurd h hdig_ne, fun _ _ => trivial⟩
          | false =>
            simp only [Bool.false_eq_true, ↓reduceIte, WP.spec_ok]
            have hne_diffs : diffs.val ≠ [] := fun h => by
              have := hemp_iff.mpr h; rw [he] at this; cases this
            have hatoms_ne : prior.atoms.val ≠ target.atoms.val := fun h => hne_diffs (hdiffs.mpr h)
            refine ⟨(fun _ h => by cases h), fun p hp1 hp2 => absurd ⟨p, hp1, hp2⟩ hno_fail, fun _ => ?_⟩
            exact ⟨fun _ => ⟨diffs, rfl, hne_diffs⟩,
                   fun h _ => absurd h hatoms_ne,
                   fun h _ => absurd h hatoms_ne⟩
  · exact ⟨Nat.zero_le _, fun _ hk => by scalar_tac⟩

end Gripsack.Kernel.Inputs
