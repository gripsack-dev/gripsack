import Extracted.GripsackKernel.Patch
import Extracted.GripsackKernel.Patch.Types
import Kernel.Ids

/-!
# Some keys of a file (docs/spec/deploy.md)

Theorems over the Aeneas translation of `gripsack_kernel::patch`. A document
is a list of cells: one for each owned key, and one that nobody owns for
everything else.
-/

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Kernel.Patch

open Classical

/-- What a switch makes of one key. -/
noncomputable def want (c : patch.Cell) : Option ids.Digest :=
  match c.to, c.from with
  | some v, _ => some v
  | none, none => c.live
  | none, some w => if c.live = none ∨ c.live = some w then c.origin else c.live

/-- The key is wanted and holds what neither generation wrote. -/
def Theirs (c : patch.Cell) : Prop :=
  ∃ v l, c.to = some v ∧ c.live = some l ∧ l ≠ v ∧ c.from ≠ some l

@[step]
theorem same_spec (a b : Option ids.Digest) : patch.same a b ⦃ r => r = true ↔ a = b ⦄ := by
  unfold patch.same
  cases a with
  | none => cases b <;> simp [core.option.Option.is_none]
  | some x =>
    cases b with
    | none => simp
    | some y =>
      simp only
      step with Kernel.Digest.same_spec as ⟨ r, hr ⟩
      simp [hr]

@[step]
theorem wanted_spec (c : patch.Cell) : patch.wanted c ⦃ r => r = want c ⦄ := by
  obtain ⟨live, from_, to_, origin⟩ := c
  unfold patch.wanted patch.undone want
  cases to_ <;> cases from_ <;> cases live <;>
    simp only [core.option.Option.is_some, core.option.Option.is_none, Option.isSome,
      Option.isNone, ↓reduceIte, Bool.false_eq_true] <;>
    step*

/-- claim: DEP-70: only a wanted key that holds what neither generation wrote
is somebody else's. -/
@[step]
theorem theirs_spec (c : patch.Cell) : patch.theirs c ⦃ r => r = true ↔ Theirs c ⦄ := by
  obtain ⟨live, from_, to_, origin⟩ := c
  unfold patch.theirs Theirs
  cases to_ <;> cases live <;>
    simp only [core.option.Option.is_some, Option.isSome, ↓reduceIte, Bool.false_eq_true] <;>
    step*

/-- claim: DEP-70: what a key had before is forsaken exactly when the key goes
and someone else's value stays in it. -/
theorem forsaken_spec (c : patch.Cell) :
    patch.forsaken c ⦃ r => ∀ k, r = some k ↔
      c.to = none ∧ c.origin = some k ∧
      ∃ w l, c.from = some w ∧ c.live = some l ∧ l ≠ w ∧ l ≠ k ⦄ := by
  obtain ⟨live, from_, to_, origin⟩ := c
  unfold patch.forsaken
  cases to_ <;> cases live <;> cases from_ <;> cases origin <;>
    simp only [core.option.Option.is_some, core.option.Option.is_none, Option.isSome,
      Option.isNone, ↓reduceIte, Bool.false_eq_true] <;>
    step* <;> grind

/-- claim: DEP-70: what gives way without consent is only what Gripsack wrote:
if no key is somebody else's, a value that changes is `from`'s. -/
theorem only_ours_gives_way (c : patch.Cell) (l : ids.Digest) (h : ¬ Theirs c)
    (hl : c.live = some l) (hw : want c ≠ some l) : c.from = some l := by
  obtain ⟨live, from_, to_, origin⟩ := c
  simp only [Theirs, want] at *
  subst hl
  cases to_ <;> cases from_ <;> simp_all <;> grind

theorem patched_spec (cells : Slice patch.Cell) :
    patch.patched cells ⦃ r => r.val = cells.val.map want ⦄ := by
  unfold patch.patched patch.patched_loop
  apply loop.spec_decr_nat
    (fun (s : alloc.vec.Vec (Option ids.Digest) × Usize) => cells.val.length - s.2.val)
    (fun s => s.2.val ≤ cells.val.length ∧ s.1.val = (cells.val.take s.2.val).map want)
  · rintro ⟨out, i⟩ ⟨hi, hout⟩
    unfold patch.patched_loop.body
    dsimp only at *
    by_cases hlt : i < cells.len
    · simp only [hlt, ↓reduceIte]
      have hlt' : i.val < cells.val.length := by scalar_tac
      have hlen : out.val.length = i.val := by rw [hout]; simp; omega
      step as ⟨ c, hc ⟩
      step as ⟨ o, ho ⟩
      step as ⟨ out1, hout1 ⟩
      step as ⟨ i2, hi2 ⟩
      refine ⟨by scalar_tac, ?_, by scalar_tac⟩
      rw [hout1, hout, hi2, List.take_add_one, List.getElem?_eq_getElem hlt', List.map_append]
      simp only [ho, hc, Option.toList_some, List.map_cons, List.map_nil]
    · simp only [hlt, ↓reduceIte, WP.spec_ok]
      have : i.val = cells.val.length := by scalar_tac
      rw [hout, this, List.take_length]
  · simp

theorem any_theirs_spec (cells : Slice patch.Cell) :
    patch.any_theirs cells ⦃ r => r = true ↔ ∃ c ∈ cells.val, Theirs c ⦄ := by
  unfold patch.any_theirs patch.any_theirs_loop
  apply loop.spec_decr_nat (fun i : Usize => cells.val.length - i.val)
    (fun i : Usize => i.val ≤ cells.val.length ∧
      ∀ (j : Nat) (hj : j < cells.val.length), j < i.val → ¬ Theirs cells.val[j])
  · intro i ⟨hi, hnone⟩
    unfold patch.any_theirs_loop.body
    dsimp only
    by_cases hlt : i < cells.len
    · simp only [hlt, ↓reduceIte]
      have hlt' : i.val < cells.val.length := by scalar_tac
      step as ⟨ c, hc ⟩
      step as ⟨ b, hb ⟩
      by_cases ht : b = true
      · simp only [ht, ↓reduceIte, WP.spec_ok, true_iff]
        exact ⟨c, by rw [hc]; exact List.getElem_mem _, hb.mp ht⟩
      · simp only [ht, Bool.false_eq_true, ↓reduceIte]
        step as ⟨ i2, hi2 ⟩
        refine ⟨by scalar_tac, ?_, by scalar_tac⟩
        intro j hj hji
        by_cases hlt'' : j < i.val
        · exact hnone j hj hlt''
        · have : j = i.val := by scalar_tac
          subst this
          intro h
          exact ht (hb.mpr (by rw [hc]; exact h))
    · simp only [hlt, ↓reduceIte, WP.spec_ok, Bool.false_eq_true, false_iff]
      rintro ⟨c, hc, ht⟩
      obtain ⟨j, hj, rfl⟩ := List.getElem_of_mem hc
      exact hnone j hj (by scalar_tac) ht
  · refine ⟨by simp, ?_⟩
    intro j _ hji
    simp at hji

theorem all_met_spec (cells : Slice patch.Cell) :
    patch.all_met cells ⦃ r => r = true ↔ ∀ c ∈ cells.val, want c = c.live ⦄ := by
  unfold patch.all_met patch.all_met_loop
  apply loop.spec_decr_nat (fun i : Usize => cells.val.length - i.val)
    (fun i : Usize => i.val ≤ cells.val.length ∧
      ∀ (j : Nat) (hj : j < cells.val.length), j < i.val →
        want cells.val[j] = cells.val[j].live)
  · intro i ⟨hi, hall⟩
    unfold patch.all_met_loop.body
    dsimp only
    by_cases hlt : i < cells.len
    · simp only [hlt, ↓reduceIte]
      have hlt' : i.val < cells.val.length := by scalar_tac
      step as ⟨ c, hc ⟩
      step as ⟨ o, ho ⟩
      step as ⟨ b, hb ⟩
      by_cases ht : b = true
      · simp only [ht, ↓reduceIte]
        step as ⟨ i2, hi2 ⟩
        refine ⟨by scalar_tac, ?_, by scalar_tac⟩
        intro j hj hji
        by_cases hlt'' : j < i.val
        · exact hall j hj hlt''
        · have : j = i.val := by scalar_tac
          subst this
          have := hb.mp ht
          rw [ho, hc] at this
          exact this
      · simp only [ht, Bool.false_eq_true, ↓reduceIte, WP.spec_ok, false_iff]
        intro h
        exact ht (hb.mpr (by rw [ho]; exact h c (by rw [hc]; exact List.getElem_mem _)))
    · simp only [hlt, ↓reduceIte, WP.spec_ok, true_iff]
      intro c hc
      obtain ⟨j, hj, rfl⟩ := List.getElem_of_mem hc
      exact hall j hj (by scalar_tac)
  · refine ⟨by simp, ?_⟩
    intro j _ hji
    simp at hji

/-- claim: DEP-70: one key of somebody else's makes the document theirs, and it
is met exactly when the switch would change nothing. -/
theorem reading_spec (cells : Slice patch.Cell) :
    patch.reading cells ⦃ r =>
      (r = .Theirs ↔ ∃ c ∈ cells.val, Theirs c) ∧
      (r = .Met ↔ (¬ ∃ c ∈ cells.val, Theirs c) ∧ ∀ c ∈ cells.val, want c = c.live) ⦄ := by
  unfold patch.reading
  step with any_theirs_spec as ⟨ b, hb ⟩
  by_cases ht : b = true
  · simp only [ht, ↓reduceIte, WP.spec_ok, reduceCtorEq, false_iff, true_iff]
    exact ⟨hb.mp ht, fun h => h.1 (hb.mp ht)⟩
  · simp only [ht, Bool.false_eq_true, ↓reduceIte]
    have hno : ¬ ∃ c ∈ cells.val, Theirs c := fun h => ht (hb.mpr h)
    step with all_met_spec as ⟨ m, hm ⟩
    by_cases hmt : m = true
    · simp only [hmt, ↓reduceIte, WP.spec_ok, reduceCtorEq, false_iff, true_iff]
      exact ⟨hno, hno, hm.mp hmt⟩
    · simp only [hmt, Bool.false_eq_true, ↓reduceIte, WP.spec_ok, reduceCtorEq, false_iff]
      exact ⟨hno, fun h => hmt (hm.mpr h.2)⟩

/-- claim: DEP-69: what no generation owns is not changed. -/
theorem patch_preserves_complement (cells : Slice patch.Cell) :
    patch.patched cells ⦃ r => r.val.length = cells.val.length ∧
      ∀ (i : Nat) (hi : i < cells.val.length) (hr : i < r.val.length),
        cells.val[i].from = none → cells.val[i].to = none →
        r.val[i] = cells.val[i].live ⦄ := by
  refine WP.spec_mono (patched_spec cells) ?_
  intro r hr
  refine ⟨by simp [hr], ?_⟩
  intro i hi hri hf ht
  simp [hr, want, hf, ht]

/-- claim: DEP-69: what is owned is what the manifest says. -/
theorem patch_put_get (cells : Slice patch.Cell) :
    patch.patched cells ⦃ r =>
      ∀ (i : Nat) (hi : i < cells.val.length) (hr : i < r.val.length) (v : ids.Digest),
        cells.val[i].to = some v → r.val[i] = some v ⦄ := by
  refine WP.spec_mono (patched_spec cells) ?_
  intro r hr i hi hri v hv
  simp [hr, want, hv]

/-- claim: DEP-69: a document whose owned keys hold what is wanted, and whose
other keys have what they had, is left as it is. -/
theorem patch_get_put (cells : Slice patch.Cell)
    (h : ∀ c ∈ cells.val, (∀ v, c.to = some v → c.live = some v) ∧
      (c.to = none → ∀ w, c.from = some w → c.live = c.origin)) :
    patch.patched cells ⦃ r => r.val = cells.val.map (·.live) ⦄ := by
  refine WP.spec_mono (patched_spec cells) ?_
  intro r hr
  rw [hr]
  apply List.map_congr_left
  intro c hc
  obtain ⟨h1, h2⟩ := h c hc
  obtain ⟨live, from_, to_, origin⟩ := c
  simp only at h1 h2
  cases to_ <;> cases from_ <;> simp_all [want]

/-- `b` is the switch after `a`, which was the first: it finds what `a` made,
and what was there before `a` is the origin. -/
def Follows (a b : patch.Cell) : Prop :=
  a.from = none ∧ b.live = want a ∧ b.from = a.to ∧ b.origin = a.live

theorem want_follows {a b : patch.Cell} (h : Follows a b) :
    want b = match b.to with | some v => some v | none => a.live := by
  obtain ⟨hf, hl, hbf, ho⟩ := h
  cases ht : a.to <;> cases hb : b.to <;> simp_all [want]

/-- claim: DEP-69: two switches leave what the second alone would have. -/
theorem patch_put_put (a b d : Slice patch.Cell)
    (hab : List.Forall₂ Follows a.val b.val)
    (had : List.Forall₂ (fun x y => y.live = x.live ∧ y.from = none) a.val d.val)
    (hbd : List.Forall₂ (fun x y => y.to = x.to) b.val d.val) :
    patch.patched b ⦃ second => patch.patched d ⦃ alone => second.val = alone.val ⦄ ⦄ := by
  refine WP.spec_mono (patched_spec b) ?_
  intro second hs
  refine WP.spec_mono (patched_spec d) ?_
  intro alone hal
  rw [hs, hal]
  apply List.ext_getElem
  · simp [← hab.length_eq, ← had.length_eq]
  · intro i h1 h2
    simp only [List.length_map] at h1 h2
    have hia : i < a.val.length := by rw [hab.length_eq]; exact h1
    have f := hab.get hia h1
    have g := had.get hia h2
    have k := hbd.get h1 h2
    simp only [List.get_eq_getElem] at f g k
    simp only [List.getElem_map]
    rw [want_follows f]
    generalize b.val[i] = y at *
    generalize d.val[i] = z at *
    obtain ⟨live, from_, to_, origin⟩ := z
    obtain ⟨g1, g2⟩ := g
    simp only at g1 g2 k
    subst g2
    cases hy : y.to <;> simp_all [want]

/-- claim: DEP-69: a switch that owns nothing any more gives back the document
that was there before Gripsack, key by key. -/
theorem patch_undo_exact (a b : Slice patch.Cell)
    (hab : List.Forall₂ Follows a.val b.val) (hnone : ∀ c ∈ b.val, c.to = none) :
    patch.patched b ⦃ r => r.val = a.val.map (·.live) ⦄ := by
  refine WP.spec_mono (patched_spec b) ?_
  intro r hr
  rw [hr]
  apply List.ext_getElem
  · simp [hab.length_eq]
  · intro i h1 h2
    simp only [List.length_map] at h1 h2
    have f := hab.get h2 h1
    simp only [List.get_eq_getElem] at f
    simp only [List.getElem_map]
    rw [want_follows f, hnone _ (List.getElem_mem _)]

end Gripsack.Kernel.Patch
