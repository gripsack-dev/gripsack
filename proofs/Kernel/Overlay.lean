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

end Gripsack.Kernel.Overlay
