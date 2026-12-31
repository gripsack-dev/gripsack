import Extracted.GripsackKernel.Crossing
import Extracted.GripsackKernel.Crossing.Types
import Kernel.Deploy

/-!
# Paths above and below each other (docs/spec/deploy.md)

Theorems over the Aeneas translation of `gripsack_kernel::crossing`.
-/

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Kernel.Crossing

open Gripsack.Kernel.Deploy

/-- ASCII case-fold on a byte value (`A..=Z` → `a..=z`). -/
def foldAscii (b : Std.U8) : Nat :=
  if 65 ≤ b.val ∧ b.val ≤ 90 then b.val + 32 else b.val

/-- `root` is a non-empty strict slash-bounded ancestor of `child`, ASCII case ignored. -/
def StrictAncestor (root child : List Std.U8) : Prop :=
  root ≠ [] ∧
  ∃ h : root.length < child.length,
    child[root.length].val = 47 ∧
    ∀ (i : Nat) (hi : i < root.length),
      foldAscii root[i] = foldAscii (child[i]'(Nat.lt_trans hi h))

@[step]
theorem fold_ascii_spec (b : Std.U8) :
    crossing.fold_ascii b ⦃ r => r.val = foldAscii b ⦄ := by
  unfold crossing.fold_ascii foldAscii
  by_cases h1 : b >= 65#u8
  · simp only [h1, ↓reduceIte]
    by_cases h2 : b <= 90#u8
    · simp only [h2, ↓reduceIte]
      have hb1 : 65 ≤ b.val := by scalar_tac
      have hb2 : b.val ≤ 90 := by scalar_tac
      step as ⟨ r, hr ⟩
      simp only [hb1, hb2, and_self, ↓reduceIte]
      scalar_tac
    · simp only [h2, ↓reduceIte, WP.spec_ok]
      have hb2 : ¬ (b.val ≤ 90) := by scalar_tac
      simp [hb2]
  · simp only [h1, ↓reduceIte, WP.spec_ok]
    have hb1 : ¬ (65 ≤ b.val) := by scalar_tac
    simp [hb1]

theorem is_strict_ancestor_loop_spec (root child : Slice Std.U8)
    (hlen : root.val.length < child.val.length) :
    crossing.is_strict_ancestor_loop root child 0#usize ⦃ r =>
      r = true ↔ ∀ (i : Nat) (hi : i < root.val.length),
        foldAscii root.val[i] = foldAscii (child.val[i]'(Nat.lt_trans hi hlen)) ⦄ := by
  unfold crossing.is_strict_ancestor_loop
  apply loop.spec_decr_nat (fun i : Usize => root.val.length - i.val)
    (fun i : Usize => i.val ≤ root.val.length ∧
      ∀ (j : Nat) (hj : j < root.val.length), j < i.val →
        foldAscii root.val[j] = foldAscii (child.val[j]'(Nat.lt_trans hj hlen)))
  · intro i ⟨hi, hprefix⟩
    unfold crossing.is_strict_ancestor_loop.body
    dsimp only
    by_cases hlt : i < root.len
    · simp only [hlt, ↓reduceIte]
      have hlt' : i.val < root.val.length := by scalar_tac
      have hltc : i.val < child.val.length := Nat.lt_trans hlt' hlen
      step as ⟨ b1, hb1 ⟩
      step as ⟨ f1, hf1 ⟩
      step as ⟨ b2, hb2 ⟩
      step as ⟨ f2, hf2 ⟩
      by_cases hne : (f1 != f2) = true
      · simp only [hne, ↓reduceIte, WP.spec_ok, Bool.false_eq_true, false_iff]
        intro hall
        have heq := hall i.val hlt'
        rw [← hb1, ← hb2] at heq
        have hval : f1.val = f2.val := by rw [hf1, hf2, heq]
        have hf : f1 = f2 := by scalar_tac
        simp [hf] at hne
      · simp only [hne, Bool.false_eq_true, ↓reduceIte]
        have hf : f1 = f2 := by
          simp only [bne_iff_ne, ne_eq, not_not] at hne
          exact hne
        step as ⟨ i2, hi2 ⟩
        refine ⟨by scalar_tac, ?_, by scalar_tac⟩
        intro j hj hji
        by_cases hlt'' : j < i.val
        · exact hprefix j hj hlt''
        · have : j = i.val := by scalar_tac
          subst this
          rw [← hb1, ← hb2, ← hf1, ← hf2, hf]
    · simp only [hlt, ↓reduceIte, WP.spec_ok, true_iff]
      intro j hj
      exact hprefix j hj (by scalar_tac)
  · refine ⟨by simp, ?_⟩
    intro j _ hji
    simp at hji

@[step]
theorem is_strict_ancestor_spec (root child : Slice Std.U8) :
    crossing.is_strict_ancestor root child ⦃ r =>
      r = true ↔ StrictAncestor root.val child.val ⦄ := by
  unfold crossing.is_strict_ancestor StrictAncestor
  step as ⟨ emp, hemp ⟩
  by_cases h0 : emp = true
  · simp only [h0, ↓reduceIte, WP.spec_ok, Bool.false_eq_true, false_iff]
    have hnil : root.val = [] := List.eq_nil_of_length_eq_zero (hemp.mp h0)
    rintro ⟨hne, _⟩
    exact hne hnil
  · simp only [h0, Bool.false_eq_true, ↓reduceIte]
    have hne : root.val ≠ [] := by
      intro hnil
      exact h0 (hemp.mpr (by simp [hnil]))
    by_cases hge : root.len >= child.len
    · simp only [hge, ↓reduceIte, WP.spec_ok, Bool.false_eq_true, false_iff]
      rintro ⟨_, hlt, _⟩
      scalar_tac
    · simp only [hge, ↓reduceIte]
      have hlen : root.val.length < child.val.length := by scalar_tac
      step as ⟨ sep, hsep ⟩
      by_cases hne47 : (sep != 47#u8) = true
      · simp only [hne47, ↓reduceIte, WP.spec_ok, Bool.false_eq_true, false_iff]
        rintro ⟨_, _, h47, _⟩
        have hsepval : sep.val = 47 := by
          have : sep = child.val[root.val.length] := by simpa using hsep
          rw [this, h47]
        have : sep = 47#u8 := by scalar_tac
        simp [this] at hne47
      · simp only [hne47, Bool.false_eq_true, ↓reduceIte]
        have h47 : child.val[root.val.length].val = 47 := by
          have : sep = 47#u8 := by
            simp only [bne_iff_ne, ne_eq, not_not] at hne47
            exact hne47
          have hs : sep = child.val[root.val.length] := by simpa using hsep
          rw [← hs, this]
          rfl
        refine WP.spec_mono (is_strict_ancestor_loop_spec root child hlen) ?_
        intro r hr
        constructor
        · intro hrt
          exact ⟨hne, hlen, h47, hr.mp hrt⟩
        · rintro ⟨_, _, _, hall⟩
          exact hr.mpr hall

/-- claim: DEP-63: a directory is needed exactly while a path is below it. -/
theorem needed_spec (root : Slice Std.U8)
    (dests : Slice (alloc.vec.Vec Std.U8)) :
    crossing.needed root dests ⦃ r =>
      r = true ↔ ∃ d ∈ dests.val, StrictAncestor root.val d.val ⦄ := by
  unfold crossing.needed crossing.needed_loop
  apply loop.spec_decr_nat (fun j : Usize => dests.val.length - j.val)
    (fun j : Usize => j.val ≤ dests.val.length ∧
      ∀ (k : Nat) (hk : k < dests.val.length), k < j.val →
        ¬ StrictAncestor root.val dests.val[k].val)
  · intro j ⟨hj, hprev⟩
    unfold crossing.needed_loop.body
    dsimp only
    by_cases hlt : j < dests.len
    · simp only [hlt, ↓reduceIte]
      have hlt' : j.val < dests.val.length := by scalar_tac
      step as ⟨ d, hd ⟩
      step as ⟨ b, hb ⟩
      by_cases hbt : b = true
      · simp only [hbt, ↓reduceIte, WP.spec_ok, true_iff]
        refine ⟨d, ?_, ?_⟩
        · rw [hd]; exact List.getElem_mem hlt'
        · simpa [deref_val] using hb.mp hbt
      · simp only [hbt, Bool.false_eq_true, ↓reduceIte]
        step as ⟨ j1, hj1 ⟩
        refine ⟨by scalar_tac, ?_, by scalar_tac⟩
        intro k hk hkj
        by_cases hlt'' : k < j.val
        · exact hprev k hk hlt''
        · have : k = j.val := by scalar_tac
          subst this
          intro hsa
          have : b = true := hb.mpr (by simpa [deref_val, hd] using hsa)
          exact hbt this
    · simp only [hlt, ↓reduceIte, WP.spec_ok, Bool.false_eq_true, false_iff]
      rintro ⟨d, hmem, hsa⟩
      obtain ⟨k, hk, rfl⟩ := List.getElem_of_mem hmem
      exact hprev k hk (by scalar_tac) hsa
  · refine ⟨by simp, ?_⟩
    intro k _ hkj
    simp at hkj

/-- One of the two paths is above the other. Nothing is below a file or a
link, so both cannot be there. -/
def Cross (p q : List Std.U8) : Prop := StrictAncestor p q ∨ StrictAncestor q p

/-- claim: DEP-52: `crosses` names a path of the list that is above or below,
and none only when there is none. -/
theorem crosses_spec (path : Slice Std.U8) (dests : Slice (alloc.vec.Vec Std.U8)) :
    crossing.crosses path dests ⦃ r =>
      (r = none ↔ ∀ d ∈ dests.val, ¬ Cross path.val d.val) ∧
      (∀ j, r = some j → ∃ h : j.val < dests.val.length,
        Cross path.val (dests.val[j.val]).val) ⦄ := by
  unfold crossing.crosses crossing.crosses_loop
  apply loop.spec_decr_nat (fun j : Usize => dests.val.length - j.val)
    (fun j : Usize => j.val ≤ dests.val.length ∧
      ∀ (k : Nat) (hk : k < dests.val.length), k < j.val →
        ¬ Cross path.val dests.val[k].val)
  · intro j ⟨hj, hprev⟩
    unfold crossing.crosses_loop.body
    dsimp only
    by_cases hlt : j < dests.len
    · simp only [hlt, ↓reduceIte]
      have hlt' : j.val < dests.val.length := by scalar_tac
      step as ⟨ d, hd ⟩
      step as ⟨ b, hb ⟩
      have hfound : Cross path.val d.val →
          (((some j : Option Usize) = none ↔ ∀ d ∈ dests.val, ¬ Cross path.val d.val) ∧
          (∀ j', some j = some j' → ∃ h : j'.val < dests.val.length,
            Cross path.val (dests.val[j'.val]).val)) := by
        intro hc
        refine ⟨Iff.intro (fun h => nomatch h) (fun h => ?_), fun j' hj' => ?_⟩
        · exact absurd hc (h d (by rw [hd]; exact List.getElem_mem hlt'))
        · cases hj'
          exact ⟨hlt', by rw [← hd]; exact hc⟩
      by_cases hbt : b = true
      · simp only [hbt, ↓reduceIte, WP.spec_ok]
        exact hfound (Or.inl (by simpa [deref_val] using hb.mp hbt))
      · simp only [hbt, Bool.false_eq_true, ↓reduceIte]
        step as ⟨ b1, hb1 ⟩
        by_cases hbt1 : b1 = true
        · simp only [hbt1, ↓reduceIte, WP.spec_ok]
          exact hfound (Or.inr (by simpa [deref_val] using hb1.mp hbt1))
        · simp only [hbt1, Bool.false_eq_true, ↓reduceIte]
          step as ⟨ j1, hj1 ⟩
          refine ⟨by scalar_tac, ?_, by scalar_tac⟩
          intro k hk hkj
          by_cases hlt'' : k < j.val
          · exact hprev k hk hlt''
          · have : k = j.val := by scalar_tac
            subst this
            rintro (hsa | hsa)
            · exact hbt (hb.mpr (by simpa [deref_val, hd] using hsa))
            · exact hbt1 (hb1.mpr (by simpa [deref_val, hd] using hsa))
    · simp only [hlt, ↓reduceIte, WP.spec_ok]
      refine ⟨Iff.intro (fun _ d hmem => ?_) (fun _ => by trivial), fun j' hj' => by cases hj'⟩
      obtain ⟨k, hk, rfl⟩ := List.getElem_of_mem hmem
      exact hprev k hk (by scalar_tac)
  · refine ⟨by simp, ?_⟩
    intro k _ hkj
    simp at hkj

/-- Converge leaves nothing at a path that only `f` has: it removes its own
object, or nothing is there. A block leaves the file it was in. -/
def Empties (f : deploy.Entry) (l : deploy.Live) : Prop :=
  f.mode ≠ .Block ∧ (deploy.decide (some f) none l = ok .Remove ∨
    (deploy.decide (some f) none l = ok .Nothing ∧ l = .Absent))

/-- The path gives its origin back. -/
def Returns (f : deploy.Entry) (l : deploy.Live) : Prop :=
  f.mode ≠ .Block ∧ ∃ k, deploy.decide (some f) none l = ok (.Restore k)

set_option maxHeartbeats 400000 in
/-- claim: DEP-52: a leaving path is clear exactly when converge leaves
nothing there, its origin gives way only with consent, and what the user has
there moves aside only with the directory they gave. -/
theorem clears_spec (f : deploy.Entry) (l : deploy.Live) (spelled consented below : Bool) :
    crossing.clears f l spelled consented below ⦃ r =>
      (r = .Clear ↔ spelled = true ∧ Empties f l) ∧
      (r = .Release ↔ spelled = true ∧ consented = true ∧ Returns f l) ∧
      (r = .Aside ↔ spelled = true ∧ consented = true ∧ below = true ∧
        ¬ Empties f l ∧ ¬ Returns f l) ⦄ := by
  obtain ⟨a, ha, -⟩ := Kernel.spec_exists_ok (decide_writes_only (some f) none l)
  unfold crossing.clears Empties Returns
  rw [ha]
  cases spelled
  · simp
  · cases hm : f.mode <;> cases a <;> simp only [] <;>
      cases consented <;> cases below <;> cases l <;> simp_all

/-- `DEP-52`: with its origin in a record, a released path is empty after
converge, whether it held Gripsack's object or nothing. -/
theorem released_empties (f : deploy.Entry) (l : deploy.Live) (h : Returns f l) :
    Empties { f with origin := none } l := by
  obtain ⟨hm, k, hk⟩ := h
  have hw := decide_writes_only (some f) none l
  rw [hk, WP.spec_ok] at hw
  obtain ⟨_, _, hlive⟩ := hw.2.2.2 k rfl
  have hw' := Kernel.spec_exists_ok (decide_writes_only (some { f with origin := none }) none l)
  refine ⟨hm, ?_⟩
  rcases hlive with rfl | hown
  · right
    refine ⟨?_, rfl⟩
    unfold deploy.decide deploy.own
    simp
  · left
    have hown' : Own (some { f with origin := none }) l := by
      cases l <;> simp_all [Own, Is]
    have : deploy.decide (some { f with origin := none }) none l ⦃ a => a = .Remove ⦄ := by
      unfold deploy.decide
      simp only
      step*
      all_goals simp_all
    obtain ⟨a, ha, rfl⟩ := Kernel.spec_exists_ok this
    exact ha

/-- `DEP-52`: the two phases never meet. Each destination of `from` that is
let through is empty before the first one of `to` is entered
(`worklist_removes_first`), or crosses none of them. -/
theorem two_phase_prefix_free (path : Slice Std.U8) (dests : Slice (alloc.vec.Vec Std.U8))
    (f : deploy.Entry) (l : deploy.Live) (spelled consented below : Bool)
    (h : crossing.crosses path dests = ok none ∨
      crossing.clears f l spelled consented below = ok .Clear) :
    Empties f l ∨ ∀ d ∈ dests.val, ¬ Cross path.val d.val := by
  rcases h with h | h
  · right
    have hs := crosses_spec path dests
    rw [h, WP.spec_ok] at hs
    exact hs.1.mp rfl
  · left
    have hs := clears_spec f l spelled consented below
    rw [h, WP.spec_ok] at hs
    exact (hs.1.mp rfl).2

end Gripsack.Kernel.Crossing
