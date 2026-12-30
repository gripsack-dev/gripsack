import Extracted.GripsackKernel.FsPlan
import Extracted.GripsackKernel.FsPlan.Compile
import Extracted.GripsackKernel.FsPlan.Types
import Kernel.Ids

/-!
# Capability-FS barrier calculus (docs/spec/store.md, #843)

Theorems over the Aeneas translation of `gripsack_kernel::fs_plan`:

* `check_barriers_total` (`FSP-1`): `check_barriers` terminates without panic
  or overflow on any plan within capacity, returning `Ok ()` iff the plan
  satisfies every S1/S2 publish barrier, D-0049 cross-parent read-only move
  prohibition, and DEP-18/DEP-19/GC-5 delete barrier.
* Well-formedness of all six canonical plan compilers:
  `publish_beside_plan_wf`, `publish_cross_dir_plan_wf`,
  `conda_prefix_plan_wf`, `repair_exchange_plan_wf`,
  `sweep_retire_plan_wf`, `capture_turn_plan_wf`.
-/

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Kernel.FsPlan

attribute [local instance] Classical.propDecidable

/-! ## Pure abstract barrier model -/

/-- A directory mode without the owner write bit (`0o200 = 128`). -/
def IsReadOnly (mode : U16) : Prop := (mode.val / 128) % 2 = 0

/-- Whether `nm` lies in `[start, start.saturating_add(len))`. -/
def InNameRange (nm start len : U16) : Prop :=
  nm ≥ start ∧ nm < core.num.U16.saturating_add start len

/-- Abstract barrier state matching `fs_plan::BarrierState`. -/
structure ModelState where
  unsynced : U16 → U16 → Prop
  dirty : U16 → Prop
  readonly : U16 → Prop
  entry : U16 → U16 → Option U16

def ModelState.empty : ModelState :=
  { unsynced := fun _ _ => False
    dirty := fun _ => False
    readonly := fun _ => False
    entry := fun _ _ => none }

/-- An entry `(dir, nm)` is clean for publication: neither the file itself
    nor any child directory bound at `(dir, nm)` has pending unsynced state. -/
def EntryClean (m : ModelState) (dir nm : U16) : Prop :=
  ¬ m.unsynced dir nm ∧
  ∀ child, m.entry dir nm = some child → ¬ m.dirty child ∧ ∀ n', ¬ m.unsynced child n'

/-- Update `(parent, nm)` in `entry` to `val`. -/
noncomputable def setEntry (e : U16 → U16 → Option U16) (p n : U16) (v : Option U16) :
    U16 → U16 → Option U16 :=
  fun p' n' => if p' = p ∧ n' = n then v else e p' n'

/-- Abstract step for `RenameNoReplace` / `RenameReplace`. -/
noncomputable def modelStepRename (roots : List U16) (m : ModelState)
    (src_dir src_name dst_dir dst_name : U16) : Option ModelState :=
  let moved := m.entry src_dir src_name
  if src_dir ≠ dst_dir ∧ ∃ child, moved = some child ∧ m.readonly child then
    none
  else if dst_dir ∈ roots ∧ ¬ EntryClean m src_dir src_name then
    none
  else
    let e1 := setEntry m.entry src_dir src_name none
    let e2 := setEntry e1 dst_dir dst_name moved
    some { m with
      dirty := fun d => m.dirty d ∨ d = src_dir ∨ d = dst_dir
      entry := e2 }

/-- Abstract step for `Unlink` / `RemoveTree`. -/
noncomputable def modelStepDelete (roots : List U16) (m : ModelState)
    (dir nm : U16) : Option ModelState :=
  if dir ∈ roots ∨ m.dirty dir ∨ ∃ r ∈ roots, m.dirty r then
    none
  else
    some { m with
      dirty := fun d => m.dirty d ∨ d = dir
      entry := setEntry m.entry dir nm none }

/-- Abstract barrier step for one `fs_plan::Op`. -/
noncomputable def modelStep (roots : List U16) (m : ModelState) (op : fs_plan.Op) :
    Option ModelState :=
  match op with
  | .CreateDir parent nm dst_slot mode =>
    some { m with
      dirty := fun d => m.dirty d ∨ d = parent ∨ d = dst_slot
      readonly := fun d => if IsReadOnly mode then m.readonly d ∨ d = dst_slot
                           else m.readonly d ∧ d ≠ dst_slot
      entry := setEntry m.entry parent nm (some dst_slot) }
  | .WriteTemp dir nm _ _ =>
    some { m with
      unsynced := fun d n => m.unsynced d n ∨ (d = dir ∧ n = nm)
      dirty := fun d => m.dirty d ∨ d = dir }
  | .HardLink _ _ dst_dir dst_name =>
    some { m with
      unsynced := fun d n => m.unsynced d n ∨ (d = dst_dir ∧ n = dst_name)
      dirty := fun d => m.dirty d ∨ d = dst_dir }
  | .Symlink dir _ _ =>
    some { m with dirty := fun d => m.dirty d ∨ d = dir }
  | .SetFileMode dir nm _ =>
    some { m with unsynced := fun d n => m.unsynced d n ∨ (d = dir ∧ n = nm) }
  | .SetDirMode dir mode =>
    some { m with
      dirty := fun d => m.dirty d ∨ d = dir
      readonly := fun d => if IsReadOnly mode then m.readonly d ∨ d = dir
                           else m.readonly d ∧ d ≠ dir }
  | .SyncFile dir nm =>
    some { m with unsynced := fun d n => m.unsynced d n ∧ ¬ (d = dir ∧ n = nm) }
  | .SyncFiles dir start len =>
    some { m with unsynced := fun d n => m.unsynced d n ∧ ¬ (d = dir ∧ InNameRange n start len) }
  | .SyncDir dir =>
    some { m with dirty := fun d => m.dirty d ∧ d ≠ dir }
  | .RenameNoReplace sd sn dd dn => modelStepRename roots m sd sn dd dn
  | .RenameReplace sd sn dd dn => modelStepRename roots m sd sn dd dn
  | .Exchange dir first second =>
    if dir ∈ roots ∧ (¬ EntryClean m dir first ∨ ¬ EntryClean m dir second) then
      none
    else
      let a := m.entry dir first
      let b := m.entry dir second
      let e1 := setEntry m.entry dir first none
      let e2 := setEntry e1 dir second none
      let e3 := match a with | none => e2 | some c => setEntry e2 dir second (some c)
      let e4 := match b with | none => e3 | some c => setEntry e3 dir first (some c)
      some { m with
        dirty := fun d => m.dirty d ∨ d = dir
        entry := e4 }
  | .Unlink dir nm => modelStepDelete roots m dir nm
  | .RemoveTree dir nm => modelStepDelete roots m dir nm

/-- Fold `modelStep` across a list of ops. -/
noncomputable def modelRun (roots : List U16) (m : ModelState) : List fs_plan.Op → Option ModelState
  | [] => some m
  | op :: rest =>
    match modelStep roots m op with
    | none => none
    | some m' => modelRun roots m' rest

theorem modelRun_append (roots : List U16) (m : ModelState) (xs ys : List fs_plan.Op) :
    modelRun roots m (xs ++ ys) =
      match modelRun roots m xs with
      | none => none
      | some m' => modelRun roots m' ys := by
  induction xs generalizing m with
  | nil => rfl
  | cons x xs ih =>
    simp only [List.cons_append, modelRun]
    cases modelStep roots m x with
    | none => rfl
    | some m' => exact ih m'

/-! ## Arithmetic & slice helpers -/

private theorem saturating_add_one {i : Usize} (h : i.val + 1 ≤ Usize.max) :
    (core.num.Usize.saturating_add i 1#usize).val = i.val + 1 := by
  change (BitVec.ofNat UScalarTy.Usize.numBits
    (min (UScalar.max .Usize) (i.val + (1#usize).val))).toNat = _
  rw [UScalar.max_USize_eq]
  simp only [UScalar.ofNatCore_val_eq] at *
  rw [min_eq_right h, BitVec.toNat_ofNat, Nat.mod_eq_of_lt]
  rw [← UScalar.max_USize_eq, UScalar.max] at h
  omega

@[simp]
private theorem deref_val {α : Type} (v : alloc.vec.Vec α) : (alloc.vec.Vec.deref v).val = v.val := by
  simp [alloc.vec.Vec.deref]

private theorem u16_bne_true {a b : U16} (h : a ≠ b) : (a != b) = true := by
  simp only [bne_iff_ne, ne_eq]
  exact h

private theorem u16_bne_false {a b : U16} (h : a = b) : (a != b) = false := by
  simp [h]

private theorem u16_ne_iff {a b : U16} : (¬ a.val = b.val) ↔ a ≠ b :=
  ⟨fun hv h => hv (congrArg UScalar.val h), fun h hv => h (UScalar.eq_of_val_eq hv)⟩

/-! ## Helper specifications -/

@[step]
theorem emit_spec (ops : alloc.vec.Vec fs_plan.Op) (op : fs_plan.Op)
    (hroom : ops.val.length < Usize.max) :
    fs_plan.compile.emit ops op ⦃ out => out.val = ops.val ++ [op] ⦄ := by
  unfold fs_plan.compile.emit
  step*

@[step]
theorem is_readonly_spec (mode : U16) :
    fs_plan.is_readonly mode ⦃ b => b = true ↔ IsReadOnly mode ⦄ := by
  unfold fs_plan.is_readonly IsReadOnly
  step*

@[step]
theorem in_name_range_spec (nm start len : U16) :
    fs_plan.in_name_range nm start len ⦃ b => b = true ↔ InNameRange nm start len ⦄ := by
  unfold fs_plan.in_name_range InNameRange
  simp only [lift]
  split_ifs with h <;> simp_all

@[step]
theorem contains_dir_spec (dirs : Slice U16) (target : U16) :
    fs_plan.contains_dir dirs target ⦃ b => b = true ↔ target ∈ dirs.val ⦄ := by
  unfold fs_plan.contains_dir fs_plan.contains_dir_loop
  apply loop.spec_decr_nat (fun i : Usize => dirs.val.length - i.val)
    (fun i : Usize => i.val ≤ dirs.val.length ∧ ∀ j (hj : j < dirs.val.length), j < i.val → dirs.val[j] ≠ target)
  · intro i ⟨hi, hpre⟩
    unfold fs_plan.contains_dir_loop.body
    simp only [core.slice.Slice.get, core.slice.index.Usize.get, Slice.getElem?_Usize_eq]
    by_cases hlt : i.val < dirs.val.length
    · rw [List.getElem?_eq_getElem hlt]
      by_cases heq : dirs.val[i.val] = target
      · simp [heq]
        rw [← heq]
        exact List.getElem_mem hlt
      · have hinc : (core.num.Usize.saturating_add i 1#usize).val = i.val + 1 :=
          saturating_add_one (by have := dirs.property; scalar_tac)
        simp [heq, lift, hinc]
        refine ⟨by omega, ?_, by omega⟩
        intro j hj hji hval
        have heq_u : dirs.val[j] = target := UScalar.eq_of_val_eq hval
        by_cases hji' : j < i.val
        · exact hpre j hj hji' heq_u
        · have : j = i.val := by omega
          subst this; exact heq heq_u
    · rw [List.getElem?_eq_none (by omega)]
      simp
      intro hmem
      obtain ⟨k, hk, hkeq⟩ := List.getElem_of_mem hmem
      exact hpre k hk (by omega) hkeq
  · exact ⟨by simp, fun _ _ hj => by simp at hj⟩

@[step]
theorem add_dir_spec (dirs : alloc.vec.Vec U16) (target : U16)
    (hroom : dirs.val.length < Usize.max) :
    fs_plan.add_dir dirs target ⦃ out =>
      out.val.length ≤ dirs.val.length + 1 ∧
      ∀ d, d ∈ out.val ↔ d ∈ dirs.val ∨ d = target ⦄ := by
  unfold fs_plan.add_dir
  step as ⟨ b, hb ⟩
  simp only [deref_val] at hb
  by_cases hbt : b = true
  · simp only [hbt, ↓reduceIte, WP.spec_ok]
    refine ⟨by omega, fun d => ?_⟩
    have ht : target ∈ dirs.val := hb.mp hbt
    constructor
    · exact Or.inl
    · rintro (hd | rfl) <;> assumption
  · simp only [hbt, Bool.false_eq_true, ↓reduceIte]
    step as ⟨ out, hout ⟩
    refine ⟨by simp [hout], fun d => ?_⟩
    simp [hout]

@[step]
theorem remove_dir_spec (dirs : Slice U16) (target : U16) :
    fs_plan.remove_dir dirs target ⦃ out =>
      out.val.length ≤ dirs.val.length ∧
      ∀ d, d ∈ out.val ↔ d ∈ dirs.val ∧ d ≠ target ⦄ := by
  unfold fs_plan.remove_dir fs_plan.remove_dir_loop
  apply loop.spec_decr_nat (fun s : Usize × alloc.vec.Vec U16 => dirs.val.length - s.1.val)
    (fun s => s.1.val ≤ dirs.val.length ∧ s.2.val.length ≤ s.1.val ∧
      ∀ d, d ∈ s.2.val ↔ d ∈ dirs.val.take s.1.val ∧ d ≠ target)
  · rintro ⟨i, out⟩ ⟨hi, hlen, hmem⟩
    dsimp only at hi hlen hmem
    unfold fs_plan.remove_dir_loop.body
    simp only [core.slice.Slice.get, core.slice.index.Usize.get, Slice.getElem?_Usize_eq]
    by_cases hlt : i.val < dirs.val.length
    · rw [List.getElem?_eq_getElem hlt]
      simp only [bind_ok]
      have htake : dirs.val.take (i.val + 1) = dirs.val.take i.val ++ [dirs.val[i.val]] := by
        rw [List.take_add_one, List.getElem?_eq_getElem hlt]; rfl
      have hinc : (core.num.Usize.saturating_add i 1#usize).val = i.val + 1 :=
        saturating_add_one (by have := dirs.property; scalar_tac)
      have hroom : out.val.length < Usize.max := by have := dirs.property; scalar_tac
      by_cases hne : dirs.val[i.val] ≠ target
      · simp only [u16_bne_true hne, ↓reduceIte]
        step as ⟨ out1, hout1 ⟩
        simp [lift, hinc]
        refine ⟨by omega, by simp [hout1]; omega, fun d => ?_, by omega⟩
        simp only [hout1, htake, List.mem_append, List.mem_singleton, hmem, u16_ne_iff]
        constructor
        · rintro (⟨h1, h2⟩ | rfl)
          · exact ⟨Or.inl h1, h2⟩
          · exact ⟨Or.inr rfl, hne⟩
        · rintro ⟨h1 | rfl, h2⟩
          · exact Or.inl ⟨h1, h2⟩
          · exact Or.inr rfl
      · push Not at hne
        simp only [u16_bne_false hne, Bool.false_eq_true, ↓reduceIte]
        simp [lift, hinc]
        refine ⟨by omega, by omega, fun d => ?_, by omega⟩
        simp only [htake, List.mem_append, List.mem_singleton, hmem, u16_ne_iff]
        constructor
        · rintro ⟨h1, h2⟩; exact ⟨Or.inl h1, h2⟩
        · rintro ⟨h1 | rfl, h2⟩
          · exact ⟨h1, h2⟩
          · exact absurd hne h2
    · rw [List.getElem?_eq_none (by omega)]
      simp
      have he : i.val = dirs.val.length := by omega
      rw [he, List.take_length] at hmem
      exact ⟨by omega, fun d => by simpa using hmem d⟩
  · exact ⟨by simp, by simp, fun d => by simp⟩

@[step]
theorem any_dir_in_spec (dirty roots : Slice U16) :
    fs_plan.any_dir_in dirty roots ⦃ b => b = true ↔ ∃ r ∈ roots.val, r ∈ dirty.val ⦄ := by
  unfold fs_plan.any_dir_in fs_plan.any_dir_in_loop
  apply loop.spec_decr_nat (fun i : Usize => roots.val.length - i.val)
    (fun i : Usize => i.val ≤ roots.val.length ∧ ∀ j (hj : j < roots.val.length), j < i.val → roots.val[j] ∉ dirty.val)
  · intro i ⟨hi, hpre⟩
    unfold fs_plan.any_dir_in_loop.body
    simp only [core.slice.Slice.get, core.slice.index.Usize.get, Slice.getElem?_Usize_eq]
    by_cases hlt : i.val < roots.val.length
    · rw [List.getElem?_eq_getElem hlt]
      step as ⟨ b, hb ⟩
      by_cases hbt : b = true
      · simp [hbt]
        exact ⟨roots.val[i.val], List.getElem_mem hlt, hb.mp hbt⟩
      · have hinc : (core.num.Usize.saturating_add i 1#usize).val = i.val + 1 :=
          saturating_add_one (by have := roots.property; scalar_tac)
        simp [hbt, lift, hinc]
        refine ⟨by omega, ?_, by omega⟩
        intro j hj hji
        by_cases hji' : j < i.val
        · exact hpre j hj hji'
        · have : j = i.val := by omega
          subst this
          exact fun hm => hbt (hb.mpr hm)
    · rw [List.getElem?_eq_none (by omega)]
      simp
      intro r hr hm
      obtain ⟨k, hk, rfl⟩ := List.getElem_of_mem hr
      exact hpre k hk (by omega) hm
  · exact ⟨by simp, fun _ _ hj => by simp at hj⟩

@[step]
theorem contains_file_spec (files : Slice (U16 × U16)) (dir nm : U16) :
    fs_plan.contains_file files dir nm ⦃ b => b = true ↔ (dir, nm) ∈ files.val ⦄ := by
  unfold fs_plan.contains_file fs_plan.contains_file_loop
  apply loop.spec_decr_nat (fun i : Usize => files.val.length - i.val)
    (fun i : Usize => i.val ≤ files.val.length ∧ ∀ j (hj : j < files.val.length), j < i.val → files.val[j] ≠ (dir, nm))
  · intro i ⟨hi, hpre⟩
    unfold fs_plan.contains_file_loop.body
    simp only [core.slice.Slice.get, core.slice.index.Usize.get, Slice.getElem?_Usize_eq]
    by_cases hlt : i.val < files.val.length
    · rw [List.getElem?_eq_getElem hlt]
      have hinc : (core.num.Usize.saturating_add i 1#usize).val = i.val + 1 :=
        saturating_add_one (by have := files.property; scalar_tac)
      rcases hp : files.val[i.val] with ⟨d, n⟩
      by_cases hd : d = dir
      · by_cases hn : n = nm
        · simp [hd, hn]
          rw [← hd, ← hn, ← hp]
          exact List.getElem_mem hlt
        · simp [hd, hn, lift, hinc]
          refine ⟨by omega, ?_, by omega⟩
          intro j hj hji
          by_cases hji' : j < i.val
          · exact hpre j hj hji'
          · have : j = i.val := by omega
            subst this; rw [hp]; intro h; cases h; exact hn rfl
      · simp [hd, lift, hinc]
        refine ⟨by omega, ?_, by omega⟩
        intro j hj hji
        by_cases hji' : j < i.val
        · exact hpre j hj hji'
        · have : j = i.val := by omega
          subst this; rw [hp]; intro h; cases h; exact hd rfl
    · rw [List.getElem?_eq_none (by omega)]
      simp
      intro hm
      obtain ⟨k, hk, hkeq⟩ := List.getElem_of_mem hm
      exact hpre k hk (by omega) hkeq
  · exact ⟨by simp, fun _ _ hj => by simp at hj⟩

@[step]
theorem has_unsynced_in_dir_spec (files : Slice (U16 × U16)) (dir : U16) :
    fs_plan.has_unsynced_in_dir files dir ⦃ b => b = true ↔ ∃ n, (dir, n) ∈ files.val ⦄ := by
  unfold fs_plan.has_unsynced_in_dir fs_plan.has_unsynced_in_dir_loop
  apply loop.spec_decr_nat (fun i : Usize => files.val.length - i.val)
    (fun i : Usize => i.val ≤ files.val.length ∧ ∀ j (hj : j < files.val.length), j < i.val → files.val[j].1 ≠ dir)
  · intro i ⟨hi, hpre⟩
    unfold fs_plan.has_unsynced_in_dir_loop.body
    simp only [core.slice.Slice.get, core.slice.index.Usize.get, Slice.getElem?_Usize_eq]
    by_cases hlt : i.val < files.val.length
    · rw [List.getElem?_eq_getElem hlt]
      rcases hp : files.val[i.val] with ⟨d, n⟩
      by_cases hd : d = dir
      · simp [hd]
        exact ⟨n, by rw [← hd, ← hp]; exact List.getElem_mem hlt⟩
      · have hinc : (core.num.Usize.saturating_add i 1#usize).val = i.val + 1 :=
          saturating_add_one (by have := files.property; scalar_tac)
        simp [hd, lift, hinc]
        refine ⟨by omega, ?_, by omega⟩
        intro j hj hji hval
        have heq_u : files.val[j].1 = dir := UScalar.eq_of_val_eq hval
        by_cases hji' : j < i.val
        · exact hpre j hj hji' heq_u
        · have : j = i.val := by omega
          subst this; rw [hp] at heq_u; exact hd heq_u
    · rw [List.getElem?_eq_none (by omega)]
      simp
      intro n hm
      obtain ⟨k, hk, hkeq⟩ := List.getElem_of_mem hm
      have h1 : files.val[k].1 = dir := by rw [hkeq]
      exact hpre k hk (by omega) h1
  · exact ⟨by simp, fun _ _ hj => by simp at hj⟩

@[step]
theorem add_file_spec (files : alloc.vec.Vec (U16 × U16)) (dir nm : U16)
    (hroom : files.val.length < Usize.max) :
    fs_plan.add_file files dir nm ⦃ out =>
      out.val.length ≤ files.val.length + 1 ∧
      ∀ d n, (d, n) ∈ out.val ↔ (d, n) ∈ files.val ∨ (d = dir ∧ n = nm) ⦄ := by
  unfold fs_plan.add_file
  step as ⟨ b, hb ⟩
  simp only [deref_val] at hb
  by_cases hbt : b = true
  · simp only [hbt, ↓reduceIte, WP.spec_ok]
    refine ⟨by omega, fun d n => ?_⟩
    have hm := hb.mp hbt
    constructor
    · exact Or.inl
    · rintro (h | ⟨rfl, rfl⟩) <;> assumption
  · simp only [hbt, Bool.false_eq_true, ↓reduceIte]
    step as ⟨ out, hout ⟩
    refine ⟨by simp [hout], fun d n => ?_⟩
    simp [hout]

@[step]
theorem remove_file_spec (files : Slice (U16 × U16)) (dir nm : U16) :
    fs_plan.remove_file files dir nm ⦃ out =>
      out.val.length ≤ files.val.length ∧
      ∀ d n, (d, n) ∈ out.val ↔ (d, n) ∈ files.val ∧ ¬ (d = dir ∧ n = nm) ⦄ := by
  unfold fs_plan.remove_file fs_plan.remove_file_loop
  apply loop.spec_decr_nat (fun s : Usize × alloc.vec.Vec (U16 × U16) => files.val.length - s.1.val)
    (fun s => s.1.val ≤ files.val.length ∧ s.2.val.length ≤ s.1.val ∧
      ∀ d n, (d, n) ∈ s.2.val ↔ (d, n) ∈ files.val.take s.1.val ∧ ¬ (d = dir ∧ n = nm))
  · rintro ⟨i, out⟩ ⟨hi, hlen, hmem⟩
    dsimp only at hi hlen hmem
    unfold fs_plan.remove_file_loop.body
    simp only [core.slice.Slice.get, core.slice.index.Usize.get, Slice.getElem?_Usize_eq]
    by_cases hlt : i.val < files.val.length
    · rw [List.getElem?_eq_getElem hlt]
      simp only [bind_ok]
      have htake : files.val.take (i.val + 1) = files.val.take i.val ++ [files.val[i.val]] := by
        rw [List.take_add_one, List.getElem?_eq_getElem hlt]; rfl
      have hinc : (core.num.Usize.saturating_add i 1#usize).val = i.val + 1 :=
        saturating_add_one (by have := files.property; scalar_tac)
      have hroom : out.val.length < Usize.max := by have := files.property; scalar_tac
      rcases hp : files.val[i.val] with ⟨d0, n0⟩
      rw [hp] at htake
      change (do
        let out1 ← if (d0 != dir) = true then alloc.vec.Vec.push out (d0, n0)
          else if (n0 != nm) = true then alloc.vec.Vec.push out (d0, n0)
          else ok out
        let i1 ← lift (core.num.Usize.saturating_add i 1#usize)
        ok (ControlFlow.cont (i1, out1))) ⦃ _ ⦄
      by_cases hd : d0 ≠ dir
      · simp only [u16_bne_true hd, ↓reduceIte]
        step as ⟨ out1, hout1 ⟩
        simp [lift, hinc]
        refine ⟨by omega, by simp [hout1]; omega, fun d n => ?_, by omega⟩
        simp only [hout1, htake, List.mem_append, List.mem_singleton, hmem, u16_ne_iff, not_and, Prod.mk.injEq]
        constructor
        · rintro (⟨h1, h2⟩ | ⟨rfl, rfl⟩)
          · exact ⟨Or.inl h1, h2⟩
          · exact ⟨Or.inr ⟨rfl, rfl⟩, fun h => absurd h hd⟩
        · rintro ⟨h1 | ⟨rfl, rfl⟩, h2⟩
          · exact Or.inl ⟨h1, h2⟩
          · exact Or.inr ⟨rfl, rfl⟩
      · push Not at hd
        by_cases hn : n0 ≠ nm
        · simp only [u16_bne_false hd, u16_bne_true hn, Bool.false_eq_true, ↓reduceIte]
          step as ⟨ out1, hout1 ⟩
          simp [lift, hinc]
          refine ⟨by omega, by simp [hout1]; omega, fun d n => ?_, by omega⟩
          simp only [hout1, htake, List.mem_append, List.mem_singleton, hmem, u16_ne_iff, not_and, Prod.mk.injEq]
          constructor
          · rintro (⟨h1, h2⟩ | ⟨rfl, rfl⟩)
            · exact ⟨Or.inl h1, h2⟩
            · exact ⟨Or.inr ⟨rfl, rfl⟩, fun _ => hn⟩
          · rintro ⟨h1 | ⟨rfl, rfl⟩, h2⟩
            · exact Or.inl ⟨h1, h2⟩
            · exact Or.inr ⟨rfl, rfl⟩
        · push Not at hn
          simp only [u16_bne_false hd, u16_bne_false hn, Bool.false_eq_true, ↓reduceIte]
          simp [lift, hinc]
          refine ⟨by omega, by omega, fun d n => ?_, by omega⟩
          simp only [htake, List.mem_append, List.mem_singleton, hmem, u16_ne_iff, not_and, Prod.mk.injEq]
          constructor
          · rintro ⟨h1, h2⟩; exact ⟨Or.inl h1, h2⟩
          · rintro ⟨h1 | ⟨rfl, rfl⟩, h2⟩
            · exact ⟨h1, h2⟩
            · exact absurd hn (h2 hd)
    · rw [List.getElem?_eq_none (by omega)]
      simp
      have he : i.val = files.val.length := by omega
      rw [he, List.take_length] at hmem
      exact ⟨by omega, fun d n => by simpa using hmem d n⟩
  · exact ⟨by simp, by simp, fun d n => by simp⟩

@[step]
theorem remove_file_range_spec (files : Slice (U16 × U16)) (dir start len : U16) :
    fs_plan.remove_file_range files dir start len ⦃ out =>
      out.val.length ≤ files.val.length ∧
      ∀ d n, (d, n) ∈ out.val ↔ (d, n) ∈ files.val ∧ ¬ (d = dir ∧ InNameRange n start len) ⦄ := by
  unfold fs_plan.remove_file_range fs_plan.remove_file_range_loop
  apply loop.spec_decr_nat (fun s : Usize × alloc.vec.Vec (U16 × U16) => files.val.length - s.1.val)
    (fun s => s.1.val ≤ files.val.length ∧ s.2.val.length ≤ s.1.val ∧
      ∀ d n, (d, n) ∈ s.2.val ↔ (d, n) ∈ files.val.take s.1.val ∧ ¬ (d = dir ∧ InNameRange n start len))
  · rintro ⟨i, out⟩ ⟨hi, hlen, hmem⟩
    dsimp only at hi hlen hmem
    unfold fs_plan.remove_file_range_loop.body
    simp only [core.slice.Slice.get, core.slice.index.Usize.get, Slice.getElem?_Usize_eq]
    by_cases hlt : i.val < files.val.length
    · rw [List.getElem?_eq_getElem hlt]
      simp only [bind_ok]
      have htake : files.val.take (i.val + 1) = files.val.take i.val ++ [files.val[i.val]] := by
        rw [List.take_add_one, List.getElem?_eq_getElem hlt]; rfl
      have hinc : (core.num.Usize.saturating_add i 1#usize).val = i.val + 1 :=
        saturating_add_one (by have := files.property; scalar_tac)
      have hroom : out.val.length < Usize.max := by have := files.property; scalar_tac
      rcases hp : files.val[i.val] with ⟨d0, n0⟩
      rw [hp] at htake
      change (do
        let out1 ← if (d0 != dir) = true then alloc.vec.Vec.push out (d0, n0)
          else do
            let b ← fs_plan.in_name_range n0 start len
            if b = true then ok out else alloc.vec.Vec.push out (d0, n0)
        let i1 ← lift (core.num.Usize.saturating_add i 1#usize)
        ok (ControlFlow.cont (i1, out1))) ⦃ _ ⦄
      by_cases hd : d0 ≠ dir
      · simp only [u16_bne_true hd, ↓reduceIte]
        step as ⟨ out1, hout1 ⟩
        simp [lift, hinc]
        refine ⟨by omega, by simp [hout1]; omega, fun d n => ?_, by omega⟩
        simp only [hout1, htake, List.mem_append, List.mem_singleton, hmem, not_and, Prod.mk.injEq]
        constructor
        · rintro (⟨h1, h2⟩ | ⟨rfl, rfl⟩)
          · exact ⟨Or.inl h1, h2⟩
          · exact ⟨Or.inr ⟨rfl, rfl⟩, fun h => absurd h hd⟩
        · rintro ⟨h1 | ⟨rfl, rfl⟩, h2⟩
          · exact Or.inl ⟨h1, h2⟩
          · exact Or.inr ⟨rfl, rfl⟩
      · push Not at hd
        simp only [u16_bne_false hd, Bool.false_eq_true, ↓reduceIte]
        step as ⟨ b, hb ⟩
        by_cases hbt : b = true
        · simp [hbt, lift, hinc]
          refine ⟨by omega, by omega, fun d n => ?_, by omega⟩
          simp only [htake, List.mem_append, List.mem_singleton, hmem, not_and, Prod.mk.injEq]
          constructor
          · rintro ⟨h1, h2⟩; exact ⟨Or.inl h1, h2⟩
          · rintro ⟨h1 | ⟨rfl, rfl⟩, h2⟩
            · exact ⟨h1, h2⟩
            · exact absurd (hb.mp hbt) (h2 hd)
        · simp only [hbt, Bool.false_eq_true, ↓reduceIte]
          step as ⟨ out1, hout1 ⟩
          simp [lift, hinc]
          refine ⟨by omega, by simp [hout1]; omega, fun d n => ?_, by omega⟩
          simp only [hout1, htake, List.mem_append, List.mem_singleton, hmem, not_and, Prod.mk.injEq]
          constructor
          · rintro (⟨h1, h2⟩ | ⟨rfl, rfl⟩)
            · exact ⟨Or.inl h1, h2⟩
            · exact ⟨Or.inr ⟨rfl, rfl⟩, fun _ hr => hbt (hb.mpr hr)⟩
          · rintro ⟨h1 | ⟨rfl, rfl⟩, h2⟩
            · exact Or.inl ⟨h1, h2⟩
            · exact Or.inr ⟨rfl, rfl⟩
    · rw [List.getElem?_eq_none (by omega)]
      simp
      have he : i.val = files.val.length := by omega
      rw [he, List.take_length] at hmem
      exact ⟨by omega, fun d n => by simpa using hmem d n⟩
  · exact ⟨by simp, by simp, fun d n => by simp⟩

/-- Unique child binding per `(parent, nm)` in `dir_entries`. -/
def UniqEntries (entries : List (U16 × U16 × U16)) : Prop :=
  ∀ p n c1 c2, (p, n, c1) ∈ entries → (p, n, c2) ∈ entries → c1 = c2

@[step]
theorem lookup_dir_entry_spec (entries : Slice (U16 × U16 × U16)) (parent nm : U16)
    (huniq : UniqEntries entries.val) :
    fs_plan.lookup_dir_entry entries parent nm ⦃ o =>
      ∀ c, o = some c ↔ (parent, nm, c) ∈ entries.val ⦄ := by
  unfold fs_plan.lookup_dir_entry fs_plan.lookup_dir_entry_loop
  apply loop.spec_decr_nat (fun i : Usize => entries.val.length - i.val)
    (fun i : Usize => i.val ≤ entries.val.length ∧
      ∀ j (hj : j < entries.val.length), j < i.val →
        ¬ (entries.val[j].1 = parent ∧ entries.val[j].2.1 = nm))
  · intro i ⟨hi, hpre⟩
    unfold fs_plan.lookup_dir_entry_loop.body
    simp only [core.slice.Slice.get, core.slice.index.Usize.get, Slice.getElem?_Usize_eq]
    by_cases hlt : i.val < entries.val.length
    · rw [List.getElem?_eq_getElem hlt]
      have hinc : (core.num.Usize.saturating_add i 1#usize).val = i.val + 1 :=
        saturating_add_one (by have := entries.property; scalar_tac)
      rcases hp : entries.val[i.val] with ⟨p, n, c0⟩
      by_cases hpe : p = parent
      · by_cases hne : n = nm
        · simp [hpe, hne]
          have hm0 : (parent, nm, c0) ∈ entries.val := by
            rw [← hpe, ← hne, ← hp]; exact List.getElem_mem hlt
          intro c
          exact ⟨fun h => by rw [← h]; exact hm0, fun hm => huniq parent nm c0 c hm0 hm⟩
        · simp [hpe, hne, lift, hinc]
          refine ⟨by omega, ?_, by omega⟩
          intro j hj hji h1 h2
          have h2u : entries.val[j].2.1 = nm := UScalar.eq_of_val_eq h2
          by_cases hji' : j < i.val
          · exact hpre j hj hji' ⟨h1, h2u⟩
          · have : j = i.val := by omega
            subst this; rw [hp] at h2u; exact hne h2u
      · simp [hpe, lift, hinc]
        refine ⟨by omega, ?_, by omega⟩
        intro j hj hji h1 h2
        have h2u : entries.val[j].2.1 = nm := UScalar.eq_of_val_eq h2
        by_cases hji' : j < i.val
        · exact hpre j hj hji' ⟨h1, h2u⟩
        · have : j = i.val := by omega
          subst this; rw [hp] at h1; exact hpe h1
    · rw [List.getElem?_eq_none (by omega)]
      simp
      intro c hm
      obtain ⟨k, hk, hkeq⟩ := List.getElem_of_mem hm
      have h1 : entries.val[k].1 = parent ∧ entries.val[k].2.1 = nm := by rw [hkeq]; exact ⟨rfl, rfl⟩
      exact hpre k hk (by omega) h1
  · exact ⟨by simp, fun _ _ hj => by simp at hj⟩

@[step]
theorem unbind_dir_entry_spec (entries : Slice (U16 × U16 × U16)) (parent nm : U16) :
    fs_plan.unbind_dir_entry entries parent nm ⦃ out =>
      out.val.length ≤ entries.val.length ∧
      ∀ p n c, (p, n, c) ∈ out.val ↔ (p, n, c) ∈ entries.val ∧ ¬ (p = parent ∧ n = nm) ⦄ := by
  unfold fs_plan.unbind_dir_entry fs_plan.unbind_dir_entry_loop
  apply loop.spec_decr_nat
    (fun s : Usize × alloc.vec.Vec (U16 × U16 × U16) => entries.val.length - s.1.val)
    (fun s => s.1.val ≤ entries.val.length ∧ s.2.val.length ≤ s.1.val ∧
      ∀ p n c, (p, n, c) ∈ s.2.val ↔ (p, n, c) ∈ entries.val.take s.1.val ∧ ¬ (p = parent ∧ n = nm))
  · rintro ⟨i, out⟩ ⟨hi, hlen, hmem⟩
    dsimp only at hi hlen hmem
    unfold fs_plan.unbind_dir_entry_loop.body
    simp only [core.slice.Slice.get, core.slice.index.Usize.get, Slice.getElem?_Usize_eq]
    by_cases hlt : i.val < entries.val.length
    · rw [List.getElem?_eq_getElem hlt]
      simp only [bind_ok]
      have htake : entries.val.take (i.val + 1) = entries.val.take i.val ++ [entries.val[i.val]] := by
        rw [List.take_add_one, List.getElem?_eq_getElem hlt]; rfl
      have hinc : (core.num.Usize.saturating_add i 1#usize).val = i.val + 1 :=
        saturating_add_one (by have := entries.property; scalar_tac)
      have hroom : out.val.length < Usize.max := by have := entries.property; scalar_tac
      rcases hp : entries.val[i.val] with ⟨p0, n0, c0⟩
      rw [hp] at htake
      change (do
        let out1 ← if (p0 != parent) = true then alloc.vec.Vec.push out (p0, n0, c0)
          else if (n0 != nm) = true then alloc.vec.Vec.push out (p0, n0, c0)
          else ok out
        let i1 ← lift (core.num.Usize.saturating_add i 1#usize)
        ok (ControlFlow.cont (i1, out1))) ⦃ _ ⦄
      by_cases hpne : p0 ≠ parent
      · simp only [u16_bne_true hpne, ↓reduceIte]
        step as ⟨ out1, hout1 ⟩
        simp [lift, hinc]
        refine ⟨by omega, by simp [hout1]; omega, fun p n c => ?_, by omega⟩
        simp only [hout1, htake, List.mem_append, List.mem_singleton, hmem, u16_ne_iff, not_and, Prod.mk.injEq]
        constructor
        · rintro (⟨h1, h2⟩ | ⟨rfl, rfl, rfl⟩)
          · exact ⟨Or.inl h1, h2⟩
          · exact ⟨Or.inr ⟨rfl, rfl, rfl⟩, fun h => absurd h hpne⟩
        · rintro ⟨h1 | ⟨rfl, rfl, rfl⟩, h2⟩
          · exact Or.inl ⟨h1, h2⟩
          · exact Or.inr ⟨rfl, rfl, rfl⟩
      · push Not at hpne
        by_cases hnne : n0 ≠ nm
        · simp only [u16_bne_false hpne, u16_bne_true hnne, Bool.false_eq_true, ↓reduceIte]
          step as ⟨ out1, hout1 ⟩
          simp [lift, hinc]
          refine ⟨by omega, by simp [hout1]; omega, fun p n c => ?_, by omega⟩
          simp only [hout1, htake, List.mem_append, List.mem_singleton, hmem, u16_ne_iff, not_and, Prod.mk.injEq]
          constructor
          · rintro (⟨h1, h2⟩ | ⟨rfl, rfl, rfl⟩)
            · exact ⟨Or.inl h1, h2⟩
            · exact ⟨Or.inr ⟨rfl, rfl, rfl⟩, fun _ => hnne⟩
          · rintro ⟨h1 | ⟨rfl, rfl, rfl⟩, h2⟩
            · exact Or.inl ⟨h1, h2⟩
            · exact Or.inr ⟨rfl, rfl, rfl⟩
        · push Not at hnne
          simp only [u16_bne_false hpne, u16_bne_false hnne, Bool.false_eq_true, ↓reduceIte]
          simp [lift, hinc]
          refine ⟨by omega, by omega, fun p n c => ?_, by omega⟩
          simp only [htake, List.mem_append, List.mem_singleton, hmem, u16_ne_iff, not_and, Prod.mk.injEq]
          constructor
          · rintro ⟨h1, h2⟩; exact ⟨Or.inl h1, h2⟩
          · rintro ⟨h1 | ⟨rfl, rfl, rfl⟩, h2⟩
            · exact ⟨h1, h2⟩
            · exact absurd hnne (h2 hpne)
    · rw [List.getElem?_eq_none (by omega)]
      simp
      have he : i.val = entries.val.length := by omega
      rw [he, List.take_length] at hmem
      exact ⟨by omega, fun p n c => by simpa using hmem p n c⟩
  · exact ⟨by simp, by simp, fun p n c => by simp⟩

@[step]
theorem bind_dir_entry_spec (entries : Slice (U16 × U16 × U16)) (parent nm child : U16)
    (hroom : entries.val.length < Usize.max) :
    fs_plan.bind_dir_entry entries parent nm child ⦃ out =>
      out.val.length ≤ entries.val.length + 1 ∧
      ∀ p n c, (p, n, c) ∈ out.val ↔
        (p = parent ∧ n = nm ∧ c = child) ∨ ((p, n, c) ∈ entries.val ∧ ¬ (p = parent ∧ n = nm)) ⦄ := by
  unfold fs_plan.bind_dir_entry
  step as ⟨ u, hulen, humem ⟩
  have hroom' : u.val.length < Usize.max := by omega
  step as ⟨ out, hout ⟩
  refine ⟨by simp [hout]; omega, fun p n c => ?_⟩
  rw [hout, List.mem_append, List.mem_singleton, humem]
  constructor
  · rintro (h | h)
    · exact Or.inr h
    · cases h; exact Or.inl ⟨rfl, rfl, rfl⟩
  · rintro (⟨rfl, rfl, rfl⟩ | h)
    · exact Or.inr rfl
    · exact Or.inl h

/-! ## Refinement between `BarrierState` and `ModelState` -/

/-- `st` refines `m` at step `k` (with size bounds linear in `k`). -/
structure Refines (k : Nat) (st : fs_plan.BarrierState) (m : ModelState) : Prop where
  unsynced_len : st.unsynced_files.val.length ≤ k
  dirty_len : st.dirty_dirs.val.length ≤ 2 * k
  readonly_len : st.readonly_dirs.val.length ≤ k
  entries_len : st.dir_entries.val.length ≤ 2 * k
  unsynced_iff : ∀ d n, (d, n) ∈ st.unsynced_files.val ↔ m.unsynced d n
  dirty_iff : ∀ d, d ∈ st.dirty_dirs.val ↔ m.dirty d
  readonly_iff : ∀ d, d ∈ st.readonly_dirs.val ↔ m.readonly d
  entry_uniq : UniqEntries st.dir_entries.val
  entry_iff : ∀ p n c, (p, n, c) ∈ st.dir_entries.val ↔ m.entry p n = some c

theorem refines_empty :
    Refines 0
      { unsynced_files := alloc.vec.Vec.new (U16 × U16)
        dirty_dirs := alloc.vec.Vec.new U16
        readonly_dirs := alloc.vec.Vec.new U16
        dir_entries := alloc.vec.Vec.new (U16 × U16 × U16) }
      ModelState.empty where
  unsynced_len := by simp
  dirty_len := by simp
  readonly_len := by simp
  entries_len := by simp
  unsynced_iff := by simp [ModelState.empty]
  dirty_iff := by simp [ModelState.empty]
  readonly_iff := by simp [ModelState.empty]
  entry_uniq := fun _ _ _ _ h => by simp at h
  entry_iff := by simp [ModelState.empty]

private theorem uniq_of_iff {l : List (U16 × U16 × U16)} {f : U16 → U16 → Option U16}
    (h : ∀ p n c, (p, n, c) ∈ l ↔ f p n = some c) : UniqEntries l := by
  intro p n c1 c2 h1 h2
  have e1 := (h p n c1).mp h1
  have e2 := (h p n c2).mp h2
  rw [e1] at e2
  exact Option.some.inj e2

theorem check_published_entry_spec {k : Nat} {st : fs_plan.BarrierState} {m : ModelState}
    (href : Refines k st m) (dir nm : U16) (op_index : Usize) :
    fs_plan.check_published_entry st dir nm op_index ⦃ r =>
      r = .Ok () ↔ EntryClean m dir nm ⦄ := by
  unfold fs_plan.check_published_entry EntryClean
  step as ⟨ b, hb ⟩
  simp only [deref_val, href.unsynced_iff] at hb
  by_cases hbt : b = true
  · simp only [hbt, ↓reduceIte, WP.spec_ok, reduceCtorEq, false_iff, not_and]
    intro hnu
    exact absurd (hb.mp hbt) hnu
  · simp only [hbt, Bool.false_eq_true, ↓reduceIte]
    have hnu : ¬ m.unsynced dir nm := fun hm => hbt (hb.mpr hm)
    step with lookup_dir_entry_spec (alloc.vec.Vec.deref st.dir_entries) dir nm (by simpa using href.entry_uniq)
      as ⟨ o, ho ⟩
    simp only [deref_val, href.entry_iff] at ho
    cases o with
    | none =>
      simp only [WP.spec_ok, true_iff]
      refine ⟨hnu, fun child hch => ?_⟩
      have := (ho child).mpr hch
      cases this
    | some child =>
      have hch : m.entry dir nm = some child := (ho child).mp rfl
      simp only
      step as ⟨ b1, hb1 ⟩
      simp only [deref_val, href.dirty_iff] at hb1
      by_cases hb1t : b1 = true
      · simp only [hb1t, ↓reduceIte, WP.spec_ok, reduceCtorEq, false_iff]
        rintro ⟨_, hall⟩
        exact (hall child hch).1 (hb1.mp hb1t)
      · simp only [hb1t, Bool.false_eq_true, ↓reduceIte]
        have hnd : ¬ m.dirty child := fun hm => hb1t (hb1.mpr hm)
        step as ⟨ b2, hb2 ⟩
        simp only [deref_val] at hb2
        by_cases hb2t : b2 = true
        · simp only [hb2t, ↓reduceIte, WP.spec_ok, reduceCtorEq, false_iff]
          rintro ⟨_, hall⟩
          obtain ⟨n', hn'⟩ := hb2.mp hb2t
          exact (hall child hch).2 n' ((href.unsynced_iff child n').mp hn')
        · simp only [hb2t, Bool.false_eq_true, ↓reduceIte, WP.spec_ok, true_iff]
          refine ⟨hnu, fun c' hc' => ?_⟩
          rw [hch] at hc'
          cases hc'
          refine ⟨hnd, fun n' hm => ?_⟩
          exact hb2t (hb2.mpr ⟨n', (href.unsynced_iff child n').mpr hm⟩)

private theorem try_branch_ok {T E : Type} (x : T) :
    core.result.Result.Insts.CoreOpsTry.branch (core.result.Result.Ok x : core.result.Result T E) =
      ok (core.ops.control_flow.ControlFlow.Continue x) := rfl

private theorem try_branch_err {T E : Type} (e : E) :
    core.result.Result.Insts.CoreOpsTry.branch (core.result.Result.Err e : core.result.Result T E) =
      ok (core.ops.control_flow.ControlFlow.Break (core.result.Result.Err e)) := rfl

private theorem from_residual_err {T E : Type} (e : E) :
    core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual T
      (core.convert.FromSame E) (core.result.Result.Err e) =
      ok (core.result.Result.Err e) := by
  simp [core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual]

theorem step_rename_spec {k : Nat} {st : fs_plan.BarrierState} {m : ModelState}
    (href : Refines k st m) (src_dir src_name dst_dir dst_name : U16) (op_index : Usize)
    (roots : Slice U16) (hroom : 2 * k + 2 ≤ Usize.max) :
    fs_plan.step_rename st src_dir src_name dst_dir dst_name op_index roots ⦃ r =>
      match modelStepRename roots.val m src_dir src_name dst_dir dst_name with
      | none => ∃ e, r = .Err e
      | some m' => ∃ st', r = .Ok st' ∧ Refines (k + 1) st' m' ⦄ := by
  have hr_dirty1 : st.dirty_dirs.val.length < Usize.max := by have := href.dirty_len; omega
  have hr_ent : st.dir_entries.val.length < Usize.max := by have := href.entries_len; omega
  have finish_ok : ∀ (moved : Option U16), (∀ c, moved = some c ↔ m.entry src_dir src_name = some c) →
      (do
        let s1 := alloc.vec.Vec.deref st.dir_entries
        let cleared ← fs_plan.unbind_dir_entry s1 src_dir src_name
        let v ← match moved with
          | none => fs_plan.unbind_dir_entry (alloc.vec.Vec.deref cleared) dst_dir dst_name
          | some child => fs_plan.bind_dir_entry (alloc.vec.Vec.deref cleared) dst_dir dst_name child
        let v1 ← fs_plan.add_dir st.dirty_dirs src_dir
        let v2 ← fs_plan.add_dir v1 dst_dir
        ok (core.result.Result.Ok { st with dirty_dirs := v2, dir_entries := v } :
          core.result.Result fs_plan.BarrierState fs_plan.WellFormedError)) ⦃ r =>
        ∃ st', r = .Ok st' ∧ Refines (k + 1) st' { m with
          dirty := fun d => m.dirty d ∨ d = src_dir ∨ d = dst_dir
          entry := setEntry (setEntry m.entry src_dir src_name none) dst_dir dst_name (m.entry src_dir src_name) } ⦄ := by
    intro moved hmoved
    have hmeq : moved = m.entry src_dir src_name := by
      cases moved with
      | none =>
        cases h : m.entry src_dir src_name with
        | none => rfl
        | some c => exact absurd ((hmoved c).mpr h) (by simp)
      | some c => exact ((hmoved c).mp rfl).symm
    subst hmeq
    step as ⟨ cleared, hcl_len, hcl_mem ⟩
    simp only [deref_val] at hcl_len hcl_mem
    have hcl_room : (alloc.vec.Vec.deref cleared).val.length < Usize.max := by simp; omega
    have hcl_iff : ∀ p n c, (p, n, c) ∈ cleared.val ↔
        setEntry m.entry src_dir src_name none p n = some c := by
      intro p n c
      rw [hcl_mem, href.entry_iff]
      unfold setEntry
      split_ifs with h <;> simp_all
    cases hmv : m.entry src_dir src_name with
    | none =>
      simp only
      step as ⟨ v, hv_len, hv_mem ⟩
      simp only [deref_val] at hv_len hv_mem
      step as ⟨ v1, hv1_len, hv1_mem ⟩
      have hr_dirty2 : v1.val.length < Usize.max := by have := href.dirty_len; omega
      step as ⟨ v2, hv2_len, hv2_mem ⟩
      refine ⟨_, rfl, ?_⟩
      have hv_iff : ∀ p n c, (p, n, c) ∈ v.val ↔
          setEntry (setEntry m.entry src_dir src_name none) dst_dir dst_name none p n = some c := by
        intro p n c
        rw [hv_mem, hcl_iff]
        unfold setEntry
        split_ifs <;> simp_all
      exact {
        unsynced_len := by dsimp only; have := href.unsynced_len; omega
        dirty_len := by dsimp only; have := href.dirty_len; omega
        readonly_len := by dsimp only; have := href.readonly_len; omega
        entries_len := by dsimp only; have := href.entries_len; omega
        unsynced_iff := href.unsynced_iff
        dirty_iff := fun d => by dsimp only; rw [hv2_mem, hv1_mem, href.dirty_iff]; tauto
        readonly_iff := href.readonly_iff
        entry_uniq := uniq_of_iff hv_iff
        entry_iff := hv_iff
      }
    | some child =>
      simp only
      step with bind_dir_entry_spec (alloc.vec.Vec.deref cleared) dst_dir dst_name child hcl_room
        as ⟨ v, hv_len, hv_mem ⟩
      simp only [deref_val] at hv_len hv_mem
      step as ⟨ v1, hv1_len, hv1_mem ⟩
      have hr_dirty2 : v1.val.length < Usize.max := by have := href.dirty_len; omega
      step as ⟨ v2, hv2_len, hv2_mem ⟩
      refine ⟨_, rfl, ?_⟩
      have hv_iff : ∀ p n c, (p, n, c) ∈ v.val ↔
          setEntry (setEntry m.entry src_dir src_name none) dst_dir dst_name (some child) p n = some c := by
        intro p n c
        rw [hv_mem, hcl_iff]
        unfold setEntry
        by_cases h : p = dst_dir ∧ n = dst_name
        · simp [h, eq_comm]
        · simp [h]; tauto
      exact {
        unsynced_len := by dsimp only; have := href.unsynced_len; omega
        dirty_len := by dsimp only; have := href.dirty_len; omega
        readonly_len := by dsimp only; have := href.readonly_len; omega
        entries_len := by dsimp only; have := href.entries_len; omega
        unsynced_iff := href.unsynced_iff
        dirty_iff := fun d => by dsimp only; rw [hv2_mem, hv1_mem, href.dirty_iff]; tauto
        readonly_iff := href.readonly_iff
        entry_uniq := uniq_of_iff hv_iff
        entry_iff := hv_iff
      }
  unfold fs_plan.step_rename modelStepRename
  step with lookup_dir_entry_spec (alloc.vec.Vec.deref st.dir_entries) src_dir src_name
    (by simpa using href.entry_uniq) as ⟨ moved, hmoved ⟩
  simp only [deref_val, href.entry_iff] at hmoved
  have hmeq : moved = m.entry src_dir src_name := by
    cases moved with
    | none =>
      cases h : m.entry src_dir src_name with
      | none => rfl
      | some c => exact absurd ((hmoved c).mpr h) (by simp)
    | some c => exact ((hmoved c).mp rfl).symm
  by_cases hne : src_dir ≠ dst_dir
  · simp only [u16_bne_true hne, ↓reduceIte]
    cases hm_eq : moved with
    | none =>
      have hm_none : m.entry src_dir src_name = none := by rw [← hmeq, hm_eq]
      simp only [hm_none, reduceCtorEq, false_and, exists_false, and_false, ↓reduceIte]
      step as ⟨ bpub, hbpub ⟩
      by_cases hpub : bpub = true
      · simp only [hpub, ↓reduceIte]
        have hdst_in : dst_dir ∈ roots.val := hbpub.mp hpub
        step with check_published_entry_spec href src_dir src_name op_index as ⟨ cr, hcr ⟩
        cases cr with
        | Ok u =>
          cases u
          have hclean : EntryClean m src_dir src_name := hcr.mp rfl
          simp only [try_branch_ok, hdst_in, hclean, not_true_eq_false, and_false, ↓reduceIte]
          simpa [hm_eq, hm_none] using finish_ok none (by simpa [hm_eq] using hmoved)
        | Err e =>
          have hnclean : ¬ EntryClean m src_dir src_name := fun hc => by cases hcr.mpr hc
          simp [try_branch_err, from_residual_err, hdst_in, hnclean]
      · simp only [hpub, Bool.false_eq_true, ↓reduceIte]
        have hdst_out : dst_dir ∉ roots.val := fun hi => hpub (hbpub.mpr hi)
        simp only [hdst_out, false_and, ↓reduceIte]
        simpa [hm_eq, hm_none] using finish_ok none (by simpa [hm_eq] using hmoved)
    | some child =>
      have hm_some : m.entry src_dir src_name = some child := by rw [← hmeq, hm_eq]
      simp only
      step as ⟨ bro, hbro ⟩
      simp only [deref_val, href.readonly_iff] at hbro
      by_cases hrot : bro = true
      · have hro : m.readonly child := hbro.mp hrot
        simp [hrot, hne, hm_some, hro]
      · have hnro : ¬ m.readonly child := fun hr => hrot (hbro.mpr hr)
        have hcond2 : ¬ (src_dir ≠ dst_dir ∧ ∃ c, m.entry src_dir src_name = some c ∧ m.readonly c) := by
          rintro ⟨_, c, hc, hr⟩
          rw [hm_some] at hc; cases hc; exact hnro hr
        simp only [hrot, Bool.false_eq_true, hcond2, ↓reduceIte]
        step as ⟨ bpub, hbpub ⟩
        by_cases hpub : bpub = true
        · have hdst_in : dst_dir ∈ roots.val := hbpub.mp hpub
          simp only [hpub, ↓reduceIte]
          step with check_published_entry_spec href src_dir src_name op_index as ⟨ cr, hcr ⟩
          cases cr with
          | Ok u =>
            cases u
            have hclean : EntryClean m src_dir src_name := hcr.mp rfl
            simp only [try_branch_ok, hdst_in, hclean, not_true_eq_false, and_false, ↓reduceIte]
            simpa [hm_eq, hm_some] using finish_ok (some child) (by simpa [hm_eq] using hmoved)
          | Err e =>
            have hnclean : ¬ EntryClean m src_dir src_name := fun hc => by cases hcr.mpr hc
            simp [try_branch_err, from_residual_err, hdst_in, hnclean]
        · have hdst_out : dst_dir ∉ roots.val := fun hi => hpub (hbpub.mpr hi)
          simp only [hpub, Bool.false_eq_true, hdst_out, false_and, ↓reduceIte]
          simpa [hm_eq, hm_some] using finish_ok (some child) (by simpa [hm_eq] using hmoved)
  · push Not at hne
    subst hne
    simp only [u16_bne_false rfl, Bool.false_eq_true, ne_eq, not_true_eq_false, false_and,
      ↓reduceIte]
    step with contains_dir_spec roots src_dir as ⟨ bpub, hbpub ⟩
    by_cases hpub : bpub = true
    · have hdst_in : src_dir ∈ roots.val := hbpub.mp hpub
      simp only [hpub, ↓reduceIte]
      step with check_published_entry_spec href src_dir src_name op_index as ⟨ cr, hcr ⟩
      cases cr with
      | Ok u =>
        cases u
        have hclean : EntryClean m src_dir src_name := hcr.mp rfl
        simp only [try_branch_ok, hdst_in, hclean, not_true_eq_false, and_false, ↓reduceIte]
        simp only [bind_ok]
        exact finish_ok moved hmoved
      | Err e =>
        have hnclean : ¬ EntryClean m src_dir src_name := fun hc => by cases hcr.mpr hc
        simp [try_branch_err, from_residual_err, hdst_in, hnclean]
    · have hdst_out : src_dir ∉ roots.val := fun hi => hpub (hbpub.mpr hi)
      simp only [hpub, Bool.false_eq_true, hdst_out, false_and, ↓reduceIte]
      exact finish_ok moved hmoved

theorem step_delete_spec {k : Nat} {st : fs_plan.BarrierState} {m : ModelState}
    (href : Refines k st m) (dir nm : U16) (op_index : Usize)
    (roots : Slice U16) (hroom : 2 * k + 2 ≤ Usize.max) :
    fs_plan.step_delete st dir nm op_index roots ⦃ r =>
      match modelStepDelete roots.val m dir nm with
      | none => ∃ e, r = .Err e
      | some m' => ∃ st', r = .Ok st' ∧ Refines (k + 1) st' m' ⦄ := by
  unfold fs_plan.step_delete modelStepDelete
  step as ⟨ b0, hb0 ⟩
  by_cases h0 : b0 = true
  · have hdin : dir ∈ roots.val := hb0.mp h0
    simp only [h0, hdin, true_or, ↓reduceIte, WP.spec_ok]
    exact ⟨_, rfl⟩
  · have hdout : dir ∉ roots.val := fun hi => h0 (hb0.mpr hi)
    simp only [h0, Bool.false_eq_true, ↓reduceIte]
    step as ⟨ b1, hb1 ⟩
    simp only [deref_val, href.dirty_iff] at hb1
    by_cases h1 : b1 = true
    · have hdd : m.dirty dir := hb1.mp h1
      simp only [h1, hdd, true_or, or_true, ↓reduceIte, WP.spec_ok]
      exact ⟨_, rfl⟩
    · have hnd : ¬ m.dirty dir := fun hd => h1 (hb1.mpr hd)
      simp only [h1, Bool.false_eq_true, ↓reduceIte]
      step as ⟨ b2, hb2 ⟩
      simp only [deref_val] at hb2
      have hb2' : b2 = true ↔ ∃ r ∈ roots.val, m.dirty r := by
        rw [hb2]; simp [href.dirty_iff]
      by_cases h2 : b2 = true
      · have hrootd : ∃ r ∈ roots.val, m.dirty r := hb2'.mp h2
        simp only [h2, hrootd, or_true, ↓reduceIte, WP.spec_ok]
        exact ⟨_, rfl⟩
      · have hnrootd : ¬ ∃ r ∈ roots.val, m.dirty r := fun hr => h2 (hb2'.mpr hr)
        simp only [h2, Bool.false_eq_true, hdout, hnd, hnrootd, or_self, ↓reduceIte]
        step as ⟨ v, hv_len, hv_mem ⟩
        simp only [deref_val] at hv_len hv_mem
        have hr_d : st.dirty_dirs.val.length < Usize.max := by have := href.dirty_len; omega
        step as ⟨ v1, hv1_len, hv1_mem ⟩
        refine ⟨_, rfl, ?_⟩
        have hv_iff : ∀ p n c, (p, n, c) ∈ v.val ↔ setEntry m.entry dir nm none p n = some c := by
          intro p n c
          rw [hv_mem, href.entry_iff]
          unfold setEntry
          split_ifs <;> simp_all
        exact {
          unsynced_len := by dsimp only; have := href.unsynced_len; omega
          dirty_len := by dsimp only; have := href.dirty_len; omega
          readonly_len := by dsimp only; have := href.readonly_len; omega
          entries_len := by dsimp only; have := href.entries_len; omega
          unsynced_iff := href.unsynced_iff
          dirty_iff := fun d => by dsimp only; rw [hv1_mem, href.dirty_iff]
          readonly_iff := href.readonly_iff
          entry_uniq := uniq_of_iff hv_iff
          entry_iff := hv_iff
        }

theorem step_op_spec {k : Nat} {st : fs_plan.BarrierState} {m : ModelState}
    (href : Refines k st m) (op : fs_plan.Op) (op_index : Usize)
    (roots : Slice U16) (hroom : 2 * k + 2 ≤ Usize.max) :
    fs_plan.step_op st op op_index roots ⦃ r =>
      match modelStep roots.val m op with
      | none => ∃ e, r = .Err e
      | some m' => ∃ st', r = .Ok st' ∧ Refines (k + 1) st' m' ⦄ := by
  have hr_u : st.unsynced_files.val.length < Usize.max := by have := href.unsynced_len; omega
  have hr_d : st.dirty_dirs.val.length < Usize.max := by have := href.dirty_len; omega
  have hr_r : st.readonly_dirs.val.length < Usize.max := by have := href.readonly_len; omega
  have hr_e : (alloc.vec.Vec.deref st.dir_entries).val.length < Usize.max := by
    simp; have := href.entries_len; omega
  cases op with
  | CreateDir parent nm dst_slot mode =>
    unfold fs_plan.step_op modelStep
    step as ⟨ v, hv_len, hv_mem ⟩
    have hr_d1 : v.val.length < Usize.max := by have := href.dirty_len; omega
    step as ⟨ v1, hv1_len, hv1_mem ⟩
    step as ⟨ bro, hbro ⟩
    have hro_step : (if bro then fs_plan.add_dir st.readonly_dirs dst_slot
        else fs_plan.remove_dir (alloc.vec.Vec.deref st.readonly_dirs) dst_slot) ⦃ v2 =>
          v2.val.length ≤ k + 1 ∧
          ∀ d, d ∈ v2.val ↔ if IsReadOnly mode then m.readonly d ∨ d = dst_slot
                            else m.readonly d ∧ d ≠ dst_slot ⦄ := by
      by_cases hbt : bro = true
      · simp only [hbt, ↓reduceIte, hbro.mp hbt]
        step as ⟨ v2, hv2_len, hv2_mem ⟩
        refine ⟨by have := href.readonly_len; omega, fun d => by rw [hv2_mem, href.readonly_iff]⟩
      · have hnf : ¬ IsReadOnly mode := fun hm => hbt (hbro.mpr hm)
        simp only [hbt, Bool.false_eq_true, ↓reduceIte, hnf]
        step as ⟨ v2, hv2_len, hv2_mem ⟩
        simp only [deref_val] at hv2_len hv2_mem
        refine ⟨by have := href.readonly_len; omega, fun d => by rw [hv2_mem, href.readonly_iff]⟩
    step with hro_step as ⟨ v2, hv2_len, hv2_mem ⟩
    step with bind_dir_entry_spec (alloc.vec.Vec.deref st.dir_entries) parent nm dst_slot hr_e
      as ⟨ v3, hv3_len, hv3_mem ⟩
    simp only [deref_val] at hv3_len hv3_mem
    refine ⟨_, rfl, ?_⟩
    have hv3_iff : ∀ p n c, (p, n, c) ∈ v3.val ↔
        setEntry m.entry parent nm (some dst_slot) p n = some c := by
      intro p n c
      rw [hv3_mem, href.entry_iff]
      unfold setEntry
      by_cases h : p = parent ∧ n = nm
      · simp [h, eq_comm]
      · simp [h]; tauto
    exact {
      unsynced_len := by dsimp only; have := href.unsynced_len; omega
      dirty_len := by dsimp only; have := href.dirty_len; omega
      readonly_len := hv2_len
      entries_len := by dsimp only; have := href.entries_len; omega
      unsynced_iff := href.unsynced_iff
      dirty_iff := fun d => by dsimp only; rw [hv1_mem, hv_mem, href.dirty_iff]; tauto
      readonly_iff := hv2_mem
      entry_uniq := uniq_of_iff hv3_iff
      entry_iff := hv3_iff
    }
  | WriteTemp dir nm content mode =>
    unfold fs_plan.step_op modelStep
    step as ⟨ v, hv_len, hv_mem ⟩
    step as ⟨ v1, hv1_len, hv1_mem ⟩
    exact ⟨_, rfl, {
      unsynced_len := by dsimp only; have := href.unsynced_len; omega
      dirty_len := by dsimp only; have := href.dirty_len; omega
      readonly_len := by dsimp only; have := href.readonly_len; omega
      entries_len := by dsimp only; have := href.entries_len; omega
      unsynced_iff := fun d n => by dsimp only; rw [hv_mem, href.unsynced_iff]
      dirty_iff := fun d => by dsimp only; rw [hv1_mem, href.dirty_iff]
      readonly_iff := href.readonly_iff
      entry_uniq := href.entry_uniq
      entry_iff := href.entry_iff
    }⟩
  | HardLink src_dir src_name dst_dir dst_name =>
    unfold fs_plan.step_op modelStep
    step as ⟨ v, hv_len, hv_mem ⟩
    step as ⟨ v1, hv1_len, hv1_mem ⟩
    exact ⟨_, rfl, {
      unsynced_len := by dsimp only; have := href.unsynced_len; omega
      dirty_len := by dsimp only; have := href.dirty_len; omega
      readonly_len := by dsimp only; have := href.readonly_len; omega
      entries_len := by dsimp only; have := href.entries_len; omega
      unsynced_iff := fun d n => by dsimp only; rw [hv_mem, href.unsynced_iff]
      dirty_iff := fun d => by dsimp only; rw [hv1_mem, href.dirty_iff]
      readonly_iff := href.readonly_iff
      entry_uniq := href.entry_uniq
      entry_iff := href.entry_iff
    }⟩
  | Symlink dir nm target =>
    unfold fs_plan.step_op modelStep
    step as ⟨ v, hv_len, hv_mem ⟩
    exact ⟨_, rfl, {
      unsynced_len := by dsimp only; have := href.unsynced_len; omega
      dirty_len := by dsimp only; have := href.dirty_len; omega
      readonly_len := by dsimp only; have := href.readonly_len; omega
      entries_len := by dsimp only; have := href.entries_len; omega
      unsynced_iff := href.unsynced_iff
      dirty_iff := fun d => by dsimp only; rw [hv_mem, href.dirty_iff]
      readonly_iff := href.readonly_iff
      entry_uniq := href.entry_uniq
      entry_iff := href.entry_iff
    }⟩
  | SetFileMode dir nm mode =>
    unfold fs_plan.step_op modelStep
    step as ⟨ v, hv_len, hv_mem ⟩
    exact ⟨_, rfl, {
      unsynced_len := by dsimp only; have := href.unsynced_len; omega
      dirty_len := by dsimp only; have := href.dirty_len; omega
      readonly_len := by dsimp only; have := href.readonly_len; omega
      entries_len := by dsimp only; have := href.entries_len; omega
      unsynced_iff := fun d n => by dsimp only; rw [hv_mem, href.unsynced_iff]
      dirty_iff := href.dirty_iff
      readonly_iff := href.readonly_iff
      entry_uniq := href.entry_uniq
      entry_iff := href.entry_iff
    }⟩
  | SetDirMode dir mode =>
    unfold fs_plan.step_op modelStep
    step as ⟨ v, hv_len, hv_mem ⟩
    step as ⟨ bro, hbro ⟩
    by_cases hbt : bro = true
    · simp only [hbt, ↓reduceIte, hbro.mp hbt]
      step as ⟨ v1, hv1_len, hv1_mem ⟩
      exact ⟨_, rfl, {
        unsynced_len := by dsimp only; have := href.unsynced_len; omega
        dirty_len := by dsimp only; have := href.dirty_len; omega
        readonly_len := by dsimp only; have := href.readonly_len; omega
        entries_len := by dsimp only; have := href.entries_len; omega
        unsynced_iff := href.unsynced_iff
        dirty_iff := fun d => by dsimp only; rw [hv_mem, href.dirty_iff]
        readonly_iff := fun d => by dsimp only; rw [hv1_mem, href.readonly_iff]
        entry_uniq := href.entry_uniq
        entry_iff := href.entry_iff
      }⟩
    · have hnf : ¬ IsReadOnly mode := fun hm => hbt (hbro.mpr hm)
      simp only [hbt, Bool.false_eq_true, ↓reduceIte, hnf]
      step as ⟨ v1, hv1_len, hv1_mem ⟩
      simp only [deref_val] at hv1_len hv1_mem
      exact ⟨_, rfl, {
        unsynced_len := by dsimp only; have := href.unsynced_len; omega
        dirty_len := by dsimp only; have := href.dirty_len; omega
        readonly_len := by dsimp only; have := href.readonly_len; omega
        entries_len := by dsimp only; have := href.entries_len; omega
        unsynced_iff := href.unsynced_iff
        dirty_iff := fun d => by dsimp only; rw [hv_mem, href.dirty_iff]
        readonly_iff := fun d => by dsimp only; rw [hv1_mem, href.readonly_iff]
        entry_uniq := href.entry_uniq
        entry_iff := href.entry_iff
      }⟩
  | SyncFile dir nm =>
    unfold fs_plan.step_op modelStep
    step as ⟨ v, hv_len, hv_mem ⟩
    simp only [deref_val] at hv_len hv_mem
    exact ⟨_, rfl, {
      unsynced_len := by dsimp only; have := href.unsynced_len; omega
      dirty_len := by dsimp only; have := href.dirty_len; omega
      readonly_len := by dsimp only; have := href.readonly_len; omega
      entries_len := by dsimp only; have := href.entries_len; omega
      unsynced_iff := fun d n => by dsimp only; rw [hv_mem, href.unsynced_iff]
      dirty_iff := href.dirty_iff
      readonly_iff := href.readonly_iff
      entry_uniq := href.entry_uniq
      entry_iff := href.entry_iff
    }⟩
  | SyncFiles dir start len =>
    unfold fs_plan.step_op modelStep
    step as ⟨ v, hv_len, hv_mem ⟩
    simp only [deref_val] at hv_len hv_mem
    exact ⟨_, rfl, {
      unsynced_len := by dsimp only; have := href.unsynced_len; omega
      dirty_len := by dsimp only; have := href.dirty_len; omega
      readonly_len := by dsimp only; have := href.readonly_len; omega
      entries_len := by dsimp only; have := href.entries_len; omega
      unsynced_iff := fun d n => by dsimp only; rw [hv_mem, href.unsynced_iff]
      dirty_iff := href.dirty_iff
      readonly_iff := href.readonly_iff
      entry_uniq := href.entry_uniq
      entry_iff := href.entry_iff
    }⟩
  | SyncDir dir =>
    unfold fs_plan.step_op modelStep
    step as ⟨ v, hv_len, hv_mem ⟩
    simp only [deref_val] at hv_len hv_mem
    exact ⟨_, rfl, {
      unsynced_len := by dsimp only; have := href.unsynced_len; omega
      dirty_len := by dsimp only; have := href.dirty_len; omega
      readonly_len := by dsimp only; have := href.readonly_len; omega
      entries_len := by dsimp only; have := href.entries_len; omega
      unsynced_iff := href.unsynced_iff
      dirty_iff := fun d => by dsimp only; rw [hv_mem, href.dirty_iff]
      readonly_iff := href.readonly_iff
      entry_uniq := href.entry_uniq
      entry_iff := href.entry_iff
    }⟩
  | RenameNoReplace sd sn dd dn =>
    exact step_rename_spec href sd sn dd dn op_index roots hroom
  | RenameReplace sd sn dd dn =>
    exact step_rename_spec href sd sn dd dn op_index roots hroom
  | Exchange dir first second =>
    have do_exchange :
      (do
        let s := alloc.vec.Vec.deref st.dir_entries
        let a ← fs_plan.lookup_dir_entry s dir first
        let s1 := alloc.vec.Vec.deref st.dir_entries
        let b1 ← fs_plan.lookup_dir_entry s1 dir second
        let s2 := alloc.vec.Vec.deref st.dir_entries
        let stripped ← fs_plan.unbind_dir_entry s2 dir first
        let s3 := alloc.vec.Vec.deref stripped
        let stripped1 ← fs_plan.unbind_dir_entry s3 dir second
        let with_a ← match a with
          | none => ok stripped1
          | some child => fs_plan.bind_dir_entry (alloc.vec.Vec.deref stripped1) dir second child
        let with_a1 ← match b1 with
          | none => ok with_a
          | some child => fs_plan.bind_dir_entry (alloc.vec.Vec.deref with_a) dir first child
        let v ← fs_plan.add_dir st.dirty_dirs dir
        ok (core.result.Result.Ok { st with dirty_dirs := v, dir_entries := with_a1 } :
          core.result.Result fs_plan.BarrierState fs_plan.WellFormedError)) ⦃ r =>
        ∃ st', r = .Ok st' ∧ Refines (k + 1) st'
          (let a := m.entry dir first
           let b := m.entry dir second
           let e1 := setEntry m.entry dir first none
           let e2 := setEntry e1 dir second none
           let e3 := match a with | none => e2 | some c => setEntry e2 dir second (some c)
           let e4 := match b with | none => e3 | some c => setEntry e3 dir first (some c)
           { m with dirty := fun d => m.dirty d ∨ d = dir, entry := e4 }) ⦄ := by
      step with lookup_dir_entry_spec (alloc.vec.Vec.deref st.dir_entries) dir first
        (by simpa using href.entry_uniq) as ⟨ a, ha ⟩
      simp only [deref_val, href.entry_iff] at ha
      have ha_eq : a = m.entry dir first := by
        cases a with
        | none =>
          cases h : m.entry dir first with
          | none => rfl
          | some c => exact absurd ((ha c).mpr h) (by simp)
        | some c => exact ((ha c).mp rfl).symm
      step with lookup_dir_entry_spec (alloc.vec.Vec.deref st.dir_entries) dir second
        (by simpa using href.entry_uniq) as ⟨ b1, hb1 ⟩
      simp only [deref_val, href.entry_iff] at hb1
      have hb_eq : b1 = m.entry dir second := by
        cases b1 with
        | none =>
          cases h : m.entry dir second with
          | none => rfl
          | some c => exact absurd ((hb1 c).mpr h) (by simp)
        | some c => exact ((hb1 c).mp rfl).symm
      step as ⟨ stripped, hs_len, hs_mem ⟩
      simp only [deref_val] at hs_len hs_mem
      step as ⟨ stripped1, hs1_len, hs1_mem ⟩
      simp only [deref_val] at hs1_len hs1_mem
      have hs1_iff : ∀ p n c, (p, n, c) ∈ stripped1.val ↔
          setEntry (setEntry m.entry dir first none) dir second none p n = some c := by
        intro p n c
        rw [hs1_mem, hs_mem, href.entry_iff]
        unfold setEntry
        by_cases h2 : p = dir ∧ n = second <;> by_cases h1 : p = dir ∧ n = first <;> simp_all
      have hwa_step : (match a with
          | none => ok stripped1
          | some child => fs_plan.bind_dir_entry (alloc.vec.Vec.deref stripped1) dir second child) ⦃ wa =>
            wa.val.length ≤ st.dir_entries.val.length + 1 ∧
            ∀ p n c, (p, n, c) ∈ wa.val ↔
              (match m.entry dir first with
               | none => setEntry (setEntry m.entry dir first none) dir second none
               | some child => setEntry (setEntry (setEntry m.entry dir first none) dir second none) dir second (some child)) p n = some c ⦄ := by
        rw [ha_eq]
        cases m.entry dir first with
        | none =>
          simp only [WP.spec_ok]
          exact ⟨by omega, hs1_iff⟩
        | some child =>
          have hr1 : (alloc.vec.Vec.deref stripped1).val.length < Usize.max := by
            simp; have := href.entries_len; omega
          step with bind_dir_entry_spec (alloc.vec.Vec.deref stripped1) dir second child hr1
            as ⟨ wa, hwa_len, hwa_mem ⟩
          simp only [deref_val] at hwa_len hwa_mem
          refine ⟨by omega, fun p n c => ?_⟩
          rw [hwa_mem, hs1_iff]
          unfold setEntry
          by_cases h : p = dir ∧ n = second
          · simp [h, eq_comm]
          · simp [h]; tauto
      step with hwa_step as ⟨ wa, hwa_len, hwa_mem ⟩
      have hwa1_step : (match b1 with
          | none => ok wa
          | some child => fs_plan.bind_dir_entry (alloc.vec.Vec.deref wa) dir first child) ⦃ wa1 =>
            wa1.val.length ≤ st.dir_entries.val.length + 2 ∧
            ∀ p n c, (p, n, c) ∈ wa1.val ↔
              (let e2 := setEntry (setEntry m.entry dir first none) dir second none
               let e3 := match m.entry dir first with | none => e2 | some c => setEntry e2 dir second (some c)
               match m.entry dir second with | none => e3 | some c => setEntry e3 dir first (some c)) p n = some c ⦄ := by
        rw [hb_eq]
        cases m.entry dir second with
        | none =>
          simp only [WP.spec_ok]
          exact ⟨by omega, hwa_mem⟩
        | some child =>
          have hr2 : (alloc.vec.Vec.deref wa).val.length < Usize.max := by
            simp; have := href.entries_len; omega
          step with bind_dir_entry_spec (alloc.vec.Vec.deref wa) dir first child hr2
            as ⟨ wa1, hwa1_len, hwa1_mem ⟩
          simp only [deref_val] at hwa1_len hwa1_mem
          refine ⟨by omega, fun p n c => ?_⟩
          rw [hwa1_mem, hwa_mem]
          unfold setEntry
          by_cases h : p = dir ∧ n = first
          · simp [h, eq_comm]
          · simp [h]; tauto
      step with hwa1_step as ⟨ wa1, hwa1_len, hwa1_mem ⟩
      step as ⟨ v, hv_len, hv_mem ⟩
      refine ⟨_, rfl, {
        unsynced_len := by dsimp only; have := href.unsynced_len; omega
        dirty_len := by dsimp only; have := href.dirty_len; omega
        readonly_len := by dsimp only; have := href.readonly_len; omega
        entries_len := by dsimp only; have := href.entries_len; omega
        unsynced_iff := href.unsynced_iff
        dirty_iff := fun d => by dsimp only; rw [hv_mem, href.dirty_iff]
        readonly_iff := href.readonly_iff
        entry_uniq := uniq_of_iff hwa1_mem
        entry_iff := hwa1_mem
      }⟩
    unfold fs_plan.step_op modelStep
    step as ⟨ bpub, hbpub ⟩
    by_cases hpub : bpub = true
    · have hdin : dir ∈ roots.val := hbpub.mp hpub
      simp only [hpub, ↓reduceIte]
      step with check_published_entry_spec href dir first op_index as ⟨ cr1, hcr1 ⟩
      cases cr1 with
      | Err e =>
        have hnc1 : ¬ EntryClean m dir first := fun hc => by cases hcr1.mpr hc
        simp [try_branch_err, from_residual_err, hdin, hnc1]
      | Ok u1 =>
        cases u1
        have hc1 : EntryClean m dir first := hcr1.mp rfl
        simp only [try_branch_ok]
        step with check_published_entry_spec href dir second op_index as ⟨ cr2, hcr2 ⟩
        cases cr2 with
        | Err e =>
          have hnc2 : ¬ EntryClean m dir second := fun hc => by cases hcr2.mpr hc
          simp [try_branch_err, from_residual_err, hdin, hnc2]
        | Ok u2 =>
          cases u2
          have hc2 : EntryClean m dir second := hcr2.mp rfl
          simp only [try_branch_ok, hdin, hc1, hc2, not_true_eq_false, or_self,
            and_false, ↓reduceIte]
          simp only [bind_ok]
          exact do_exchange
    · have hdout : dir ∉ roots.val := fun hi => hpub (hbpub.mpr hi)
      simp only [hpub, Bool.false_eq_true, hdout, false_and, ↓reduceIte]
      exact do_exchange
  | Unlink dir nm =>
    exact step_delete_spec href dir nm op_index roots hroom
  | RemoveTree dir nm =>
    exact step_delete_spec href dir nm op_index roots hroom

/-! ## Headline theorem `FSP-1`: `check_barriers_total` -/

theorem check_barriers_loop_spec (ops : Slice fs_plan.Op) (roots : Slice U16)
    (i : Usize) (st : fs_plan.BarrierState) (m : ModelState)
    (hi : i.val ≤ ops.val.length)
    (href : Refines i.val st m)
    (hroom : 2 * ops.val.length + 2 ≤ Usize.max) :
    fs_plan.check_barriers_loop i ops roots st ⦃ r =>
      r = .Ok () ↔ (modelRun roots.val m (ops.val.drop i.val)).isSome ⦄ := by
  unfold fs_plan.check_barriers_loop
  apply loop.spec_decr_nat
    (fun s : Usize × fs_plan.BarrierState => ops.val.length - s.1.val)
    (fun s => ∃ m', s.1.val ≤ ops.val.length ∧ Refines s.1.val s.2 m' ∧
      ((modelRun roots.val m' (ops.val.drop s.1.val)).isSome ↔
        (modelRun roots.val m (ops.val.drop i.val)).isSome))
  · rintro ⟨j, st'⟩ ⟨m', hj, href', hequiv⟩
    dsimp only at hj href' hequiv
    unfold fs_plan.check_barriers_loop.body
    simp only [core.slice.Slice.get, core.slice.index.Usize.get, Slice.getElem?_Usize_eq]
    by_cases hlt : j.val < ops.val.length
    · rw [List.getElem?_eq_getElem hlt]
      have hdrop : ops.val.drop j.val = ops.val[j.val] :: ops.val.drop (j.val + 1) :=
        List.drop_eq_getElem_cons hlt
      have hinc : (core.num.Usize.saturating_add j 1#usize).val = j.val + 1 :=
        saturating_add_one (by omega)
      step with step_op_spec href' ops.val[j.val] j roots (by omega) as ⟨ sr, hsr ⟩
      cases hms : modelStep roots.val m' ops.val[j.val] with
      | none =>
        rw [hms] at hsr
        obtain ⟨e, rfl⟩ := hsr
        simp [try_branch_err, from_residual_err]
        have hnone : (modelRun roots.val m' (ops.val.drop j.val)).isSome = false := by
          rw [hdrop, modelRun, hms]; rfl
        rw [hnone] at hequiv
        cases h : modelRun roots.val m (ops.val.drop i.val) with
        | none => rfl
        | some _ =>
          have : true = true := rfl
          have := hequiv.mpr (by simp [h])
          cases this
      | some m'' =>
        rw [hms] at hsr
        obtain ⟨st'', rfl, href''⟩ := hsr
        simp [try_branch_ok, lift, hinc]
        refine ⟨by omega, ⟨m'', href'', ?_⟩, by omega⟩
        rw [hdrop, modelRun, hms] at hequiv
        exact Bool.eq_iff_iff.mpr hequiv
    · rw [List.getElem?_eq_none (by omega)]
      have he : j.val = ops.val.length := by omega
      simp
      rw [← hequiv, he, List.drop_length, modelRun]
      rfl
  · exact ⟨m, hi, href, Iff.rfl⟩

/-- `FSP-1`: `check_barriers` terminates without panic or overflow on any plan
    within capacity and returns `Ok ()` iff `modelRun` accepts the plan. -/
theorem check_barriers_total (ops : Slice fs_plan.Op) (roots : Slice U16)
    (hroom : 2 * ops.val.length + 2 ≤ Usize.max) :
    fs_plan.check_barriers ops roots ⦃ r =>
      r = .Ok () ↔ (modelRun roots.val ModelState.empty ops.val).isSome ⦄ := by
  unfold fs_plan.check_barriers
  simpa using check_barriers_loop_spec ops roots 0#usize _ ModelState.empty (by simp) refines_empty hroom

/-! ## Canonical plan compiler well-formedness theorems -/

private theorem emit_new (op : fs_plan.Op) :
    fs_plan.compile.emit (alloc.vec.Vec.new fs_plan.Op) op ⦃ out => out.val = [op] ⦄ := by
  simpa using emit_spec (alloc.vec.Vec.new fs_plan.Op) op (by simp; scalar_tac)

private theorem emit_small (ops : alloc.vec.Vec fs_plan.Op) (op : fs_plan.Op)
    (h : ops.val.length < 16) :
    fs_plan.compile.emit ops op ⦃ out => out.val = ops.val ++ [op] ⦄ :=
  emit_spec ops op (by scalar_tac)

/-- `publish_beside_plan` always compiles to a barrier-valid plan. -/
theorem publish_beside_plan_wf (root_dir staged_dir staged_name target_name : U16)
    (sync_root : Bool) (roots : Slice U16) :
    fs_plan.compile.publish_beside_plan root_dir staged_dir staged_name target_name sync_root ⦃ ops =>
      fs_plan.check_barriers (alloc.vec.Vec.deref ops) roots = ok (.Ok ()) ⦄ := by
  unfold fs_plan.compile.publish_beside_plan
  step with emit_new as ⟨ ops0, hops0 ⟩
  step with emit_small ops0 _ (by simp [hops0]) as ⟨ ops1, hops1 ⟩
  step with emit_small ops1 _ (by simp [hops1, hops0]) as ⟨ ops2, hops2 ⟩
  cases sync_root with
  | false =>
    simp only [Bool.false_eq_true, ↓reduceIte, WP.spec_ok]
    have hval : ops2.val = [
      .SetDirMode staged_dir 365#u16,
      .SyncDir staged_dir,
      .RenameNoReplace root_dir staged_name root_dir target_name] := by
      simp [hops2, hops1, hops0]
    have hspec := check_barriers_total (alloc.vec.Vec.deref ops2) roots (by simp [hval]; scalar_tac)
    obtain ⟨r, hr, hiff⟩ := Kernel.spec_exists_ok hspec
    rw [hr]
    congr 1
    apply hiff.mpr
    simp [hval, modelRun, modelStep, modelStepRename, ModelState.empty, EntryClean]
  | true =>
    simp only [↓reduceIte]
    step with emit_small ops2 _ (by simp [hops2, hops1, hops0]) as ⟨ ops3, hops3 ⟩
    have hval : ops3.val = [
      .SetDirMode staged_dir 365#u16,
      .SyncDir staged_dir,
      .RenameNoReplace root_dir staged_name root_dir target_name,
      .SyncDir root_dir] := by
      simp [hops3, hops2, hops1, hops0]
    have hspec := check_barriers_total (alloc.vec.Vec.deref ops3) roots (by simp [hval]; scalar_tac)
    obtain ⟨r, hr, hiff⟩ := Kernel.spec_exists_ok hspec
    rw [hr]
    congr 1
    apply hiff.mpr
    simp [hval, modelRun, modelStep, modelStepRename, ModelState.empty, EntryClean]

/-- `publish_cross_dir_plan` always compiles to a barrier-valid plan. -/
theorem publish_cross_dir_plan_wf (staging_dir staged_dir staged_name pub_root target_name : U16)
    (roots : Slice U16) :
    fs_plan.compile.publish_cross_dir_plan staging_dir staged_dir staged_name pub_root target_name ⦃ ops =>
      fs_plan.check_barriers (alloc.vec.Vec.deref ops) roots = ok (.Ok ()) ⦄ := by
  unfold fs_plan.compile.publish_cross_dir_plan
  step with emit_new as ⟨ o0, ho0 ⟩
  step with emit_small o0 _ (by simp [ho0]) as ⟨ o1, ho1 ⟩
  step with emit_small o1 _ (by simp [ho1, ho0]) as ⟨ o2, ho2 ⟩
  step with emit_small o2 _ (by simp [ho2, ho1, ho0]) as ⟨ o3, ho3 ⟩
  step with emit_small o3 _ (by simp [ho3, ho2, ho1, ho0]) as ⟨ o4, ho4 ⟩
  have hval : o4.val = [
    .SyncDir staged_dir,
    .RenameNoReplace staging_dir staged_name pub_root target_name,
    .SyncDir pub_root,
    .SetDirMode staged_dir 365#u16,
    .SyncDir staged_dir] := by
    simp [ho4, ho3, ho2, ho1, ho0]
  have hspec := check_barriers_total (alloc.vec.Vec.deref o4) roots (by simp [hval]; scalar_tac)
  obtain ⟨r, hr, hiff⟩ := Kernel.spec_exists_ok hspec
  rw [hr]
  congr 1
  apply hiff.mpr
  simp [hval, modelRun, modelStep, modelStepRename, ModelState.empty, EntryClean]

private theorem publish_beside_batch_loop0_spec (items : Slice fs_plan.compile.PublishBesideItem)
    (roots : Slice U16) (hroom : 6 * items.val.length + 2 * roots.val.length + 16 ≤ Usize.max) :
    fs_plan.compile.publish_beside_batch_plan_loop0 0#usize items (alloc.vec.Vec.new fs_plan.Op) ⦃ ops =>
      ops.val.length = items.val.length ∧
      ∃ m', modelRun roots.val ModelState.empty ops.val = some m' ∧
        (∀ d n, ¬ m'.unsynced d n) ∧ (∀ p n, m'.entry p n = none) ⦄ := by
  unfold fs_plan.compile.publish_beside_batch_plan_loop0
  apply loop.spec_decr_nat
    (fun s : Usize × alloc.vec.Vec fs_plan.Op => items.val.length - s.1.val)
    (fun s => s.1.val ≤ items.val.length ∧ s.2.val.length = s.1.val ∧
      ∃ m', modelRun roots.val ModelState.empty s.2.val = some m' ∧
        (∀ d n, ¬ m'.unsynced d n) ∧ (∀ p n, m'.entry p n = none))
  · rintro ⟨i, ops⟩ ⟨hi, hlen, m', hrun, hnu, hne⟩
    dsimp only at hi hlen hrun hnu hne
    unfold fs_plan.compile.publish_beside_batch_plan_loop0.body
    simp only [core.slice.Slice.get, core.slice.index.Usize.get, Slice.getElem?_Usize_eq]
    by_cases hlt : i.val < items.val.length
    · rw [List.getElem?_eq_getElem hlt]
      have hinc : (core.num.Usize.saturating_add i 1#usize).val = i.val + 1 :=
        saturating_add_one (by omega)
      have hr1 : ops.val.length < Usize.max := by omega
      step as ⟨ ops1, hops1 ⟩
      simp [lift, hinc]
      refine ⟨by omega, by simp [hops1]; omega, ?_, by omega⟩
      rw [hops1, modelRun_append, hrun]
      simp [modelRun, modelStep, hnu, hne]
    · rw [List.getElem?_eq_none (by omega)]
      simp
      have he : i.val = items.val.length := by omega
      exact ⟨by omega, m', hrun, hnu, hne⟩
  · exact ⟨by simp, by simp, ModelState.empty, rfl, by simp [ModelState.empty], by simp [ModelState.empty]⟩

private theorem publish_beside_batch_loop1_spec (items : Slice fs_plan.compile.PublishBesideItem)
    (ops0 : alloc.vec.Vec fs_plan.Op) (roots : Slice U16) (m0 : ModelState)
    (hrun0 : modelRun roots.val ModelState.empty ops0.val = some m0)
    (hnu0 : ∀ d n, ¬ m0.unsynced d n) (hne0 : ∀ p n, m0.entry p n = none)
    (hroom : ops0.val.length + items.val.length + 1 ≤ Usize.max) :
    fs_plan.compile.publish_beside_batch_plan_loop1 0#usize items ops0 ⦃ ops =>
      ops.val.length = ops0.val.length + items.val.length ∧
      ∃ m', modelRun roots.val ModelState.empty ops.val = some m' ∧
        (∀ d n, ¬ m'.unsynced d n) ∧ (∀ p n, m'.entry p n = none) ⦄ := by
  unfold fs_plan.compile.publish_beside_batch_plan_loop1
  apply loop.spec_decr_nat
    (fun s : Usize × alloc.vec.Vec fs_plan.Op => items.val.length - s.1.val)
    (fun s => s.1.val ≤ items.val.length ∧ s.2.val.length = ops0.val.length + s.1.val ∧
      ∃ m', modelRun roots.val ModelState.empty s.2.val = some m' ∧
        (∀ d n, ¬ m'.unsynced d n) ∧ (∀ p n, m'.entry p n = none))
  · rintro ⟨j, ops⟩ ⟨hj, hlen, m', hrun, hnu, hne⟩
    dsimp only at hj hlen hrun hnu hne
    unfold fs_plan.compile.publish_beside_batch_plan_loop1.body
    simp only [core.slice.Slice.get, core.slice.index.Usize.get, Slice.getElem?_Usize_eq]
    by_cases hlt : j.val < items.val.length
    · rw [List.getElem?_eq_getElem hlt]
      have hinc : (core.num.Usize.saturating_add j 1#usize).val = j.val + 1 :=
        saturating_add_one (by omega)
      have hr1 : ops.val.length < Usize.max := by omega
      step as ⟨ ops1, hops1 ⟩
      simp [lift, hinc]
      refine ⟨by omega, by simp [hops1]; omega, ?_, by omega⟩
      rw [hops1, modelRun_append, hrun]
      simp [modelRun, modelStep, hnu, hne]
    · rw [List.getElem?_eq_none (by omega)]
      simp
      have he : j.val = items.val.length := by omega
      exact ⟨by omega, m', hrun, hnu, hne⟩
  · exact ⟨by simp, by simp, m0, hrun0, hnu0, hne0⟩

private theorem publish_beside_batch_loop2_spec (items : Slice fs_plan.compile.PublishBesideItem)
    (ops0 : alloc.vec.Vec fs_plan.Op) (roots : Slice U16) (m0 : ModelState)
    (hrun0 : modelRun roots.val ModelState.empty ops0.val = some m0)
    (hnu0 : ∀ d n, ¬ m0.unsynced d n) (hne0 : ∀ p n, m0.entry p n = none)
    (hroom : ops0.val.length + items.val.length + 1 ≤ Usize.max) :
    fs_plan.compile.publish_beside_batch_plan_loop2 0#usize items ops0 ⦃ ops =>
      ops.val.length = ops0.val.length + items.val.length ∧
      ∃ m', modelRun roots.val ModelState.empty ops.val = some m' ∧
        (∀ d n, ¬ m'.unsynced d n) ∧ (∀ p n, m'.entry p n = none) ⦄ := by
  unfold fs_plan.compile.publish_beside_batch_plan_loop2
  apply loop.spec_decr_nat
    (fun s : Usize × alloc.vec.Vec fs_plan.Op => items.val.length - s.1.val)
    (fun s => s.1.val ≤ items.val.length ∧ s.2.val.length = ops0.val.length + s.1.val ∧
      ∃ m', modelRun roots.val ModelState.empty s.2.val = some m' ∧
        (∀ d n, ¬ m'.unsynced d n) ∧ (∀ p n, m'.entry p n = none))
  · rintro ⟨k, ops⟩ ⟨hk, hlen, m', hrun, hnu, hne⟩
    dsimp only at hk hlen hrun hnu hne
    unfold fs_plan.compile.publish_beside_batch_plan_loop2.body
    simp only [core.slice.Slice.get, core.slice.index.Usize.get, Slice.getElem?_Usize_eq]
    by_cases hlt : k.val < items.val.length
    · rw [List.getElem?_eq_getElem hlt]
      have hinc : (core.num.Usize.saturating_add k 1#usize).val = k.val + 1 :=
        saturating_add_one (by omega)
      have hr1 : ops.val.length < Usize.max := by omega
      step as ⟨ ops1, hops1 ⟩
      simp [lift, hinc]
      refine ⟨by omega, by simp [hops1]; omega, ?_, by omega⟩
      rw [hops1, modelRun_append, hrun]
      simp [modelRun, modelStep, modelStepRename, EntryClean, setEntry, hnu, hne]
    · rw [List.getElem?_eq_none (by omega)]
      simp
      have he : k.val = items.val.length := by omega
      exact ⟨by omega, m', hrun, hnu, hne⟩
  · exact ⟨by simp, by simp, m0, hrun0, hnu0, hne0⟩

private theorem publish_beside_batch_loop3_spec (sync_roots : Slice U16)
    (ops0 : alloc.vec.Vec fs_plan.Op) (roots : Slice U16) (m0 : ModelState)
    (hrun0 : modelRun roots.val ModelState.empty ops0.val = some m0)
    (hnu0 : ∀ d n, ¬ m0.unsynced d n) (hne0 : ∀ p n, m0.entry p n = none)
    (hroom : ops0.val.length + sync_roots.val.length + 1 ≤ Usize.max) :
    fs_plan.compile.publish_beside_batch_plan_loop3 0#usize sync_roots ops0 ⦃ ops =>
      ops.val.length = ops0.val.length + sync_roots.val.length ∧
      ∃ m', modelRun roots.val ModelState.empty ops.val = some m' ∧
        (∀ d n, ¬ m'.unsynced d n) ∧ (∀ p n, m'.entry p n = none) ⦄ := by
  unfold fs_plan.compile.publish_beside_batch_plan_loop3
  apply loop.spec_decr_nat
    (fun s : Usize × alloc.vec.Vec fs_plan.Op => sync_roots.val.length - s.1.val)
    (fun s => s.1.val ≤ sync_roots.val.length ∧ s.2.val.length = ops0.val.length + s.1.val ∧
      ∃ m', modelRun roots.val ModelState.empty s.2.val = some m' ∧
        (∀ d n, ¬ m'.unsynced d n) ∧ (∀ p n, m'.entry p n = none))
  · rintro ⟨r, ops⟩ ⟨hr, hlen, m', hrun, hnu, hne⟩
    dsimp only at hr hlen hrun hnu hne
    unfold fs_plan.compile.publish_beside_batch_plan_loop3.body
    simp only [core.slice.Slice.get, core.slice.index.Usize.get, Slice.getElem?_Usize_eq]
    by_cases hlt : r.val < sync_roots.val.length
    · rw [List.getElem?_eq_getElem hlt]
      have hinc : (core.num.Usize.saturating_add r 1#usize).val = r.val + 1 :=
        saturating_add_one (by omega)
      have hr1 : ops.val.length < Usize.max := by omega
      step as ⟨ ops1, hops1 ⟩
      simp [lift, hinc]
      refine ⟨by omega, by simp [hops1]; omega, ?_, by omega⟩
      rw [hops1, modelRun_append, hrun]
      simp [modelRun, modelStep, hnu, hne]
    · rw [List.getElem?_eq_none (by omega)]
      simp
      have he : r.val = sync_roots.val.length := by omega
      exact ⟨by omega, m', hrun, hnu, hne⟩
  · exact ⟨by simp, by simp, m0, hrun0, hnu0, hne0⟩

/-- `publish_beside_batch_plan` compiles to a barrier-valid plan for any batch
    of beside-staged objects and root syncs within capacity (`STORE-21`, `FSP-2`, `#860`). -/
theorem publish_beside_batch_plan_wf (items : Slice fs_plan.compile.PublishBesideItem)
    (sync_roots : Slice U16) (roots : Slice U16)
    (hroom : 6 * items.val.length + 2 * sync_roots.val.length + 2 * roots.val.length + 16 ≤ Usize.max) :
    fs_plan.compile.publish_beside_batch_plan items sync_roots ⦃ ops =>
      fs_plan.check_barriers (alloc.vec.Vec.deref ops) roots = ok (.Ok ()) ⦄ := by
  unfold fs_plan.compile.publish_beside_batch_plan
  step with publish_beside_batch_loop0_spec items roots (by omega) as ⟨ o0, hlen0, m0, hrun0, hnu0, hne0 ⟩
  step with publish_beside_batch_loop1_spec items o0 roots m0 hrun0 hnu0 hne0 (by omega)
    as ⟨ o1, hlen1, m1, hrun1, hnu1, hne1 ⟩
  step with publish_beside_batch_loop2_spec items o1 roots m1 hrun1 hnu1 hne1 (by omega)
    as ⟨ o2, hlen2, m2, hrun2, hnu2, hne2 ⟩
  step with publish_beside_batch_loop3_spec sync_roots o2 roots m2 hrun2 hnu2 hne2 (by omega)
    as ⟨ o3, hlen3, m3, hrun3, _, _ ⟩
  have hspec := check_barriers_total (alloc.vec.Vec.deref o3) roots (by simp [hlen3, hlen2, hlen1, hlen0]; omega)
  obtain ⟨r, hr, hiff⟩ := Kernel.spec_exists_ok hspec
  rw [hr]
  congr 1
  apply hiff.mpr
  simp [hrun3]

private theorem conda_loop0_spec (subdirs : Slice U16) (roots : Slice U16)
    (hroom : 4 * subdirs.val.length + 16 ≤ Usize.max) :
    fs_plan.compile.conda_prefix_plan_loop0 0#usize subdirs (alloc.vec.Vec.new fs_plan.Op) ⦃ ops =>
      ops.val.length = subdirs.val.length ∧
      ∃ m', modelRun roots.val ModelState.empty ops.val = some m' ∧
        (∀ d n, ¬ m'.unsynced d n) ∧ (∀ p n, m'.entry p n = none) ⦄ := by
  unfold fs_plan.compile.conda_prefix_plan_loop0
  apply loop.spec_decr_nat
    (fun s : Usize × alloc.vec.Vec fs_plan.Op => subdirs.val.length - s.1.val)
    (fun s => s.1.val ≤ subdirs.val.length ∧ s.2.val.length = s.1.val ∧
      ∃ m', modelRun roots.val ModelState.empty s.2.val = some m' ∧
        (∀ d n, ¬ m'.unsynced d n) ∧ (∀ p n, m'.entry p n = none))
  · rintro ⟨i, ops⟩ ⟨hi, hlen, m', hrun, hnu, hne⟩
    dsimp only at hi hlen hrun hnu hne
    unfold fs_plan.compile.conda_prefix_plan_loop0.body
    simp only [core.slice.Slice.get, core.slice.index.Usize.get, Slice.getElem?_Usize_eq]
    by_cases hlt : i.val < subdirs.val.length
    · rw [List.getElem?_eq_getElem hlt]
      have hinc : (core.num.Usize.saturating_add i 1#usize).val = i.val + 1 :=
        saturating_add_one (by omega)
      have hr1 : ops.val.length < Usize.max := by omega
      step as ⟨ ops1, hops1 ⟩
      simp [lift, hinc]
      refine ⟨by omega, by simp [hops1]; omega, ?_, by omega⟩
      rw [hops1, modelRun_append, hrun]
      simp [modelRun, modelStep, hnu, hne]
    · rw [List.getElem?_eq_none (by omega)]
      simp
      have he : i.val = subdirs.val.length := by omega
      exact ⟨by omega, m', hrun, hnu, hne⟩
  · exact ⟨by simp, by simp, ModelState.empty, rfl, by simp [ModelState.empty], by simp [ModelState.empty]⟩

private theorem conda_loop1_spec (subdirs : Slice U16) (ops0 : alloc.vec.Vec fs_plan.Op)
    (roots : Slice U16) (m0 : ModelState)
    (hrun0 : modelRun roots.val ModelState.empty ops0.val = some m0)
    (hnu0 : ∀ d n, ¬ m0.unsynced d n) (hne0 : ∀ p n, m0.entry p n = none)
    (hroom : ops0.val.length + subdirs.val.length + 1 ≤ Usize.max) :
    fs_plan.compile.conda_prefix_plan_loop1 0#usize subdirs ops0 ⦃ ops =>
      ops.val.length = ops0.val.length + subdirs.val.length ∧
      ∃ m', modelRun roots.val ModelState.empty ops.val = some m' ∧
        (∀ d n, ¬ m'.unsynced d n) ∧ (∀ p n, m'.entry p n = none) ⦄ := by
  unfold fs_plan.compile.conda_prefix_plan_loop1
  apply loop.spec_decr_nat
    (fun s : Usize × alloc.vec.Vec fs_plan.Op => subdirs.val.length - s.1.val)
    (fun s => s.1.val ≤ subdirs.val.length ∧ s.2.val.length = ops0.val.length + s.1.val ∧
      ∃ m', modelRun roots.val ModelState.empty s.2.val = some m' ∧
        (∀ d n, ¬ m'.unsynced d n) ∧ (∀ p n, m'.entry p n = none))
  · rintro ⟨j, ops⟩ ⟨hj, hlen, m', hrun, hnu, hne⟩
    dsimp only at hj hlen hrun hnu hne
    unfold fs_plan.compile.conda_prefix_plan_loop1.body
    simp only [core.slice.Slice.get, core.slice.index.Usize.get, Slice.getElem?_Usize_eq]
    by_cases hlt : j.val < subdirs.val.length
    · rw [List.getElem?_eq_getElem hlt]
      have hinc : (core.num.Usize.saturating_add j 1#usize).val = j.val + 1 :=
        saturating_add_one (by omega)
      have hr1 : ops.val.length < Usize.max := by omega
      step as ⟨ ops1, hops1 ⟩
      simp [lift, hinc]
      refine ⟨by omega, by simp [hops1]; omega, ?_, by omega⟩
      rw [hops1, modelRun_append, hrun]
      simp [modelRun, modelStep, hnu, hne]
    · rw [List.getElem?_eq_none (by omega)]
      simp
      have he : j.val = subdirs.val.length := by omega
      exact ⟨by omega, m', hrun, hnu, hne⟩
  · exact ⟨by simp, by simp, m0, hrun0, hnu0, hne0⟩

/-- `conda_prefix_plan` compiles to a barrier-valid plan for any interior
    directory list within capacity (`D-0099`). -/
theorem conda_prefix_plan_wf (staging_dir root_dir staged_name store_dir target_name : U16)
    (subdirs : Slice U16) (roots : Slice U16)
    (hroom : 4 * subdirs.val.length + 16 ≤ Usize.max) :
    fs_plan.compile.conda_prefix_plan staging_dir root_dir staged_name store_dir target_name subdirs ⦃ ops =>
      fs_plan.check_barriers (alloc.vec.Vec.deref ops) roots = ok (.Ok ()) ⦄ := by
  unfold fs_plan.compile.conda_prefix_plan
  step with conda_loop0_spec subdirs roots hroom as ⟨ o0, hlen0, m0, hrun0, hnu0, hne0 ⟩
  step with conda_loop1_spec subdirs o0 roots m0 hrun0 hnu0 hne0 (by omega)
    as ⟨ ops, hlen, m', hrun, hnu, hne ⟩
  have hr1 : ops.val.length < Usize.max := by omega
  step as ⟨ o1, ho1 ⟩
  have hr2 : o1.val.length < Usize.max := by simp [ho1]; omega
  step as ⟨ o2, ho2 ⟩
  have hr3 : o2.val.length < Usize.max := by simp [ho2, ho1]; omega
  step as ⟨ o3, ho3 ⟩
  have hr4 : o3.val.length < Usize.max := by simp [ho3, ho2, ho1]; omega
  step as ⟨ o4, ho4 ⟩
  have hr5 : o4.val.length < Usize.max := by simp [ho4, ho3, ho2, ho1]; omega
  step as ⟨ o5, ho5 ⟩
  have hval : o5.val = ops.val ++ [
    .SyncDir root_dir,
    .RenameNoReplace staging_dir staged_name store_dir target_name,
    .SyncDir store_dir,
    .SetDirMode root_dir 365#u16,
    .SyncDir root_dir] := by
    simp [ho5, ho4, ho3, ho2, ho1, List.append_assoc]
  have hspec := check_barriers_total (alloc.vec.Vec.deref o5) roots (by simp [hval, hlen, hlen0]; omega)
  obtain ⟨r, hr, hiff⟩ := Kernel.spec_exists_ok hspec
  rw [hr]
  congr 1
  apply hiff.mpr
  rw [deref_val, hval, modelRun_append, hrun]
  simp [modelRun, modelStep, modelStepRename, EntryClean, hnu, hne]

/-- `repair_exchange_plan` always compiles to a barrier-valid plan (`STORE-15`). -/
theorem repair_exchange_plan_wf (root_dir cand_dir sibling_name target_name : U16)
    (roots : Slice U16) :
    fs_plan.compile.repair_exchange_plan root_dir cand_dir sibling_name target_name ⦃ ops =>
      fs_plan.check_barriers (alloc.vec.Vec.deref ops) roots = ok (.Ok ()) ⦄ := by
  unfold fs_plan.compile.repair_exchange_plan
  step with emit_new as ⟨ o0, ho0 ⟩
  step with emit_small o0 _ (by simp [ho0]) as ⟨ o1, ho1 ⟩
  step with emit_small o1 _ (by simp [ho1, ho0]) as ⟨ o2, ho2 ⟩
  step with emit_small o2 _ (by simp [ho2, ho1, ho0]) as ⟨ o3, ho3 ⟩
  step with emit_small o3 _ (by simp [ho3, ho2, ho1, ho0]) as ⟨ o4, ho4 ⟩
  have hval : o4.val = [
    .SetDirMode cand_dir 365#u16,
    .SyncDir cand_dir,
    .SyncDir root_dir,
    .Exchange root_dir sibling_name target_name,
    .SyncDir root_dir] := by
    simp [ho4, ho3, ho2, ho1, ho0]
  have hspec := check_barriers_total (alloc.vec.Vec.deref o4) roots (by simp [hval]; scalar_tac)
  obtain ⟨r, hr, hiff⟩ := Kernel.spec_exists_ok hspec
  rw [hr]
  congr 1
  apply hiff.mpr
  simp [hval, modelRun, modelStep, ModelState.empty, EntryClean]

/-- `sweep_retire_plan` compiles to a barrier-valid plan whenever `staging_dir`
    and `target_dir` are outside `published_roots` (`GC-5`, `FSP-3`). -/
theorem sweep_retire_plan_wf (root_dir target_dir target_name staging_dir staging_name : U16)
    (remove_after : Bool) (roots : Slice U16)
    (hstaging : staging_dir ∉ roots.val)
    (htarget : target_dir ∉ roots.val) :
    fs_plan.compile.sweep_retire_plan root_dir target_dir target_name staging_dir staging_name remove_after ⦃ ops =>
      fs_plan.check_barriers (alloc.vec.Vec.deref ops) roots = ok (.Ok ()) ⦄ := by
  unfold fs_plan.compile.sweep_retire_plan
  step with emit_new as ⟨ o0, ho0 ⟩
  step with emit_small o0 _ (by simp [ho0]) as ⟨ o1, ho1 ⟩
  step with emit_small o1 _ (by simp [ho1, ho0]) as ⟨ o2, ho2 ⟩
  step with emit_small o2 _ (by simp [ho2, ho1, ho0]) as ⟨ o3, ho3 ⟩
  cases remove_after with
  | false =>
    simp only [Bool.false_eq_true, ↓reduceIte, WP.spec_ok]
    have hval : o3.val = [
      .SetDirMode target_dir 448#u16,
      .RenameNoReplace root_dir target_name staging_dir staging_name,
      .SyncDir root_dir,
      .SyncDir staging_dir] := by
      simp [ho3, ho2, ho1, ho0]
    have hspec := check_barriers_total (alloc.vec.Vec.deref o3) roots (by simp [hval]; scalar_tac)
    obtain ⟨r, hr, hiff⟩ := Kernel.spec_exists_ok hspec
    rw [hr]
    congr 1
    apply hiff.mpr
    simp [hval, modelRun, modelStep, modelStepRename, ModelState.empty, EntryClean]
  | true =>
    simp only [↓reduceIte]
    step with emit_small o3 _ (by simp [ho3, ho2, ho1, ho0]) as ⟨ o4, ho4 ⟩
    step with emit_small o4 _ (by simp [ho4, ho3, ho2, ho1, ho0]) as ⟨ o5, ho5 ⟩
    have hval : o5.val = [
      .SetDirMode target_dir 448#u16,
      .RenameNoReplace root_dir target_name staging_dir staging_name,
      .SyncDir root_dir,
      .SyncDir staging_dir,
      .RemoveTree staging_dir staging_name,
      .SyncDir staging_dir] := by
      simp [ho5, ho4, ho3, ho2, ho1, ho0]
    have hspec := check_barriers_total (alloc.vec.Vec.deref o5) roots (by simp [hval]; scalar_tac)
    obtain ⟨r, hr, hiff⟩ := Kernel.spec_exists_ok hspec
    rw [hr]
    congr 1
    apply hiff.mpr
    have hno_dirty_root : ¬ ∃ r ∈ roots.val,
        (r = target_dir ∨ r = root_dir ∨ r = staging_dir) ∧ ¬ r.val = root_dir.val ∧
          ¬ r.val = staging_dir.val := by
      rintro ⟨r, hr, h1 | h2 | h3, hnr, hns⟩
      · subst h1; exact htarget hr
      · exact hnr (congrArg UScalar.val h2)
      · exact hns (congrArg UScalar.val h3)
    simp [hval, modelRun, modelStep, modelStepRename, modelStepDelete, ModelState.empty,
      EntryClean, hstaging, hno_dirty_root]

private theorem sweep_retire_batch_loop0_spec (items : Slice fs_plan.compile.SweepRetireItem)
    (roots : Slice U16) (hroom : 4 * items.val.length + 16 ≤ Usize.max) :
    fs_plan.compile.sweep_retire_batch_plan_loop0 0#usize items (alloc.vec.Vec.new fs_plan.Op) ⦃ ops =>
      ops.val.length = items.val.length ∧
      ∃ m', modelRun roots.val ModelState.empty ops.val = some m' ∧
        (∀ d n, ¬ m'.unsynced d n) ∧ (∀ p n, m'.entry p n = none) ⦄ := by
  unfold fs_plan.compile.sweep_retire_batch_plan_loop0
  apply loop.spec_decr_nat
    (fun s : Usize × alloc.vec.Vec fs_plan.Op => items.val.length - s.1.val)
    (fun s => s.1.val ≤ items.val.length ∧ s.2.val.length = s.1.val ∧
      ∃ m', modelRun roots.val ModelState.empty s.2.val = some m' ∧
        (∀ d n, ¬ m'.unsynced d n) ∧ (∀ p n, m'.entry p n = none))
  · rintro ⟨i, ops⟩ ⟨hi, hlen, m', hrun, hnu, hne⟩
    dsimp only at hi hlen hrun hnu hne
    unfold fs_plan.compile.sweep_retire_batch_plan_loop0.body
    simp only [core.slice.Slice.get, core.slice.index.Usize.get, Slice.getElem?_Usize_eq]
    by_cases hlt : i.val < items.val.length
    · rw [List.getElem?_eq_getElem hlt]
      have hinc : (core.num.Usize.saturating_add i 1#usize).val = i.val + 1 :=
        saturating_add_one (by omega)
      have hr1 : ops.val.length < Usize.max := by omega
      step as ⟨ ops1, hops1 ⟩
      simp [lift, hinc]
      refine ⟨by omega, by simp [hops1]; omega, ?_, by omega⟩
      rw [hops1, modelRun_append, hrun]
      simp [modelRun, modelStep, hnu, hne]
    · rw [List.getElem?_eq_none (by omega)]
      simp
      have he : i.val = items.val.length := by omega
      exact ⟨by omega, m', hrun, hnu, hne⟩
  · exact ⟨by simp, by simp, ModelState.empty, rfl, by simp [ModelState.empty], by simp [ModelState.empty]⟩

private theorem sweep_retire_batch_loop1_spec (items : Slice fs_plan.compile.SweepRetireItem)
    (staging_dir : U16) (ops0 : alloc.vec.Vec fs_plan.Op) (roots : Slice U16) (m0 : ModelState)
    (hrun0 : modelRun roots.val ModelState.empty ops0.val = some m0)
    (hnu0 : ∀ d n, ¬ m0.unsynced d n) (hne0 : ∀ p n, m0.entry p n = none)
    (hroom : ops0.val.length + items.val.length + 1 ≤ Usize.max) :
    fs_plan.compile.sweep_retire_batch_plan_loop1 0#usize items staging_dir ops0 ⦃ ops =>
      ops.val.length = ops0.val.length + items.val.length ∧
      ∃ m', modelRun roots.val ModelState.empty ops.val = some m' ∧
        (∀ d n, ¬ m'.unsynced d n) ∧ (∀ p n, m'.entry p n = none) ⦄ := by
  unfold fs_plan.compile.sweep_retire_batch_plan_loop1
  apply loop.spec_decr_nat
    (fun s : Usize × alloc.vec.Vec fs_plan.Op => items.val.length - s.1.val)
    (fun s => s.1.val ≤ items.val.length ∧ s.2.val.length = ops0.val.length + s.1.val ∧
      ∃ m', modelRun roots.val ModelState.empty s.2.val = some m' ∧
        (∀ d n, ¬ m'.unsynced d n) ∧ (∀ p n, m'.entry p n = none))
  · rintro ⟨j, ops⟩ ⟨hj, hlen, m', hrun, hnu, hne⟩
    dsimp only at hj hlen hrun hnu hne
    unfold fs_plan.compile.sweep_retire_batch_plan_loop1.body
    simp only [core.slice.Slice.get, core.slice.index.Usize.get, Slice.getElem?_Usize_eq]
    by_cases hlt : j.val < items.val.length
    · rw [List.getElem?_eq_getElem hlt]
      have hinc : (core.num.Usize.saturating_add j 1#usize).val = j.val + 1 :=
        saturating_add_one (by omega)
      have hr1 : ops.val.length < Usize.max := by omega
      step as ⟨ ops1, hops1 ⟩
      simp [lift, hinc]
      refine ⟨by omega, by simp [hops1]; omega, ?_, by omega⟩
      rw [hops1, modelRun_append, hrun]
      simp [modelRun, modelStep, modelStepRename, EntryClean, setEntry, hnu, hne]
    · rw [List.getElem?_eq_none (by omega)]
      simp
      have he : j.val = items.val.length := by omega
      exact ⟨by omega, m', hrun, hnu, hne⟩
  · exact ⟨by simp, by simp, m0, hrun0, hnu0, hne0⟩

private theorem sweep_retire_batch_loop2_spec (sync_roots : Slice U16)
    (ops0 : alloc.vec.Vec fs_plan.Op) (roots : Slice U16) (m0 : ModelState)
    (hrun0 : modelRun roots.val ModelState.empty ops0.val = some m0)
    (hnu0 : ∀ d n, ¬ m0.unsynced d n) (hne0 : ∀ p n, m0.entry p n = none)
    (hroom : ops0.val.length + sync_roots.val.length + 1 ≤ Usize.max) :
    fs_plan.compile.sweep_retire_batch_plan_loop2 0#usize sync_roots ops0 ⦃ ops =>
      ops.val.length = ops0.val.length + sync_roots.val.length ∧
      ∃ m', modelRun roots.val ModelState.empty ops.val = some m' ∧
        (∀ d n, ¬ m'.unsynced d n) ∧ (∀ p n, m'.entry p n = none) ⦄ := by
  unfold fs_plan.compile.sweep_retire_batch_plan_loop2
  apply loop.spec_decr_nat
    (fun s : Usize × alloc.vec.Vec fs_plan.Op => sync_roots.val.length - s.1.val)
    (fun s => s.1.val ≤ sync_roots.val.length ∧ s.2.val.length = ops0.val.length + s.1.val ∧
      ∃ m', modelRun roots.val ModelState.empty s.2.val = some m' ∧
        (∀ d n, ¬ m'.unsynced d n) ∧ (∀ p n, m'.entry p n = none))
  · rintro ⟨r, ops⟩ ⟨hr, hlen, m', hrun, hnu, hne⟩
    dsimp only at hr hlen hrun hnu hne
    unfold fs_plan.compile.sweep_retire_batch_plan_loop2.body
    simp only [core.slice.Slice.get, core.slice.index.Usize.get, Slice.getElem?_Usize_eq]
    by_cases hlt : r.val < sync_roots.val.length
    · rw [List.getElem?_eq_getElem hlt]
      have hinc : (core.num.Usize.saturating_add r 1#usize).val = r.val + 1 :=
        saturating_add_one (by omega)
      have hr1 : ops.val.length < Usize.max := by omega
      step as ⟨ ops1, hops1 ⟩
      simp [lift, hinc]
      refine ⟨by omega, by simp [hops1]; omega, ?_, by omega⟩
      rw [hops1, modelRun_append, hrun]
      simp [modelRun, modelStep, hnu, hne]
    · rw [List.getElem?_eq_none (by omega)]
      simp
      have he : r.val = sync_roots.val.length := by omega
      exact ⟨by omega, m', hrun, hnu, hne⟩
  · exact ⟨by simp, by simp, m0, hrun0, hnu0, hne0⟩

/-- `sweep_retire_batch_plan` compiles to a barrier-valid phase-1 retirement plan
    for any batch of retired targets and touched roots within capacity (`GC-5`, `FSP-3`, `#860`). -/
theorem sweep_retire_batch_plan_wf (items : Slice fs_plan.compile.SweepRetireItem)
    (sync_roots : Slice U16) (staging_dir : U16) (roots : Slice U16)
    (hroom : 4 * items.val.length + 2 * sync_roots.val.length + 16 ≤ Usize.max) :
    fs_plan.compile.sweep_retire_batch_plan items sync_roots staging_dir ⦃ ops =>
      fs_plan.check_barriers (alloc.vec.Vec.deref ops) roots = ok (.Ok ()) ⦄ := by
  unfold fs_plan.compile.sweep_retire_batch_plan
  step with sweep_retire_batch_loop0_spec items roots (by omega) as ⟨ o0, hlen0, m0, hrun0, hnu0, hne0 ⟩
  step with sweep_retire_batch_loop1_spec items staging_dir o0 roots m0 hrun0 hnu0 hne0 (by omega)
    as ⟨ o1, hlen1, m1, hrun1, hnu1, hne1 ⟩
  step with sweep_retire_batch_loop2_spec sync_roots o1 roots m1 hrun1 hnu1 hne1 (by omega)
    as ⟨ o2, hlen2, m2, hrun2, hnu2, hne2 ⟩
  have hr : o2.val.length < Usize.max := by omega
  step as ⟨ o3, ho3 ⟩
  have hspec := check_barriers_total (alloc.vec.Vec.deref o3) roots
    (by simp [ho3, hlen2, hlen1, hlen0]; omega)
  obtain ⟨r, hr_eq, hiff⟩ := Kernel.spec_exists_ok hspec
  rw [hr_eq]
  congr 1
  apply hiff.mpr
  rw [deref_val, ho3, modelRun_append, hrun2]
  simp [modelRun, modelStep]

/-- `capture_turn_plan` always compiles to a barrier-valid plan (`DEP-27`). -/
theorem capture_turn_plan_wf (turn : fs_plan.compile.CaptureTurn) (roots : Slice U16) :
    fs_plan.compile.capture_turn_plan turn ⦃ ops =>
      fs_plan.check_barriers (alloc.vec.Vec.deref ops) roots = ok (.Ok ()) ⦄ := by
  unfold fs_plan.compile.capture_turn_plan
  step with emit_new as ⟨ o0, ho0 ⟩
  step with emit_small o0 _ (by simp [ho0]) as ⟨ o1, ho1 ⟩
  step with emit_small o1 _ (by simp [ho1, ho0]) as ⟨ o2, ho2 ⟩
  step with emit_small o2 _ (by simp [ho2, ho1, ho0]) as ⟨ o3, ho3 ⟩
  step with emit_small o3 _ (by simp [ho3, ho2, ho1, ho0]) as ⟨ o4, ho4 ⟩
  step with emit_small o4 _ (by simp [ho4, ho3, ho2, ho1, ho0]) as ⟨ o5, ho5 ⟩
  step with emit_small o5 _ (by simp [ho5, ho4, ho3, ho2, ho1, ho0]) as ⟨ o6, ho6 ⟩
  step with emit_small o6 _ (by simp [ho6, ho5, ho4, ho3, ho2, ho1, ho0]) as ⟨ o7, ho7 ⟩
  have hval : o7.val = [
    .WriteTemp turn.captures_dir turn.intent_name turn.intent_content 384#u16,
    .SyncFile turn.captures_dir turn.intent_name,
    .SyncDir turn.captures_dir,
    .RenameNoReplace turn.home_dir turn.live_name turn.home_dir turn.aside_name,
    .SyncDir turn.home_dir,
    .WriteTemp turn.captures_dir turn.retained_name turn.retained_content 384#u16,
    .SyncFile turn.captures_dir turn.retained_name,
    .SyncDir turn.captures_dir] := by
    simp [ho7, ho6, ho5, ho4, ho3, ho2, ho1, ho0]
  have hspec := check_barriers_total (alloc.vec.Vec.deref o7) roots (by simp [hval]; scalar_tac)
  obtain ⟨r, hr, hiff⟩ := Kernel.spec_exists_ok hspec
  rw [hr]
  congr 1
  apply hiff.mpr
  simp [hval, modelRun, modelStep, modelStepRename, ModelState.empty, EntryClean]
  split_ifs with hc
  · exfalso
    rcases hc with ⟨_, h1, h2, h3⟩
    exact h3 h1 (congrArg UScalar.val h2)
  · rfl

end Gripsack.Kernel.FsPlan
