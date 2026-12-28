import Extracted.GripsackKernel.EnvAdmit
import Kernel.Version

/-!
# Host admission (docs/spec/env.md, #511, E0401)

Theorems over the Aeneas translation of `gripsack_kernel::env_admit`:

* `admits_spec`: `admits` is total (`Tauten.Total`) and returns `Ok ()` iff
  the host's glibc satisfies `version::admits` whenever the tool requires
  glibc and every required host library is present in `host.libraries`; each
  `Err` variant matches the exact missing requirement.
-/

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Kernel.EnvAdmit

@[simp] theorem deref_val {α : Type} (v : alloc.vec.Vec α) :
    (alloc.vec.Vec.deref v).val = v.val := by
  simp [alloc.vec.Vec.deref]

theorem contains_spec (haystack : Slice U32) (id : U32) :
    env_admit.contains haystack id ⦃ r => r = true ↔ id ∈ haystack.val ⦄ := by
  unfold env_admit.contains env_admit.contains_loop
  apply loop.spec_decr_nat (fun i : Usize => haystack.val.length - i.val)
    (fun i : Usize => i.val ≤ haystack.val.length ∧
      ∀ j, j < i.val → haystack.val[j]? ≠ some id)
  · intro i ⟨hi, hprev⟩
    unfold env_admit.contains_loop.body
    dsimp only
    by_cases hlt : i < haystack.len
    · simp only [hlt, ↓reduceIte]
      have hlt' : i.val < haystack.val.length := by scalar_tac
      step as ⟨ x, hx ⟩
      by_cases heq : x = id
      · simp only [heq, ↓reduceIte, WP.spec_ok, true_iff]
        subst heq
        have hmem : haystack.val[i.val] ∈ haystack.val := List.getElem_mem hlt'
        rw [hx]; exact hmem
      · simp only [heq, ↓reduceIte]
        step as ⟨ i2, hi2 ⟩
        refine ⟨by scalar_tac, ?_, by scalar_tac⟩
        intro j hj
        by_cases hji : j < i.val
        · exact hprev j hji
        · have hji_eq : j = i.val := by scalar_tac
          subst hji_eq
          rw [List.getElem?_eq_getElem hlt', ← hx]
          simp [heq]
    · simp only [hlt, ↓reduceIte, WP.spec_ok, Bool.false_eq_true, false_iff]
      intro hmem
      obtain ⟨j, hj, hval⟩ := List.getElem_of_mem hmem
      have := hprev j (by scalar_tac)
      rw [List.getElem?_eq_getElem hj, hval] at this
      exact this rfl
  · exact ⟨Nat.zero_le _, fun j hj => by scalar_tac⟩

theorem missing_libraries_loop_spec (required available : Slice U32) :
    env_admit.missing_libraries_loop required available (alloc.vec.Vec.new U32) 0#usize ⦃ r =>
      r.val = required.val.filter (fun id => decide (id ∉ available.val)) ⦄ := by
  unfold env_admit.missing_libraries_loop
  apply loop.spec_decr_nat
    (fun (p : alloc.vec.Vec U32 × Usize) => required.val.length - p.2.val)
    (fun (p : alloc.vec.Vec U32 × Usize) =>
      p.2.val ≤ required.val.length ∧
      p.1.val = (required.val.take p.2.val).filter (fun id => decide (id ∉ available.val)))
  · rintro ⟨missing, i⟩ ⟨hi, hval⟩
    dsimp only at hi hval
    unfold env_admit.missing_libraries_loop.body
    dsimp only
    by_cases hlt : i < required.len
    · simp only [hlt, ↓reduceIte]
      have hlt' : i.val < required.val.length := by scalar_tac
      step as ⟨ id, hid ⟩
      step with contains_spec as ⟨ b, hb ⟩
      have htake : required.val.take (i.val + 1) = required.val.take i.val ++ [id] := by
        rw [List.take_succ_eq_append_getElem hlt', hid]
      cases hb_val : b
      · simp only [Bool.false_eq_true, ↓reduceIte]
        have hnot : id ∉ available.val := fun h => by
          have := hb.mpr h
          rw [hb_val] at this; cases this
        have hlen_le : missing.val.length ≤ i.val := by
          rw [hval]
          have h1 := List.length_filter_le (fun id => decide (id ∉ available.val)) (required.val.take i.val)
          rw [List.length_take] at h1
          omega
        have hpush_ok : missing.val.length < Usize.max := by scalar_tac
        step as ⟨ missing1, hmissing1 ⟩
        step as ⟨ i2, hi2 ⟩
        refine ⟨by scalar_tac, ?_, by scalar_tac⟩
        rw [hi2, htake, List.filter_append, List.filter_cons]
        simp [hnot, hmissing1, hval]
      · simp only [↓reduceIte, bind_ok]
        step as ⟨ i2, hi2 ⟩
        have hin : id ∈ available.val := hb.mp hb_val
        refine ⟨by scalar_tac, ?_, by scalar_tac⟩
        rw [hi2, htake, List.filter_append, List.filter_cons, decide_eq_false (not_not.mpr hin)]
        simp [hval]
    · simp only [hlt, ↓reduceIte, WP.spec_ok]
      have heq : i.val = required.val.length := by scalar_tac
      rw [hval, heq, List.take_length]
  · exact ⟨Nat.zero_le _, by simp⟩

theorem missing_libraries_spec (required available : Slice U32) :
    env_admit.missing_libraries required available ⦃ r =>
      r.val = required.val.filter (fun id => decide (id ∉ available.val)) ∧
      (r.val = [] ↔ ∀ id ∈ required.val, id ∈ available.val) ⦄ := by
  unfold env_admit.missing_libraries
  refine WP.spec_mono (missing_libraries_loop_spec required available) ?_
  intro r hr
  refine ⟨hr, ?_⟩
  rw [hr, List.filter_eq_nil_iff]
  simp

/-- Host glibc satisfies `needs.glibc` (if any). -/
def GlibcOk (needs : Option (alloc.vec.Vec U64)) (host : Option (alloc.vec.Vec U64)) : Prop :=
  ∀ req, needs = some req → ∃ has, host = some has ∧ Version.nums req.val ≤ Version.nums has.val

/-- `admits` is total and admits iff glibc and all required libraries are satisfied (`E0401`). -/
theorem admits_spec (needs : env_admit.HostNeeds) (host : env_admit.HostCaps) :
    env_admit.admits needs host ⦃ r =>
      (r = .Ok () ↔
        GlibcOk needs.glibc host.glibc ∧
        ∀ id ∈ needs.libraries.val, id ∈ host.libraries.val) ∧
      (r = .Err .GlibcUnknown ↔ needs.glibc.isSome ∧ host.glibc = none) ∧
      (r = .Err .GlibcTooOld ↔
        ∃ req has, needs.glibc = some req ∧ host.glibc = some has ∧
          Version.nums has.val < Version.nums req.val) ∧
      (∀ libs, r = .Err (.Libraries libs) →
        GlibcOk needs.glibc host.glibc ∧
        libs.val = needs.libraries.val.filter (fun id => decide (id ∉ host.libraries.val)) ∧
        libs.val ≠ []) ⦄ := by
  unfold env_admit.admits
  cases hng : needs.glibc with
  | none =>
    simp only
    step with missing_libraries_spec as ⟨ missing, hfilt, hnil ⟩
    simp only [deref_val] at hfilt hnil
    step as ⟨ empty, hempty ⟩
    have hempty_iff : empty = true ↔ missing.val = [] := by
      rw [hempty, List.length_eq_zero_iff]
    cases he : empty
    · simp only [Bool.false_eq_true, ↓reduceIte, WP.spec_ok]
      have hne : missing.val ≠ [] := fun h => by
        have := hempty_iff.mpr h
        rw [he] at this; cases this
      have hnotall : ¬ ∀ id ∈ needs.libraries.val, id ∈ host.libraries.val :=
        fun h => hne (hnil.mpr h)
      refine ⟨⟨(fun h => by cases h), (fun h => absurd h.2 hnotall)⟩, by simp, by simp, ?_⟩
      intro libs h
      cases h
      exact ⟨(fun _ h => by cases h), hfilt, hne⟩
    · simp only [↓reduceIte, WP.spec_ok]
      have hall : ∀ id ∈ needs.libraries.val, id ∈ host.libraries.val :=
        hnil.mp (hempty_iff.mp he)
      refine ⟨⟨(fun _ => ⟨(fun _ h => by cases h), hall⟩), (fun _ => trivial)⟩, by simp, by simp,
        (fun _ h => by cases h)⟩
  | some req =>
    cases hhg : host.glibc with
    | none =>
      simp only [WP.spec_ok]
      refine ⟨⟨(fun h => by cases h), ?_⟩, by simp, by simp, (fun _ h => by cases h)⟩
      intro h
      obtain ⟨has, hsome, _⟩ := h.1 req rfl
      cases hsome
    | some has =>
      simp only
      step with Version.admits_iff_le as ⟨ ok_glibc, hok ⟩
      simp only [deref_val] at hok
      cases hgt : ok_glibc
      · simp only [Bool.false_eq_true, ↓reduceIte, WP.spec_ok]
        have hlt : Version.nums has.val < Version.nums req.val := by
          by_contra hnot
          have hle : Version.nums req.val ≤ Version.nums has.val := le_of_not_gt hnot
          have := hok.mpr hle
          rw [hgt] at this; cases this
        refine ⟨⟨(fun h => by cases h), ?_⟩, by simp, ?_, (fun _ h => by cases h)⟩
        · intro h
          obtain ⟨has', hh', hle'⟩ := h.1 req rfl
          cases hh'
          exact absurd hlt (not_lt_of_ge hle')
        · simp only [true_iff]
          exact ⟨req, has, rfl, rfl, hlt⟩
      · simp only [↓reduceIte]
        have hle : Version.nums req.val ≤ Version.nums has.val := hok.mp hgt
        have hgl : GlibcOk (some req) (some has) := by
          intro r hr; cases hr; exact ⟨has, rfl, hle⟩
        step with missing_libraries_spec as ⟨ missing, hfilt, hnil ⟩
        simp only [deref_val] at hfilt hnil
        step as ⟨ empty, hempty ⟩
        have hempty_iff : empty = true ↔ missing.val = [] := by
          rw [hempty, List.length_eq_zero_iff]
        cases he : empty
        · simp only [Bool.false_eq_true, ↓reduceIte, WP.spec_ok]
          have hne : missing.val ≠ [] := fun h => by
            have := hempty_iff.mpr h
            rw [he] at this; cases this
          have hnotall : ¬ ∀ id ∈ needs.libraries.val, id ∈ host.libraries.val :=
            fun h => hne (hnil.mpr h)
          refine ⟨⟨(fun h => by cases h), (fun h => absurd h.2 hnotall)⟩, by simp, ?_, ?_⟩
          · constructor
            · intro h; cases h
            · rintro ⟨r', h', hr', hh', hlt⟩
              cases hr'; cases hh'; exact absurd hlt (not_lt_of_ge hle)
          · intro libs h
            cases h
            exact ⟨hgl, hfilt, hne⟩
        · simp only [↓reduceIte, WP.spec_ok]
          have hall : ∀ id ∈ needs.libraries.val, id ∈ host.libraries.val :=
            hnil.mp (hempty_iff.mp he)
          refine ⟨⟨(fun _ => ⟨hgl, hall⟩), (fun _ => trivial)⟩, by simp, ?_, (fun _ h => by cases h)⟩
          constructor
          · intro h; cases h
          · rintro ⟨r', h', hr', hh', hlt⟩
            cases hr'; cases hh'; exact absurd hlt (not_lt_of_ge hle)

end Gripsack.Kernel.EnvAdmit
