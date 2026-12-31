import Extracted.GripsackKernel.Overlay
import Kernel.Ids

/-!
# Overlay and conflict calculus (docs/spec/machines.md, #840)

Theorems over the Aeneas translation of `gripsack_kernel::overlay`:

* `overlay_total`: `resolve_overlay` never panics, traps, or overflows on any
  input slice (`Tauten.Total`).
* `overlay_order_independent`: permuting `claims` preserves `Ok` vs `Err` and
  produces the exact same canonical `ResolvedEntry` list on `Ok`.
* `overlay_latest_wins`: on `Ok`, the result is strictly ascending by
  `case_key`, every entry comes from `claims` with maximum `layer` for its
  `case_key`, and every claim's `case_key` is present.
* `overlay_prefix_free`: on `Ok`, all entries have pairwise distinct
  `case_key`s and no entry's `case_key` is a strict prefix of another's.
* `overlay_complete_refusal`: any same-key conflict (case-folding mismatch,
  same-layer collision, `Command`/`Part` collision, `Scalar` kind mismatch),
  hidden `TreeLeaf` (same `case_key` with a `FileRule` not overridden by a
  later `FileRule`), or strict prefix containment between any two claimed
  `case_key`s causes `resolve_overlay` to return `Err`.
-/

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Kernel.Overlay

/-! ## Pure model predicates and order on interned ID paths -/

/-- Interned ID path as a list of natural numbers (injective). -/
def nums (l : List U32) : List Nat := l.map (·.val)

theorem nums_inj {a b : List U32} (h : nums a = nums b) : a = b := by
  induction a generalizing b with
  | nil =>
    cases b with
    | nil => rfl
    | cons _ _ => simp [nums] at h
  | cons x xs ih =>
    cases b with
    | nil => simp [nums] at h
    | cons y ys =>
      simp only [nums, List.map_cons, List.cons.injEq] at h
      exact congrArg₂ List.cons (UScalar.eq_of_val_eq h.1) (ih h.2)

theorem nums_eq_iff {a b : List U32} : nums a = nums b ↔ a = b :=
  ⟨nums_inj, fun h => by rw [h]⟩

/-- Strict lexicographic `<` on `List Nat` as a `Bool`. -/
def ltList : List Nat → List Nat → Bool
  | [], [] => false
  | [], _ :: _ => true
  | _ :: _, [] => false
  | x :: xs, y :: ys => if x = y then ltList xs ys else decide (x < y)

theorem ltList_iff (a b : List Nat) : ltList a b = true ↔ a < b := by
  induction a generalizing b with
  | nil =>
    cases b <;> simp [ltList]
  | cons x xs ih =>
    cases b with
    | nil => simp [ltList]
    | cons y ys =>
      simp only [ltList, List.cons_lt_cons_iff]
      split_ifs with h
      · subst h
        simp [ih]
      · simp only [decide_eq_true_eq]
        constructor
        · exact Or.inl
        · rintro (hlt | ⟨heq, _⟩)
          · exact hlt
          · exact absurd heq h

/-- `a` is a strict prefix of `b`. -/
def StrictPrefix (a b : List U32) : Prop := a <+: b ∧ a ≠ b

/-- Key-order on `ResolvedEntry`: strictly ascending by `nums case_key.val`. -/
def KeyLt (a b : List U32) : Prop := nums a < nums b

theorem keyLt_irrefl (a : List U32) : ¬ KeyLt a a := lt_irrefl _

theorem keyLt_trans {a b c : List U32} (h1 : KeyLt a b) (h2 : KeyLt b c) : KeyLt a c :=
  lt_trans h1 h2

theorem keyLt_trichotomy (a b : List U32) : KeyLt a b ∨ a = b ∨ KeyLt b a := by
  rcases lt_trichotomy (nums a) (nums b) with h | h | h
  · exact Or.inl h
  · exact Or.inr (Or.inl (nums_inj h))
  · exact Or.inr (Or.inr h)

/-- Strictly ascending by `case_key`. -/
def Ascending (l : List overlay.ResolvedEntry) : Prop :=
  l.Pairwise (fun a b => KeyLt a.case_key.val b.case_key.val)

/-- Key lemma: in lexicographic order, if `a < b ≤ c` and `a <+: c`, then `a <+: b`. -/
theorem lex_prefix_between {a b c : List Nat} (hab : a < b) (hbc : b ≤ c) (hac : a <+: c) :
    a <+: b := by
  induction a generalizing b c with
  | nil => exact List.nil_prefix
  | cons x xs ih =>
    obtain ⟨t, rfl⟩ := hac
    cases b with
    | nil => simp at hab
    | cons y ys =>
      rw [List.cons_append] at hbc
      rw [List.cons_lt_cons_iff] at hab
      rcases hab with hxy | ⟨rfl, hxs⟩
      · exfalso
        have hlt : x :: (xs ++ t) < y :: ys := List.cons_lt_cons_iff.mpr (Or.inl hxy)
        exact not_lt_of_ge hbc hlt
      · have hys_le : ys ≤ xs ++ t := by
          rcases lt_or_eq_of_le hbc with hlt | heq
          · rw [List.cons_lt_cons_iff] at hlt
            rcases hlt with hne | ⟨_, hlt'⟩
            · exact absurd rfl (ne_of_lt hne)
            · exact le_of_lt hlt'
          · cases heq; exact le_refl _
        exact List.cons_prefix_cons.mpr ⟨rfl, ih hxs hys_le ⟨t, rfl⟩⟩

theorem strict_prefix_implies_keyLt {a b : List U32} (h : StrictPrefix a b) : KeyLt a b := by
  obtain ⟨⟨t, rfl⟩, hne⟩ := h
  have ht : t ≠ [] := fun e => hne (by simp [e])
  clear hne
  unfold KeyLt nums
  induction a with
  | nil =>
    cases t with
    | nil => exact absurd rfl ht
    | cons y ys => simp
  | cons x xs ih =>
    simp only [List.cons_append, List.map_cons, List.cons_lt_cons_iff]
    exact Or.inr ⟨trivial, ih⟩

/-- In a strictly ascending list, any strict prefix pair witnesses an adjacent strict prefix pair. -/
theorem ascending_prefix_adjacent {l : List overlay.ResolvedEntry} (hl : Ascending l)
    {i j : Nat} (hi : i < l.length) (hj : j < l.length)
    (hpref : StrictPrefix l[i].case_key.val l[j].case_key.val) :
    ∃ k, ∃ hk : k + 1 < l.length,
      StrictPrefix l[k].case_key.val l[k + 1].case_key.val := by
  have hij : i < j := by
    have hlt := strict_prefix_implies_keyLt hpref
    by_contra hge
    have hji : j ≤ i := Nat.le_of_not_lt hge
    rcases Nat.eq_or_lt_of_le hji with rfl | hjlt
    · exact keyLt_irrefl _ hlt
    · have hrev := (List.pairwise_iff_getElem.mp hl) j i hj hi hjlt
      exact lt_asymm hlt hrev
  have hi1 : i + 1 < l.length := by omega
  refine ⟨i, hi1, ?_, ?_⟩
  · have hlt1 : nums l[i].case_key.val < nums l[i + 1].case_key.val :=
      (List.pairwise_iff_getElem.mp hl) i (i + 1) hi hi1 (Nat.lt_succ_self i)
    have hle2 : nums l[i + 1].case_key.val ≤ nums l[j].case_key.val := by
      rcases Nat.eq_or_lt_of_le (Nat.succ_le_of_lt hij) with heq | hlt2
      · subst heq; exact le_refl _
      · exact le_of_lt ((List.pairwise_iff_getElem.mp hl) (i + 1) j hi1 hj hlt2)
    have hpref_nums : nums l[i].case_key.val <+: nums l[j].case_key.val := by
      obtain ⟨t, ht⟩ := hpref.1
      exact ⟨nums t, by unfold nums; rw [← List.map_append, ht]⟩
    have hres := lex_prefix_between hlt1 hle2 hpref_nums
    obtain ⟨t', ht'⟩ := hres
    have htake' : l[i + 1].case_key.val.take l[i].case_key.val.length = l[i].case_key.val := by
      apply nums_inj
      have hm : (l[i + 1].case_key.val.take l[i].case_key.val.length).map (·.val) =
          (l[i + 1].case_key.val.map (·.val)).take l[i].case_key.val.length := List.map_take
      unfold nums at ht' ⊢
      rw [hm, ← ht', List.take_left' (by simp)]
    refine ⟨l[i + 1].case_key.val.drop l[i].case_key.val.length, ?_⟩
    have hsplit := List.take_append_drop l[i].case_key.val.length l[i + 1].case_key.val
    rw [htake'] at hsplit
    exact hsplit
  · intro heq
    have hlt1 := (List.pairwise_iff_getElem.mp hl) i (i + 1) hi hi1 (Nat.lt_succ_self i)
    rw [heq] at hlt1
    exact keyLt_irrefl _ hlt1

/-! ## Kind predicates and conflict relations -/

def IsTreeLeaf : overlay.EntryKind → Prop
  | .TreeLeaf => True
  | _ => False

def IsFileRule : overlay.EntryKind → Prop
  | .FileRule _ => True
  | _ => False

def IsWholeDir : overlay.EntryKind → Prop
  | .FileRule true => True
  | _ => False

def IsScalar : overlay.EntryKind → Prop
  | .Scalar => True
  | _ => False

def IsUnique : overlay.EntryKind → Prop
  | .Command | .Part => True
  | _ => False

/-- Pairwise conflict body on two claims (assuming equal `case_key`). -/
def SameKeyConflictBody (a b : overlay.OverlayClaim) : Prop :=
  a.path.val ≠ b.path.val ∨
  IsUnique a.kind ∨ IsUnique b.kind ∨
  (IsScalar a.kind ↔ ¬ IsScalar b.kind) ∨
  a.layer = b.layer

/-- Symmetric pairwise conflict on two claims sharing `case_key`. -/
def SameKeyConflict (a b : overlay.OverlayClaim) : Prop :=
  a.case_key.val = b.case_key.val ∧ SameKeyConflictBody a b

theorem sameKeyConflict_symm {a b : overlay.OverlayClaim} :
    SameKeyConflict a b ↔ SameKeyConflict b a := by
  constructor <;> rintro ⟨hk, h⟩ <;> refine ⟨hk.symm, ?_⟩
  · rcases h with hp | hu1 | hu2 | hs | hl
    · exact Or.inl hp.symm
    · exact Or.inr (Or.inr (Or.inl hu1))
    · exact Or.inr (Or.inl hu2)
    · exact Or.inr (Or.inr (Or.inr (Or.inl (by tauto))))
    · exact Or.inr (Or.inr (Or.inr (Or.inr hl.symm)))
  · rcases h with hp | hu1 | hu2 | hs | hl
    · exact Or.inl hp.symm
    · exact Or.inr (Or.inr (Or.inl hu1))
    · exact Or.inr (Or.inl hu2)
    · exact Or.inr (Or.inr (Or.inr (Or.inl (by tauto))))
    · exact Or.inr (Or.inr (Or.inr (Or.inr hl.symm)))

/-- Pure conversion from `OverlayClaim` to `ResolvedEntry`. -/
def claimToEntry (c : overlay.OverlayClaim) : overlay.ResolvedEntry :=
  { path := c.path, case_key := c.case_key, layer := c.layer, kind := c.kind, payload := c.payload }

/-- Of a held entry and an incoming claim on the same `case_key`, the later layer. -/
def laterOf (h : overlay.ResolvedEntry) (c : overlay.OverlayClaim) : overlay.ResolvedEntry :=
  if h.layer < c.layer then claimToEntry c else h

/-- Pure sorted insertion of `c` into a `case_key`-ascending list. -/
def placed (c : overlay.OverlayClaim) : List overlay.ResolvedEntry → List overlay.ResolvedEntry
  | [] => [claimToEntry c]
  | h :: t =>
    if ltList (nums h.case_key.val) (nums c.case_key.val) then h :: placed c t
    else if h.case_key.val = c.case_key.val then laterOf h c :: t
    else claimToEntry c :: h :: t

/-- Pure fold over `claims`. -/
def folded (claims : List overlay.OverlayClaim) : List overlay.ResolvedEntry :=
  claims.foldl (fun won c => placed c won) []

/-- `won` holds, once per `case_key`, the latest claim of `claims`. -/
def Latest (claims : List overlay.OverlayClaim) (won : List overlay.ResolvedEntry) : Prop :=
  Ascending won ∧
  (∀ w ∈ won, (∃ c ∈ claims, w = claimToEntry c) ∧
    ∀ c ∈ claims, c.case_key.val = w.case_key.val → c.layer.val ≤ w.layer.val) ∧
  (∀ c ∈ claims, ∃ w ∈ won, w.case_key.val = c.case_key.val)

/-! ## Properties of `placed` and `folded` -/

theorem laterOf_key {h : overlay.ResolvedEntry} {c : overlay.OverlayClaim}
    (heq : h.case_key.val = c.case_key.val) :
    (laterOf h c).case_key.val = c.case_key.val := by
  unfold laterOf
  split_ifs <;> simp [claimToEntry, heq]

theorem length_placed (c : overlay.OverlayClaim) (l : List overlay.ResolvedEntry) :
    (placed c l).length ≤ l.length + 1 := by
  induction l with
  | nil => simp [placed]
  | cons h t ih =>
    unfold placed
    split_ifs <;> simp
    omega

theorem mem_placed {c : overlay.OverlayClaim} {x : overlay.ResolvedEntry}
    {l : List overlay.ResolvedEntry} (hl : Ascending l) (hx : x ∈ placed c l) :
    (x ∈ l ∧ x.case_key.val ≠ c.case_key.val) ∨
    (x.case_key.val = c.case_key.val ∧ (x = claimToEntry c ∨ x ∈ l) ∧
      c.layer.val ≤ x.layer.val ∧
      ∀ y ∈ l, y.case_key.val = c.case_key.val → y.layer.val ≤ x.layer.val) := by
  induction l with
  | nil =>
    simp only [placed, List.mem_singleton] at hx
    subst hx
    simp [claimToEntry]
  | cons h t ih =>
    have ⟨hh, ht⟩ := List.pairwise_cons.mp hl
    unfold placed at hx
    split_ifs at hx with hlt heq
    · have hlt' : KeyLt h.case_key.val c.case_key.val := (ltList_iff _ _).mp hlt
      rcases List.mem_cons.mp hx with rfl | hx
      · left
        exact ⟨List.mem_cons_self, fun e => keyLt_irrefl _ (e ▸ hlt')⟩
      · rcases ih ht hx with ⟨hm, hk⟩ | ⟨hk, hm, hle, hall⟩
        · exact Or.inl ⟨List.mem_cons_of_mem _ hm, hk⟩
        · right
          refine ⟨hk, hm.imp id (List.mem_cons_of_mem _), hle, ?_⟩
          intro y hy hyk
          rcases List.mem_cons.mp hy with rfl | hy
          · exact absurd (hyk ▸ hlt') (keyLt_irrefl _)
          · exact hall y hy hyk
    · rcases List.mem_cons.mp hx with rfl | hx
      · right
        refine ⟨laterOf_key heq, ?_, ?_, ?_⟩
        · unfold laterOf; split_ifs <;> simp
        · unfold laterOf; split_ifs with hlt2
          · simp only [claimToEntry]; omega
          · scalar_tac
        · intro y hy hyk
          rcases List.mem_cons.mp hy with rfl | hy
          · unfold laterOf; split_ifs with hlt2
            · simp only [claimToEntry]; scalar_tac
            · omega
          · have := hh y hy
            rw [hyk, ← heq] at this
            exact absurd this (keyLt_irrefl _)
      · left
        refine ⟨List.mem_cons_of_mem _ hx, ?_⟩
        intro hk
        have := hh x hx
        rw [hk, ← heq] at this
        exact absurd this (keyLt_irrefl _)
    · have hgt : KeyLt c.case_key.val h.case_key.val := by
        rcases keyLt_trichotomy h.case_key.val c.case_key.val with h1 | h2 | h3
        · exact absurd ((ltList_iff _ _).mpr h1) hlt
        · exact absurd h2 heq
        · exact h3
      rcases List.mem_cons.mp hx with rfl | hx
      · right
        refine ⟨rfl, Or.inl rfl, le_refl _, ?_⟩
        intro y hy hyk
        rcases List.mem_cons.mp hy with rfl | hy
        · exact absurd (hyk ▸ hgt) (keyLt_irrefl _)
        · have := hh y hy
          rw [hyk] at this
          exact absurd (keyLt_trans hgt this) (keyLt_irrefl _)
      · left
        refine ⟨hx, ?_⟩
        intro hk
        rcases List.mem_cons.mp hx with rfl | hx
        · exact absurd (hk ▸ hgt) (keyLt_irrefl _)
        · have := hh x hx
          rw [hk] at this
          exact absurd (keyLt_trans hgt this) (keyLt_irrefl _)

theorem placed_keeps (c : overlay.OverlayClaim) (l : List overlay.ResolvedEntry) :
    (∃ x ∈ placed c l, x.case_key.val = c.case_key.val) ∧
    ∀ y ∈ l, ∃ x ∈ placed c l, x.case_key.val = y.case_key.val := by
  induction l with
  | nil => simp [placed, claimToEntry]
  | cons h t ih =>
    unfold placed
    split_ifs with hlt heq
    · obtain ⟨⟨x, hx, hk⟩, hall⟩ := ih
      refine ⟨⟨x, List.mem_cons_of_mem _ hx, hk⟩, ?_⟩
      intro y hy
      rcases List.mem_cons.mp hy with rfl | hy
      · exact ⟨y, List.mem_cons_self, rfl⟩
      · obtain ⟨x, hx, hk⟩ := hall y hy
        exact ⟨x, List.mem_cons_of_mem _ hx, hk⟩
    · refine ⟨⟨_, List.mem_cons_self, laterOf_key heq⟩, ?_⟩
      intro y hy
      rcases List.mem_cons.mp hy with rfl | hy
      · exact ⟨_, List.mem_cons_self, (laterOf_key heq).trans heq.symm⟩
      · exact ⟨y, List.mem_cons_of_mem _ hy, rfl⟩
    · refine ⟨⟨claimToEntry c, List.mem_cons_self, rfl⟩, ?_⟩
      intro y hy
      exact ⟨y, List.mem_cons_of_mem _ hy, rfl⟩

theorem ascending_placed {c : overlay.OverlayClaim} {l : List overlay.ResolvedEntry}
    (hl : Ascending l) : Ascending (placed c l) := by
  induction l with
  | nil => simp [placed, Ascending]
  | cons h t ih =>
    have ⟨hh, ht⟩ := List.pairwise_cons.mp hl
    unfold placed
    split_ifs with hlt heq
    · have hlt' : KeyLt h.case_key.val c.case_key.val := (ltList_iff _ _).mp hlt
      refine List.pairwise_cons.mpr ⟨?_, ih ht⟩
      intro x hx
      rcases mem_placed ht hx with ⟨hm, _⟩ | ⟨hk, _⟩
      · exact hh x hm
      · rw [hk]; exact hlt'
    · refine List.pairwise_cons.mpr ⟨?_, ht⟩
      intro x hx
      unfold KeyLt
      rw [laterOf_key heq, ← heq]
      exact hh x hx
    · have hgt : KeyLt c.case_key.val h.case_key.val := by
        rcases keyLt_trichotomy h.case_key.val c.case_key.val with h1 | h2 | h3
        · exact absurd ((ltList_iff _ _).mpr h1) hlt
        · exact absurd h2 heq
        · exact h3
      refine List.pairwise_cons.mpr ⟨?_, hl⟩
      intro x hx
      rcases List.mem_cons.mp hx with rfl | hx
      · exact hgt
      · exact keyLt_trans hgt (hh x hx)

theorem latest_placed {claims : List overlay.OverlayClaim} {won : List overlay.ResolvedEntry}
    (c : overlay.OverlayClaim) (h : Latest claims won) :
    Latest (claims ++ [c]) (placed c won) := by
  obtain ⟨hasc, hmax, hall⟩ := h
  refine ⟨ascending_placed hasc, ?_, ?_⟩
  · intro w hw
    rcases mem_placed hasc hw with ⟨hm, hk⟩ | ⟨hk, hm, hle, hrest⟩
    · obtain ⟨⟨c0, hc0, hw0⟩, hle0⟩ := hmax w hm
      refine ⟨⟨c0, List.mem_append_left _ hc0, hw0⟩, ?_⟩
      intro d hd hdk
      rcases List.mem_append.mp hd with hd | hd
      · exact hle0 d hd hdk
      · rw [List.mem_singleton.mp hd] at hdk
        exact absurd hdk.symm hk
    · refine ⟨?_, ?_⟩
      · rcases hm with rfl | hm
        · exact ⟨c, by simp, rfl⟩
        · obtain ⟨c0, hc0, hw0⟩ := (hmax w hm).1
          exact ⟨c0, List.mem_append_left _ hc0, hw0⟩
      · intro d hd hdk
        rcases List.mem_append.mp hd with hd | hd
        · obtain ⟨y, hy, hyk⟩ := hall d hd
          have h1 := (hmax y hy).2 d hd hyk.symm
          have h2 := hrest y hy (by rw [hyk, hdk, hk])
          omega
        · rw [List.mem_singleton.mp hd]
          exact hle
  · intro d hd
    obtain ⟨hc, hkeep⟩ := placed_keeps c won
    rcases List.mem_append.mp hd with hd | hd
    · obtain ⟨y, hy, hyk⟩ := hall d hd
      obtain ⟨x, hx, hxk⟩ := hkeep y hy
      exact ⟨x, hx, hxk.trans hyk⟩
    · rw [List.mem_singleton.mp hd]
      exact hc

theorem latest_folded (claims : List overlay.OverlayClaim) : Latest claims (folded claims) := by
  induction claims using List.reverseRecOn with
  | nil => simp [folded, Latest, Ascending]
  | append_singleton l c ih =>
    have : folded (l ++ [c]) = placed c (folded l) := by simp [folded]
    rw [this]
    exact latest_placed c ih

theorem length_folded_le (claims : List overlay.OverlayClaim) :
    (folded claims).length ≤ claims.length := by
  induction claims using List.reverseRecOn with
  | nil => simp [folded]
  | append_singleton l c ih =>
    have : folded (l ++ [c]) = placed c (folded l) := by simp [folded]
    rw [this, List.length_append, List.length_singleton]
    exact Nat.le_trans (length_placed c (folded l)) (Nat.add_le_add_right ih 1)

/-- If no two distinct positions in `claims` share `(case_key, layer)`, then
    `Latest` determines a unique list regardless of permutation. -/
theorem latest_unique {claims claims' : List overlay.OverlayClaim}
    {won won' : List overlay.ResolvedEntry}
    (hperm : claims.Perm claims')
    (huniq : claims.Pairwise (fun a b => ¬ SameKeyConflict a b))
    (h : Latest claims won) (h' : Latest claims' won') :
    won = won' := by
  have hsub : ∀ {a a' : List overlay.OverlayClaim} {w w' : List overlay.ResolvedEntry},
      a.Perm a' → a.Pairwise (fun x y => ¬ SameKeyConflict x y) →
      Latest a w → Latest a' w' → ∀ x ∈ w, x ∈ w' := by
    intro a a' w w' hp hu hw hw' x hx
    obtain ⟨⟨cx, hcx, rfl⟩, hlex⟩ := hw.2.1 x hx
    obtain ⟨y, hy, hyk⟩ := hw'.2.2 cx (hp.mem_iff.mp hcx)
    obtain ⟨⟨cy, hcy', rfl⟩, hley⟩ := hw'.2.1 y hy
    have hcy : cy ∈ a := hp.mem_iff.mpr hcy'
    have h1 := hlex cy hcy hyk
    have h2 := hley cx (hp.mem_iff.mp hcx) hyk.symm
    have hlayer : cx.layer = cy.layer := UScalar.eq_of_val_eq (Nat.le_antisymm h2 h1)
    have hce : cx = cy := by
      obtain ⟨i, hi, rfl⟩ := List.getElem_of_mem hcx
      obtain ⟨j, hj, rfl⟩ := List.getElem_of_mem hcy
      by_cases hij : i = j
      · subst hij; rfl
      · exfalso
        rcases Nat.lt_or_gt_of_ne hij with hlt | hgt
        · exact (List.pairwise_iff_getElem.mp hu) i j hi hj hlt
            ⟨hyk.symm, Or.inr (Or.inr (Or.inr (Or.inr hlayer)))⟩
        · exact (List.pairwise_iff_getElem.mp hu) j i hj hi hgt
            ⟨hyk, Or.inr (Or.inr (Or.inr (Or.inr hlayer.symm)))⟩
    rw [hce]; exact hy
  have huniq' : claims'.Pairwise (fun a b => ¬ SameKeyConflict a b) :=
    (hperm.pairwise_iff (fun {_ _} hnc hc => hnc (sameKeyConflict_symm.mp hc))).mp huniq
  have hmem : ∀ x, x ∈ won ↔ x ∈ won' :=
    fun x => ⟨hsub hperm huniq h h' x, hsub hperm.symm huniq' h' h x⟩
  have nodup : ∀ {l : List overlay.ResolvedEntry}, Ascending l → l.Nodup := by
    intro l hl
    exact hl.imp (fun {a b} hab (e : a = b) => keyLt_irrefl _ (e ▸ hab))
  have hp : won.Perm won' := (List.perm_ext_iff_of_nodup (nodup h.1) (nodup h'.1)).mpr hmem
  have h1 : Ascending won := h.1
  have h2 : Ascending won' := h'.1
  clear h h' hperm huniq huniq' hsub hmem nodup
  induction won generalizing won' with
  | nil => exact hp.nil_eq
  | cons x xs ih =>
    cases won' with
    | nil => exact absurd hp.symm.nil_eq (by simp)
    | cons y ys =>
      have ⟨hx, hxs⟩ := List.pairwise_cons.mp h1
      have ⟨hy, hys⟩ := List.pairwise_cons.mp h2
      have hxy : x = y := by
        have hxin : x ∈ y :: ys := hp.subset List.mem_cons_self
        have hyin : y ∈ x :: xs := hp.symm.subset List.mem_cons_self
        rcases List.mem_cons.mp hxin with rfl | hxin
        · rfl
        · rcases List.mem_cons.mp hyin with rfl | hyin
          · rfl
          · exact absurd (keyLt_trans (hx y hyin) (hy x hxin)) (keyLt_irrefl _)
      subst hxy
      exact congrArg (List.cons x) (ih (hp.cons_inv) hxs hys)

/-- Splitting `placed c l` at the first index `i` where `¬ KeyLt l[i] c`. -/
theorem placed_eq_split {c : overlay.OverlayClaim} {l : List overlay.ResolvedEntry}
    (hl : Ascending l) {i : Nat} (hi : i ≤ l.length)
    (hbefore : ∀ j (hj : j < i), KeyLt (l[j]'(Nat.lt_of_lt_of_le hj hi)).case_key.val c.case_key.val)
    (hstop : ∀ (hlt : i < l.length), ¬ KeyLt l[i].case_key.val c.case_key.val) :
    placed c l =
      if hlt : i < l.length then
        if l[i].case_key.val = c.case_key.val then
          l.take i ++ [laterOf l[i] c] ++ l.drop (i + 1)
        else
          l.take i ++ [claimToEntry c] ++ l.drop i
      else
        l.take i ++ [claimToEntry c] := by
  induction l generalizing i with
  | nil =>
    have hi0 : i = 0 := by simp at hi; exact hi
    subst hi0
    simp [placed]
  | cons h t ih =>
    have ⟨hh, ht⟩ := List.pairwise_cons.mp hl
    cases i with
    | zero =>
      have hnotlt : ¬ KeyLt h.case_key.val c.case_key.val := hstop (Nat.zero_lt_succ _)
      have hlt_false : ltList (nums h.case_key.val) (nums c.case_key.val) = false := by
        cases hval : ltList (nums h.case_key.val) (nums c.case_key.val)
        · rfl
        · exact absurd ((ltList_iff _ _).mp hval) hnotlt
      simp only [placed, hlt_false, Bool.false_eq_true, ↓reduceIte,
        List.getElem_cons_zero, List.take_zero, List.nil_append, List.drop_succ_cons,
        List.drop_zero, List.singleton_append]
      by_cases heq : h.case_key.val = c.case_key.val
      · simp [heq]
      · simp [heq]
    | succ k =>
      have hk : k ≤ t.length := by simpa using hi
      have hlt0 : KeyLt h.case_key.val c.case_key.val := hbefore 0 (Nat.zero_lt_succ k)
      have hlt_true : ltList (nums h.case_key.val) (nums c.case_key.val) = true :=
        (ltList_iff _ _).mpr hlt0
      have ih' := ih ht hk
        (fun j hj => hbefore (j + 1) (Nat.succ_lt_succ hj))
        (fun hlt => hstop (Nat.succ_lt_succ hlt))
      simp only [placed, hlt_true, ↓reduceIte]
      rw [ih']
      by_cases hkt : k < t.length
      · have hkt' : k + 1 < (h :: t).length := Nat.succ_lt_succ hkt
        simp only [hkt, hkt', ↓reduceDIte, List.getElem_cons_succ, List.take_succ_cons,
          List.drop_succ_cons, List.cons_append]
        split_ifs <;> rfl
      · have hkt' : ¬ (k + 1 < (h :: t).length) := by simpa using hkt
        simp only [hkt, hkt', ↓reduceDIte, List.take_succ_cons, List.cons_append]

/-! ## Specifications of the extracted helper functions -/

@[simp] theorem deref_val {α : Type} (v : alloc.vec.Vec α) :
    (alloc.vec.Vec.deref v).val = v.val := by
  simp [alloc.vec.Vec.deref]

theorem vec_eq_of_val_eq {α : Type} {a b : alloc.vec.Vec α} (h : a.val = b.val) : a = b :=
  alloc.vec.Vec.ext a b h

@[step]
theorem same_ids_spec (a b : Slice U32) :
    overlay.same_ids a b ⦃ r => r = true ↔ a.val = b.val ⦄ := by
  unfold overlay.same_ids
  dsimp only
  by_cases hne : (a.len != b.len) = true
  · simp only [hne, ↓reduceIte, WP.spec_ok, Bool.false_eq_true, false_iff]
    intro h
    rw [bne_iff_ne] at hne
    have hlen : a.val.length = b.val.length := congrArg List.length h
    exact hne (by scalar_tac)
  · simp only [hne, Bool.false_eq_true, ↓reduceIte]
    have hlen : a.val.length = b.val.length := by
      rw [bne_iff_ne, not_not] at hne
      scalar_tac
    unfold overlay.same_ids_loop
    apply loop.spec_decr_nat (fun i : Usize => a.val.length - i.val)
      (fun i : Usize => i.val ≤ a.val.length ∧
        ∀ j, j < i.val → a.val[j]? = b.val[j]?)
    · intro i ⟨hi, hprev⟩
      unfold overlay.same_ids_loop.body
      dsimp only
      by_cases hlt : i < a.len
      · simp only [hlt, ↓reduceIte]
        have hlta : i.val < a.val.length := by scalar_tac
        have hltb : i.val < b.val.length := by omega
        step as ⟨ x, hx ⟩
        step as ⟨ y, hy ⟩
        by_cases hd : (x != y) = true
        · simp only [hd, ↓reduceIte, WP.spec_ok, Bool.false_eq_true, false_iff]
          intro heq
          rw [bne_iff_ne] at hd
          apply hd
          rw [hx, hy]
          simp [heq]
        · simp only [hd, Bool.false_eq_true, ↓reduceIte]
          rw [bne_iff_ne, not_not] at hd
          step as ⟨ i2, hi2 ⟩
          refine ⟨by scalar_tac, ?_, by scalar_tac⟩
          intro j hj
          by_cases hji : j < i.val
          · exact hprev j hji
          · have : j = i.val := by scalar_tac
            subst this
            rw [List.getElem?_eq_getElem hlta, List.getElem?_eq_getElem hltb, ← hx, ← hy, hd]
      · simp only [hlt, ↓reduceIte, WP.spec_ok, true_iff]
        have heq : i.val = a.val.length := by scalar_tac
        apply List.ext_getElem?
        intro j
        by_cases hj : j < a.val.length
        · exact hprev j (by omega)
        · rw [List.getElem?_eq_none (by omega), List.getElem?_eq_none (by omega)]
    · exact ⟨Nat.zero_le _, fun j hj => by scalar_tac⟩

theorem lt_ids_loop_spec (a b : Slice U32) :
    overlay.lt_ids_loop a b 0#usize ⦃ r => r = ltList (nums a.val) (nums b.val) ⦄ := by
  unfold overlay.lt_ids_loop
  apply loop.spec_decr_nat (fun i : Usize => a.val.length - i.val)
    (fun i : Usize => i.val ≤ a.val.length ∧ i.val ≤ b.val.length ∧
      ltList (nums (a.val.drop i.val)) (nums (b.val.drop i.val)) =
        ltList (nums a.val) (nums b.val))
  · intro i ⟨hia, hib, hinv⟩
    unfold overlay.lt_ids_loop.body
    dsimp only
    by_cases hlta : i < a.len
    · simp only [hlta, ↓reduceIte]
      have hlta' : i.val < a.val.length := by scalar_tac
      by_cases hltb : i < b.len
      · simp only [hltb, ↓reduceIte]
        have hltb' : i.val < b.val.length := by scalar_tac
        step as ⟨ x, hx ⟩
        step as ⟨ y, hy ⟩
        have hda : nums (a.val.drop i.val) = x.val :: nums (a.val.drop (i.val + 1)) := by
          rw [List.drop_eq_getElem_cons hlta', ← hx]; rfl
        have hdb : nums (b.val.drop i.val) = y.val :: nums (b.val.drop (i.val + 1)) := by
          rw [List.drop_eq_getElem_cons hltb', ← hy]; rfl
        by_cases hne : (x != y) = true
        · simp only [hne, ↓reduceIte, WP.spec_ok]
          rw [bne_iff_ne] at hne
          have hvalne : x.val ≠ y.val := fun e => hne (UScalar.eq_of_val_eq e)
          rw [← hinv, hda, hdb]
          simp [ltList, hvalne]
        · simp only [hne, Bool.false_eq_true, ↓reduceIte]
          rw [bne_iff_ne, not_not] at hne
          step as ⟨ i2, hi2 ⟩
          refine ⟨by scalar_tac, by scalar_tac, ?_, by scalar_tac⟩
          rw [← hinv, hda, hdb, hne]
          simp [ltList, hi2]
      · simp only [hltb, ↓reduceIte, WP.spec_ok]
        have hge : b.val.length ≤ i.val := by scalar_tac
        have hbnil : b.val.drop i.val = [] := List.drop_eq_nil_of_le hge
        have hda : nums (a.val.drop i.val) = a.val[i.val].val :: nums (a.val.drop (i.val + 1)) := by
          rw [List.drop_eq_getElem_cons hlta']; rfl
        have hnotlt : ¬ (a.len < b.len) := by scalar_tac
        rw [← hinv, hda, hbnil]
        simp [hnotlt, ltList, nums]
    · simp only [hlta, ↓reduceIte, WP.spec_ok]
      have haeq : i.val = a.val.length := by scalar_tac
      have hanil : a.val.drop i.val = [] := List.drop_eq_nil_of_le (by omega)
      rw [← hinv, hanil]
      by_cases hltlen : a.val.length < b.val.length
      · have hltb' : i.val < b.val.length := by omega
        have hdb : nums (b.val.drop i.val) = b.val[i.val].val :: nums (b.val.drop (i.val + 1)) := by
          rw [List.drop_eq_getElem_cons hltb']; rfl
        have hlt_ab : a.len < b.len := by scalar_tac
        rw [hdb]
        simp [hlt_ab, ltList, nums]
      · have hbnil : b.val.drop i.val = [] := List.drop_eq_nil_of_le (by omega)
        have hnotlt : ¬ (a.len < b.len) := by scalar_tac
        rw [hbnil]
        simp [hnotlt, ltList, nums]
  · exact ⟨Nat.zero_le _, Nat.zero_le _, by simp⟩

@[step]
theorem lt_ids_spec (a b : Slice U32) :
    overlay.lt_ids a b ⦃ r => r = true ↔ KeyLt a.val b.val ⦄ := by
  unfold overlay.lt_ids
  refine WP.spec_mono (lt_ids_loop_spec a b) ?_
  intro r hr
  rw [hr]
  exact ltList_iff _ _

@[step]
theorem strict_prefix_spec (a b : Slice U32) :
    overlay.strict_prefix a b ⦃ r => r = true ↔ StrictPrefix a.val b.val ⦄ := by
  unfold overlay.strict_prefix StrictPrefix
  dsimp only
  by_cases hge : a.len >= b.len
  · simp only [hge, ↓reduceIte, WP.spec_ok, Bool.false_eq_true, false_iff]
    rintro ⟨hpref, hne⟩
    have hle := hpref.length_le
    have hge' : b.val.length ≤ a.val.length := by scalar_tac
    have heq_len : a.val.length = b.val.length := Nat.le_antisymm hle hge'
    obtain ⟨t, ht⟩ := hpref
    have ht0 : t = [] := List.eq_nil_of_length_eq_zero (by have := congrArg List.length ht; simp at this; omega)
    exact hne (by simpa [ht0] using ht)
  · simp only [hge, ↓reduceIte]
    have hltlen : a.val.length < b.val.length := by scalar_tac
    unfold overlay.strict_prefix_loop
    apply loop.spec_decr_nat (fun i : Usize => a.val.length - i.val)
      (fun i : Usize => i.val ≤ a.val.length ∧
        ∀ j, j < i.val → a.val[j]? = b.val[j]?)
    · intro i ⟨hi, hprev⟩
      unfold overlay.strict_prefix_loop.body
      dsimp only
      by_cases hlt : i < a.len
      · simp only [hlt, ↓reduceIte]
        have hlta : i.val < a.val.length := by scalar_tac
        have hltb : i.val < b.val.length := by omega
        step as ⟨ x, hx ⟩
        step as ⟨ y, hy ⟩
        by_cases hd : (x != y) = true
        · simp only [hd, ↓reduceIte, WP.spec_ok, Bool.false_eq_true, false_iff]
          rintro ⟨⟨t, ht⟩, _⟩
          rw [bne_iff_ne] at hd
          apply hd
          rw [hx, hy]
          have : b.val[i.val] = a.val[i.val] := by
            simp [← ht, List.getElem_append_left hlta]
          exact this.symm
        · simp only [hd, Bool.false_eq_true, ↓reduceIte]
          rw [bne_iff_ne, not_not] at hd
          step as ⟨ i2, hi2 ⟩
          refine ⟨by scalar_tac, ?_, by scalar_tac⟩
          intro j hj
          by_cases hji : j < i.val
          · exact hprev j hji
          · have : j = i.val := by scalar_tac
            subst this
            rw [List.getElem?_eq_getElem hlta, List.getElem?_eq_getElem hltb, ← hx, ← hy, hd]
      · simp only [hlt, ↓reduceIte, WP.spec_ok, true_iff]
        have haeq : i.val = a.val.length := by scalar_tac
        refine ⟨⟨b.val.drop a.val.length, ?_⟩, fun e => by rw [e] at hltlen; omega⟩
        have htake : b.val.take a.val.length = a.val := by
          apply List.ext_getElem?
          intro j
          by_cases hj : j < a.val.length
          · rw [List.getElem?_take_of_lt hj]
            exact (hprev j (by omega)).symm
          · rw [List.getElem?_eq_none (by simp; omega), List.getElem?_eq_none (by omega)]
        have hsplit := List.take_append_drop a.val.length b.val
        rw [htake] at hsplit
        exact hsplit
    · exact ⟨Nat.zero_le _, fun j hj => by scalar_tac⟩

@[step]
theorem clone_ids_spec (src : Slice U32) :
    overlay.clone_ids src ⦃ r => r.val = src.val ⦄ := by
  unfold overlay.clone_ids overlay.clone_ids_loop
  apply loop.spec_decr_nat (fun (p : alloc.vec.Vec U32 × Usize) => src.val.length - p.2.val)
    (fun (p : alloc.vec.Vec U32 × Usize) =>
      p.2.val ≤ src.val.length ∧ p.1.val = src.val.take p.2.val)
  · rintro ⟨out, i⟩ ⟨hi, hval⟩
    unfold overlay.clone_ids_loop.body
    dsimp only
    by_cases hlt : i < src.len
    · simp only [hlt, ↓reduceIte]
      have hlt' : i.val < src.val.length := by scalar_tac
      step as ⟨ x, hx ⟩
      have hpush : out.val.length < Usize.max := by
        rw [hval, List.length_take]; scalar_tac
      step as ⟨ out1, hout1 ⟩
      step as ⟨ i2, hi2 ⟩
      refine ⟨by scalar_tac, ?_, by scalar_tac⟩
      rw [hout1, hval, hi2, List.take_succ_eq_append_getElem hlt', hx]
    · simp only [hlt, ↓reduceIte, WP.spec_ok]
      have heq : i.val = src.val.length := by scalar_tac
      rw [hval, heq, List.take_length]
  · exact ⟨Nat.zero_le _, by simp⟩

@[step]
theorem copy_kind_spec (k : overlay.EntryKind) :
    overlay.copy_kind k ⦃ r => r = k ⦄ := by
  unfold overlay.copy_kind
  cases k <;> simp [WP.spec_ok]

@[step]
theorem is_tree_leaf_spec (k : overlay.EntryKind) :
    overlay.is_tree_leaf k ⦃ r => r = true ↔ IsTreeLeaf k ⦄ := by
  unfold overlay.is_tree_leaf
  cases k <;> simp [IsTreeLeaf, WP.spec_ok]

@[step]
theorem is_file_rule_spec (k : overlay.EntryKind) :
    overlay.is_file_rule k ⦃ r => r = true ↔ IsFileRule k ⦄ := by
  unfold overlay.is_file_rule
  cases k <;> simp [IsFileRule, WP.spec_ok]

@[step]
theorem is_whole_dir_rule_spec (k : overlay.EntryKind) :
    overlay.is_whole_dir_rule k ⦃ r => r = true ↔ IsWholeDir k ⦄ := by
  unfold overlay.is_whole_dir_rule
  cases k with
  | FileRule w => cases w <;> simp [IsWholeDir, WP.spec_ok]
  | _ => simp [IsWholeDir, WP.spec_ok]

@[step]
theorem is_scalar_spec (k : overlay.EntryKind) :
    overlay.is_scalar k ⦃ r => r = true ↔ IsScalar k ⦄ := by
  cases k <;> simp [overlay.is_scalar, IsScalar, WP.spec_ok]

@[step]
theorem is_unique_kind_spec (k : overlay.EntryKind) :
    overlay.is_unique_kind k ⦃ r => r = true ↔ IsUnique k ⦄ := by
  cases k <;> simp [overlay.is_unique_kind, IsUnique, WP.spec_ok]

@[step]
theorem to_entry_spec (c : overlay.OverlayClaim) :
    overlay.to_entry c ⦃ r => r = claimToEntry c ⦄ := by
  unfold overlay.to_entry
  step as ⟨ v, hv ⟩
  step as ⟨ v1, hv1 ⟩
  step as ⟨ ek, hek ⟩
  unfold claimToEntry
  have hv' : v = c.path := vec_eq_of_val_eq (by simpa using hv)
  have hv1' : v1 = c.case_key := vec_eq_of_val_eq (by simpa using hv1)
  rw [hv', hv1', hek]

@[step]
theorem clone_entry_spec (e : overlay.ResolvedEntry) :
    overlay.clone_entry e ⦃ r => r = e ⦄ := by
  unfold overlay.clone_entry
  step as ⟨ v, hv ⟩
  step as ⟨ v1, hv1 ⟩
  step as ⟨ ek, hek ⟩
  cases e
  have hv' : v = _ := vec_eq_of_val_eq (by simpa using hv)
  have hv1' : v1 = _ := vec_eq_of_val_eq (by simpa using hv1)
  subst hv'; subst hv1'; subst hek
  rfl

@[step]
theorem later_entry_spec (h : overlay.ResolvedEntry) (c : overlay.OverlayClaim) :
    overlay.later_entry h c ⦃ r => r = laterOf h c ⦄ := by
  unfold overlay.later_entry laterOf
  split_ifs
  · exact to_entry_spec c
  · exact clone_entry_spec h

/-! ## Step 1: pairwise same-key conflict check -/

@[step]
theorem same_key_conflict_spec (a b : overlay.OverlayClaim) :
    overlay.same_key_conflict a b ⦃ o => o = none ↔ ¬ SameKeyConflictBody a b ⦄ := by
  unfold overlay.same_key_conflict SameKeyConflictBody
  step as ⟨ sp, hsp ⟩
  cases hspt : sp
  · simp only [Bool.false_eq_true, ↓reduceIte, WP.spec_ok, reduceCtorEq, false_iff, not_not]
    have hpne : a.path.val ≠ b.path.val := fun h => by
      have := hsp.mpr (by simpa using h)
      rw [hspt] at this; cases this
    exact Or.inl hpne
  · simp only [↓reduceIte]
    have hpeq : a.path.val = b.path.val := by simpa using hsp.mp hspt
    step as ⟨ u1, hu1 ⟩
    cases hu1t : u1
    · simp only [Bool.false_eq_true, ↓reduceIte]
      have hnu1 : ¬ IsUnique a.kind := fun h => by
        have := hu1.mpr h; rw [hu1t] at this; cases this
      step as ⟨ u2, hu2 ⟩
      cases hu2t : u2
      · simp only [Bool.false_eq_true, ↓reduceIte]
        have hnu2 : ¬ IsUnique b.kind := fun h => by
          have := hu2.mpr h; rw [hu2t] at this; cases this
        step as ⟨ s1, hs1 ⟩
        step as ⟨ s2, hs2 ⟩
        by_cases hsne : (s1 != s2) = true
        · simp only [hsne, ↓reduceIte, WP.spec_ok, reduceCtorEq, false_iff, not_not]
          rw [bne_iff_ne] at hsne
          refine Or.inr (Or.inr (Or.inr (Or.inl ?_)))
          cases s1 <;> cases s2 <;> simp_all
        · simp only [hsne, Bool.false_eq_true, ↓reduceIte]
          rw [bne_iff_ne, not_not] at hsne
          have hseq : IsScalar a.kind ↔ IsScalar b.kind := by
            rw [← hs1, ← hs2, hsne]
          by_cases hleq : a.layer = b.layer
          · simp only [hleq, ↓reduceIte]
            have hconf : a.path.val ≠ b.path.val ∨ IsUnique a.kind ∨ IsUnique b.kind ∨
                  (IsScalar a.kind ↔ ¬ IsScalar b.kind) ∨ True :=
              Or.inr (Or.inr (Or.inr (Or.inr trivial)))
            step as ⟨ tl1, _ ⟩
            cases tl1
            · simp only [Bool.false_eq_true, ↓reduceIte]
              step as ⟨ fr1, _ ⟩
              cases fr1
              · simp only [Bool.false_eq_true, ↓reduceIte, WP.spec_ok, reduceCtorEq, false_iff, not_not]
                exact hconf
              · simp only [↓reduceIte]
                step as ⟨ tl2, _ ⟩
                cases tl2 <;>
                  simp only [Bool.false_eq_true, ↓reduceIte, WP.spec_ok, reduceCtorEq, false_iff, not_not] <;>
                  exact hconf
            · simp only [↓reduceIte]
              step as ⟨ fr2, _ ⟩
              cases fr2
              · simp only [Bool.false_eq_true, ↓reduceIte]
                step as ⟨ fr1, _ ⟩
                cases fr1
                · simp only [Bool.false_eq_true, ↓reduceIte, WP.spec_ok, reduceCtorEq, false_iff, not_not]
                  exact hconf
                · simp only [↓reduceIte]
                  step as ⟨ tl2, _ ⟩
                  cases tl2 <;>
                    simp only [Bool.false_eq_true, ↓reduceIte, WP.spec_ok, reduceCtorEq, false_iff, not_not] <;>
                    exact hconf
              · simp only [↓reduceIte, WP.spec_ok, reduceCtorEq, false_iff, not_not]
                exact hconf
          · simp only [hleq, ↓reduceIte, WP.spec_ok, true_iff]
            rintro (hp | hu | hu | hs | hl)
            · exact hp hpeq
            · exact hnu1 hu
            · exact hnu2 hu
            · exact (by tauto : ¬ (IsScalar a.kind ↔ ¬ IsScalar b.kind)) hs
            · exact hl
      · simp only [↓reduceIte, WP.spec_ok, reduceCtorEq, false_iff, not_not]
        exact Or.inr (Or.inr (Or.inl (hu2.mp hu2t)))
    · simp only [↓reduceIte, WP.spec_ok, reduceCtorEq, false_iff, not_not]
      exact Or.inr (Or.inl (hu1.mp hu1t))

theorem check_same_key_after_spec (claims : Slice overlay.OverlayClaim) (i : Usize)
    (hi : i.val + 1 < claims.val.length) :
    overlay.check_same_key_after claims i ⦃ o =>
      o = none ↔ ∀ j (hj : j < claims.val.length), i.val < j →
        ¬ SameKeyConflict (claims.val[i.val]'(by omega)) claims.val[j] ⦄ := by
  unfold overlay.check_same_key_after
  have hi_add : i.val + 1 ≤ Usize.max := by scalar_tac
  step as ⟨ j0, hj0 ⟩
  unfold overlay.check_same_key_after_loop
  apply loop.spec_decr_nat (fun j : Usize => claims.val.length - j.val)
    (fun j : Usize => i.val + 1 ≤ j.val ∧ j.val ≤ claims.val.length ∧
      ∀ k (hk : k < claims.val.length), i.val < k → k < j.val →
        ¬ SameKeyConflict (claims.val[i.val]'(by omega)) claims.val[k])
  · intro j ⟨hji, hjle, hprev⟩
    unfold overlay.check_same_key_after_loop.body
    dsimp only
    by_cases hlt : j < claims.len
    · simp only [hlt, ↓reduceIte]
      have hlt' : j.val < claims.val.length := by scalar_tac
      have hilt : i.val < claims.val.length := by omega
      step as ⟨ ci, hci ⟩
      step as ⟨ cj, hcj ⟩
      step as ⟨ sk, hsk ⟩
      cases hskt : sk
      · simp only [Bool.false_eq_true, ↓reduceIte]
        have hkne : ci.case_key.val ≠ cj.case_key.val := fun h => by
          have := hsk.mpr (by simpa using h)
          rw [hskt] at this; cases this
        step as ⟨ j1, hj1 ⟩
        refine ⟨by scalar_tac, by scalar_tac, ?_, by scalar_tac⟩
        intro k hk hik hkj1
        by_cases hkj : k < j.val
        · exact hprev k hk hik hkj
        · have : k = j.val := by scalar_tac
          subst this
          rw [← hci, ← hcj]
          intro hc
          exact hkne hc.1
      · simp only [↓reduceIte]
        have hkeq : ci.case_key.val = cj.case_key.val := by simpa using hsk.mp hskt
        step with same_key_conflict_spec ci cj as ⟨ o, ho ⟩
        cases o with
        | none =>
          simp only
          step as ⟨ j1, hj1 ⟩
          refine ⟨by scalar_tac, by scalar_tac, ?_, by scalar_tac⟩
          intro k hk hik hkj1
          by_cases hkj : k < j.val
          · exact hprev k hk hik hkj
          · have : k = j.val := by scalar_tac
            subst this
            rw [← hci, ← hcj]
            intro hconf
            exact ho.mp rfl hconf.2
        | some err =>
          simp only [WP.spec_ok, reduceCtorEq, false_iff, not_forall]
          refine ⟨j.val, hlt', by omega, ?_⟩
          rw [← hci, ← hcj]
          intro hnc
          have := ho.mpr (fun hb => hnc ⟨hkeq, hb⟩)
          cases this
    · simp only [hlt, ↓reduceIte, WP.spec_ok, true_iff]
      have hjeq : j.val = claims.val.length := by scalar_tac
      intro k hk hik
      exact hprev k hk hik (by omega)
  · exact ⟨by scalar_tac, by scalar_tac, fun k _ hik hkj => by scalar_tac⟩

@[step]
theorem check_same_key_conflicts_spec (claims : Slice overlay.OverlayClaim) :
    overlay.check_same_key_conflicts claims ⦃ o =>
      o = none ↔ claims.val.Pairwise (fun a b => ¬ SameKeyConflict a b) ⦄ := by
  unfold overlay.check_same_key_conflicts
  dsimp only
  by_cases hlt2 : claims.len < 2#usize
  · simp only [hlt2, ↓reduceIte, WP.spec_ok, true_iff]
    rw [List.pairwise_iff_getElem]
    intro i j hi hj hij
    have : claims.val.length < 2 := by scalar_tac
    omega
  · simp only [hlt2, ↓reduceIte]
    have hge2 : 2 ≤ claims.val.length := by scalar_tac
    step as ⟨ limit, hlimit ⟩
    unfold overlay.check_same_key_conflicts_loop
    apply loop.spec_decr_nat (fun i : Usize => limit.val - i.val)
      (fun i : Usize => i.val ≤ limit.val ∧
        ∀ a b (ha : a < claims.val.length) (hb : b < claims.val.length), a < i.val → a < b →
          ¬ SameKeyConflict claims.val[a] claims.val[b])
    · intro i ⟨hi, hprev⟩
      unfold overlay.check_same_key_conflicts_loop.body
      by_cases hlt : i < limit
      · simp only [hlt, ↓reduceIte]
        have hi1 : i.val + 1 < claims.val.length := by scalar_tac
        step with check_same_key_after_spec claims i hi1 as ⟨ o, ho ⟩
        cases o with
        | none =>
          simp only
          step as ⟨ i1, hi1' ⟩
          refine ⟨by scalar_tac, ?_, by scalar_tac⟩
          intro a b ha hb hai1 hab
          by_cases hai : a < i.val
          · exact hprev a b ha hb hai hab
          · have : a = i.val := by scalar_tac
            subst this
            exact ho.mp rfl b hb hab
        | some err =>
          simp only [WP.spec_ok, reduceCtorEq, false_iff]
          intro hpw
          have hnone : (some err : Option overlay.OverlayError) = none := ho.mpr (fun j hj hij =>
            (List.pairwise_iff_getElem.mp hpw) i.val j (by omega) hj hij)
          cases hnone
      · simp only [hlt, ↓reduceIte, WP.spec_ok, true_iff]
        rw [List.pairwise_iff_getElem]
        intro a b ha hb hab
        have hieq : i.val = claims.val.length - 1 := by scalar_tac
        exact hprev a b ha hb (by omega) hab
    · exact ⟨Nat.zero_le _, fun _ _ _ _ ha _ => by scalar_tac⟩

/-! ## Step 2: sorted winner collection -/

theorem place_winner_loop0_spec (won : Slice overlay.ResolvedEntry) (claim : overlay.OverlayClaim)
    (hwon : won.val.length < Usize.max) :
    overlay.place_winner_loop0 won claim (alloc.vec.Vec.new overlay.ResolvedEntry) 0#usize
      ⦃ r =>
        r.1 = claim ∧
        r.2.2.val ≤ won.val.length ∧
        r.2.1.val = won.val.take r.2.2.val ∧
        (∀ j (hj : j < won.val.length), j < r.2.2.val → KeyLt won.val[j].case_key.val claim.case_key.val) ∧
        (∀ (hlt : r.2.2.val < won.val.length), ¬ KeyLt won.val[r.2.2.val].case_key.val claim.case_key.val) ⦄ := by
  unfold overlay.place_winner_loop0
  apply loop.spec_decr_nat
    (fun (p : alloc.vec.Vec overlay.ResolvedEntry × Usize) => won.val.length - p.2.val)
    (fun (p : alloc.vec.Vec overlay.ResolvedEntry × Usize) =>
      p.2.val ≤ won.val.length ∧
      p.1.val = won.val.take p.2.val ∧
      ∀ j (hj : j < won.val.length), j < p.2.val → KeyLt won.val[j].case_key.val claim.case_key.val)
  · rintro ⟨out, i⟩ ⟨hi, hout, hlt_prev⟩
    dsimp only at hi hout hlt_prev
    unfold overlay.place_winner_loop0.body
    dsimp only
    by_cases hlt : i < won.len
    · simp only [hlt, ↓reduceIte]
      have hlt' : i.val < won.val.length := by scalar_tac
      step as ⟨ re, hre ⟩
      step as ⟨ b, hb ⟩
      cases hbt : b
      · simp only [Bool.false_eq_true, ↓reduceIte, WP.spec_ok]
        refine ⟨trivial, hi, hout, hlt_prev, ?_⟩
        intro _ hkey
        have := hb.mpr (by simpa [hre] using hkey)
        rw [hbt] at this; cases this
      · simp only [↓reduceIte]
        have hkeylt : KeyLt re.case_key.val claim.case_key.val := by simpa using hb.mp hbt
        step as ⟨ re1, hre1 ⟩
        have hpush : out.val.length < Usize.max := by
          rw [hout, List.length_take]; omega
        step as ⟨ out1, hout1 ⟩
        step as ⟨ i2, hi2 ⟩
        refine ⟨by scalar_tac, ?_, ?_, by scalar_tac⟩
        · rw [hout1, hout, hre1, hi2, List.take_succ_eq_append_getElem hlt', hre]
        · intro j hj hji2
          by_cases hji : j < i.val
          · exact hlt_prev j hj hji
          · have : j = i.val := by scalar_tac
            subst this
            rw [← hre]; exact hkeylt
    · simp only [hlt, ↓reduceIte, WP.spec_ok]
      have heq : i.val = won.val.length := by scalar_tac
      exact ⟨trivial, hi, hout, hlt_prev, fun hlt' => by omega⟩
  · exact ⟨Nat.zero_le _, by simp, fun _ _ hj => by scalar_tac⟩

theorem place_winner_loop1_spec (won : Slice overlay.ResolvedEntry)
    (out0 : alloc.vec.Vec overlay.ResolvedEntry) (i0 : Usize)
    (hi0 : i0.val ≤ won.val.length)
    (hcap : out0.val.length + (won.val.length - i0.val) ≤ Usize.max) :
    overlay.place_winner_loop1 won out0 i0
      ⦃ r => r.val = out0.val ++ won.val.drop i0.val ⦄ := by
  unfold overlay.place_winner_loop1
  apply loop.spec_decr_nat
    (fun (p : alloc.vec.Vec overlay.ResolvedEntry × Usize) => won.val.length - p.2.val)
    (fun (p : alloc.vec.Vec overlay.ResolvedEntry × Usize) =>
      i0.val ≤ p.2.val ∧ p.2.val ≤ won.val.length ∧
      p.1.val = out0.val ++ (won.val.drop i0.val).take (p.2.val - i0.val))
  · rintro ⟨out, i⟩ ⟨hge, hle, hout⟩
    dsimp only at hge hle hout
    unfold overlay.place_winner_loop1.body
    dsimp only
    by_cases hlt : i < won.len
    · simp only [hlt, ↓reduceIte]
      have hlt' : i.val < won.val.length := by scalar_tac
      step as ⟨ re, hre ⟩
      step as ⟨ re1, hre1 ⟩
      have hpush : out.val.length < Usize.max := by
        rw [hout, List.length_append, List.length_take, List.length_drop]
        omega
      step as ⟨ out1, hout1 ⟩
      step as ⟨ i2, hi2 ⟩
      refine ⟨by scalar_tac, by scalar_tac, ?_, by scalar_tac⟩
      have hsub : i2.val - i0.val = (i.val - i0.val) + 1 := by scalar_tac
      have hdrop_lt : i.val - i0.val < (won.val.drop i0.val).length := by
        rw [List.length_drop]; omega
      rw [hout1, hout, hre1, hsub, List.take_succ_eq_append_getElem hdrop_lt,
        List.getElem_drop, List.append_assoc]
      have hidx : i0.val + (i.val - i0.val) = i.val := by omega
      simp [hidx, hre]
    · simp only [hlt, ↓reduceIte, WP.spec_ok]
      have heq : i.val = won.val.length := by scalar_tac
      rw [hout, heq]
      have htake_all : (won.val.drop i0.val).take (won.val.length - i0.val) =
          won.val.drop i0.val := by
        rw [List.take_of_length_le (by rw [List.length_drop])]
      rw [htake_all]
  · exact ⟨le_refl _, hi0, by simp⟩

theorem place_winner_spec (won : Slice overlay.ResolvedEntry) (claim : overlay.OverlayClaim)
    (hasc : Ascending won.val) (hwon : won.val.length < Usize.max) :
    overlay.place_winner won claim ⦃ r => r.val = placed claim won.val ⦄ := by
  unfold overlay.place_winner
  step with place_winner_loop0_spec won claim hwon as ⟨ claim1, out, i, hc1, hi, hout, hbefore, hstop ⟩
  subst claim1
  have hbefore' : ∀ j (hj : j < i.val), KeyLt (won.val[j]'(Nat.lt_of_lt_of_le hj hi)).case_key.val claim.case_key.val :=
    fun j hj => hbefore j (Nat.lt_of_lt_of_le hj hi) hj
  by_cases hlt : i < won.len
  · simp only [hlt, ↓reduceIte]
    have hlt' : i.val < won.val.length := by scalar_tac
    step as ⟨ re, hre ⟩
    step as ⟨ matched, hmatched ⟩
    cases hm : matched
    · simp only [Bool.false_eq_true, ↓reduceIte]
      have hkne : won.val[i.val].case_key.val ≠ claim.case_key.val := fun h => by
        have := hmatched.mpr (by simpa [hre] using h)
        rw [hm] at this; cases this
      step as ⟨ ent, hent ⟩
      have hpush : out.val.length < Usize.max := by
        rw [hout, List.length_take]; omega
      step as ⟨ out2, hout2 ⟩
      have hcap : out2.val.length + (won.val.length - i.val) ≤ Usize.max := by
        rw [hout2, List.length_append, List.length_singleton, hout, List.length_take]
        omega
      refine WP.spec_mono (place_winner_loop1_spec won out2 i hi hcap) ?_
      intro r hr
      rw [hr, hout2, hout, hent, placed_eq_split hasc hi hbefore' hstop]
      simp [hlt', hkne]
    · simp only [↓reduceIte]
      have hkeq : won.val[i.val].case_key.val = claim.case_key.val := by
        have := hmatched.mp hm; simpa [hre] using this
      step as ⟨ re', hre' ⟩
      step as ⟨ lat, hlat ⟩
      have hpush : out.val.length < Usize.max := by
        rw [hout, List.length_take]; omega
      step as ⟨ out2, hout2 ⟩
      step as ⟨ i3, hi3 ⟩
      have hcap : out2.val.length + (won.val.length - i3.val) ≤ Usize.max := by
        rw [hout2, List.length_append, List.length_singleton, hout, List.length_take]
        scalar_tac
      refine WP.spec_mono (place_winner_loop1_spec won out2 i3 (by scalar_tac) hcap) ?_
      intro r hr
      rw [hr, hout2, hout, hlat, hre', hi3, placed_eq_split hasc hi hbefore' hstop]
      simp [hlt', hkeq]
  · simp [hlt]
    have hieq : i.val = won.val.length := by scalar_tac
    step as ⟨ ent, hent ⟩
    have hpush : out.val.length < Usize.max := by
      rw [hout, List.length_take]; omega
    step as ⟨ out2, hout2 ⟩
    have hcap : out2.val.length + (won.val.length - i.val) ≤ Usize.max := by
      rw [hout2, List.length_append, List.length_singleton, hout, List.length_take]
      omega
    refine WP.spec_mono (place_winner_loop1_spec won out2 i hi hcap) ?_
    intro r hr
    rw [hr, hout2, hout, hent, placed_eq_split hasc hi hbefore' hstop]
    have hdrop : won.val.drop i.val = [] := List.drop_eq_nil_of_le (by omega)
    have hnotlt : ¬ i.val < won.val.length := by omega
    simp [hnotlt, hdrop]

@[step]
theorem collect_winners_spec (claims : Slice overlay.OverlayClaim) :
    overlay.collect_winners claims ⦃ r => r.val = folded claims.val ⦄ := by
  unfold overlay.collect_winners overlay.collect_winners_loop
  apply loop.spec_decr_nat
    (fun (p : alloc.vec.Vec overlay.ResolvedEntry × Usize) => claims.val.length - p.2.val)
    (fun (p : alloc.vec.Vec overlay.ResolvedEntry × Usize) =>
      p.2.val ≤ claims.val.length ∧ p.1.val = folded (claims.val.take p.2.val))
  · rintro ⟨won, i⟩ ⟨hi, hwon⟩
    dsimp only at hi hwon
    unfold overlay.collect_winners_loop.body
    dsimp only
    by_cases hlt : i < claims.len
    · simp only [hlt, ↓reduceIte]
      have hlt' : i.val < claims.val.length := by scalar_tac
      step as ⟨ c, hc ⟩
      have hasc : Ascending (alloc.vec.Vec.deref won).val := by
        rw [deref_val, hwon]
        exact (latest_folded _).1
      have hlen : (alloc.vec.Vec.deref won).val.length < Usize.max := by
        rw [deref_val, hwon]
        have := length_folded_le (claims.val.take i.val)
        rw [List.length_take] at this
        scalar_tac
      step with place_winner_spec (alloc.vec.Vec.deref won) c hasc hlen as ⟨ won1, hwon1 ⟩
      step as ⟨ i2, hi2 ⟩
      refine ⟨by scalar_tac, ?_, by scalar_tac⟩
      rw [hwon1, deref_val, hwon, hi2, List.take_succ_eq_append_getElem hlt', hc]
      unfold folded
      rw [List.foldl_append, List.foldl_cons, List.foldl_nil]
    · simp only [hlt, ↓reduceIte, WP.spec_ok]
      have heq : i.val = claims.val.length := by scalar_tac
      rw [hwon, heq, List.take_length]
  · exact ⟨Nat.zero_le _, by simp [folded]⟩

/-! ## Step 3: hidden `TreeLeaf` check -/

@[step]
theorem find_file_rule_for_key_spec (claims : Slice overlay.OverlayClaim) (case_key : Slice U32) :
    overlay.find_file_rule_for_key claims case_key ⦃ o =>
      o = none ↔ ∀ c ∈ claims.val, c.case_key.val = case_key.val → ¬ IsFileRule c.kind ⦄ := by
  unfold overlay.find_file_rule_for_key overlay.find_file_rule_for_key_loop
  apply loop.spec_decr_nat (fun j : Usize => claims.val.length - j.val)
    (fun j : Usize => j.val ≤ claims.val.length ∧
      ∀ k (hk : k < claims.val.length), k < j.val →
        claims.val[k].case_key.val = case_key.val → ¬ IsFileRule claims.val[k].kind)
  · intro j ⟨hj, hprev⟩
    unfold overlay.find_file_rule_for_key_loop.body
    dsimp only
    by_cases hlt : j < claims.len
    · simp only [hlt, ↓reduceIte]
      have hlt' : j.val < claims.val.length := by scalar_tac
      step as ⟨ c, hc ⟩
      step as ⟨ sk, hsk ⟩
      cases hskt : sk
      · simp only [Bool.false_eq_true, ↓reduceIte]
        have hkne : c.case_key.val ≠ case_key.val := fun h => by
          have := hsk.mpr (by simpa using h)
          rw [hskt] at this; cases this
        step as ⟨ j1, hj1 ⟩
        refine ⟨by scalar_tac, ?_, by scalar_tac⟩
        intro k hk hkj1 hck
        by_cases hkj : k < j.val
        · exact hprev k hk hkj hck
        · have : k = j.val := by scalar_tac
          subst this
          rw [← hc] at hck
          exact absurd hck hkne
      · simp only [↓reduceIte]
        have hkeq : c.case_key.val = case_key.val := by simpa using hsk.mp hskt
        step as ⟨ fr, hfr ⟩
        cases hfrt : fr
        · simp only [Bool.false_eq_true, ↓reduceIte]
          step as ⟨ j1, hj1 ⟩
          refine ⟨by scalar_tac, ?_, by scalar_tac⟩
          intro k hk hkj1 hck
          by_cases hkj : k < j.val
          · exact hprev k hk hkj hck
          · have : k = j.val := by scalar_tac
            subst this
            rw [← hc]
            intro h
            have := hfr.mpr h; rw [hfrt] at this; cases this
        · simp only [↓reduceIte, WP.spec_ok, reduceCtorEq, false_iff, not_forall]
          refine ⟨c, ?_, hkeq, not_not.mpr (hfr.mp hfrt)⟩
          rw [hc]; exact List.getElem_mem hlt'
    · simp only [hlt, ↓reduceIte, WP.spec_ok, true_iff]
      have hjeq : j.val = claims.val.length := by scalar_tac
      intro c hc hck
      obtain ⟨k, hk, rfl⟩ := List.getElem_of_mem hc
      exact hprev k hk (by omega) hck
  · exact ⟨Nat.zero_le _, fun _ _ hk => by scalar_tac⟩

@[step]
theorem check_hidden_winners_spec (winners : Slice overlay.ResolvedEntry)
    (claims : Slice overlay.OverlayClaim) :
    overlay.check_hidden_winners winners claims ⦃ o =>
      o = none ↔ ∀ w ∈ winners.val, IsTreeLeaf w.kind →
        ∀ c ∈ claims.val, c.case_key.val = w.case_key.val → ¬ IsFileRule c.kind ⦄ := by
  unfold overlay.check_hidden_winners overlay.check_hidden_winners_loop
  apply loop.spec_decr_nat (fun i : Usize => winners.val.length - i.val)
    (fun i : Usize => i.val ≤ winners.val.length ∧
      ∀ k (hk : k < winners.val.length), k < i.val → IsTreeLeaf winners.val[k].kind →
        ∀ c ∈ claims.val, c.case_key.val = winners.val[k].case_key.val →
          ¬ IsFileRule c.kind)
  · intro i ⟨hi, hprev⟩
    unfold overlay.check_hidden_winners_loop.body
    dsimp only
    by_cases hlt : i < winners.len
    · simp only [hlt, ↓reduceIte]
      have hlt' : i.val < winners.val.length := by scalar_tac
      step as ⟨ w, hw ⟩
      step as ⟨ tl, htl ⟩
      cases htlt : tl
      · simp only [Bool.false_eq_true, ↓reduceIte]
        have hnleaf : ¬ IsTreeLeaf w.kind := fun h => by
          have := htl.mpr h; rw [htlt] at this; cases this
        step as ⟨ i1, hi1 ⟩
        refine ⟨by scalar_tac, ?_, by scalar_tac⟩
        intro k hk hki1 hkl c hc hck
        by_cases hki : k < i.val
        · exact hprev k hk hki hkl c hc hck
        · have : k = i.val := by scalar_tac
          subst this
          rw [← hw] at hkl
          exact absurd hkl hnleaf
      · simp only [↓reduceIte]
        have hleaf : IsTreeLeaf w.kind := htl.mp htlt
        step as ⟨ o, ho ⟩
        cases o with
        | none =>
          simp only
          step as ⟨ i1, hi1 ⟩
          refine ⟨by scalar_tac, ?_, by scalar_tac⟩
          intro k hk hki1 hkl c hc hck
          by_cases hki : k < i.val
          · exact hprev k hk hki hkl c hc hck
          · have : k = i.val := by scalar_tac
            subst this
            rw [← hw] at hck
            exact ho.mp rfl c hc (by simpa using hck)
        | some rule =>
          simp only [WP.spec_ok, reduceCtorEq, false_iff]
          intro hall
          have hnone : (some rule : Option U32) = none := ho.mpr (fun c hc hck =>
            hall w (hw ▸ List.getElem_mem hlt') hleaf c hc (by simpa using hck))
          cases hnone
    · simp only [hlt, ↓reduceIte, WP.spec_ok, true_iff]
      have hieq : i.val = winners.val.length := by scalar_tac
      intro w hw hwl c hc hck
      obtain ⟨k, hk, rfl⟩ := List.getElem_of_mem hw
      exact hprev k hk (by omega) hwl c hc hck
  · exact ⟨Nat.zero_le _, fun _ _ hk => by scalar_tac⟩

/-! ## Step 4: adjacent prefix check -/

@[step]
theorem check_prefixes_spec (winners : Slice overlay.ResolvedEntry) :
    overlay.check_prefixes winners ⦃ o =>
      o = none ↔ ∀ i (hi : i + 1 < winners.val.length),
        ¬ StrictPrefix (winners.val[i]'(by omega)).case_key.val
          winners.val[i + 1].case_key.val ⦄ := by
  unfold overlay.check_prefixes
  dsimp only
  by_cases hlt2 : winners.len < 2#usize
  · simp only [hlt2, ↓reduceIte, WP.spec_ok, true_iff]
    intro i hi
    have : winners.val.length < 2 := by scalar_tac
    omega
  · simp only [hlt2, ↓reduceIte]
    have hge2 : 2 ≤ winners.val.length := by scalar_tac
    step as ⟨ limit, hlimit ⟩
    unfold overlay.check_prefixes_loop
    apply loop.spec_decr_nat (fun i : Usize => limit.val - i.val)
      (fun i : Usize => i.val ≤ limit.val ∧
        ∀ k (hk : k + 1 < winners.val.length), k < i.val →
          ¬ StrictPrefix (winners.val[k]'(by omega)).case_key.val
            winners.val[k + 1].case_key.val)
    · intro i ⟨hi, hprev⟩
      unfold overlay.check_prefixes_loop.body
      by_cases hlt : i < limit
      · simp only [hlt, ↓reduceIte]
        have hi1 : i.val + 1 < winners.val.length := by scalar_tac
        step as ⟨ next, hnext ⟩
        step as ⟨ w0, hw0 ⟩
        step as ⟨ w1, hw1 ⟩
        step as ⟨ sp, hsp ⟩
        cases hspt : sp
        · simp only [Bool.false_eq_true, ↓reduceIte, WP.spec_ok]
          have hnpref : ¬ StrictPrefix (winners.val[i.val]'(by omega)).case_key.val
              winners.val[i.val + 1].case_key.val := by
            intro h
            have := hsp.mpr (by simpa [hw0, hw1, hnext] using h)
            rw [hspt] at this; cases this
          refine ⟨by scalar_tac, ?_, by scalar_tac⟩
          intro k hk hkn
          by_cases hki : k < i.val
          · exact hprev k hk hki
          · have : k = i.val := by scalar_tac
            subst this
            exact hnpref
        · simp only [↓reduceIte]
          have hpref : StrictPrefix (winners.val[i.val]'(by omega)).case_key.val
              winners.val[i.val + 1].case_key.val := by
            have := hsp.mp hspt
            simpa [hw0, hw1, hnext] using this
          step as ⟨ wd, _ ⟩
          cases wd
          · simp only [Bool.false_eq_true, ↓reduceIte, WP.spec_ok, reduceCtorEq, false_iff, not_forall]
            exact ⟨i.val, hi1, not_not.mpr hpref⟩
          · simp only [↓reduceIte]
            step as ⟨ tl, _ ⟩
            cases tl <;>
              simp only [Bool.false_eq_true, ↓reduceIte, WP.spec_ok, reduceCtorEq, false_iff, not_forall]
            · exact ⟨i.val, hi1, not_not.mpr hpref⟩
            · exact ⟨i.val, hi1, not_not.mpr hpref⟩
      · simp only [hlt, ↓reduceIte, WP.spec_ok, true_iff]
        have hieq : i.val = winners.val.length - 1 := by scalar_tac
        intro k hk
        exact hprev k hk (by omega)
    · exact ⟨Nat.zero_le _, fun _ _ hk => by scalar_tac⟩

/-! ## Master specification and the five headline theorems -/

/-- The exact acceptance condition of `resolve_overlay` as a pure predicate on `claims`. -/
def ValidOverlay (claims : List overlay.OverlayClaim) : Prop :=
  claims.Pairwise (fun a b => ¬ SameKeyConflict a b) ∧
  (∀ w ∈ folded claims, IsTreeLeaf w.kind →
    ∀ c ∈ claims, c.case_key.val = w.case_key.val → ¬ IsFileRule c.kind) ∧
  (∀ a ∈ claims, ∀ b ∈ claims, ¬ StrictPrefix a.case_key.val b.case_key.val)

theorem resolve_overlay_spec (claims : Slice overlay.OverlayClaim) :
    overlay.resolve_overlay claims ⦃ r =>
      (∃ out, r = .Ok out ∧ out.val = folded claims.val ∧ ValidOverlay claims.val) ∨
      (∃ err, r = .Err err ∧ ¬ ValidOverlay claims.val) ⦄ := by
  unfold overlay.resolve_overlay
  step as ⟨ o1, ho1 ⟩
  cases o1 with
  | some err =>
    simp only [WP.spec_ok]
    right
    refine ⟨err, rfl, fun hv => ?_⟩
    have := ho1.mpr hv.1
    cases this
  | none =>
    simp only
    have hpw : claims.val.Pairwise (fun a b => ¬ SameKeyConflict a b) := ho1.mp rfl
    step as ⟨ winners, hwinners ⟩
    step as ⟨ o2, ho2 ⟩
    cases o2 with
    | some err =>
      simp only [WP.spec_ok]
      right
      refine ⟨err, rfl, fun hv => ?_⟩
      have := ho2.mpr (by simpa [deref_val, hwinners] using hv.2.1)
      cases this
    | none =>
      simp only
      have hhid : ∀ w ∈ folded claims.val, IsTreeLeaf w.kind →
          ∀ c ∈ claims.val, c.case_key.val = w.case_key.val → ¬ IsFileRule c.kind := by
        simpa [deref_val, hwinners] using ho2.mp rfl
      step as ⟨ o3, ho3 ⟩
      cases o3 with
      | some err =>
        simp only [WP.spec_ok]
        right
        refine ⟨err, rfl, fun hv => ?_⟩
        have hadj : ∀ i (hi : i + 1 < (alloc.vec.Vec.deref winners).val.length),
            ¬ StrictPrefix ((alloc.vec.Vec.deref winners).val[i]'(by omega)).case_key.val
              (alloc.vec.Vec.deref winners).val[i + 1].case_key.val := by
          intro i hi hsp
          have hw_i : (alloc.vec.Vec.deref winners).val[i]'(by omega) ∈ folded claims.val := by
            rw [← hwinners, ← deref_val]; exact List.getElem_mem (by omega)
          have hw_i1 : (alloc.vec.Vec.deref winners).val[i + 1] ∈ folded claims.val := by
            rw [← hwinners, ← deref_val]; exact List.getElem_mem hi
          obtain ⟨a, ha, hae⟩ := ((latest_folded claims.val).2.1 _ hw_i).1
          obtain ⟨b, hb, hbe⟩ := ((latest_folded claims.val).2.1 _ hw_i1).1
          rw [hae, hbe] at hsp
          exact hv.2.2 a ha b hb hsp
        have := ho3.mpr hadj
        cases this
      | none =>
        simp only [WP.spec_ok]
        left
        have hadj : ∀ i (hi : i + 1 < (folded claims.val).length),
            ¬ StrictPrefix ((folded claims.val)[i]'(by omega)).case_key.val
              (folded claims.val)[i + 1].case_key.val := by
          simpa [deref_val, hwinners] using ho3.mp rfl
        have hpf : ∀ a ∈ claims.val, ∀ b ∈ claims.val, ¬ StrictPrefix a.case_key.val b.case_key.val := by
          intro a ha b hb hsp
          obtain ⟨wa, hwa, hwak⟩ := (latest_folded claims.val).2.2 a ha
          obtain ⟨wb, hwb, hwbk⟩ := (latest_folded claims.val).2.2 b hb
          obtain ⟨i, hi, rfl⟩ := List.getElem_of_mem hwa
          obtain ⟨j, hj, rfl⟩ := List.getElem_of_mem hwb
          rw [← hwak, ← hwbk] at hsp
          obtain ⟨k, hk, hsp_adj⟩ := ascending_prefix_adjacent (latest_folded claims.val).1 hi hj hsp
          exact hadj k hk hsp_adj
        exact ⟨winners, rfl, hwinners, hpw, hhid, hpf⟩

/-- Theorem 1 (`overlay_total`): `resolve_overlay` never fails on any input slice (`Tauten.Total`). -/
theorem overlay_total (claims : Slice overlay.OverlayClaim) :
    overlay.resolve_overlay claims ⦃ _ => True ⦄ :=
  WP.spec_mono (resolve_overlay_spec claims) (fun _ _ => trivial)

/-- Theorem 2 (`overlay_order_independent`): permuting `claims` preserves `Ok` vs `Err`
    and produces the exact same canonical `ResolvedEntry` list on `Ok`. -/
theorem overlay_order_independent (claims claims' : Slice overlay.OverlayClaim)
    (hperm : claims.val.Perm claims'.val) :
    ∃ r r', overlay.resolve_overlay claims = ok r ∧
      overlay.resolve_overlay claims' = ok r' ∧
      ((∃ out, r = .Ok out) ↔ (∃ out', r' = .Ok out')) ∧
      (∀ out out', r = .Ok out → r' = .Ok out' → out.val = out'.val) := by
  obtain ⟨r, hr, hspec⟩ := Kernel.spec_exists_ok (resolve_overlay_spec claims)
  obtain ⟨r', hr', hspec'⟩ := Kernel.spec_exists_ok (resolve_overlay_spec claims')
  have hvalid_iff : ValidOverlay claims.val ↔ ValidOverlay claims'.val := by
    have dir : ∀ {a b : List overlay.OverlayClaim}, a.Perm b → ValidOverlay a → ValidOverlay b := by
      intro a b hp ⟨hpw, hhid, hpf⟩
      have hpw' : b.Pairwise (fun x y => ¬ SameKeyConflict x y) :=
        (hp.pairwise_iff (fun {_ _} hnc hc => hnc (sameKeyConflict_symm.mp hc))).mp hpw
      have hfeq : folded a = folded b :=
        latest_unique hp hpw (latest_folded a) (latest_folded b)
      refine ⟨hpw', ?_, ?_⟩
      · intro w hw htl c hc hck
        exact hhid w (hfeq ▸ hw) htl c (hp.mem_iff.mpr hc) hck
      · intro x hx y hy
        exact hpf x (hp.mem_iff.mpr hx) y (hp.mem_iff.mpr hy)
    exact ⟨dir hperm, dir hperm.symm⟩
  refine ⟨r, r', hr, hr', ?_, ?_⟩
  · constructor
    · rintro ⟨out, rfl⟩
      rcases hspec with ⟨_, _, _, hv⟩ | ⟨_, h, _⟩
      · rcases hspec' with ⟨out', rfl, _, _⟩ | ⟨_, _, hnv'⟩
        · exact ⟨out', rfl⟩
        · exact absurd (hvalid_iff.mp hv) hnv'
      · cases h
    · rintro ⟨out', rfl⟩
      rcases hspec' with ⟨_, _, _, hv'⟩ | ⟨_, h, _⟩
      · rcases hspec with ⟨out, rfl, _, _⟩ | ⟨_, _, hnv⟩
        · exact ⟨out, rfl⟩
        · exact absurd (hvalid_iff.mpr hv') hnv
      · cases h
  · intro out out' h1 h2
    subst h1; subst h2
    rcases hspec with ⟨_, h1, hfold, hv⟩ | ⟨_, h, _⟩
    · cases h1
      rcases hspec' with ⟨_, h2, hfold', _⟩ | ⟨_, h, _⟩
      · cases h2
        rw [hfold, hfold']
        exact latest_unique hperm hv.1 (latest_folded claims.val) (latest_folded claims'.val)
      · cases h
    · cases h

/-- Theorem 3 (`overlay_latest_wins`): on `Ok`, the output is strictly ascending by `case_key`,
    carries the maximum `layer` per claimed `case_key`, and omits no claimed key. -/
theorem overlay_latest_wins (claims : Slice overlay.OverlayClaim) :
    overlay.resolve_overlay claims ⦃ r =>
      ∀ out, r = .Ok out → Latest claims.val out.val ⦄ := by
  refine WP.spec_mono (resolve_overlay_spec claims) ?_
  rintro r (⟨out0, rfl, hfold, _⟩ | ⟨err, rfl, _⟩) out hok
  · cases hok
    rw [hfold]
    exact latest_folded claims.val
  · cases hok

/-- Theorem 4 (`overlay_prefix_free`): on `Ok`, all entries have pairwise distinct `case_key`s
    and no entry's `case_key` is a strict prefix of any other entry's `case_key`. -/
theorem overlay_prefix_free (claims : Slice overlay.OverlayClaim) :
    overlay.resolve_overlay claims ⦃ r =>
      ∀ out, r = .Ok out →
        (∀ i j (hi : i < out.val.length) (hj : j < out.val.length), i ≠ j →
          out.val[i].case_key.val ≠ out.val[j].case_key.val) ∧
        (∀ a ∈ out.val, ∀ b ∈ out.val, ¬ StrictPrefix a.case_key.val b.case_key.val) ⦄ := by
  refine WP.spec_mono (resolve_overlay_spec claims) ?_
  rintro r (⟨out0, rfl, hfold, hv⟩ | ⟨err, rfl, _⟩) out hok
  · cases hok
    have hl : Latest claims.val out0.val := hfold ▸ latest_folded claims.val
    refine ⟨?_, ?_⟩
    · intro i j hi hj hij heq
      rcases Nat.lt_or_gt_of_ne hij with hlt | hgt
      · exact keyLt_irrefl _ (heq ▸ (List.pairwise_iff_getElem.mp hl.1) i j hi hj hlt)
      · exact keyLt_irrefl _ (heq ▸ (List.pairwise_iff_getElem.mp hl.1) j i hj hi hgt)
    · intro a ha b hb
      obtain ⟨ca, hca, rfl⟩ := (hl.2.1 a ha).1
      obtain ⟨cb, hcb, rfl⟩ := (hl.2.1 b hb).1
      exact hv.2.2 ca hca cb hcb
  · cases hok

/-- Theorem 5 (`overlay_complete_refusal`): any same-key conflict, hidden `TreeLeaf`, or
    strict prefix containment between claimed `case_key`s forces `resolve_overlay` to return `Err`. -/
theorem overlay_complete_refusal (claims : Slice overlay.OverlayClaim) :
    overlay.resolve_overlay claims ⦃ r =>
      ((∃ i j, ∃ hi : i < claims.val.length, ∃ hj : j < claims.val.length,
          i ≠ j ∧ SameKeyConflict claims.val[i] claims.val[j]) ∨
       (∃ l ∈ claims.val, ∃ fr ∈ claims.val,
          l.case_key.val = fr.case_key.val ∧ IsTreeLeaf l.kind ∧ IsFileRule fr.kind ∧
          ∀ fr' ∈ claims.val, fr'.case_key.val = l.case_key.val → IsFileRule fr'.kind →
            fr'.layer.val ≤ l.layer.val) ∨
       (∃ a ∈ claims.val, ∃ b ∈ claims.val, StrictPrefix a.case_key.val b.case_key.val)) →
      ∃ err, r = .Err err ⦄ := by
  refine WP.spec_mono (resolve_overlay_spec claims) ?_
  rintro r (⟨out, rfl, hfold, hv⟩ | ⟨err, rfl, _⟩) hbad
  · exfalso
    rcases hbad with ⟨i, j, hi, hj, hij, hconf⟩ | ⟨l, hl, fr, hfr, hkeq, hleaf, hrule, hmaxr⟩ | ⟨a, ha, b, hb, hsp⟩
    · rcases Nat.lt_or_gt_of_ne hij with hlt | hgt
      · exact (List.pairwise_iff_getElem.mp hv.1) i j hi hj hlt hconf
      · exact (List.pairwise_iff_getElem.mp hv.1) j i hj hi hgt (sameKeyConflict_symm.mp hconf)
    · obtain ⟨w, hw, hwk⟩ := (latest_folded claims.val).2.2 l hl
      obtain ⟨⟨cw, hcw, rfl⟩, hmaxw⟩ := (latest_folded claims.val).2.1 w hw
      have hlle : l.layer.val ≤ cw.layer.val := hmaxw l hl hwk.symm
      have htree_l : l.kind = .TreeLeaf := by
        cases hlk : l.kind <;> simp [hlk, IsTreeLeaf] at hleaf
        rfl
      by_cases hcw_leaf : IsTreeLeaf cw.kind
      · exact hv.2.1 (claimToEntry cw) hw hcw_leaf fr hfr (hkeq.symm.trans hwk.symm) hrule
      · have hcw_rule : IsFileRule cw.kind := by
          obtain ⟨il, hil, hileq⟩ := List.getElem_of_mem hl
          obtain ⟨iw, hiw, hiweq⟩ := List.getElem_of_mem hcw
          have hno_conf : ∀ (hdisj : IsUnique cw.kind ∨ (IsScalar l.kind ↔ ¬ IsScalar cw.kind)), False := by
            intro hdisj
            have hne : il ≠ iw := by
              intro e; subst e
              rw [hileq] at hiweq
              rw [← hiweq, htree_l] at hcw_leaf
              exact hcw_leaf trivial
            have hconf : SameKeyConflict claims.val[il] claims.val[iw] := by
              rw [hileq, hiweq]
              rcases hdisj with hu | hs
              · exact ⟨hwk.symm, Or.inr (Or.inr (Or.inl hu))⟩
              · exact ⟨hwk.symm, Or.inr (Or.inr (Or.inr (Or.inl hs)))⟩
            rcases Nat.lt_or_gt_of_ne hne with hlt | hgt
            · exact (List.pairwise_iff_getElem.mp hv.1) il iw hil hiw hlt hconf
            · exact (List.pairwise_iff_getElem.mp hv.1) iw il hiw hil hgt (sameKeyConflict_symm.mp hconf)
          cases hck : cw.kind with
          | TreeLeaf => simp [hck, IsTreeLeaf] at hcw_leaf
          | FileRule _ => trivial
          | Command => exact hno_conf (Or.inl (by simp [hck, IsUnique]))
          | Part => exact hno_conf (Or.inl (by simp [hck, IsUnique]))
          | Scalar => exact hno_conf (Or.inr (by simp [htree_l, hck, IsScalar]))
        have hle2 : cw.layer.val ≤ l.layer.val := hmaxr cw hcw hwk hcw_rule
        have hlayereq : cw.layer = l.layer := UScalar.eq_of_val_eq (Nat.le_antisymm hle2 hlle)
        obtain ⟨il, hil, hileq⟩ := List.getElem_of_mem hl
        obtain ⟨iw, hiw, hiweq⟩ := List.getElem_of_mem hcw
        have hne : il ≠ iw := by
          intro e; subst e
          rw [hileq] at hiweq
          rw [← hiweq, htree_l] at hcw_rule
          cases hcw_rule
        have hconf : SameKeyConflict claims.val[il] claims.val[iw] := by
          rw [hileq, hiweq]
          exact ⟨hwk.symm, Or.inr (Or.inr (Or.inr (Or.inr hlayereq.symm)))⟩
        rcases Nat.lt_or_gt_of_ne hne with hlt | hgt
        · exact (List.pairwise_iff_getElem.mp hv.1) il iw hil hiw hlt hconf
        · exact (List.pairwise_iff_getElem.mp hv.1) iw il hiw hil hgt (sameKeyConflict_symm.mp hconf)
    · exact hv.2.2 a ha b hb hsp
  · exact ⟨err, rfl⟩

/-! ## Sorted fast path (`resolve_overlay_sorted`, #863) -/

/-- Non-strict key order: `KeyLt a b ∨ a = b`. -/
def KeyLe (a b : List U32) : Prop := KeyLt a b ∨ a = b

theorem keyLe_refl (a : List U32) : KeyLe a a := Or.inr rfl

theorem keyLe_trans {a b c : List U32} (h1 : KeyLe a b) (h2 : KeyLe b c) : KeyLe a c := by
  rcases h1 with h1 | rfl
  · rcases h2 with h2 | rfl
    · exact Or.inl (keyLt_trans h1 h2)
    · exact Or.inl h1
  · exact h2

theorem keyLt_of_le_of_lt {a b c : List U32} (h1 : KeyLe a b) (h2 : KeyLt b c) : KeyLt a c := by
  rcases h1 with h1 | rfl
  · exact keyLt_trans h1 h2
  · exact h2

theorem keyLt_of_lt_of_le {a b c : List U32} (h1 : KeyLt a b) (h2 : KeyLe b c) : KeyLt a c := by
  rcases h2 with h2 | rfl
  · exact keyLt_trans h1 h2
  · exact h1

theorem keyLe_of_not_lt {a b : List U32} (h : ¬ KeyLt b a) : KeyLe a b := by
  rcases keyLt_trichotomy a b with h1 | h2 | h3
  · exact Or.inl h1
  · exact Or.inr h2
  · exact absurd h3 h

/-- Claims sorted non-decreasing by `case_key`. -/
def SortedByKey (l : List overlay.OverlayClaim) : Prop :=
  ∀ j (hj : j < l.length), 0 < j → KeyLe (l[j - 1]'(by omega)).case_key.val l[j].case_key.val

theorem sortedByKey_le {l : List overlay.OverlayClaim} (hs : SortedByKey l)
    {i j : Nat} (hi : i < l.length) (hj : j < l.length) (hij : i ≤ j) :
    KeyLe l[i].case_key.val l[j].case_key.val := by
  obtain ⟨d, rfl⟩ := Nat.exists_eq_add_of_le hij
  induction d with
  | zero => exact keyLe_refl _
  | succ d ih =>
    have hprev : i + d < l.length := by omega
    have hstep := hs (i + d + 1) hj (by omega)
    have heq : i + d + 1 - 1 = i + d := by omega
    simp only [heq] at hstep
    exact keyLe_trans (ih hprev (by omega)) hstep

@[step]
theorem is_sorted_by_key_spec (claims : Slice overlay.OverlayClaim) :
    overlay.is_sorted_by_key claims ⦃ b => b = true ↔ SortedByKey claims.val ⦄ := by
  unfold overlay.is_sorted_by_key overlay.is_sorted_by_key_loop
  apply loop.spec_decr_nat (fun i : Usize => claims.val.length - i.val)
    (fun i : Usize => 1 ≤ i.val ∧ ∀ j (hj : j < claims.val.length), 0 < j → j < i.val →
      KeyLe (claims.val[j - 1]'(by omega)).case_key.val claims.val[j].case_key.val)
  · intro i ⟨hi, hprev⟩
    unfold overlay.is_sorted_by_key_loop.body
    dsimp only
    by_cases hlt : i < claims.len
    · simp only [hlt, ↓reduceIte]
      have hlt' : i.val < claims.val.length := by scalar_tac
      step as ⟨ c, hc ⟩
      step as ⟨ i2, hi2 ⟩
      step as ⟨ c1, hc1 ⟩
      step as ⟨ lt, hlt_spec ⟩
      cases hltt : lt
      · simp only [Bool.false_eq_true, ↓reduceIte]
        have hnot : ¬ KeyLt c.case_key.val c1.case_key.val := fun h => by
          have := hlt_spec.mpr (by simpa using h)
          rw [hltt] at this; cases this
        step as ⟨ i3, hi3 ⟩
        refine ⟨by scalar_tac, ?_, by scalar_tac⟩
        intro j hj hpos hji
        by_cases hlt'' : j < i.val
        · exact hprev j hj hpos hlt''
        · have : j = i.val := by scalar_tac
          subst this
          have hle := keyLe_of_not_lt hnot
          have hi2' : i2.val = i.val - 1 := hi2
          rw [hc, hc1] at hle
          simpa [hi2'] using hle
      · simp only [↓reduceIte, WP.spec_ok, Bool.false_eq_true, false_iff]
        intro hs
        have hle := hs i.val hlt' (by omega)
        have hlt_cc1 : KeyLt c.case_key.val c1.case_key.val := by
          have := hlt_spec.mp hltt
          simpa using this
        have hi2' : i2.val = i.val - 1 := hi2
        rw [hc, hc1] at hlt_cc1
        simp only [hi2'] at hlt_cc1
        rcases hle with h1 | h2
        · exact lt_asymm h1 hlt_cc1
        · rw [h2] at hlt_cc1
          exact keyLt_irrefl _ hlt_cc1
    · simp only [hlt, ↓reduceIte, WP.spec_ok, true_iff]
      intro j hj hpos
      exact hprev j hj hpos (by scalar_tac)
  · exact ⟨by simp, fun _ _ hpos hj => by simp at hj; omega⟩

theorem group_end_spec (claims : Slice overlay.OverlayClaim) (start : Usize)
    (hstart : start.val < claims.val.length) :
    overlay.group_end claims start ⦃ e =>
      start.val < e.val ∧ e.val ≤ claims.val.length ∧
      (∀ k (hk : k < claims.val.length), start.val ≤ k → k < e.val →
        claims.val[k].case_key.val = claims.val[start.val].case_key.val) ∧
      (∀ (he : e.val < claims.val.length),
        claims.val[e.val].case_key.val ≠ claims.val[start.val].case_key.val) ⦄ := by
  unfold overlay.group_end
  step as ⟨ e0, he0 ⟩
  unfold overlay.group_end_loop
  apply loop.spec_decr_nat (fun e : Usize => claims.val.length - e.val)
    (fun e : Usize => start.val < e.val ∧ e.val ≤ claims.val.length ∧
      ∀ k (hk : k < claims.val.length), start.val ≤ k → k < e.val →
        claims.val[k].case_key.val = claims.val[start.val].case_key.val)
  · intro e ⟨hgt, hle, hall⟩
    unfold overlay.group_end_loop.body
    dsimp only
    by_cases hlt : e < claims.len
    · simp only [hlt, ↓reduceIte]
      have hlt' : e.val < claims.val.length := by scalar_tac
      step as ⟨ cs, hcs ⟩
      step as ⟨ ce, hce ⟩
      step as ⟨ same, hsame ⟩
      cases hst : same
      · simp only [Bool.false_eq_true, ↓reduceIte, WP.spec_ok]
        refine ⟨hgt, hle, hall, fun _ heq => ?_⟩
        have := hsame.mpr (by simpa [hcs, hce] using heq.symm)
        rw [hst] at this; cases this
      · simp only [↓reduceIte]
        have heq : claims.val[e.val].case_key.val = claims.val[start.val].case_key.val := by
          have := hsame.mp hst
          simpa [hcs, hce] using this.symm
        step as ⟨ e1, he1 ⟩
        refine ⟨by scalar_tac, by scalar_tac, ?_, by scalar_tac⟩
        intro k hk hsk hke1
        by_cases hke : k < e.val
        · exact hall k hk hsk hke
        · have : k = e.val := by scalar_tac
          subst this; exact heq
    · simp only [hlt, ↓reduceIte, WP.spec_ok]
      have heq : e.val = claims.val.length := by scalar_tac
      exact ⟨hgt, hle, hall, fun h => by omega⟩
  · refine ⟨by scalar_tac, by scalar_tac, ?_⟩
    intro k hk hsk hke0
    have : k = start.val := by scalar_tac
    subst this; rfl

theorem check_sorted_same_key_after_spec (claims : Slice overlay.OverlayClaim)
    (hs : SortedByKey claims.val) (i : Usize) (hi : i.val < claims.val.length) :
    overlay.check_sorted_same_key_after claims i ⦃ o =>
      o = none ↔ ∀ j (hj : j < claims.val.length), i.val < j →
        ¬ SameKeyConflict claims.val[i.val] claims.val[j] ⦄ := by
  unfold overlay.check_sorted_same_key_after
  step as ⟨ j0, hj0 ⟩
  unfold overlay.check_sorted_same_key_after_loop
  apply loop.spec_decr_nat (fun j : Usize => claims.val.length - j.val)
    (fun j : Usize => i.val < j.val ∧ j.val ≤ claims.val.length ∧
      ∀ k (hk : k < claims.val.length), i.val < k → k < j.val →
        ¬ SameKeyConflict claims.val[i.val] claims.val[k])
  · intro j ⟨hij, hjlen, hprev⟩
    unfold overlay.check_sorted_same_key_after_loop.body
    dsimp only
    by_cases hlt : j < claims.len
    · simp only [hlt, ↓reduceIte]
      have hlt' : j.val < claims.val.length := by scalar_tac
      step as ⟨ ci, hci ⟩
      step as ⟨ cj, hcj ⟩
      step as ⟨ same, hsame ⟩
      cases hst : same
      · simp only [Bool.false_eq_true, ↓reduceIte, WP.spec_ok, true_iff]
        have hkne : claims.val[i.val].case_key.val ≠ claims.val[j.val].case_key.val := fun h => by
          have := hsame.mpr (by simpa [hci, hcj] using h)
          rw [hst] at this; cases this
        have hlt_ij : KeyLt claims.val[i.val].case_key.val claims.val[j.val].case_key.val := by
          rcases sortedByKey_le hs hi hlt' (Nat.le_of_lt hij) with h1 | h2
          · exact h1
          · exact absurd h2 hkne
        intro k hk hik hconf
        by_cases hkj : k < j.val
        · exact hprev k hk hik hkj hconf
        · have hle_jk := sortedByKey_le hs hlt' hk (Nat.le_of_not_lt hkj)
          have hlt_ik := keyLt_of_lt_of_le hlt_ij hle_jk
          rw [hconf.1] at hlt_ik
          exact keyLt_irrefl _ hlt_ik
      · simp only [↓reduceIte]
        have hkeq : ci.case_key.val = cj.case_key.val := by simpa using hsame.mp hst
        step as ⟨ o, ho ⟩
        cases o with
        | none =>
          simp only
          have hnc : ¬ SameKeyConflict claims.val[i.val] claims.val[j.val] := by
            rw [← hci, ← hcj]
            exact fun h => ho.mp rfl h.2
          step as ⟨ j1, hj1 ⟩
          refine ⟨by scalar_tac, by scalar_tac, ?_, by scalar_tac⟩
          intro k hk hik hkj1
          by_cases hkj : k < j.val
          · exact hprev k hk hik hkj
          · have : k = j.val := by scalar_tac
            subst this; exact hnc
        | some err =>
          simp only [WP.spec_ok, reduceCtorEq, false_iff, not_forall]
          have hcb : SameKeyConflictBody ci cj := by
            by_contra hnb
            have := ho.mpr hnb; cases this
          exact ⟨j.val, hlt', hij, not_not.mpr (by rw [← hci, ← hcj]; exact ⟨hkeq, hcb⟩)⟩
    · simp only [hlt, ↓reduceIte, WP.spec_ok, true_iff]
      have hjeq : j.val = claims.val.length := by scalar_tac
      intro k hk hik
      exact hprev k hk hik (by omega)
  · exact ⟨by scalar_tac, by scalar_tac, fun _ _ h1 h2 => by scalar_tac⟩

theorem check_sorted_same_key_conflicts_spec (claims : Slice overlay.OverlayClaim)
    (hs : SortedByKey claims.val) :
    overlay.check_sorted_same_key_conflicts claims ⦃ o =>
      o = none ↔ claims.val.Pairwise (fun a b => ¬ SameKeyConflict a b) ⦄ := by
  unfold overlay.check_sorted_same_key_conflicts
  dsimp only
  by_cases hlt2 : claims.len < 2#usize
  · simp only [hlt2, ↓reduceIte, WP.spec_ok, true_iff]
    rw [List.pairwise_iff_getElem]
    intro i j hi hj hij
    have : claims.val.length < 2 := by scalar_tac
    omega
  · simp only [hlt2, ↓reduceIte]
    have hge2 : 2 ≤ claims.val.length := by scalar_tac
    step as ⟨ limit, hlimit ⟩
    unfold overlay.check_sorted_same_key_conflicts_loop
    apply loop.spec_decr_nat (fun i : Usize => limit.val - i.val)
      (fun i : Usize => i.val ≤ limit.val ∧
        ∀ a b (ha : a < claims.val.length) (hb : b < claims.val.length), a < i.val → a < b →
          ¬ SameKeyConflict claims.val[a] claims.val[b])
    · intro i ⟨hi, hprev⟩
      unfold overlay.check_sorted_same_key_conflicts_loop.body
      by_cases hlt : i < limit
      · simp only [hlt, ↓reduceIte]
        have hi' : i.val < claims.val.length := by scalar_tac
        step with check_sorted_same_key_after_spec claims hs i hi' as ⟨ o, ho ⟩
        cases o with
        | none =>
          simp only
          step as ⟨ i1, hi1 ⟩
          refine ⟨by scalar_tac, ?_, by scalar_tac⟩
          intro a b ha hb hai hab
          by_cases hlt_a : a < i.val
          · exact hprev a b ha hb hlt_a hab
          · have : a = i.val := by scalar_tac
            subst this
            exact ho.mp rfl b hb hab
        | some err =>
          simp only [WP.spec_ok, reduceCtorEq, false_iff]
          intro hpw
          have hnone : (some err : Option overlay.OverlayError) = none :=
            ho.mpr (fun j hj hij => (List.pairwise_iff_getElem.mp hpw) i.val j hi' hj hij)
          cases hnone
      · simp only [hlt, ↓reduceIte, WP.spec_ok, true_iff]
        have hieq : i.val = claims.val.length - 1 := by scalar_tac
        rw [List.pairwise_iff_getElem]
        intro a b ha hb hab
        exact hprev a b ha hb (by omega) hab
    · exact ⟨Nat.zero_le _, fun _ _ _ _ ha => by scalar_tac⟩

theorem best_in_group_spec (claims : Slice overlay.OverlayClaim) (start e : Usize)
    (hse : start.val < e.val) (he : e.val ≤ claims.val.length) :
    overlay.best_in_group claims start e ⦃ b =>
      start.val ≤ b.val ∧ b.val < e.val ∧
      ∀ (hb : b.val < claims.val.length) k (hk : k < claims.val.length), start.val ≤ k → k < e.val →
        claims.val[k].layer.val ≤ claims.val[b.val].layer.val ⦄ := by
  unfold overlay.best_in_group
  step as ⟨ i0, hi0 ⟩
  unfold overlay.best_in_group_loop
  apply loop.spec_decr_nat (fun s : Usize × Usize => e.val - s.2.val)
    (fun s : Usize × Usize =>
      start.val ≤ s.1.val ∧ s.1.val < s.2.val ∧ s.2.val ≤ e.val ∧
      ∀ (hb : s.1.val < claims.val.length) k (hk : k < claims.val.length), start.val ≤ k → k < s.2.val →
        claims.val[k].layer.val ≤ claims.val[s.1.val].layer.val)
  · rintro ⟨best, i⟩ ⟨hstart_b, hb_i, hi_e, hmax⟩
    dsimp only at hstart_b hb_i hi_e hmax
    unfold overlay.best_in_group_loop.body
    dsimp only
    by_cases hlt : i < e
    · simp only [hlt, ↓reduceIte]
      have hi_lt : i.val < e.val := by scalar_tac
      have hb_len : best.val < claims.val.length := by omega
      have hi_len : i.val < claims.val.length := by omega
      step as ⟨ cb, hcb ⟩
      step as ⟨ ci, hci ⟩
      have hbest_step :
          (if cb.layer < ci.layer then ok i else ok best) ⦃ best1 =>
            start.val ≤ best1.val ∧ best1.val < i.val + 1 ∧
            ∀ (hb1 : best1.val < claims.val.length) k (hk : k < claims.val.length),
              start.val ≤ k → k < i.val + 1 →
              claims.val[k].layer.val ≤ claims.val[best1.val].layer.val ⦄ := by
        by_cases hclt : cb.layer < ci.layer
        · simp only [hclt, ↓reduceIte, WP.spec_ok]
          refine ⟨by omega, by omega, ?_⟩
          intro _ k hk hsk hki1
          by_cases hki : k < i.val
          · have h1 := hmax hb_len k hk hsk hki
            have h2 : claims.val[best.val].layer.val < claims.val[i.val].layer.val := by
              rw [← hcb, ← hci]; scalar_tac
            omega
          · have : k = i.val := by omega
            subst this; exact Nat.le_refl _
        · simp only [hclt, ↓reduceIte, WP.spec_ok]
          refine ⟨hstart_b, by omega, ?_⟩
          intro _ k hk hsk hki1
          by_cases hki : k < i.val
          · exact hmax hb_len k hk hsk hki
          · have : k = i.val := by omega
            subst this
            rw [hcb, hci] at hclt
            scalar_tac
      apply WP.spec_bind hbest_step
      intro best1 ⟨h1, h2, h3⟩
      step as ⟨ i1, hi1 ⟩
      have hi1v : i1.val = i.val + 1 := by scalar_tac
      refine ⟨h1, by omega, by omega, fun hb1 k hk hsk hki1 => h3 hb1 k hk hsk (by omega), by omega⟩
    · simp only [hlt, ↓reduceIte, WP.spec_ok]
      have hieq : i.val = e.val := by scalar_tac
      exact ⟨hstart_b, by omega, fun hb k hk hsk hke => hmax hb k hk hsk (by omega)⟩
  · refine ⟨Nat.le_refl _, by scalar_tac, by scalar_tac, ?_⟩
    intro _ k hk hsk hki0
    have : k = start.val := by scalar_tac
    subst this; exact Nat.le_refl _

theorem find_file_rule_in_group_spec (claims : Slice overlay.OverlayClaim) (start e : Usize)
    (hse : start.val ≤ e.val) (he : e.val ≤ claims.val.length) :
    overlay.find_file_rule_in_group claims start e ⦃ o =>
      o = none ↔ ∀ k (hk : k < claims.val.length), start.val ≤ k → k < e.val →
        ¬ IsFileRule claims.val[k].kind ⦄ := by
  unfold overlay.find_file_rule_in_group overlay.find_file_rule_in_group_loop
  apply loop.spec_decr_nat (fun i : Usize => e.val - i.val)
    (fun i : Usize => start.val ≤ i.val ∧ i.val ≤ e.val ∧
      ∀ k (hk : k < claims.val.length), start.val ≤ k → k < i.val →
        ¬ IsFileRule claims.val[k].kind)
  · intro i ⟨hsi, hie, hprev⟩
    unfold overlay.find_file_rule_in_group_loop.body
    by_cases hlt : i < e
    · simp only [hlt, ↓reduceIte]
      have hi_lt : i.val < e.val := by scalar_tac
      have hi_len : i.val < claims.val.length := by omega
      step as ⟨ c, hc ⟩
      step as ⟨ fr, hfr ⟩
      cases hfrt : fr
      · simp only [Bool.false_eq_true, ↓reduceIte]
        step as ⟨ i1, hi1 ⟩
        refine ⟨by scalar_tac, by scalar_tac, ?_, by scalar_tac⟩
        intro k hk hsk hki1
        by_cases hki : k < i.val
        · exact hprev k hk hsk hki
        · have : k = i.val := by scalar_tac
          subst this
          rw [← hc]
          intro h; have := hfr.mpr h; rw [hfrt] at this; cases this
      · simp only [↓reduceIte, WP.spec_ok, reduceCtorEq, false_iff, not_forall]
        exact ⟨i.val, hi_len, hsi, hi_lt, not_not.mpr (by rw [← hc]; exact hfr.mp hfrt)⟩
    · simp only [hlt, ↓reduceIte, WP.spec_ok, true_iff]
      have hieq : i.val = e.val := by scalar_tac
      intro k hk hsk hke
      exact hprev k hk hsk (by omega)
  · exact ⟨Nat.le_refl _, hse, fun _ _ h1 h2 => by omega⟩

theorem resolve_group_spec (claims : Slice overlay.OverlayClaim) (start e : Usize)
    (hse : start.val < e.val) (he : e.val ≤ claims.val.length) :
    overlay.resolve_group claims start e ⦃ r =>
      (∃ w, r = .Ok w ∧
        (∃ b, ∃ hb : b < claims.val.length, start.val ≤ b ∧ b < e.val ∧ w = claimToEntry claims.val[b] ∧
          ∀ k (hk : k < claims.val.length), start.val ≤ k → k < e.val →
            claims.val[k].layer.val ≤ claims.val[b].layer.val) ∧
        (IsTreeLeaf w.kind →
          ∀ k (hk : k < claims.val.length), start.val ≤ k → k < e.val → ¬ IsFileRule claims.val[k].kind)) ∨
      (∃ err, r = .Err err ∧
        ∃ b, ∃ hb : b < claims.val.length, start.val ≤ b ∧ b < e.val ∧
          IsTreeLeaf claims.val[b].kind ∧
          (∀ k (hk : k < claims.val.length), start.val ≤ k → k < e.val →
            claims.val[k].layer.val ≤ claims.val[b].layer.val) ∧
          ∃ k, ∃ hk : k < claims.val.length, start.val ≤ k ∧ k < e.val ∧ IsFileRule claims.val[k].kind) ⦄ := by
  unfold overlay.resolve_group
  step with best_in_group_spec claims start e hse he as ⟨ best, hsb, hbe, hmax ⟩
  have hb_len : best.val < claims.val.length := by omega
  have hmax' := hmax hb_len
  step as ⟨ cb, hcb ⟩
  step as ⟨ tl, htl ⟩
  cases htlt : tl
  · simp only [Bool.false_eq_true, ↓reduceIte]
    have hnot_tl : ¬ IsTreeLeaf cb.kind := fun h => by
      have := htl.mpr h; rw [htlt] at this; cases this
    step as ⟨ ent, hent ⟩
    left
    refine ⟨ent, rfl, ⟨best.val, hb_len, hsb, hbe, by rw [hent, hcb], hmax'⟩, fun h => ?_⟩
    rw [hent] at h
    exact absurd h hnot_tl
  · simp only [↓reduceIte]
    have hcb_tl : IsTreeLeaf cb.kind := htl.mp htlt
    step with find_file_rule_in_group_spec claims start e (Nat.le_of_lt hse) he as ⟨ o, ho ⟩
    cases o with
    | none =>
      simp only
      step as ⟨ ent, hent ⟩
      left
      exact ⟨ent, rfl, ⟨best.val, hb_len, hsb, hbe, by rw [hent, hcb], hmax'⟩, fun _ => ho.mp rfl⟩
    | some rule =>
      simp only [WP.spec_ok]
      right
      have hex : ∃ k, ∃ hk : k < claims.val.length, start.val ≤ k ∧ k < e.val ∧
          IsFileRule claims.val[k].kind := by
        by_contra hno
        have hall : ∀ k (hk : k < claims.val.length), start.val ≤ k → k < e.val →
            ¬ IsFileRule claims.val[k].kind := fun k hk h1 h2 hfr => hno ⟨k, hk, h1, h2, hfr⟩
        have := ho.mpr hall; cases this
      exact ⟨_, rfl, best.val, hb_len, hsb, hbe, by rw [← hcb]; exact hcb_tl, hmax', hex⟩

/-- Exact master specification of `resolve_overlay_sorted`, matching `resolve_overlay_spec`. -/
theorem resolve_overlay_sorted_spec (claims : Slice overlay.OverlayClaim) :
    overlay.resolve_overlay_sorted claims ⦃ r =>
      (∃ out, r = .Ok out ∧ out.val = folded claims.val ∧ ValidOverlay claims.val) ∨
      (∃ err, r = .Err err ∧ ¬ ValidOverlay claims.val) ⦄ := by
  unfold overlay.resolve_overlay_sorted
  step as ⟨ sorted, hsorted ⟩
  cases hs : sorted
  · simp only [Bool.false_eq_true, ↓reduceIte]
    exact resolve_overlay_spec claims
  · simp only [↓reduceIte]
    have hsort : SortedByKey claims.val := hsorted.mp hs
    step with check_sorted_same_key_conflicts_spec claims hsort as ⟨ o1, ho1 ⟩
    cases o1 with
    | some err =>
      simp only [WP.spec_ok]
      right
      refine ⟨err, rfl, fun hv => ?_⟩
      have := ho1.mpr hv.1; cases this
    | none =>
      simp only
      have hpw : claims.val.Pairwise (fun a b => ¬ SameKeyConflict a b) := ho1.mp rfl
      unfold overlay.resolve_overlay_sorted_loop
      apply loop.spec_decr_nat
        (fun s : alloc.vec.Vec overlay.ResolvedEntry × Usize => claims.val.length - s.2.val)
        (fun s : alloc.vec.Vec overlay.ResolvedEntry × Usize =>
          s.2.val ≤ claims.val.length ∧
          s.1.val.length ≤ s.2.val ∧
          (∀ k (hk : k < claims.val.length), k < s.2.val → ∀ (hs' : s.2.val < claims.val.length),
            KeyLt claims.val[k].case_key.val claims.val[s.2.val].case_key.val) ∧
          Latest (claims.val.take s.2.val) s.1.val ∧
          (∀ w ∈ s.1.val, IsTreeLeaf w.kind →
            ∀ c ∈ claims.val.take s.2.val, c.case_key.val = w.case_key.val → ¬ IsFileRule c.kind))
      · rintro ⟨winners, start⟩ ⟨hstart_le, hlen, hbdry, hlat, hhid⟩
        dsimp only at hstart_le hlen hbdry hlat hhid
        unfold overlay.resolve_overlay_sorted_loop.body
        dsimp only
        by_cases hlt : start < claims.len
        · simp only [hlt, ↓reduceIte]
          have hstart_lt : start.val < claims.val.length := by scalar_tac
          step with group_end_spec claims start hstart_lt as ⟨ e, hse, he_le, hgrp_eq, hgrp_ne ⟩
          have hgroup_lt_after : ∀ k (hk : k < claims.val.length), e.val ≤ k →
              KeyLt claims.val[start.val].case_key.val claims.val[k].case_key.val := by
            intro k hk hek
            have he_lt : e.val < claims.val.length := Nat.lt_of_le_of_lt hek hk
            have hle_se := sortedByKey_le hsort hstart_lt he_lt (Nat.le_of_lt hse)
            have hlt_se : KeyLt claims.val[start.val].case_key.val claims.val[e.val].case_key.val := by
              rcases hle_se with h1 | h2
              · exact h1
              · exact absurd h2.symm (hgrp_ne he_lt)
            exact keyLt_of_lt_of_le hlt_se (sortedByKey_le hsort he_lt hk hek)
          have hgroup_gt_before : ∀ k (hk : k < claims.val.length), k < start.val →
              KeyLt claims.val[k].case_key.val claims.val[start.val].case_key.val :=
            fun k hk hks => hbdry k hk hks hstart_lt
          step with resolve_group_spec claims start e hse he_le as ⟨ r, hr ⟩
          rcases hr with ⟨w, rfl, ⟨b, hb_len, hsb, hbe, hw_eq, hmax_b⟩, hno_rule⟩ |
                         ⟨err, rfl, b, hb_len, hsb, hbe, htl_b, hmax_b, ⟨kf, hkf_len, hskf, hkf_e, hfr_kf⟩⟩
          · simp only [core.result.Result.Insts.CoreOpsTry.branch]
            have hpush : winners.val.length < Usize.max := by scalar_tac
            step as ⟨ winners1, hwinners1 ⟩
            have hw_key : w.case_key.val = claims.val[start.val].case_key.val := by
              rw [hw_eq]; exact hgrp_eq b hb_len hsb hbe
            have htake_split : claims.val.take e.val =
                claims.val.take start.val ++ (claims.val.drop start.val).take (e.val - start.val) := by
              rw [← List.take_append_drop start.val (claims.val.take e.val), List.take_take,
                Nat.min_eq_left (Nat.le_of_lt hse), List.drop_take]
            have hmem_take : ∀ c, c ∈ claims.val.take e.val ↔
                ∃ k, ∃ hk : k < claims.val.length, k < e.val ∧ claims.val[k] = c := by
              intro c
              constructor
              · intro hc
                obtain ⟨k, hk, hkeq⟩ := List.getElem_of_mem hc
                rw [List.length_take, Nat.min_eq_left he_le] at hk
                rw [List.getElem_take] at hkeq
                exact ⟨k, Nat.lt_of_lt_of_le hk he_le, hk, hkeq⟩
              · rintro ⟨k, hk, hke, rfl⟩
                have hk' : k < (claims.val.take e.val).length := by
                  rw [List.length_take, Nat.min_eq_left he_le]; exact hke
                have hget : (claims.val.take e.val)[k]'hk' = claims.val[k] := List.getElem_take
                rw [← hget]; exact List.getElem_mem hk'
            have hmem_take_start : ∀ c, c ∈ claims.val.take start.val ↔
                ∃ k, ∃ hk : k < claims.val.length, k < start.val ∧ claims.val[k] = c := by
              intro c
              constructor
              · intro hc
                obtain ⟨k, hk, hkeq⟩ := List.getElem_of_mem hc
                rw [List.length_take, Nat.min_eq_left hstart_le] at hk
                rw [List.getElem_take] at hkeq
                exact ⟨k, Nat.lt_of_lt_of_le hk hstart_le, hk, hkeq⟩
              · rintro ⟨k, hk, hks, rfl⟩
                have hk' : k < (claims.val.take start.val).length := by
                  rw [List.length_take, Nat.min_eq_left hstart_le]; exact hks
                have hget : (claims.val.take start.val)[k]'hk' = claims.val[k] := List.getElem_take
                rw [← hget]; exact List.getElem_mem hk'
            refine ⟨he_le, by rw [hwinners1]; simp; omega, ?_, ?_, ?_, by omega⟩
            · intro k hk hke he_lt
              by_cases hks : k < start.val
              · exact keyLt_trans (hgroup_gt_before k hk hks) (hgroup_lt_after e.val he_lt (Nat.le_refl _))
              · have hkeq := hgrp_eq k hk (Nat.le_of_not_lt hks) hke
                rw [hkeq]
                exact hgroup_lt_after e.val he_lt (Nat.le_refl _)
            · refine ⟨?_, ?_, ?_⟩
              · rw [hwinners1]
                refine List.pairwise_append.mpr ⟨hlat.1, List.pairwise_singleton _ _, ?_⟩
                intro x hx y hy
                rw [List.mem_singleton.mp hy, hw_key]
                obtain ⟨cx, hcx, rfl⟩ := (hlat.2.1 x hx).1
                obtain ⟨kx, hkx, hkxs, rfl⟩ := (hmem_take_start cx).mp hcx
                exact hgroup_gt_before kx hkx hkxs
              · intro x hx
                rw [hwinners1, List.mem_append, List.mem_singleton] at hx
                rcases hx with hx | rfl
                · obtain ⟨⟨cx, hcx, rfl⟩, hle_x⟩ := hlat.2.1 x hx
                  obtain ⟨kx, hkx, hkxs, rfl⟩ := (hmem_take_start cx).mp hcx
                  refine ⟨⟨claims.val[kx], (hmem_take _).mpr ⟨kx, hkx, Nat.lt_trans hkxs hse, rfl⟩, rfl⟩, ?_⟩
                  intro c hc hck
                  obtain ⟨kc, hkc, hkce, rfl⟩ := (hmem_take c).mp hc
                  by_cases hkcs : kc < start.val
                  · exact hle_x claims.val[kc] ((hmem_take_start _).mpr ⟨kc, hkc, hkcs, rfl⟩) hck
                  · exfalso
                    have h1 := hgrp_eq kc hkc (Nat.le_of_not_lt hkcs) hkce
                    have h2 := hgroup_gt_before kx hkx hkxs
                    rw [← h1, hck] at h2
                    exact keyLt_irrefl _ h2
                · refine ⟨⟨claims.val[b], (hmem_take _).mpr ⟨b, hb_len, hbe, rfl⟩, hw_eq⟩, ?_⟩
                  intro c hc hck
                  obtain ⟨kc, hkc, hkce, rfl⟩ := (hmem_take c).mp hc
                  by_cases hkcs : kc < start.val
                  · exfalso
                    have h2 := hgroup_gt_before kc hkc hkcs
                    rw [hck, hw_key] at h2
                    exact keyLt_irrefl _ h2
                  · rw [hw_eq]
                    exact hmax_b kc hkc (Nat.le_of_not_lt hkcs) hkce
              · intro c hc
                obtain ⟨kc, hkc, hkce, rfl⟩ := (hmem_take c).mp hc
                by_cases hkcs : kc < start.val
                · obtain ⟨x, hx, hxk⟩ := hlat.2.2 claims.val[kc] ((hmem_take_start _).mpr ⟨kc, hkc, hkcs, rfl⟩)
                  exact ⟨x, by rw [hwinners1, List.mem_append]; exact Or.inl hx, hxk⟩
                · refine ⟨w, by rw [hwinners1, List.mem_append]; exact Or.inr List.mem_cons_self, ?_⟩
                  rw [hw_key]
                  exact (hgrp_eq kc hkc (Nat.le_of_not_lt hkcs) hkce).symm
            · intro x hx htlx c hc hck
              obtain ⟨kc, hkc, hkce, rfl⟩ := (hmem_take c).mp hc
              rw [hwinners1, List.mem_append, List.mem_singleton] at hx
              rcases hx with hx | rfl
              · obtain ⟨cx, hcx, rfl⟩ := (hlat.2.1 x hx).1
                obtain ⟨kx, hkx, hkxs, rfl⟩ := (hmem_take_start cx).mp hcx
                by_cases hkcs : kc < start.val
                · exact hhid _ hx htlx claims.val[kc] ((hmem_take_start _).mpr ⟨kc, hkc, hkcs, rfl⟩) hck
                · exfalso
                  have h1 := hgrp_eq kc hkc (Nat.le_of_not_lt hkcs) hkce
                  have h2 := hgroup_gt_before kx hkx hkxs
                  rw [← h1, hck] at h2
                  exact keyLt_irrefl _ h2
              · by_cases hkcs : kc < start.val
                · exfalso
                  have h2 := hgroup_gt_before kc hkc hkcs
                  rw [hck, hw_key] at h2
                  exact keyLt_irrefl _ h2
                · exact hno_rule htlx kc hkc (Nat.le_of_not_lt hkcs) hkce
          · simp only [core.result.Result.Insts.CoreOpsTry.branch,
              core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual,
              core.convert.FromSame.from, Std.bind_ok, bind_tc_ok, WP.spec_ok]
            right
            refine ⟨err, rfl, fun hv => ?_⟩
            have hlat_all := latest_folded claims.val
            obtain ⟨wf, hwf, hwfk⟩ := hlat_all.2.2 claims.val[b] (List.getElem_mem hb_len)
            obtain ⟨⟨cw, hcw, rfl⟩, hmax_cw⟩ := hlat_all.2.1 wf hwf
            obtain ⟨kw, hkw_len, rfl⟩ := List.getElem_of_mem hcw
            dsimp only [claimToEntry] at hwfk hmax_cw
            have hb_key := hgrp_eq b hb_len hsb hbe
            have hkw_in_grp : start.val ≤ kw ∧ kw < e.val := by
              constructor
              · by_contra hlt_s
                have h1 := hgroup_gt_before kw hkw_len (Nat.lt_of_not_ge hlt_s)
                rw [hwfk, hb_key] at h1
                exact keyLt_irrefl _ h1
              · by_contra hge_e
                have h1 := hgroup_lt_after kw hkw_len (Nat.le_of_not_lt hge_e)
                rw [← hb_key, ← hwfk] at h1
                exact keyLt_irrefl _ h1
            have hle1 : claims.val[b].layer.val ≤ claims.val[kw].layer.val :=
              hmax_cw claims.val[b] (List.getElem_mem hb_len) hwfk.symm
            have hle2 : claims.val[kw].layer.val ≤ claims.val[b].layer.val :=
              hmax_b kw hkw_len hkw_in_grp.1 hkw_in_grp.2
            have hlayereq : claims.val[kw].layer = claims.val[b].layer :=
              UScalar.eq_of_val_eq (Nat.le_antisymm hle2 hle1)
            have hkw_eq_b : kw = b := by
              by_contra hne
              rcases Nat.lt_or_gt_of_ne hne with h1 | h2
              · exact (List.pairwise_iff_getElem.mp hpw) kw b hkw_len hb_len h1
                  ⟨hwfk, Or.inr (Or.inr (Or.inr (Or.inr hlayereq)))⟩
              · exact (List.pairwise_iff_getElem.mp hpw) b kw hb_len hkw_len h2
                  ⟨hwfk.symm, Or.inr (Or.inr (Or.inr (Or.inr hlayereq.symm)))⟩
            subst hkw_eq_b
            have hkf_key : claims.val[kf].case_key.val = claims.val[kw].case_key.val :=
              (hgrp_eq kf hkf_len hskf hkf_e).trans hb_key.symm
            exact hv.2.1 (claimToEntry claims.val[kw]) hwf htl_b claims.val[kf]
              (List.getElem_mem hkf_len) hkf_key hfr_kf
        · simp only [hlt, ↓reduceIte]
          have hstart_eq : start.val = claims.val.length := by scalar_tac
          rw [hstart_eq, List.take_length] at hlat hhid
          have hfold_eq : winners.val = folded claims.val :=
            latest_unique (List.Perm.refl _) hpw hlat (latest_folded claims.val)
          step as ⟨ o3, ho3 ⟩
          cases o3 with
          | some err =>
            simp only [WP.spec_ok]
            right
            refine ⟨err, rfl, fun hv => ?_⟩
            have hadj : ∀ i (hi : i + 1 < (alloc.vec.Vec.deref winners).val.length),
                ¬ StrictPrefix ((alloc.vec.Vec.deref winners).val[i]'(by omega)).case_key.val
                  (alloc.vec.Vec.deref winners).val[i + 1].case_key.val := by
              intro i hi hsp
              have hw_i : (alloc.vec.Vec.deref winners).val[i]'(by omega) ∈ folded claims.val := by
                rw [← hfold_eq, ← deref_val]; exact List.getElem_mem (by omega)
              have hw_i1 : (alloc.vec.Vec.deref winners).val[i + 1] ∈ folded claims.val := by
                rw [← hfold_eq, ← deref_val]; exact List.getElem_mem hi
              obtain ⟨a, ha, hae⟩ := ((latest_folded claims.val).2.1 _ hw_i).1
              obtain ⟨b, hb, hbe⟩ := ((latest_folded claims.val).2.1 _ hw_i1).1
              rw [hae, hbe] at hsp
              exact hv.2.2 a ha b hb hsp
            have := ho3.mpr hadj; cases this
          | none =>
            simp only [WP.spec_ok]
            left
            have hadj : ∀ i (hi : i + 1 < (folded claims.val).length),
                ¬ StrictPrefix ((folded claims.val)[i]'(by omega)).case_key.val
                  (folded claims.val)[i + 1].case_key.val := by
              simpa [deref_val, hfold_eq] using ho3.mp rfl
            have hpf : ∀ a ∈ claims.val, ∀ b ∈ claims.val,
                ¬ StrictPrefix a.case_key.val b.case_key.val := by
              intro a ha b hb hsp
              obtain ⟨wa, hwa, hwak⟩ := (latest_folded claims.val).2.2 a ha
              obtain ⟨wb, hwb, hwbk⟩ := (latest_folded claims.val).2.2 b hb
              obtain ⟨i, hi, rfl⟩ := List.getElem_of_mem hwa
              obtain ⟨j, hj, rfl⟩ := List.getElem_of_mem hwb
              rw [← hwak, ← hwbk] at hsp
              obtain ⟨k, hk, hsp_adj⟩ := ascending_prefix_adjacent (latest_folded claims.val).1 hi hj hsp
              exact hadj k hk hsp_adj
            exact ⟨winners, rfl, hfold_eq, hpw, by rw [← hfold_eq]; exact hhid, hpf⟩
      · exact ⟨Nat.zero_le _, by simp, fun _ _ h => by simp at h, by simp [Latest, Ascending], by simp⟩

/-- Theorem 6 (`resolve_overlay_sorted_equiv`, #863): `resolve_overlay_sorted` is total,
    agrees with `resolve_overlay` on `Ok` vs `Err` for every claim slice, and returns the
    exact same canonical `ResolvedEntry` list on `Ok`. -/
theorem resolve_overlay_sorted_equiv (claims : Slice overlay.OverlayClaim) :
    overlay.resolve_overlay_sorted claims ⦃ r =>
      ∃ r0, overlay.resolve_overlay claims = ok r0 ∧
        ((∃ out, r = .Ok out) ↔ (∃ out0, r0 = .Ok out0)) ∧
        (∀ out out0, r = .Ok out → r0 = .Ok out0 → out.val = out0.val) ⦄ := by
  obtain ⟨r0, hr0, hspec0⟩ := Kernel.spec_exists_ok (resolve_overlay_spec claims)
  refine WP.spec_mono (resolve_overlay_sorted_spec claims) ?_
  intro r hspec
  refine ⟨r0, hr0, ?_, ?_⟩
  · constructor
    · rintro ⟨out, rfl⟩
      rcases hspec with ⟨_, _, _, hv⟩ | ⟨_, h, _⟩
      · rcases hspec0 with ⟨out0, rfl, _, _⟩ | ⟨_, _, hnv⟩
        · exact ⟨out0, rfl⟩
        · exact absurd hv hnv
      · cases h
    · rintro ⟨out0, rfl⟩
      rcases hspec0 with ⟨_, _, _, hv0⟩ | ⟨_, h, _⟩
      · rcases hspec with ⟨out, rfl, _, _⟩ | ⟨_, _, hnv⟩
        · exact ⟨out, rfl⟩
        · exact absurd hv0 hnv
      · cases h
  · intro out out0 h1 h2
    subst h1; subst h2
    rcases hspec with ⟨_, h1, hf1, _⟩ | ⟨_, h, _⟩
    · cases h1
      rcases hspec0 with ⟨_, h2, hf2, _⟩ | ⟨_, h, _⟩
      · cases h2; exact hf1.trans hf2.symm
      · cases h
    · cases h

/-! ## Layers that take away (#941) -/

/-- `mask` clears `claim`: it is of a later layer and lies at or above it. -/
def Clears (mask : overlay.Mask) (claim : overlay.OverlayClaim) : Prop :=
  claim.layer.val < mask.layer.val ∧
    (mask.case_key.val = claim.case_key.val ∨ StrictPrefix mask.case_key.val claim.case_key.val)

/-- Some mask of `masks` clears `claim`. -/
def Masked (masks : List overlay.Mask) (claim : overlay.OverlayClaim) : Prop :=
  ∃ m ∈ masks, Clears m claim

open Classical in
/-- The claims that `masks` leave. -/
noncomputable def survivors (claims : List overlay.OverlayClaim) (masks : List overlay.Mask) :
    List overlay.OverlayClaim :=
  claims.filter (fun c => decide (¬ Masked masks c))

theorem mem_survivors {claims : List overlay.OverlayClaim} {masks : List overlay.Mask}
    {c : overlay.OverlayClaim} : c ∈ survivors claims masks ↔ c ∈ claims ∧ ¬ Masked masks c := by
  simp [survivors]

@[step]
theorem clears_spec (mask : overlay.Mask) (claim : overlay.OverlayClaim) :
    overlay.clears mask claim ⦃ b => b = true ↔ Clears mask claim ⦄ := by
  unfold overlay.clears Clears
  split_ifs with hlt
  · have hlt' : claim.layer.val < mask.layer.val := by scalar_tac
    dsimp only
    step as ⟨ b, hb ⟩
    simp only [deref_val] at hb
    split_ifs with h
    · simp only [WP.spec_ok, true_iff]
      exact ⟨hlt', .inl (hb.mp h)⟩
    · step as ⟨ b2, hb2 ⟩
      simp only [deref_val] at hb2
      rw [hb2]
      exact ⟨fun h2 => ⟨hlt', .inr h2⟩, fun h2 => h2.2.resolve_left (fun h3 => h (hb.mpr h3))⟩
  · simp only [WP.spec_ok, Bool.false_eq_true, false_iff]
    intro h
    exact hlt (by have := h.1; scalar_tac)

@[step]
theorem is_masked_spec (claim : overlay.OverlayClaim) (masks : Slice overlay.Mask) :
    overlay.is_masked claim masks ⦃ b => b = true ↔ Masked masks.val claim ⦄ := by
  unfold overlay.is_masked overlay.is_masked_loop
  apply loop.spec_decr_nat (fun i : Usize => masks.val.length - i.val)
    (fun i : Usize => i.val ≤ masks.val.length ∧
      (Masked masks.val claim ↔ Masked (masks.val.drop i.val) claim))
  · intro i ⟨hi, hmem⟩
    unfold overlay.is_masked_loop.body
    dsimp only
    split_ifs with hlt
    · have hlt' : i.val < masks.val.length := by scalar_tac
      step as ⟨ m, hm ⟩
      rw [List.drop_eq_getElem_cons hlt', ← hm] at hmem
      step as ⟨ b, hb ⟩
      split_ifs with h
      · simp only [WP.spec_ok, true_iff]
        exact hmem.mpr ⟨m, List.mem_cons_self, hb.mp h⟩
      · step as ⟨ i2, hi2 ⟩
        refine ⟨by scalar_tac, ?_, by scalar_tac⟩
        rw [hmem, hi2]
        constructor
        · rintro ⟨x, hx, hc⟩
          rcases List.mem_cons.mp hx with rfl | hx
          · exact absurd (hb.mpr hc) h
          · exact ⟨x, hx, hc⟩
        · rintro ⟨x, hx, hc⟩
          exact ⟨x, List.mem_cons_of_mem _ hx, hc⟩
    · simp only [WP.spec_ok, Bool.false_eq_true, false_iff]
      rw [hmem, List.drop_eq_nil_of_le (by scalar_tac)]
      rintro ⟨x, hx, _⟩
      exact List.not_mem_nil hx
  · exact ⟨Nat.zero_le _, by simp⟩

@[step]
theorem clone_claim_spec (c : overlay.OverlayClaim) :
    overlay.clone_claim c ⦃ r => r = c ⦄ := by
  unfold overlay.clone_claim
  step as ⟨ v, hv ⟩
  step as ⟨ v1, hv1 ⟩
  step as ⟨ ek, hek ⟩
  cases c
  have hv' : v = _ := vec_eq_of_val_eq (by simpa using hv)
  have hv1' : v1 = _ := vec_eq_of_val_eq (by simpa using hv1)
  subst hv'; subst hv1'; subst hek
  rfl

theorem unmask_spec (claims : Slice overlay.OverlayClaim) (masks : Slice overlay.Mask) :
    overlay.unmask claims masks ⦃ r => r.val = survivors claims.val masks.val ⦄ := by
  unfold overlay.unmask overlay.unmask_loop
  apply loop.spec_decr_nat
    (fun (p : alloc.vec.Vec overlay.OverlayClaim × Usize) => claims.val.length - p.2.val)
    (fun (p : alloc.vec.Vec overlay.OverlayClaim × Usize) => p.2.val ≤ claims.val.length ∧
      p.1.val = survivors (claims.val.take p.2.val) masks.val)
  · rintro ⟨out, i⟩ ⟨hi, hout⟩
    dsimp only at hi hout
    unfold overlay.unmask_loop.body
    dsimp only
    split_ifs with hlt
    · have hlt' : i.val < claims.val.length := by scalar_tac
      step as ⟨ c, hc ⟩
      step as ⟨ b, hb ⟩
      have hnext : survivors (claims.val.take (i.val + 1)) masks.val =
          out.val ++ survivors [c] masks.val := by
        rw [List.take_succ_eq_append_getElem hlt', ← hc, hout]
        simp [survivors, List.filter_append]
      split_ifs with h
      · have hm := hb.mp h
        step as ⟨ i2, hi2 ⟩
        refine ⟨by scalar_tac, ?_, by scalar_tac⟩
        rw [hi2, hnext]
        simp [survivors, hm]
      · have hm : ¬ Masked masks.val c := fun hm => h (hb.mpr hm)
        have hpush : out.val.length < Usize.max := by
          have h1 : out.val.length ≤ (claims.val.take i.val).length := by
            rw [hout]; exact List.length_filter_le _ _
          rw [List.length_take] at h1
          scalar_tac
        step as ⟨ c1, hc1 ⟩
        step as ⟨ out1, hout1 ⟩
        step as ⟨ i2, hi2 ⟩
        refine ⟨by scalar_tac, ?_, by scalar_tac⟩
        rw [hi2, hnext, hout1, hc1]
        simp [survivors, hm]
    · simp only [WP.spec_ok]
      rw [hout, List.take_of_length_le (by scalar_tac)]
  · exact ⟨Nat.zero_le _, by simp [survivors]⟩

/-- `resolve_layers` is `resolve_overlay` on what the masks leave: accepted
    exactly when that is, with its fold. -/
theorem resolve_layers_spec (claims : Slice overlay.OverlayClaim) (masks : Slice overlay.Mask) :
    overlay.resolve_layers claims masks ⦃ r =>
      (∃ out, r = .Ok out ∧ out.val = folded (survivors claims.val masks.val) ∧
        ValidOverlay (survivors claims.val masks.val)) ∨
      (∃ err, r = .Err err ∧ ¬ ValidOverlay (survivors claims.val masks.val)) ⦄ := by
  unfold overlay.resolve_layers
  step with unmask_spec as ⟨ v, hv ⟩
  have h := resolve_overlay_sorted_spec (alloc.vec.Vec.deref v)
  rw [deref_val, hv] at h
  exact h

/-- What some layers do to those before them: the claims they make and the
    masks they carry. -/
structure Patch where
  claims : List overlay.OverlayClaim
  masks : List overlay.Mask

/-- `p`, then `q`. -/
noncomputable def Patch.then (p q : Patch) : Patch :=
  ⟨survivors p.claims q.masks ++ q.claims, p.masks ++ q.masks⟩

/-- No mask of `p` reaches a claim of `q`: `q` comes at or after `p`. -/
def Patch.Spares (p q : Patch) : Prop := ∀ c ∈ q.claims, ¬ Masked p.masks c

theorem survivors_append (a b : List overlay.OverlayClaim) (masks : List overlay.Mask) :
    survivors (a ++ b) masks = survivors a masks ++ survivors b masks := by
  simp [survivors, List.filter_append]

theorem survivors_masks_append (a : List overlay.OverlayClaim) (m n : List overlay.Mask) :
    survivors a (m ++ n) = survivors (survivors a m) n := by
  unfold survivors
  rw [List.filter_filter]
  apply List.filter_congr
  intro c _
  have : Masked (m ++ n) c ↔ Masked m c ∨ Masked n c := by
    unfold Masked
    constructor
    · rintro ⟨x, hx, hc⟩
      rcases List.mem_append.mp hx with hx | hx
      · exact .inl ⟨x, hx, hc⟩
      · exact .inr ⟨x, hx, hc⟩
    · rintro (⟨x, hx, hc⟩ | ⟨x, hx, hc⟩)
      · exact ⟨x, List.mem_append_left _ hx, hc⟩
      · exact ⟨x, List.mem_append_right _ hx, hc⟩
  by_cases h1 : Masked m c <;> by_cases h2 : Masked n c <;> simp [this, h1, h2]

theorem survivors_spared {a : List overlay.OverlayClaim} {m : List overlay.Mask}
    (h : ∀ c ∈ a, ¬ Masked m c) : survivors a m = a := by
  unfold survivors
  rw [List.filter_eq_self]
  intro c hc; simpa using h c hc

/-- Layers associate, and the shipped `unmask` over all of them at once is
    either way of folding them. -/
theorem overlay_monoid_assoc (p q r : Patch) :
    (p.then q).then r = p.then (q.then r) ∧
    ∀ (claims : Slice overlay.OverlayClaim) (masks : Slice overlay.Mask),
      claims.val = p.claims ++ q.claims ++ r.claims → masks.val = p.masks ++ q.masks ++ r.masks →
      p.Spares p → p.Spares q → p.Spares r → q.Spares q → q.Spares r → r.Spares r →
      overlay.unmask claims masks ⦃ s => s.val = (p.then (q.then r)).claims ⦄ := by
  have hassoc : (p.then q).then r = p.then (q.then r) := by
    unfold Patch.then
    simp only [survivors_append, survivors_masks_append, List.append_assoc]
  refine ⟨hassoc, ?_⟩
  intro claims masks hc hm pp pq pr qq qr rr
  refine WP.spec_mono (unmask_spec claims masks) ?_
  intro s hs
  rw [hs, hc, hm]
  unfold Patch.then
  simp only [survivors_append, survivors_masks_append, List.append_assoc]
  rw [survivors_spared pp, survivors_spared pq, survivors_spared pr, survivors_spared qq,
    survivors_spared qr, survivors_spared rr]

/-- A layer that claims and masks nothing changes nothing, on either side;
    without masks `unmask` keeps every claim. -/
theorem overlay_monoid_id (p : Patch) :
    p.then ⟨[], []⟩ = p ∧ Patch.then ⟨[], []⟩ p = p ∧
    ∀ (claims : Slice overlay.OverlayClaim) (masks : Slice overlay.Mask), masks.val = [] →
      overlay.unmask claims masks ⦃ s => s.val = claims.val ⦄ := by
  have hnil : ∀ a : List overlay.OverlayClaim, survivors a [] = a := fun a =>
    survivors_spared (fun c _ => by rintro ⟨x, hx, _⟩; exact List.not_mem_nil hx)
  refine ⟨?_, ?_, ?_⟩
  · unfold Patch.then; simp [hnil]
  · unfold Patch.then; simp [survivors]
  · intro claims masks hm
    refine WP.spec_mono (unmask_spec claims masks) ?_
    intro s hs
    rw [hs, hm, hnil]

/-- What is resolved at or below a mask comes from its layer or a later one. -/
theorem overlay_mask_clears_prior (claims : Slice overlay.OverlayClaim)
    (masks : Slice overlay.Mask) (m : overlay.Mask) (hm : m ∈ masks.val) :
    overlay.resolve_layers claims masks ⦃ r => ∀ out, r = .Ok out → ∀ w ∈ out.val,
      (m.case_key.val = w.case_key.val ∨ StrictPrefix m.case_key.val w.case_key.val) →
      m.layer.val ≤ w.layer.val ⦄ := by
  refine WP.spec_mono (resolve_layers_spec claims masks) ?_
  rintro r (⟨out0, rfl, hfold, _⟩ | ⟨err, rfl, _⟩) out hok w hw hat
  · cases hok
    rw [hfold] at hw
    obtain ⟨⟨c, hc, rfl⟩, _⟩ := (latest_folded _).2.1 w hw
    obtain ⟨_, hnm⟩ := mem_survivors.mp hc
    by_contra hlt
    exact hnm ⟨m, hm, by simpa [claimToEntry] using hlt, hat⟩
  · cases hok

/-- A claim that no later mask covers stands, whatever earlier layers
    masked: its key is resolved, from its layer or a later one. -/
theorem overlay_reput_after_mask (claims : Slice overlay.OverlayClaim)
    (masks : Slice overlay.Mask) (c : overlay.OverlayClaim) (hc : c ∈ claims.val)
    (hlast : ∀ m ∈ masks.val, m.case_key.val = c.case_key.val ∨
      StrictPrefix m.case_key.val c.case_key.val → m.layer.val ≤ c.layer.val) :
    overlay.resolve_layers claims masks ⦃ r => ∀ out, r = .Ok out →
      ∃ w ∈ out.val, w.case_key.val = c.case_key.val ∧ c.layer.val ≤ w.layer.val ⦄ := by
  refine WP.spec_mono (resolve_layers_spec claims masks) ?_
  rintro r (⟨out0, rfl, hfold, _⟩ | ⟨err, rfl, _⟩) out hok
  · cases hok
    have hs : c ∈ survivors claims.val masks.val := by
      refine mem_survivors.mpr ⟨hc, ?_⟩
      rintro ⟨m, hm, hlt, hat⟩
      have := hlast m hm hat
      omega
    obtain ⟨w, hw, hk⟩ := (latest_folded (survivors claims.val masks.val)).2.2 c hs
    refine ⟨w, hfold ▸ hw, hk, ?_⟩
    exact ((latest_folded _).2.1 w hw).2 c hs hk.symm
  · cases hok

end Gripsack.Kernel.Overlay
