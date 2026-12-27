import Extracted.GripsackKernel.Parts
import Kernel.Scan

/-!
# A tool made of parts (docs/spec/select.md, #633)

Theorems over the Aeneas translation of `gripsack_kernel::parts`:

* `assemble_tree` (`TREE-6`): when `assemble` gives a tree, its placements
  are part by part, entry by entry: every entry of every part, each once
  (`placements_mem`, `placements_nodup`).
* `assemble_perm` (`TREE-7`): for the parts in another order, `assemble`
  refuses exactly when it refused, and the placed (path, entry) pairs are a
  permutation of the first ones.
* `assemble_clash_iff` (`TREE-8`): `assemble` refuses exactly when two part
  paths clash: one is the other or a directory above it, ASCII case
  ignored; the pair it names is such a pair.
* `placed_disjoint`: under two paths that do not clash, no placement of
  one part is a placement of the other, even with case ignored.
-/

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Kernel.Parts

/-! ## Names and clashes -/

/-- A byte with ASCII capitals lowered. -/
def Fold (b : U8) : Nat := if 65 ≤ b.val ∧ b.val ≤ 90 then b.val + 32 else b.val

/-- A name with ASCII case ignored. -/
def Name (c : alloc.vec.Vec U8) : List Nat := c.val.map Fold

/-- `a` is `b`, or a directory above it, with ASCII case ignored. -/
def Leads (a b : List (alloc.vec.Vec U8)) : Prop := a.map Name <+: b.map Name

/-- Two part paths cannot share one tree. -/
def Clash (a b : List (alloc.vec.Vec U8)) : Prop := Leads a b ∨ Leads b a

@[simp] theorem deref_val' {α : Type} (v : alloc.vec.Vec α) :
    (alloc.vec.Vec.deref v).val = v.val := by
  simp [alloc.vec.Vec.deref]

theorem clash_comm {a b : List (alloc.vec.Vec U8)} : Clash a b ↔ Clash b a := Or.comm

@[step]
theorem between_spec (b low high : U8) :
    parts.between b low high ⦃ r => r = true ↔ low.val ≤ b.val ∧ b.val ≤ high.val ⦄ := by
  unfold parts.between
  split_ifs with h
  · simp only [WP.spec_ok, decide_eq_true_eq]
    constructor
    · intro h2; exact ⟨by scalar_tac, by scalar_tac⟩
    · intro h2; scalar_tac
  · simp only [WP.spec_ok, Bool.false_eq_true, false_iff, not_and, not_le]
    intro h2; exfalso; apply h; scalar_tac

@[step]
theorem fold_spec (b : U8) : parts.fold b ⦃ r => r.val = Fold b ⦄ := by
  unfold parts.fold
  step as ⟨ c, hc ⟩
  unfold Fold
  by_cases hcap : 65 ≤ b.val ∧ b.val ≤ 90
  · have : c = true := hc.mpr (by simpa using hcap)
    simp only [this, ↓reduceIte, hcap, and_self]
    step as ⟨ r, hr ⟩
    simpa using hr
  · have : c = false := by
      cases c
      · rfl
      · exact absurd (by simpa using hc.mp rfl) hcap
    simp [this, hcap]

theorem same_folded_spec (a b : Slice U8) :
    parts.same_folded a b ⦃ r => r = true ↔ a.val.map Fold = b.val.map Fold ⦄ := by
  unfold parts.same_folded
  dsimp only
  by_cases hne : (a.len != b.len) = true
  · simp only [hne, ↓reduceIte, WP.spec_ok, Bool.false_eq_true, false_iff]
    intro h
    have := congrArg List.length h
    simp only [List.length_map] at this
    rw [bne_iff_ne] at hne
    exact hne (by scalar_tac)
  · simp only [hne, Bool.false_eq_true, ↓reduceIte]
    have hlen : a.val.length = b.val.length := by
      rw [bne_iff_ne, not_not] at hne
      have := congrArg UScalar.val hne
      simpa [Slice.len_val] using this
    unfold parts.same_folded_loop
    refine WP.spec_mono (scan_spec a.val.length false
      (fun j => (a.val.map Fold)[j]? ≠ (b.val.map Fold)[j]?) _ _ ?_) ?_
    · intro i _
      unfold parts.same_folded_loop.body
      dsimp only
      by_cases hlt : i < a.len
      · simp only [hlt, ↓reduceIte]
        have hlt' : i.val < a.val.length := by scalar_tac
        step as ⟨ x, hx ⟩
        step as ⟨ fx, hfx ⟩
        step as ⟨ y, hy ⟩
        step as ⟨ fy, hfy ⟩
        have hiff : (fx != fy) = true ↔ (a.val.map Fold)[i.val]? ≠ (b.val.map Fold)[i.val]? := by
          rw [List.getElem?_map, List.getElem?_map, List.getElem?_eq_getElem hlt',
            List.getElem?_eq_getElem (by omega), ← hx, ← hy]
          simp only [Option.map_some, ne_eq, Option.some.injEq, bne_iff_ne, ← hfx, ← hfy]
          constructor
          · intro h h2; exact h (UScalar.eq_of_val_eq h2)
          · intro h h2; exact h (by rw [h2])
        by_cases hd : (fx != fy) = true
        · simp only [hd, ↓reduceIte]
          exact (WP.spec_ok _).mpr (Or.inr ⟨hlt', Or.inl ⟨hiff.mp hd, rfl⟩⟩)
        · simp only [hd, Bool.false_eq_true, ↓reduceIte]
          step as ⟨ i2, hi2 ⟩
          exact Or.inr ⟨hlt', Or.inr ⟨fun h => hd (hiff.mpr h), i2, rfl, hi2⟩⟩
      · simp only [hlt, ↓reduceIte]
        exact (WP.spec_ok _).mpr (Or.inl ⟨by scalar_tac, rfl⟩)
    · intro r hr
      constructor
      · intro hrt
        apply List.ext_getElem?
        intro j
        by_contra hne'
        have hj : j < a.val.length := by
          by_contra hj
          apply hne'
          rw [List.getElem?_eq_none (by simp; omega), List.getElem?_eq_none (by simp; omega)]
        have : r = false := hr.mpr ⟨j, by simp, hj, hne'⟩
        simp [this] at hrt
      · intro heq
        cases r
        · obtain ⟨j, _, _, hj⟩ := hr.mp rfl
          exact absurd (by rw [heq]) hj
        · rfl

@[step]
theorem leads_spec (a b : Slice (alloc.vec.Vec U8)) :
    parts.leads a b ⦃ r => r = true ↔ Leads a.val b.val ⦄ := by
  unfold parts.leads Leads
  dsimp only
  by_cases hgt : a.len > b.len
  · simp only [hgt, ↓reduceIte, WP.spec_ok, Bool.false_eq_true, false_iff]
    intro h
    have := h.length_le
    simp only [List.length_map] at this
    scalar_tac
  · simp only [hgt, ↓reduceIte]
    have hle : a.val.length ≤ b.val.length := by scalar_tac
    unfold parts.leads_loop
    refine WP.spec_mono (scan_spec a.val.length false
      (fun j => (a.val.map Name)[j]? ≠ (b.val.map Name)[j]?) _ _ ?_) ?_
    · intro i _
      unfold parts.leads_loop.body
      dsimp only
      by_cases hlt : i < a.len
      · simp only [hlt, ↓reduceIte]
        have hlt' : i.val < a.val.length := by scalar_tac
        step as ⟨ v, hv ⟩
        step as ⟨ w, hw ⟩
        step with same_folded_spec as ⟨ s, hs ⟩
        have hiff : s = true ↔ (a.val.map Name)[i.val]? = (b.val.map Name)[i.val]? := by
          rw [hs, List.getElem?_map, List.getElem?_map, List.getElem?_eq_getElem hlt',
            List.getElem?_eq_getElem (by omega), ← hv, ← hw]
          simp [Name, deref_val']
        by_cases hst : s = true
        · simp only [hst, ↓reduceIte]
          step as ⟨ i2, hi2 ⟩
          exact Or.inr ⟨hlt', Or.inr ⟨not_not.mpr (hiff.mp hst), i2, rfl, hi2⟩⟩
        · simp only [hst, Bool.false_eq_true, ↓reduceIte]
          exact (WP.spec_ok _).mpr (Or.inr ⟨hlt', Or.inl ⟨fun h => hst (hiff.mpr h), rfl⟩⟩)
      · simp only [hlt, ↓reduceIte]
        exact (WP.spec_ok _).mpr (Or.inl ⟨by scalar_tac, rfl⟩)
    · intro r hr
      rw [List.prefix_iff_eq_take]
      constructor
      · intro hrt
        apply List.ext_getElem?
        intro j
        by_cases hj : j < a.val.length
        · by_contra hne'
          have : r = false := hr.mpr ⟨j, by simp, hj, by
            rw [List.getElem?_take_of_lt (by simpa using hj)] at hne'
            exact hne'⟩
          simp [this] at hrt
        · rw [List.getElem?_eq_none (by simp; omega), List.getElem?_eq_none (by simp; omega)]
      · intro heq
        cases r
        · exfalso
          obtain ⟨j, _, hj, hne'⟩ := hr.mp rfl
          apply hne'
          rw [heq, List.getElem?_take_of_lt (by simpa using hj)]
        · rfl

@[step]
theorem clash_spec (a b : Slice (alloc.vec.Vec U8)) :
    parts.clash a b ⦃ r => r = true ↔ Clash a.val b.val ⦄ := by
  unfold parts.clash Clash
  step as ⟨ x, hx ⟩
  by_cases hxt : x = true
  · simp only [hxt, ↓reduceIte, WP.spec_ok, true_iff]
    exact Or.inl (hx.mp hxt)
  · simp only [hxt, Bool.false_eq_true, ↓reduceIte]
    step as ⟨ y, hy ⟩
    rw [hy]
    constructor
    · exact Or.inr
    · rintro (h | h)
      · exact absurd (hx.mpr h) hxt
      · exact h

/-! ## Searches that return what they found -/

/-- A search over `[start, n)` that returns the first hit with what it
found: the body returns `some x` at the first index with `Q`, and moves on
otherwise; past the end it returns `none`. -/
theorem find_spec {α : Type} (n : Nat) (Q : Nat → Prop) (R : Nat → α → Prop)
    (body : Usize → Result (ControlFlow Usize (Option α))) (start : Usize)
    (hbody : ∀ i : Usize, start.val ≤ i.val → body i ⦃ r =>
      (n ≤ i.val ∧ r = .done none) ∨
      (i.val < n ∧ ((Q i.val ∧ ∃ x, R i.val x ∧ r = .done (some x)) ∨
        (¬ Q i.val ∧ ∃ i' : Usize, r = .cont i' ∧ i'.val = i.val + 1))) ⦄) :
    loop body start ⦃ r => (r = none ↔ ∀ j, start.val ≤ j → j < n → ¬ Q j) ∧
      ∀ x, r = some x → ∃ j, start.val ≤ j ∧ j < n ∧ R j x ⦄ := by
  apply loop.spec_decr_nat (fun i : Usize => n - i.val)
    (fun i : Usize => start.val ≤ i.val ∧ ∀ j, start.val ≤ j → j < i.val → ¬ Q j)
  · intro i ⟨hi, hprefix⟩
    refine WP.spec_mono (hbody i hi) ?_
    rintro r (⟨hn, rfl⟩ | ⟨hn, ⟨hq, x, hx, rfl⟩ | ⟨hq, i', rfl, hi'⟩⟩)
    · refine ⟨⟨fun _ j hj hjn => hprefix j hj (by omega), fun _ => rfl⟩, ?_⟩
      intro x hx; cases hx
    · refine ⟨⟨fun h => (by cases h), fun h => absurd hq (h i.val hi hn)⟩, ?_⟩
      intro y hy
      have hxy : x = y := by simpa using hy
      subst hxy
      exact ⟨i.val, hi, hn, hx⟩
    · refine ⟨⟨by omega, ?_⟩, by omega⟩
      intro j hj hji
      by_cases hlt : j < i.val
      · exact hprefix j hj hlt
      · have : j = i.val := by omega
        subst this
        exact hq
  · exact ⟨le_refl _, fun j hj hji => by omega⟩

/-- The path of part `i`, or none past the end. -/
def PathAt (ps : List parts.Part) (i : Nat) : List (alloc.vec.Vec U8) :=
  (ps[i]?.map (·.path.val)).getD []

/-- Parts `i` and `j` are both there and their paths clash. -/
def ClashAt (ps : List parts.Part) (i j : Nat) : Prop :=
  i < ps.length ∧ j < ps.length ∧ Clash (PathAt ps i) (PathAt ps j)

theorem pathAt_get {ps : List parts.Part} {i : Nat} (h : i < ps.length) :
    PathAt ps i = ps[i].path.val := by
  simp [PathAt, List.getElem?_eq_getElem h]

theorem clashing_after_spec (ps : Slice parts.Part) (i : Usize) (hi : i.val < ps.val.length) :
    parts.clashing_after ps i ⦃ r =>
      (r = none ↔ ∀ j, i.val < j → j < ps.val.length → ¬ ClashAt ps.val i.val j) ∧
      ∀ j, r = some j → i.val < j.val ∧ ClashAt ps.val i.val j.val ⦄ := by
  unfold parts.clashing_after
  step as ⟨ j0, hj0 ⟩
  unfold parts.clashing_after_loop
  refine WP.spec_mono (find_spec ps.val.length (fun j => ClashAt ps.val i.val j)
    (fun j (x : Usize) => x.val = j ∧ ClashAt ps.val i.val j) _ _ ?_) ?_
  · intro j _
    unfold parts.clashing_after_loop.body
    dsimp only
    by_cases hlt : j < ps.len
    · simp only [hlt, ↓reduceIte]
      have hlt' : j.val < ps.val.length := by scalar_tac
      step as ⟨ p, hp ⟩
      step as ⟨ q, hq ⟩
      step as ⟨ c, hc ⟩
      have hiff : c = true ↔ ClashAt ps.val i.val j.val := by
        rw [hc]
        unfold ClashAt
        rw [pathAt_get hi, pathAt_get hlt', ← hp, ← hq]
        simp [hi, hlt', deref_val']
      by_cases hct : c = true
      · simp only [hct, ↓reduceIte]
        exact (WP.spec_ok _).mpr (Or.inr ⟨hlt', Or.inl ⟨hiff.mp hct, j, rfl, hiff.mp hct, rfl⟩⟩)
      · simp only [hct, Bool.false_eq_true, ↓reduceIte]
        step as ⟨ j1, hj1 ⟩
        exact Or.inr ⟨hlt', Or.inr ⟨fun h => hct (hiff.mpr h), j1, rfl, hj1⟩⟩
    · simp only [hlt, ↓reduceIte]
      exact (WP.spec_ok _).mpr (Or.inl ⟨by scalar_tac, rfl⟩)
  · rintro r ⟨hnone, hsome⟩
    refine ⟨?_, ?_⟩
    · rw [hnone]
      constructor
      · intro h j hij hj; exact h j (by omega) hj
      · intro h j hij hj; exact h j (by omega) hj
    · intro j hj
      obtain ⟨k, hk, _, hjk, hc⟩ := hsome j hj
      rw [hjk]
      exact ⟨by omega, hc⟩

@[step]
theorem clashing_spec (ps : Slice parts.Part) :
    parts.clashing ps ⦃ r =>
      (r = none ↔ ∀ i j, i < j → j < ps.val.length → ¬ ClashAt ps.val i j) ∧
      ∀ p : Usize × Usize, r = some p → p.1.val < p.2.val ∧ ClashAt ps.val p.1.val p.2.val ⦄ := by
  unfold parts.clashing parts.clashing_loop
  refine WP.spec_mono (find_spec ps.val.length
    (fun i => ∃ j, i < j ∧ j < ps.val.length ∧ ClashAt ps.val i j)
    (fun i (p : Usize × Usize) => p.1.val = i ∧ p.1.val < p.2.val ∧ ClashAt ps.val p.1.val p.2.val)
    _ _ ?_) ?_
  · intro i _
    unfold parts.clashing_loop.body
    dsimp only
    by_cases hlt : i < ps.len
    · simp only [hlt, ↓reduceIte]
      have hlt' : i.val < ps.val.length := by scalar_tac
      apply WP.spec_bind (clashing_after_spec ps i hlt')
      rintro o ⟨ho1, ho2⟩
      cases o with
      | none =>
        simp only
        step as ⟨ i2, hi2 ⟩
        refine Or.inr ⟨hlt', Or.inr ⟨?_, i2, rfl, hi2⟩⟩
        rintro ⟨j, hij, hj, hc⟩
        exact ho1.mp rfl j hij hj hc
      | some j =>
        simp only [WP.spec_ok]
        obtain ⟨hij, hc⟩ := ho2 j rfl
        exact Or.inr ⟨hlt', Or.inl ⟨⟨j.val, hij, hc.2.1, hc⟩, (i, j), ⟨rfl, hij, hc⟩, rfl⟩⟩
    · simp only [hlt, ↓reduceIte]
      exact (WP.spec_ok _).mpr (Or.inl ⟨by scalar_tac, rfl⟩)
  · rintro r ⟨hnone, hsome⟩
    refine ⟨?_, ?_⟩
    · rw [hnone]
      constructor
      · intro h i j hij hj hc
        exact h i (by simp) (by omega) ⟨j, hij, hj, hc⟩
      · rintro h i _ _ ⟨j, hij, hj, hc⟩
        exact h i j hij hj hc
    · intro p hp
      obtain ⟨_, _, _, _, h2, h3⟩ := hsome p hp
      exact ⟨h2, h3⟩

/-! ## Placements -/

/-- The placements of a vector, as numbers. -/
def Pl (v : alloc.vec.Vec (Usize × Usize)) : List (Nat × Nat) :=
  v.val.map (fun p => (p.1.val, p.2.val))

/-- How many entries part `i` has, or none past the end. -/
def EntriesAt (ps : List parts.Part) (i : Nat) : Nat :=
  (ps[i]?.map (·.entries.val)).getD 0

/-- The placements of the first `m` parts: part by part, entry by entry. -/
def PlacementsUpTo (ps : List parts.Part) (m : Nat) : List (Nat × Nat) :=
  (List.range m).flatMap (fun i => (List.range (EntriesAt ps i)).map (fun k => (i, k)))

/-- Every placement of the parts. -/
def Placements (ps : List parts.Part) : List (Nat × Nat) := PlacementsUpTo ps ps.length

/-- How many entries the first `m` parts have together. -/
def TotalUpTo (ps : List parts.Part) (m : Nat) : Nat :=
  ((List.range m).map (EntriesAt ps)).sum

theorem placementsUpTo_length (ps : List parts.Part) (m : Nat) :
    (PlacementsUpTo ps m).length = TotalUpTo ps m := by
  induction m with
  | zero => simp [PlacementsUpTo, TotalUpTo]
  | succ m ih =>
    unfold PlacementsUpTo TotalUpTo at *
    rw [List.range_succ, List.flatMap_append, List.length_append, ih, List.map_append,
      List.sum_append]
    simp

theorem place_spec (out : alloc.vec.Vec (Usize × Usize)) (i entries : Usize)
    (hcap : out.val.length + entries.val ≤ Usize.max) :
    parts.place out i entries ⦃ r =>
      Pl r = Pl out ++ (List.range entries.val).map (fun k => (i.val, k)) ∧
      r.val.length = out.val.length + entries.val ⦄ := by
  unfold parts.place parts.place_loop
  apply loop.spec_decr_nat (fun s : alloc.vec.Vec (Usize × Usize) × Usize => entries.val - s.2.val)
    (fun s : alloc.vec.Vec (Usize × Usize) × Usize => s.2.val ≤ entries.val ∧
      Pl s.1 = Pl out ++ (List.range s.2.val).map (fun k => (i.val, k)) ∧
      s.1.val.length = out.val.length + s.2.val)
  · rintro ⟨acc, k⟩ ⟨hk, hacc, hlen⟩
    dsimp only at hk hacc hlen
    unfold parts.place_loop.body
    dsimp only
    by_cases hlt : k < entries
    · simp only [hlt, ↓reduceIte]
      have hmax : acc.val.length < Usize.max := by scalar_tac
      apply WP.spec_bind (alloc.vec.Vec.push_spec acc (i, k) hmax)
      intro acc1 hacc1
      step as ⟨ k1, hk1 ⟩
      have e1 : Pl acc1 = Pl out ++ (List.range k1.val).map (fun k => (i.val, k)) := by
        rw [hk1, List.range_succ, List.map_append, ← List.append_assoc, ← hacc]
        simp [Pl, hacc1]
      have e2 : acc1.val.length = out.val.length + k1.val := by
        rw [hacc1]; simp; scalar_tac
      all_goals (try and_intros)
      all_goals first | exact e1 | exact e2 | scalar_tac
    · simp only [hlt, ↓reduceIte, WP.spec_ok]
      have : k.val = entries.val := by scalar_tac
      rw [← this]
      exact ⟨hacc, hlen⟩
  · simp

theorem assemble_loop_spec (ps : Slice parts.Part)
    (hcap : TotalUpTo ps.val ps.val.length ≤ Usize.max) :
    parts.assemble_loop ps (alloc.vec.Vec.new (Usize × Usize)) 0#usize ⦃ r =>
      Pl r = Placements ps.val ⦄ := by
  unfold parts.assemble_loop
  have hmono : ∀ m, m ≤ ps.val.length → TotalUpTo ps.val m ≤ TotalUpTo ps.val ps.val.length := by
    intro m hm
    unfold TotalUpTo
    obtain ⟨d, hd⟩ := Nat.exists_eq_add_of_le hm
    rw [hd, List.range_add, List.map_append, List.sum_append]
    omega
  apply loop.spec_decr_nat (fun s : alloc.vec.Vec (Usize × Usize) × Usize => ps.val.length - s.2.val)
    (fun s : alloc.vec.Vec (Usize × Usize) × Usize => s.2.val ≤ ps.val.length ∧
      Pl s.1 = PlacementsUpTo ps.val s.2.val ∧ s.1.val.length = TotalUpTo ps.val s.2.val)
  · rintro ⟨acc, i⟩ ⟨hi, hacc, hlen⟩
    dsimp only at hi hacc hlen
    unfold parts.assemble_loop.body
    dsimp only
    by_cases hlt : i < ps.len
    · simp only [hlt, ↓reduceIte]
      have hlt' : i.val < ps.val.length := by scalar_tac
      step as ⟨ p, hp ⟩
      have hent : p.entries.val = EntriesAt ps.val i.val := by
        simp [EntriesAt, List.getElem?_eq_getElem hlt', hp]
      have hstep : TotalUpTo ps.val (i.val + 1) = TotalUpTo ps.val i.val + EntriesAt ps.val i.val := by
        unfold TotalUpTo
        rw [List.range_succ, List.map_append, List.sum_append]
        simp
      have hcap' : acc.val.length + p.entries.val ≤ Usize.max := by
        rw [hlen, hent, ← hstep]
        exact le_trans (hmono _ (by omega)) hcap
      apply WP.spec_bind (place_spec acc i p.entries hcap')
      rintro acc1 ⟨hacc1, hlen1⟩
      step as ⟨ i2, hi2 ⟩
      have e1 : Pl acc1 = PlacementsUpTo ps.val i2.val := by
        rw [hacc1, hacc, hi2, hent]
        unfold PlacementsUpTo
        rw [List.range_succ, List.flatMap_append]
        simp
      have e2 : acc1.val.length = TotalUpTo ps.val i2.val := by
        rw [hlen1, hlen, hi2, hstep, hent]
      all_goals (try and_intros)
      all_goals first | exact e1 | exact e2 | scalar_tac
    · simp only [hlt, ↓reduceIte, WP.spec_ok]
      have : i.val = ps.val.length := by scalar_tac
      rw [Placements, ← this]
      exact hacc
  · simp [PlacementsUpTo, TotalUpTo, Pl]

/-- `assemble`: a clash refuses, and the tree is the placements. -/
@[step]
theorem assemble_spec (ps : Slice parts.Part)
    (hcap : TotalUpTo ps.val ps.val.length ≤ Usize.max) :
    parts.assemble ps ⦃ r =>
      match r with
      | .Tree out => (∀ i j, i < j → j < ps.val.length → ¬ ClashAt ps.val i j) ∧
          Pl out = Placements ps.val
      | .Clash i j => i.val < j.val ∧ ClashAt ps.val i.val j.val ⦄ := by
  unfold parts.assemble
  step as ⟨ o, ho1, ho2 ⟩
  cases o with
  | none =>
    simp only
    apply WP.spec_bind (assemble_loop_spec ps hcap)
    intro out hout
    simp only [WP.spec_ok]
    exact ⟨ho1.mp rfl, hout⟩
  | some p =>
    obtain ⟨i, j⟩ := p
    exact (WP.spec_ok _).mpr (ho2 (i, j) rfl)

/-! ## The claims -/

/-- `TREE-6`: a tree is the placements, part by part, entry by entry. -/
theorem assemble_tree (ps : Slice parts.Part)
    (hcap : TotalUpTo ps.val ps.val.length ≤ Usize.max) (out : alloc.vec.Vec (Usize × Usize))
    (h : parts.assemble ps = ok (.Tree out)) : Pl out = Placements ps.val := by
  have := assemble_spec ps hcap
  rw [h] at this
  exact ((WP.spec_ok _).mp this).2

/-- `TREE-6`: the placements are every entry of every part. -/
theorem placements_mem (ps : List parts.Part) (i k : Nat) :
    (i, k) ∈ Placements ps ↔ ∃ h : i < ps.length, k < ps[i].entries.val := by
  unfold Placements PlacementsUpTo EntriesAt
  simp only [List.mem_flatMap, List.mem_range, List.mem_map, Prod.mk.injEq]
  constructor
  · rintro ⟨i', hi', k', hk', rfl, rfl⟩
    refine ⟨hi', ?_⟩
    simpa [List.getElem?_eq_getElem hi'] using hk'
  · rintro ⟨hi, hk⟩
    exact ⟨i, hi, k, by simpa [List.getElem?_eq_getElem hi] using hk, rfl, rfl⟩

/-- `TREE-6`: each once. -/
theorem placements_nodup (ps : List parts.Part) : (Placements ps).Nodup := by
  unfold Placements PlacementsUpTo
  rw [List.nodup_flatMap]
  refine ⟨?_, ?_⟩
  · intro i _
    exact (List.nodup_range).map (fun a b h => by simpa using h)
  · apply List.Pairwise.imp _ List.nodup_range
    intro a b hab
    simp only [Function.onFun, List.disjoint_iff_ne, List.mem_map, List.mem_range]
    rintro _ ⟨k, _, rfl⟩ _ ⟨k', _, rfl⟩ h
    exact hab (by simpa using congrArg Prod.fst h)

/-- `TREE-8`: `assemble` refuses exactly when two part paths clash. -/
theorem assemble_clash_iff (ps : Slice parts.Part)
    (hcap : TotalUpTo ps.val ps.val.length ≤ Usize.max) :
    parts.assemble ps ⦃ r =>
      (∃ i j, r = .Clash i j) ↔ ∃ i j, i < j ∧ j < ps.val.length ∧ ClashAt ps.val i j ⦄ := by
  apply WP.spec_mono (assemble_spec ps hcap)
  intro r hr
  cases r with
  | Tree out =>
    simp only [reduceCtorEq, exists_false, false_iff, not_exists, not_and]
    intro i j hij hj hc
    exact hr.1 i j hij hj hc
  | Clash i j =>
    exact ⟨fun _ => ⟨i.val, j.val, hr.1, hr.2.2.1, hr.2⟩, fun _ => ⟨i, j, rfl⟩⟩

/-- Under two paths that do not clash, no placement of one part is a
placement of the other, even with ASCII case ignored. -/
theorem placed_disjoint {a b : List (alloc.vec.Vec U8)} (h : ¬ Clash a b)
    (e e' : List (alloc.vec.Vec U8)) : (a ++ e).map Name ≠ (b ++ e').map Name := by
  intro heq
  apply h
  have ha : a.map Name <+: (b ++ e').map Name := by
    rw [← heq, List.map_append]; exact List.prefix_append _ _
  have hb : b.map Name <+: (b ++ e').map Name := by
    rw [List.map_append]; exact List.prefix_append _ _
  by_cases hle : a.length ≤ b.length
  · exact Or.inl (List.prefix_of_prefix_length_le ha hb (by simpa using hle))
  · exact Or.inr (List.prefix_of_prefix_length_le hb ha (by simp; omega))

/-- The placed (path, entry) pairs of a list of parts. -/
def Placed (ps : List parts.Part) : List (List (alloc.vec.Vec U8) × Nat) :=
  ps.flatMap (fun p => (List.range p.entries.val).map (fun k => (p.path.val, k)))

theorem placedUpTo (ps : List parts.Part) (m : Nat) (hm : m ≤ ps.length) :
    (PlacementsUpTo ps m).map (fun ik => (PathAt ps ik.1, ik.2)) = Placed (ps.take m) := by
  induction m with
  | zero => simp [PlacementsUpTo, Placed]
  | succ m ih =>
    have hm' : m < ps.length := by omega
    have hih := ih (by omega)
    unfold PlacementsUpTo at hih ⊢
    rw [List.range_succ, List.flatMap_append, List.map_append, hih]
    unfold Placed
    rw [List.take_add_one, List.getElem?_eq_getElem hm', Option.toList_some, List.flatMap_append]
    simp [EntriesAt, PathAt, List.getElem?_eq_getElem hm']

theorem placed_eq (ps : List parts.Part) :
    (Placements ps).map (fun ik => (PathAt ps ik.1, ik.2)) = Placed ps := by
  rw [Placements, placedUpTo ps ps.length (le_refl _), List.take_length]

/-- No two parts clash, as a property of the list. -/
def Clean (ps : List parts.Part) : Prop := ps.Pairwise (fun p q => ¬ Clash p.path.val q.path.val)

theorem clean_iff (ps : List parts.Part) :
    Clean ps ↔ ∀ i j, i < j → j < ps.length → ¬ ClashAt ps i j := by
  unfold Clean ClashAt
  rw [List.pairwise_iff_getElem]
  constructor
  · rintro h i j hij hj ⟨hi, _, hc⟩
    rw [pathAt_get hi, pathAt_get hj] at hc
    exact h i j hi hj hij hc
  · intro h i j hi hj hij hc
    exact h i j hij hj ⟨hi, hj, by rw [pathAt_get hi, pathAt_get hj]; exact hc⟩

/-- `TREE-7`: in another order, `assemble` refuses exactly when it refused,
and places a permutation of the same (path, entry) pairs. -/
theorem assemble_perm (ps qs : Slice parts.Part) (hperm : ps.val.Perm qs.val) :
    (Clean ps.val ↔ Clean qs.val) ∧ (Placed ps.val).Perm (Placed qs.val) := by
  refine ⟨?_, hperm.flatMap_right _⟩
  unfold Clean
  exact hperm.pairwise_iff (fun {p q} h hc => h (clash_comm.mp hc))

end Gripsack.Kernel.Parts
