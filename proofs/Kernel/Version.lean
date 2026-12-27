import Extracted.GripsackKernel.Version
import Kernel.Ids
import Kernel.Scan

/-!
# Version choice (docs/spec/lock.md)

Theorems over the Aeneas translation of `gripsack_kernel::version`.

* `choose_greatest` (`LOCK-4`): the chosen tag is a version, is not a
  pre-release and starts with the wanted parts; no such tag has greater
  parts, and every such tag before it has smaller ones, so of equal versions
  the first is chosen. No tag is chosen exactly when none is eligible.
* `admits_iff_le` (`LOCK-11`): `admits target needs` is true exactly when
  `needs` is not greater than `target`.

Parts are compared as lists of natural numbers in their lexicographic order,
Lean's own order on lists: `[2, 9] < [2, 28]`, and a list is less than every
list it starts. `gt` is `greater` as a list function; `gt_iff_lt` shows it is
that order.
-/

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Kernel.Version

/-- The parts of a version as numbers. -/
def nums (l : List U64) : List Nat := l.map (·.val)

/-- `greater` as a list function. -/
def gt : List Nat → List Nat → Bool
  | [], _ => false
  | _ :: _, [] => true
  | x :: xs, y :: ys => if x = y then gt xs ys else decide (y < x)

/-- `gt a b` is the lexicographic order of lists of numbers: `b < a`. -/
theorem gt_iff_lt (a b : List Nat) : gt a b = true ↔ b < a := by
  induction a generalizing b with
  | nil => simp [gt]
  | cons x xs ih =>
    cases b with
    | nil => simp [gt]
    | cons y ys =>
      simp only [gt, List.cons_lt_cons_iff]
      split_ifs with h
      · subst h
        simp [ih]
      · simp only [decide_eq_true_eq]
        constructor
        · exact Or.inl
        · rintro (hlt | ⟨heq, _⟩)
          · exact hlt
          · exact absurd heq.symm h

theorem nums_drop_cons {l : List U64} {i : Nat} (h : i < l.length) :
    nums (l.drop i) = l[i].val :: nums (l.drop (i + 1)) := by
  rw [List.drop_eq_getElem_cons h]
  rfl

theorem gt_cons_nil (x : Nat) (xs : List Nat) : gt (x :: xs) [] = true := rfl

theorem gt_nil (b : List Nat) : gt [] b = false := rfl

theorem gt_cons_cons (x y : Nat) (xs ys : List Nat) :
    gt (x :: xs) (y :: ys) = if x = y then gt xs ys else decide (y < x) := rfl

/-! ## `greater` -/

theorem greater_loop_spec (a b : Slice U64) (i : Usize) (hi : i.val ≤ a.val.length)
    (hinv : gt (nums (a.val.drop i.val)) (nums (b.val.drop i.val)) = gt (nums a.val) (nums b.val)) :
    version.greater_loop a b i ⦃ r => r = gt (nums a.val) (nums b.val) ⦄ := by
  unfold version.greater_loop
  apply loop.spec_decr_nat (fun i : Usize => a.val.length - i.val)
    (fun i : Usize => i.val ≤ a.val.length ∧
      gt (nums (a.val.drop i.val)) (nums (b.val.drop i.val)) = gt (nums a.val) (nums b.val))
  · intro i ⟨hi, hinv⟩
    unfold version.greater_loop.body
    try dsimp only
    split_ifs with hlt hge
    · have hlt' : i.val < a.val.length := by scalar_tac
      have hb : b.val.drop i.val = [] := List.drop_eq_nil_of_le (by scalar_tac)
      simp only [WP.spec_ok]
      rw [← hinv, nums_drop_cons hlt', hb]
      rfl
    · have hlt' : i.val < a.val.length := by scalar_tac
      have hltb : i.val < b.val.length := by scalar_tac
      step as ⟨ x, hx ⟩
      step as ⟨ y, hy ⟩
      have hdrop : gt (nums (a.val.drop i.val)) (nums (b.val.drop i.val)) =
          if x.val = y.val then gt (nums (a.val.drop (i.val + 1))) (nums (b.val.drop (i.val + 1)))
          else decide (y.val < x.val) := by
        rw [nums_drop_cons hlt', nums_drop_cons hltb, ← hx, ← hy, gt_cons_cons]
      split_ifs with hne
      · simp only [WP.spec_ok]
        rw [bne_iff_ne] at hne
        have hval : x.val ≠ y.val := fun h => hne (by scalar_tac)
        rw [← hinv, hdrop]
        simp [hval]
      · rw [bne_iff_ne, not_not] at hne
        apply WP.spec_bind (Usize.add_spec (by scalar_tac))
        intro i' hi'
        have hi'' : i'.val = i.val + 1 := by scalar_tac
        simp only [WP.spec_ok]
        refine ⟨by scalar_tac, ?_, by scalar_tac⟩
        rw [hi'', ← hinv, hdrop]
        simp [hne]
    · have ha : a.val.drop i.val = [] := List.drop_eq_nil_of_le (by scalar_tac)
      simp only [WP.spec_ok]
      rw [← hinv, ha]
      rfl
  · exact ⟨hi, hinv⟩

/-- `greater a b` says whether `b` is less than `a`, the parts compared as
numbers from the left. -/
@[step]
theorem greater_spec (a b : Slice U64) :
    version.greater a b ⦃ r => r = true ↔ nums b.val < nums a.val ⦄ := by
  unfold version.greater
  apply WP.spec_mono (greater_loop_spec a b 0#usize (by simp) (by simp))
  intro r hr
  rw [hr, gt_iff_lt]

/-! ## `starts` -/

theorem starts_loop_spec (parts wanted : Slice U64) (i : Usize)
    (hlen : wanted.val.length ≤ parts.val.length) (hi : i.val ≤ wanted.val.length)
    (hsame : ∀ j, j < i.val → parts.val[j]? = wanted.val[j]?) :
    version.starts_loop parts wanted i ⦃ r => r = true ↔ wanted.val <+: parts.val ⦄ := by
  unfold version.starts_loop
  apply loop.spec_decr_nat (fun i : Usize => wanted.val.length - i.val)
    (fun i : Usize => i.val ≤ wanted.val.length ∧
      ∀ j, j < i.val → parts.val[j]? = wanted.val[j]?)
  · intro i ⟨hi, hsame⟩
    unfold version.starts_loop.body
    try dsimp only
    split_ifs with hlt
    · have hlt' : i.val < wanted.val.length := by scalar_tac
      step as ⟨ x, hx ⟩
      step as ⟨ y, hy ⟩
      split_ifs with hne
      · simp only [WP.spec_ok, Bool.false_eq_true, false_iff]
        intro hpre
        rw [bne_iff_ne] at hne
        apply hne
        rw [hx, hy]
        exact (List.IsPrefix.getElem hpre hlt').symm
      · rw [bne_iff_ne, not_not] at hne
        apply WP.spec_bind (Usize.add_spec (by scalar_tac))
        intro i' hi'
        simp only [WP.spec_ok]
        and_intros
        all_goals try scalar_tac
        intro j hj
        by_cases hji : j < i.val
        · exact hsame j hji
        · have : j = i.val := by scalar_tac
          subst this
          rw [List.getElem?_eq_getElem (by scalar_tac), List.getElem?_eq_getElem (by scalar_tac),
            ← hx, ← hy, hne]
    · simp only [WP.spec_ok, true_iff]
      have h : i.val = wanted.val.length := by scalar_tac
      rw [List.prefix_iff_eq_take]
      apply List.ext_getElem?
      intro j
      by_cases hj : j < wanted.val.length
      · rw [List.getElem?_take_of_lt hj]
        exact (hsame j (by omega)).symm
      · rw [List.getElem?_eq_none (by omega), List.getElem?_eq_none (by simp; omega)]
  · exact ⟨hi, hsame⟩

/-- `starts` says whether the parts start with the wanted ones. -/
@[step]
theorem starts_spec (parts wanted : Slice U64) :
    version.starts parts wanted ⦃ r => r = true ↔ wanted.val <+: parts.val ⦄ := by
  unfold version.starts
  dsimp only
  split_ifs with hshort
  · simp only [WP.spec_ok, Bool.false_eq_true, false_iff]
    intro hpre
    have := hpre.length_le
    scalar_tac
  · apply starts_loop_spec
    · scalar_tac
    · simp
    · intro j hj; simp at hj

/-! ## `choose` -/

/-- A tag the requirement admits: a version, not a pre-release, whose parts
start with the wanted ones. -/
def Eligible (wanted : List U64) (t : version.Tag) : Prop :=
  t.prerelease = false ∧ t.parts.val ≠ [] ∧ wanted <+: t.parts.val

@[step]
theorem eligible_spec (t : version.Tag) (wanted : Slice U64) :
    version.eligible t wanted ⦃ r => r = true ↔ Eligible wanted.val t ⦄ := by
  unfold version.eligible Eligible
  split_ifs with hpre
  · simp [hpre]
  · simp only [alloc.vec.Vec.is_empty, Std.bind_ok]
    split_ifs with hempty
    · simp only [WP.spec_ok, Bool.false_eq_true, false_iff]
      rintro ⟨_, hne, _⟩
      exact hne (by simpa using hempty)
    · apply WP.spec_mono (starts_spec (alloc.vec.Vec.deref t.parts) wanted)
      intro r hr
      simp only [alloc.vec.Vec.deref, Slice.from_val] at hr
      rw [hr]
      constructor
      · intro h
        exact ⟨by simpa using hpre, by simpa using hempty, h⟩
      · exact fun h => h.2.2

/-- `o` is the choice among the first `n` tags: an eligible tag that no
eligible tag exceeds and that exceeds every eligible tag before it, or none
when none is eligible. -/
def Chosen (tags : List version.Tag) (wanted : List U64) (n : Nat) (o : Option Usize) : Prop :=
  match o with
  | none => ∀ j q, j < n → tags[j]? = some q → ¬ Eligible wanted q
  | some k => k.val < n ∧ ∃ t, tags[k.val]? = some t ∧ Eligible wanted t ∧
      (∀ j q, j < n → tags[j]? = some q → Eligible wanted q →
        nums q.parts.val ≤ nums t.parts.val) ∧
      (∀ j q, j < k.val → tags[j]? = some q → Eligible wanted q →
        nums q.parts.val < nums t.parts.val)

/-- One more tag keeps `Chosen`. -/
theorem better_spec (tags : Slice version.Tag) (wanted : Slice U64) (chosen : Option Usize)
    (i : Usize) (hi : i.val < tags.val.length) (h : Chosen tags.val wanted.val i.val chosen) :
    version.better tags wanted chosen i ⦃ r => Chosen tags.val wanted.val (i.val + 1) r ⦄ := by
  unfold version.better
  step as ⟨ c, hc ⟩
  have hci : tags.val[i.val]? = some c := by rw [List.getElem?_eq_getElem hi, hc]
  step as ⟨ b, hb ⟩
  -- the tags before `i`, then tag `i`
  have upto : ∀ {j : Nat} {q : version.Tag}, j < i.val + 1 → tags.val[j]? = some q →
      j < i.val ∨ q = c := by
    intro j q hj hq
    by_cases hji : j < i.val
    · exact Or.inl hji
    · have : j = i.val := by omega
      subst this
      rw [hci] at hq
      exact Or.inr (Option.some.inj hq).symm
  split_ifs with helig
  · have hce : Eligible wanted.val c := hb.mp helig
    cases chosen with
    | none =>
      simp only [WP.spec_ok]
      refine ⟨by omega, c, hci, hce, ?_, ?_⟩
      · intro j q hj hq hqe
        rcases upto hj hq with hlt | rfl
        · exact absurd hqe (h j q hlt hq)
        · exact le_refl _
      · intro j q hj hq hqe
        exact absurd hqe (h j q hj hq)
    | some held =>
      obtain ⟨hheld, t, ht, hte, hmax, hfirst⟩ := h
      have hheld' : held.val < tags.val.length := by omega
      simp only
      step as ⟨ t1, ht1 ⟩
      have : t1 = t := by
        rw [List.getElem?_eq_getElem hheld'] at ht
        rw [ht1]
        exact Option.some.inj ht
      subst this
      step as ⟨ g, hg ⟩
      simp only [alloc.vec.Vec.deref, Slice.from_val] at hg
      split_ifs with hgreater
      · have hlt : nums t1.parts.val < nums c.parts.val := hg.mp hgreater
        simp only [WP.spec_ok]
        refine ⟨by omega, c, hci, hce, ?_, ?_⟩
        · intro j q hj hq hqe
          rcases upto hj hq with hlt' | rfl
          · exact le_trans (hmax j q hlt' hq hqe) (le_of_lt hlt)
          · exact le_refl _
        · intro j q hj hq hqe
          exact lt_of_le_of_lt (hmax j q hj hq hqe) hlt
      · have hle : nums c.parts.val ≤ nums t1.parts.val :=
          not_lt.mp (fun hlt => hgreater (hg.mpr hlt))
        simp only [WP.spec_ok]
        refine ⟨by omega, t1, ht, hte, ?_, hfirst⟩
        intro j q hj hq hqe
        rcases upto hj hq with hlt' | rfl
        · exact hmax j q hlt' hq hqe
        · exact hle
  · have hce : ¬ Eligible wanted.val c := fun he => helig (hb.mpr he)
    simp only [WP.spec_ok]
    cases chosen with
    | none =>
      intro j q hj hq
      rcases upto hj hq with hlt | rfl
      · exact h j q hlt hq
      · exact hce
    | some held =>
      obtain ⟨hheld, t, ht, hte, hmax, hfirst⟩ := h
      refine ⟨by omega, t, ht, hte, ?_, hfirst⟩
      intro j q hj hq hqe
      rcases upto hj hq with hlt | rfl
      · exact hmax j q hlt hq hqe
      · exact absurd hqe hce

theorem choose_loop_spec (tags : Slice version.Tag) (wanted : Slice U64) (chosen : Option Usize)
    (i : Usize) (hi : i.val ≤ tags.val.length) (h : Chosen tags.val wanted.val i.val chosen) :
    version.choose_loop tags wanted chosen i ⦃ r =>
      Chosen tags.val wanted.val tags.val.length r ⦄ := by
  unfold version.choose_loop
  apply loop.spec_decr_nat
    (fun s : Option Usize × Usize => tags.val.length - s.2.val)
    (fun s => s.2.val ≤ tags.val.length ∧ Chosen tags.val wanted.val s.2.val s.1)
  · rintro ⟨chosen, i⟩ ⟨hi, h⟩
    dsimp only at hi h
    unfold version.choose_loop.body
    try dsimp only
    split_ifs with hlt
    · have hlt' : i.val < tags.val.length := by scalar_tac
      apply WP.spec_bind (better_spec tags wanted chosen i hlt' h)
      intro chosen' h'
      apply WP.spec_bind (Usize.add_spec (by scalar_tac))
      intro i' hi'
      have hi'' : i'.val = i.val + 1 := by scalar_tac
      simp only [WP.spec_ok]
      exact ⟨⟨by scalar_tac, hi'' ▸ h'⟩, by scalar_tac⟩
    · simp only [WP.spec_ok]
      have : i.val = tags.val.length := by scalar_tac
      exact this ▸ h
  · exact ⟨hi, h⟩

/-- `LOCK-4`: `choose` returns a tag that is a version, is not a pre-release
and starts with `wanted`; no such tag has greater parts, and every such tag
before it has smaller parts, so equal versions resolve to the earlier
position. It returns none only when no tag is eligible. -/
theorem choose_greatest (tags : Slice version.Tag) (wanted : Slice U64) :
    version.choose tags wanted ⦃ o =>
      match o with
      | none => ∀ q ∈ tags.val, ¬ Eligible wanted.val q
      | some k => ∃ t, tags.val[k.val]? = some t ∧ Eligible wanted.val t ∧
          (∀ q ∈ tags.val, Eligible wanted.val q → nums q.parts.val ≤ nums t.parts.val) ∧
          (∀ j q, j < k.val → tags.val[j]? = some q → Eligible wanted.val q →
            nums q.parts.val < nums t.parts.val) ⦄ := by
  unfold version.choose
  apply WP.spec_mono (choose_loop_spec tags wanted none 0#usize (by simp) (by simp [Chosen]))
  intro o ho
  cases o with
  | none =>
    intro q hq
    obtain ⟨j, hj, hjq⟩ := List.getElem_of_mem hq
    exact ho j q hj (by rw [List.getElem?_eq_getElem hj, hjq])
  | some k =>
    obtain ⟨_, t, ht, hte, hmax, hfirst⟩ := ho
    refine ⟨t, ht, hte, ?_, hfirst⟩
    intro q hq hqe
    obtain ⟨j, hj, hjq⟩ := List.getElem_of_mem hq
    exact hmax j q hj (by rw [List.getElem?_eq_getElem hj, hjq]) hqe

/-! ## `admits` -/

/-- `LOCK-11`: `admits target needs` is true exactly when `needs` is not
greater than `target`, the parts compared as numbers from the left: `2.9` is
admitted by `2.28`, and `2.34` is not. -/
theorem admits_iff_le (target needs : Slice U64) :
    version.admits target needs ⦃ r => r = true ↔ nums needs.val ≤ nums target.val ⦄ := by
  unfold version.admits
  step as ⟨ b, hb ⟩
  simp only [decide_eq_true_eq]
  rw [← not_lt]
  exact not_congr (by simpa using hb)

/-- `LOCK-19` (#632): what a tool is locked for under the least glibc stated
for it is admitted under every glibc at or above that one. So a lock checked
against the least of the environments that contain a tool runs, as far as
glibc goes, on every one of them. -/
theorem admits_under_least (least target needs : Slice U64)
    (hle : nums least.val ≤ nums target.val)
    (h : version.admits least needs = ok true) :
    version.admits target needs = ok true := by
  obtain ⟨r, hr, hp⟩ := spec_exists_ok (admits_iff_le least needs)
  rw [h] at hr
  have hrt : r = true := by simpa using hr.symm
  subst hrt
  obtain ⟨r', hr', hp'⟩ := spec_exists_ok (admits_iff_le target needs)
  rw [hr', hp'.mpr (le_trans (hp.mp rfl) hle)]

/-- `LOCK-19`, over a set: under the least of the stated glibcs, under all. -/
theorem admits_least_all (least needs : Slice U64) (stated : List (Slice U64))
    (hleast : ∀ s ∈ stated, nums least.val ≤ nums s.val)
    (h : version.admits least needs = ok true) :
    ∀ s ∈ stated, version.admits s needs = ok true :=
  fun s hs => admits_under_least least s needs (hleast s hs) h

end Gripsack.Kernel.Version
