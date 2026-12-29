import Extracted.GripsackKernel.Generation
import Extracted.GripsackKernel.Ids
import Extracted.GripsackKernel.Retention
import Kernel.Generation
import Kernel.Ids

/-!
# Retention (docs/spec/gc.md)

Theorems over the Aeneas translation of `gripsack_kernel::retention` and
`gripsack_kernel::generation` (`Extracted/GripsackKernel.lean`):

- inventory admission accepts exactly strictly ascending identities
  (`strictly_ascending_spec`, `GenerationList.new_spec`);
- `T5`: `plan` deletes nothing a retained manifest names, as an entry or as
  displaced, and nothing a root names (`Retention.plan_deletes_nothing_live`);
- `GC-1`: a pruned generation is in the inventory and is none of `current`,
  `pending` and the newest `keep` (`Retention.plan_prunes_only_old`);
- `GC-2`: every deleted digest is an object of the inventory, and with `keep`
  at least the number of generations nothing is pruned
  (`Retention.plan_within_inventory`).

`same_bytes` and `contains_bytes` are the byte identities the inference rules
use (`Kernel/Select.lean`, `Kernel/Tree.lean`).
-/

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Kernel

instance : DecidableEq generation.GenerationId := fun a b =>
  decidable_of_iff (a.number = b.number) (by cases a; cases b; simp)

/-- `Vec::deref` exposes the vector's own list. -/
@[simp] theorem deref_val {α : Type} (v : alloc.vec.Vec α) :
    (alloc.vec.Vec.deref v).val = v.val := by
  simp [alloc.vec.Vec.deref, Slice.from_val]

@[simp] theorem deref_len {α : Type} (v : alloc.vec.Vec α) :
    (alloc.vec.Vec.deref v).len.val = v.val.length := by
  simp

/-- Numbers strictly increase from each position to the next. -/
def StrictlyAscending (ids : List generation.GenerationId) : Prop :=
  ∀ j (h : j < ids.length), 0 < j → ids[j - 1].number.val < ids[j].number.val

/-- `names_generation current g` is `current = some g`. -/
theorem names_generation_spec (current : Option generation.GenerationId)
    (g : generation.GenerationId) :
    generation.names_generation current g ⦃ r => r ↔ current = some g ⦄ := by
  cases current with
  | none => simp [generation.names_generation]
  | some c =>
    simp only [generation.names_generation]
    step with GenerationId.same_spec as ⟨ r, hr ⟩
    simp_all

/-- The ascent check from position `i`, knowing every earlier step ascends. -/
theorem strictly_ascending_loop_spec (ids : Slice generation.GenerationId) (i : Usize)
    (hi : 1 ≤ i.val)
    (hprefix : ∀ j (h : j < ids.val.length), 0 < j → j < i.val →
      ids.val[j - 1].number.val < ids.val[j].number.val) :
    generation.strictly_ascending_loop ids i ⦃ r => r ↔ StrictlyAscending ids.val ⦄ := by
  unfold generation.strictly_ascending_loop
  apply loop.spec_decr_nat (fun i : Usize => ids.val.length - i.val)
    (fun i : Usize => 1 ≤ i.val ∧ ∀ j (h : j < ids.val.length), 0 < j → j < i.val →
      ids.val[j - 1].number.val < ids.val[j].number.val)
  · intro i ⟨hi, hprefix⟩
    unfold generation.strictly_ascending_loop.body
    try dsimp only
    split_ifs with hlt
    · have hlt' : i.val < ids.val.length := by scalar_tac
      step as ⟨ i2, hi2 ⟩
      have hi2' : i2.val = i.val - 1 := hi2
      step as ⟨ x, hx ⟩
      step as ⟨ y, hy ⟩
      simp only [hi2'] at hx
      split_ifs with hge
      · simp only [WP.spec_ok, Bool.false_eq_true, false_iff]
        intro hasc
        have := hasc i.val hlt' (by omega)
        rw [← hx, ← hy] at this
        scalar_tac
      · apply WP.spec_bind (Usize.add_spec (by scalar_tac))
        intro i3 hi3
        simp only [WP.spec_ok]
        and_intros
        all_goals try scalar_tac
        intro j hj hpos hji
        by_cases hlt'' : j < i.val
        · exact hprefix j hj hpos hlt''
        · have : j = i.val := by scalar_tac
          subst this
          rw [← hx, ← hy]
          scalar_tac
    · simp only [WP.spec_ok, true_iff]
      intro j hj hpos
      exact hprefix j hj hpos (by scalar_tac)
  · exact ⟨hi, hprefix⟩

/-- `strictly_ascending` decides `StrictlyAscending`. -/
theorem strictly_ascending_spec (ids : Slice generation.GenerationId) :
    generation.strictly_ascending ids ⦃ r => r ↔ StrictlyAscending ids.val ⦄ := by
  unfold generation.strictly_ascending
  apply strictly_ascending_loop_spec
  · simp
  · intro j _ hpos hj
    simp at hj
    omega

/-- Inventory admission: a list is admitted iff strictly ascending, and the
admitted inventory holds exactly the given identities. -/
theorem GenerationList.new_spec (ids : alloc.vec.Vec generation.GenerationId) :
    generation.GenerationList.new ids ⦃ r =>
      (r.isSome ↔ StrictlyAscending ids.val) ∧
      (∀ l, r = some l → l.ids = ids) ⦄ := by
  unfold generation.GenerationList.new
  apply WP.spec_bind (strictly_ascending_spec _)
  intro b hb
  split_ifs with h <;> simp_all [alloc.vec.Vec.deref, Slice.from_val]

/-- Membership from position `i`, knowing the needle is not before `i`. -/
theorem contains_generation_loop_spec (haystack : Slice generation.GenerationId)
    (needle : generation.GenerationId) (i : Usize)
    (hi : i.val ≤ haystack.val.length)
    (hprefix : ∀ j (h : j < haystack.val.length), j < i.val → haystack.val[j] ≠ needle) :
    retention.contains_generation_loop haystack needle i ⦃ r => r ↔ needle ∈ haystack.val ⦄ := by
  unfold retention.contains_generation_loop
  apply loop.spec_decr_nat (fun i : Usize => haystack.val.length - i.val)
    (fun i : Usize => i.val ≤ haystack.val.length ∧
      ∀ j (h : j < haystack.val.length), j < i.val → haystack.val[j] ≠ needle)
  · intro i ⟨hi, hprefix⟩
    unfold retention.contains_generation_loop.body
    try dsimp only
    split_ifs with hlt
    · have hlt' : i.val < haystack.val.length := by scalar_tac
      step as ⟨ x, hx ⟩
      apply WP.spec_bind (GenerationId.same_spec x needle)
      intro b hb
      split_ifs with hsame
      · simp only [WP.spec_ok, true_iff]
        rw [← hb.mp hsame, hx]
        exact List.getElem_mem _
      · apply WP.spec_bind (Usize.add_spec (by scalar_tac))
        intro i2 hi2
        simp only [WP.spec_ok]
        and_intros
        all_goals try scalar_tac
        intro j hj hji
        by_cases hlt'' : j < i.val
        · exact hprefix j hj hlt''
        · have : j = i.val := by scalar_tac
          subst this
          intro heq
          exact hsame (hb.mpr (by rw [hx, heq]))
    · simp only [WP.spec_ok, Bool.false_eq_true, false_iff]
      have hlen : i.val = haystack.val.length := by scalar_tac
      intro hmem
      obtain ⟨j, hj, hjeq⟩ := List.getElem_of_mem hmem
      exact hprefix j hj (by omega) hjeq
  · exact ⟨hi, hprefix⟩

/-- `contains_generation` is membership. -/
theorem contains_generation_spec (haystack : Slice generation.GenerationId)
    (needle : generation.GenerationId) :
    retention.contains_generation haystack needle ⦃ r => r ↔ needle ∈ haystack.val ⦄ := by
  unfold retention.contains_generation
  apply contains_generation_loop_spec
  · simp
  · intro j _ hj; simp at hj


/-- The byte loop of `same_bytes` from position `i`: equality of two
equal-length slices, given the bytes before `i` agree. -/
theorem same_bytes_loop_spec (a b : Slice U8) (i : Usize)
    (hlen : a.val.length = b.val.length) (hi : i.val ≤ a.val.length)
    (hprefix : ∀ j, j < i.val → a.val[j]? = b.val[j]?) :
    retention.same_bytes_loop a b i ⦃ r => r ↔ a.val = b.val ⦄ := by
  unfold retention.same_bytes_loop
  apply loop.spec_decr_nat (fun i : Usize => a.val.length - i.val)
    (fun i : Usize => i.val ≤ a.val.length ∧ ∀ j, j < i.val → a.val[j]? = b.val[j]?)
  · intro i ⟨hi, hprefix⟩
    unfold retention.same_bytes_loop.body
    try dsimp only
    split_ifs with hlt
    · have hlt' : i.val < a.val.length := by scalar_tac
      step as ⟨ x, hx ⟩
      step as ⟨ y, hy ⟩
      split_ifs with hne
      · simp only [WP.spec_ok, Bool.false_eq_true, false_iff]
        intro heq
        rw [bne_iff_ne] at hne
        apply hne
        rw [hx, hy]
        exact List.getElem_of_eq heq _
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
      have h : i.val = a.val.length := by scalar_tac
      apply List.ext_getElem?
      intro j
      by_cases hj : j < a.val.length
      · exact hprefix j (by omega)
      · rw [List.getElem?_eq_none (by scalar_tac), List.getElem?_eq_none (by scalar_tac)]
  · exact ⟨hi, hprefix⟩

/-- `same_bytes` is byte equality. -/
theorem same_bytes_spec (a b : Slice U8) :
    retention.same_bytes a b ⦃ r => r ↔ a.val = b.val ⦄ := by
  unfold retention.same_bytes
  dsimp only
  split_ifs with hne
  · simp only [WP.spec_ok, Bool.false_eq_true, false_iff]
    intro h
    rw [bne_iff_ne] at hne
    apply hne
    apply UScalar.eq_of_val_eq
    simp [h]
  · apply same_bytes_loop_spec
    · rw [bne_iff_ne, not_not] at hne
      have := congrArg UScalar.val hne
      simpa [Slice.len_val] using this
    · simp
    · intro j hj; simp at hj

/-- Membership of a byte identity among owned identities, from position `i`. -/
theorem contains_bytes_loop_spec (haystack : Slice (alloc.vec.Vec U8)) (needle : Slice U8)
    (i : Usize) (hi : i.val ≤ haystack.val.length)
    (hprefix : ∀ j (h : j < haystack.val.length), j < i.val → haystack.val[j].val ≠ needle.val) :
    retention.contains_bytes_loop haystack needle i ⦃ r =>
      r ↔ ∃ v ∈ haystack.val, v.val = needle.val ⦄ := by
  unfold retention.contains_bytes_loop
  apply loop.spec_decr_nat (fun i : Usize => haystack.val.length - i.val)
    (fun i : Usize => i.val ≤ haystack.val.length ∧
      ∀ j (h : j < haystack.val.length), j < i.val → haystack.val[j].val ≠ needle.val)
  · intro i ⟨hi, hprefix⟩
    unfold retention.contains_bytes_loop.body
    try dsimp only
    split_ifs with hlt
    · have hlt' : i.val < haystack.val.length := by scalar_tac
      step as ⟨ v, hv ⟩
      apply WP.spec_bind (same_bytes_spec _ _)
      intro b hb
      split_ifs with hsame
      · simp only [WP.spec_ok, true_iff]
        refine ⟨v, ?_, ?_⟩
        · rw [hv]; exact List.getElem_mem _
        · have := hb.mp hsame
          simpa [alloc.vec.Vec.deref, Slice.from_val] using this
      · apply WP.spec_bind (Usize.add_spec (by scalar_tac))
        intro i2 hi2
        simp only [WP.spec_ok]
        and_intros
        all_goals try scalar_tac
        intro j hj hji
        by_cases hlt'' : j < i.val
        · exact hprefix j hj hlt''
        · have : j = i.val := by scalar_tac
          subst this
          intro heq
          apply hsame
          apply hb.mpr
          simp only [alloc.vec.Vec.deref, Slice.from_val]
          rw [hv]
          exact heq
    · simp only [WP.spec_ok, Bool.false_eq_true, false_iff]
      have hlen : i.val = haystack.val.length := by scalar_tac
      rintro ⟨v, hmem, heq⟩
      obtain ⟨j, hj, hjeq⟩ := List.getElem_of_mem hmem
      exact hprefix j hj (by omega) (hjeq ▸ heq)
  · exact ⟨hi, hprefix⟩

/-- `contains_bytes` is membership by byte equality. -/
theorem contains_bytes_spec (haystack : Slice (alloc.vec.Vec U8)) (needle : Slice U8) :
    retention.contains_bytes haystack needle ⦃ r =>
      r ↔ ∃ v ∈ haystack.val, v.val = needle.val ⦄ := by
  unfold retention.contains_bytes
  apply contains_bytes_loop_spec
  · simp
  · intro j _ hj; simp at hj


end Gripsack.Kernel

/-! ## The plan (`T5`, `GC-1`, `GC-2`) -/

namespace Gripsack.Kernel.Retention

open Aeneas Aeneas.Std Result
open gripsack_kernel

/-- `g` stands at one of the newest `keep` positions of `gs`. -/
def Newest (gs : List generation.GenerationId) (keep : Usize) (g : generation.GenerationId) :
    Prop :=
  ∃ i, ∃ h : i < gs.length, gs[i] = g ∧ gs.length - i ≤ keep.val

/-- A generation `gc` keeps: one of the newest `keep`, `current` or `pending`. -/
def Retained (inv : retention.Inventory) (keep : Usize) (g : generation.GenerationId) : Prop :=
  (∃ i, ∃ h : i < inv.generations.ids.val.length,
      inv.generations.ids.val[i] = g ∧ inv.generations.ids.val.length - i ≤ keep.val) ∨
    inv.current = some g ∨ inv.pending = some g

/-- A manifest whose generation is not pruned names `d`, as an entry or as
displaced. -/
def Names (m : retention.Pins) (pruned : List generation.GenerationId) (d : ids.Digest) : Prop :=
  m.generation ∉ pruned ∧ (d ∈ m.entries.val ∨ d ∈ m.displaced.val)

/-- Some manifest of the inventory whose generation is not pruned names `d`. -/
def Pinned (inv : retention.Inventory) (pruned : List generation.GenerationId)
    (d : ids.Digest) : Prop :=
  ∃ m ∈ inv.manifests.val, Names m pruned d

/-- Membership of a digest from position `i`, knowing it is not before `i`. -/
theorem contains_digest_loop_spec (haystack : Slice ids.Digest) (needle : ids.Digest) (i : Usize)
    (hi : i.val ≤ haystack.val.length)
    (hprefix : ∀ j (h : j < haystack.val.length), j < i.val → haystack.val[j] ≠ needle) :
    retention.contains_digest_loop haystack needle i ⦃ r => r ↔ needle ∈ haystack.val ⦄ := by
  unfold retention.contains_digest_loop
  apply loop.spec_decr_nat (fun i : Usize => haystack.val.length - i.val)
    (fun i : Usize => i.val ≤ haystack.val.length ∧
      ∀ j (h : j < haystack.val.length), j < i.val → haystack.val[j] ≠ needle)
  · intro i ⟨hi, hprefix⟩
    unfold retention.contains_digest_loop.body
    try dsimp only
    split_ifs with hlt
    · have hlt' : i.val < haystack.val.length := by scalar_tac
      step as ⟨ x, hx ⟩
      apply WP.spec_bind (Digest.same_spec x needle)
      intro b hb
      split_ifs with hsame
      · simp only [WP.spec_ok, true_iff]
        rw [← hb.mp hsame, hx]
        exact List.getElem_mem _
      · apply WP.spec_bind (Usize.add_spec (by scalar_tac))
        intro i2 hi2
        simp only [WP.spec_ok]
        and_intros
        all_goals try scalar_tac
        intro j hj hji
        by_cases hlt'' : j < i.val
        · exact hprefix j hj hlt''
        · have : j = i.val := by scalar_tac
          subst this
          intro heq
          exact hsame (hb.mpr (by rw [hx, heq]))
    · simp only [WP.spec_ok, Bool.false_eq_true, false_iff]
      have hlen : i.val = haystack.val.length := by scalar_tac
      intro hmem
      obtain ⟨j, hj, hjeq⟩ := List.getElem_of_mem hmem
      exact hprefix j hj (by omega) hjeq
  · exact ⟨hi, hprefix⟩

/-- `contains_digest` is membership. -/
theorem contains_digest_spec (haystack : Slice ids.Digest) (needle : ids.Digest) :
    retention.contains_digest haystack needle ⦃ r => r ↔ needle ∈ haystack.val ⦄ := by
  unfold retention.contains_digest
  apply contains_digest_loop_spec
  · simp
  · intro j _ hj; simp at hj

/-- Digests are non-decreasing under `DigestLe`. -/
def SortedDigests (ds : List ids.Digest) : Prop :=
  ∀ j (hj : j < ds.length), 0 < j → DigestLe (ds[j - 1]'(by omega)) ds[j]

theorem sortedDigests_le {ds : List ids.Digest} (hs : SortedDigests ds)
    {i j : Nat} (hi : i < ds.length) (hj : j < ds.length) (hij : i ≤ j) :
    DigestLe ds[i] ds[j] := by
  obtain ⟨d, rfl⟩ := Nat.exists_eq_add_of_le hij
  induction d with
  | zero => exact digestLe_refl _
  | succ d ih =>
    have hprev : i + d < ds.length := by omega
    have hstep := hs (i + d + 1) hj (by omega)
    have heq : i + d + 1 - 1 = i + d := by omega
    simp only [heq] at hstep
    exact digestLe_trans (ih hprev (by omega)) hstep

/-- `is_sorted_digests` decides `SortedDigests`. -/
theorem is_sorted_digests_loop_spec (ds : Slice ids.Digest) (i : Usize)
    (hi : 1 ≤ i.val)
    (hprefix : ∀ j (hj : j < ds.val.length), 0 < j → j < i.val →
      DigestLe (ds.val[j - 1]'(by omega)) ds.val[j]) :
    retention.is_sorted_digests_loop ds i ⦃ r => r ↔ SortedDigests ds.val ⦄ := by
  unfold retention.is_sorted_digests_loop
  apply loop.spec_decr_nat (fun i : Usize => ds.val.length - i.val)
    (fun i : Usize => 1 ≤ i.val ∧ ∀ j (hj : j < ds.val.length), 0 < j → j < i.val →
      DigestLe (ds.val[j - 1]'(by omega)) ds.val[j])
  · intro i ⟨hi, hprefix⟩
    unfold retention.is_sorted_digests_loop.body
    try dsimp only
    split_ifs with hlt
    · have hlt' : i.val < ds.val.length := by scalar_tac
      step as ⟨ d, hd ⟩
      step as ⟨ i2, hi2 ⟩
      step as ⟨ d1, hd1 ⟩
      apply WP.spec_bind (Digest.lt_spec d d1)
      intro b hb
      split_ifs with hgt
      · simp only [WP.spec_ok, Bool.false_eq_true, false_iff]
        intro hs
        have hle := hs i.val hlt' (by omega)
        have hlt_dd1 : DigestLt d d1 := hb.mp hgt
        rw [hd, hd1] at hlt_dd1
        have hi2' : i2.val = i.val - 1 := hi2
        simp only [hi2'] at hlt_dd1
        rcases hle with h1 | h2
        · exact digestLt_asymm h1 hlt_dd1
        · rw [h2] at hlt_dd1
          exact digestLt_irrefl _ hlt_dd1
      · apply WP.spec_bind (Usize.add_spec (by scalar_tac))
        intro i3 hi3
        simp only [WP.spec_ok]
        and_intros
        all_goals try scalar_tac
        intro j hj hpos hji
        by_cases hlt'' : j < i.val
        · exact hprefix j hj hpos hlt''
        · have : j = i.val := by scalar_tac
          subst this
          have hnot : ¬ DigestLt d d1 := fun h => hgt (hb.mpr h)
          have hle : DigestLe d1 d := digestLe_of_not_lt hnot
          have hi2' : i2.val = i.val - 1 := hi2
          rw [hd, hd1] at hle
          simpa [hi2'] using hle
    · simp only [WP.spec_ok, true_iff]
      intro j hj hpos
      exact hprefix j hj hpos (by scalar_tac)
  · exact ⟨hi, hprefix⟩

theorem is_sorted_digests_spec (ds : Slice ids.Digest) :
    retention.is_sorted_digests ds ⦃ r => r ↔ SortedDigests ds.val ⦄ := by
  unfold retention.is_sorted_digests
  apply is_sorted_digests_loop_spec
  · simp
  · intro j _ hpos hj
    simp at hj
    omega

/-- Binary search over a `SortedDigests` slice decides membership. -/
theorem contains_digest_sorted_loop_spec (haystack : Slice ids.Digest) (needle : ids.Digest)
    (hs : SortedDigests haystack.val) (lo hi : Usize)
    (hbounds : lo.val ≤ hi.val ∧ hi.val ≤ haystack.val.length)
    (hinv : needle ∈ haystack.val ↔
      ∃ k, ∃ hk : k < haystack.val.length, lo.val ≤ k ∧ k < hi.val ∧ haystack.val[k] = needle) :
    retention.contains_digest_sorted_loop haystack needle lo hi ⦃ r => r ↔ needle ∈ haystack.val ⦄ := by
  unfold retention.contains_digest_sorted_loop
  apply loop.spec_decr_nat (fun s : Usize × Usize => s.2.val - s.1.val)
    (fun s : Usize × Usize => s.1.val ≤ s.2.val ∧ s.2.val ≤ haystack.val.length ∧
      (needle ∈ haystack.val ↔
        ∃ k, ∃ hk : k < haystack.val.length, s.1.val ≤ k ∧ k < s.2.val ∧ haystack.val[k] = needle))
  · rintro ⟨lo, hi⟩ ⟨hlo_hi, hhi_len, hinv⟩
    dsimp only at hlo_hi hhi_len hinv
    unfold retention.contains_digest_sorted_loop.body
    try dsimp only
    split_ifs with hlt
    · have hlt' : lo.val < hi.val := by scalar_tac
      step as ⟨ diff, hdiff ⟩
      step as ⟨ half, hhalf ⟩
      step as ⟨ mid, hmid ⟩
      have hmid_lo : lo.val ≤ mid.val := by scalar_tac
      have hmid_hi : mid.val < hi.val := by scalar_tac
      have hmid_len : mid.val < haystack.val.length := by omega
      step as ⟨ d, hd ⟩
      apply WP.spec_bind (Digest.lt_spec d needle)
      intro b hb
      split_ifs with hdn
      · have hlt_dn : DigestLt haystack.val[mid.val] needle := by rw [← hd]; exact hb.mp hdn
        step as ⟨ lo1, hlo1 ⟩
        refine ⟨by omega, hhi_len, ?_, by omega⟩
        rw [hinv]
        constructor
        · rintro ⟨k, hk, hkl, hkh, hkeq⟩
          refine ⟨k, hk, ?_, hkh, hkeq⟩
          by_contra hkle
          have hk_le_mid : k ≤ mid.val := by scalar_tac
          have hle := sortedDigests_le hs hk hmid_len hk_le_mid
          have hlt_kn := digestLt_of_le_of_lt hle hlt_dn
          rw [hkeq] at hlt_kn
          exact digestLt_irrefl _ hlt_kn
        · rintro ⟨k, hk, hkl, hkh, hkeq⟩
          exact ⟨k, hk, by scalar_tac, hkh, hkeq⟩
      · apply WP.spec_bind (Digest.lt_spec needle d)
        intro b1 hb1
        split_ifs with hnd
        · have hlt_nd : DigestLt needle haystack.val[mid.val] := by rw [← hd]; exact hb1.mp hnd
          simp only [WP.spec_ok]
          refine ⟨hmid_lo, by omega, ?_, by omega⟩
          rw [hinv]
          constructor
          · rintro ⟨k, hk, hkl, hkh, hkeq⟩
            refine ⟨k, hk, hkl, ?_, hkeq⟩
            by_contra hkge
            have hmid_le_k : mid.val ≤ k := by omega
            have hle := sortedDigests_le hs hmid_len hk hmid_le_k
            have hlt_nk := digestLt_of_lt_of_le hlt_nd hle
            rw [hkeq] at hlt_nk
            exact digestLt_irrefl _ hlt_nk
          · rintro ⟨k, hk, hkl, hkh, hkeq⟩
            exact ⟨k, hk, hkl, by omega, hkeq⟩
        · simp only [WP.spec_ok, true_iff]
          have hnot1 : ¬ DigestLt d needle := fun h => hdn (hb.mpr h)
          have hnot2 : ¬ DigestLt needle d := fun h => hnd (hb1.mpr h)
          have heq : d = needle := by
            rcases digestLt_trichotomy d needle with h1 | h2 | h3
            · exact absurd h1 hnot1
            · exact h2
            · exact absurd h3 hnot2
          rw [← heq, hd]
          exact List.getElem_mem hmid_len
    · simp only [WP.spec_ok, Bool.false_eq_true, false_iff]
      have heq : lo.val = hi.val := by scalar_tac
      rw [hinv]
      rintro ⟨k, _, hkl, hkh, _⟩
      omega
  · exact ⟨hbounds.1, hbounds.2, hinv⟩

theorem contains_digest_sorted_spec (haystack : Slice ids.Digest) (needle : ids.Digest)
    (hs : SortedDigests haystack.val) :
    retention.contains_digest_sorted haystack needle ⦃ r => r ↔ needle ∈ haystack.val ⦄ := by
  unfold retention.contains_digest_sorted
  apply contains_digest_sorted_loop_spec haystack needle hs
  · simp
  · constructor
    · intro hmem
      obtain ⟨k, hk, hkeq⟩ := List.getElem_of_mem hmem
      exact ⟨k, hk, Nat.zero_le _, by simpa using hk, hkeq⟩
    · rintro ⟨k, hk, _, _, rfl⟩
      exact List.getElem_mem hk

theorem contains_digest_fast_spec (haystack : Slice ids.Digest) (needle : ids.Digest)
    (sorted : Bool) (hs : sorted = true → SortedDigests haystack.val) :
    retention.contains_digest_fast haystack needle sorted ⦃ r => r ↔ needle ∈ haystack.val ⦄ := by
  unfold retention.contains_digest_fast
  cases sorted with
  | true =>
    simp only [↓reduceIte]
    exact contains_digest_sorted_spec haystack needle (hs rfl)
  | false =>
    simp only [Bool.false_eq_true, ↓reduceIte]
    exact contains_digest_spec haystack needle

/-- Validity of precomputed per-manifest retention & sortedness flags. -/
def FlagsValid (inv : retention.Inventory) (pruned : List generation.GenerationId)
    (flags : List retention.ManifestFlags) : Prop :=
  flags.length = inv.manifests.val.length ∧
  ∀ i (hi : i < inv.manifests.val.length) (hf : i < flags.length),
    (flags[i].kept = true ↔ inv.manifests.val[i].generation ∉ pruned) ∧
    (flags[i].entries_sorted = true → SortedDigests inv.manifests.val[i].entries.val) ∧
    (flags[i].displaced_sorted = true → SortedDigests inv.manifests.val[i].displaced.val)

theorem compute_manifest_flags_loop_spec (inv : retention.Inventory)
    (pruned : Slice generation.GenerationId)
    (flags : alloc.vec.Vec retention.ManifestFlags) (i : Usize)
    (hi : i.val ≤ inv.manifests.val.length) (hlen : flags.val.length = i.val)
    (hpre : ∀ j (hj : j < inv.manifests.val.length) (hf : j < flags.val.length),
      (flags.val[j].kept = true ↔ inv.manifests.val[j].generation ∉ pruned.val) ∧
      (flags.val[j].entries_sorted = true → SortedDigests inv.manifests.val[j].entries.val) ∧
      (flags.val[j].displaced_sorted = true → SortedDigests inv.manifests.val[j].displaced.val)) :
    retention.compute_manifest_flags_loop inv pruned flags i ⦃ out =>
      FlagsValid inv pruned.val out.val ⦄ := by
  unfold retention.compute_manifest_flags_loop
  apply loop.spec_decr_nat
    (fun s : alloc.vec.Vec retention.ManifestFlags × Usize => inv.manifests.val.length - s.2.val)
    (fun s : alloc.vec.Vec retention.ManifestFlags × Usize =>
      s.2.val ≤ inv.manifests.val.length ∧ s.1.val.length = s.2.val ∧
      ∀ j (hj : j < inv.manifests.val.length) (hf : j < s.1.val.length),
        (s.1.val[j].kept = true ↔ inv.manifests.val[j].generation ∉ pruned.val) ∧
        (s.1.val[j].entries_sorted = true → SortedDigests inv.manifests.val[j].entries.val) ∧
        (s.1.val[j].displaced_sorted = true → SortedDigests inv.manifests.val[j].displaced.val))
  · rintro ⟨flags, i⟩ ⟨hi, hlen, hpre⟩
    dsimp only at hi hlen hpre
    unfold retention.compute_manifest_flags_loop.body
    try dsimp only
    split_ifs with hlt
    · have hlt' : i.val < inv.manifests.val.length := by scalar_tac
      step as ⟨ pins, hpins ⟩
      apply WP.spec_bind (contains_generation_spec pruned pins.generation)
      intro b hb
      have hmax : flags.val.length < Usize.max := by
        have := inv.manifests.property
        scalar_tac
      have hent_step :
          (if ¬b = true then retention.is_sorted_digests (alloc.vec.Vec.deref pins.entries)
           else ok false) ⦃ es => es = true → SortedDigests pins.entries.val ⦄ := by
        cases b with
        | true => simp
        | false =>
          simp only [Bool.false_eq_true, not_false_eq_true, ↓reduceIte]
          refine WP.spec_mono (is_sorted_digests_spec (alloc.vec.Vec.deref pins.entries)) ?_
          intro r hr hrt
          simpa [deref_val] using hr.mp hrt
      apply WP.spec_bind hent_step
      intro es hes
      have hdisp_step :
          (if ¬b = true then retention.is_sorted_digests (alloc.vec.Vec.deref pins.displaced)
           else ok false) ⦃ ds => ds = true → SortedDigests pins.displaced.val ⦄ := by
        cases b with
        | true => simp
        | false =>
          simp only [Bool.false_eq_true, not_false_eq_true, ↓reduceIte]
          refine WP.spec_mono (is_sorted_digests_spec (alloc.vec.Vec.deref pins.displaced)) ?_
          intro r hr hrt
          simpa [deref_val] using hr.mp hrt
      apply WP.spec_bind hdisp_step
      intro ds hds
      let fl : retention.ManifestFlags :=
        { kept := (!b), entries_sorted := es, displaced_sorted := ds }
      apply WP.spec_bind (alloc.vec.Vec.push_spec flags fl hmax)
      intro flags1 hflags1
      apply WP.spec_bind (Usize.add_spec (by scalar_tac))
      intro i2 hi2
      simp only [WP.spec_ok]
      refine ⟨by scalar_tac, ?_, ?_, by scalar_tac⟩
      · rw [hflags1, List.length_append, List.length_singleton, hlen]
        scalar_tac
      · intro j hj hf
        by_cases hji : j < i.val
        · have hfj : j < flags.val.length := by omega
          have hget : flags1.val[j] = flags.val[j] := by
            simp [hflags1, List.getElem_append_left hfj]
          rw [hget]
          exact hpre j hj hfj
        · have hjeq : j = i.val := by
            rw [hflags1, List.length_append, List.length_singleton, hlen] at hf
            omega
          subst hjeq
          have hget : flags1.val[i.val] = fl := by
            simp [hflags1, hlen]
          rw [hget]
          refine ⟨?_, ?_, ?_⟩
          · dsimp only [fl]
            rw [hpins] at hb
            cases b <;> simp_all
          · dsimp only [fl]; rw [hpins] at hes; exact hes
          · dsimp only [fl]; rw [hpins] at hds; exact hds
    · simp only [WP.spec_ok]
      have heq : i.val = inv.manifests.val.length := by scalar_tac
      exact ⟨by omega, hpre⟩
  · exact ⟨hi, hlen, hpre⟩

theorem compute_manifest_flags_spec (inv : retention.Inventory)
    (pruned : Slice generation.GenerationId) :
    retention.compute_manifest_flags inv pruned ⦃ out => FlagsValid inv pruned.val out.val ⦄ := by
  unfold retention.compute_manifest_flags
  apply compute_manifest_flags_loop_spec inv pruned _ 0#usize (by simp) (by simp)
  intro j _ hf; simp at hf

theorem pinned_fast_loop_spec (inv : retention.Inventory)
    (pruned : List generation.GenerationId) (flags : Slice retention.ManifestFlags)
    (hvalid : FlagsValid inv pruned flags.val) (d : ids.Digest) (i : Usize)
    (hi : i.val ≤ inv.manifests.val.length)
    (hprefix : ∀ j (h : j < inv.manifests.val.length), j < i.val →
      ¬ Names inv.manifests.val[j] pruned d) :
    retention.pinned_fast_loop inv flags d i ⦃ r => r ↔ Pinned inv pruned d ⦄ := by
  unfold retention.pinned_fast_loop
  apply loop.spec_decr_nat (fun i : Usize => inv.manifests.val.length - i.val)
    (fun i : Usize => i.val ≤ inv.manifests.val.length ∧
      ∀ j (h : j < inv.manifests.val.length), j < i.val → ¬ Names inv.manifests.val[j] pruned d)
  · intro i ⟨hi, hprefix⟩
    unfold retention.pinned_fast_loop.body
    try dsimp only
    split_ifs with hlt hltf
    · have hlt' : i.val < inv.manifests.val.length := by scalar_tac
      have hltf' : i.val < flags.val.length := by rw [hvalid.1]; exact hlt'
      step as ⟨ fl, hfl ⟩
      have hfl_spec := hvalid.2 i.val hlt' hltf'
      rw [← hfl] at hfl_spec
      split_ifs with hkept
      · step as ⟨ m, hm ⟩
        have hmem : m ∈ inv.manifests.val := by rw [hm]; exact List.getElem_mem _
        have hnotpruned : m.generation ∉ pruned := by rw [hm]; exact hfl_spec.1.mp hkept
        have hes_valid : fl.entries_sorted = true → SortedDigests (alloc.vec.Vec.deref m.entries).val := by
          intro h; rw [deref_val, hm]; exact hfl_spec.2.1 h
        apply WP.spec_bind (contains_digest_fast_spec (alloc.vec.Vec.deref m.entries) d fl.entries_sorted hes_valid)
        intro b1 hb1
        rw [deref_val] at hb1
        split_ifs with he
        · simp only [WP.spec_ok, true_iff]
          exact ⟨m, hmem, hnotpruned, Or.inl (hb1.mp he)⟩
        · have hds_valid : fl.displaced_sorted = true → SortedDigests (alloc.vec.Vec.deref m.displaced).val := by
            intro h; rw [deref_val, hm]; exact hfl_spec.2.2 h
          apply WP.spec_bind (contains_digest_fast_spec (alloc.vec.Vec.deref m.displaced) d fl.displaced_sorted hds_valid)
          intro b2 hb2
          rw [deref_val] at hb2
          split_ifs with hd
          · simp only [WP.spec_ok, true_iff]
            exact ⟨m, hmem, hnotpruned, Or.inr (hb2.mp hd)⟩
          · have hnot : ¬ Names m pruned d :=
              fun ⟨_, h⟩ => h.elim (fun h => he (hb1.mpr h)) (fun h => hd (hb2.mpr h))
            apply WP.spec_bind (Usize.add_spec (by scalar_tac))
            intro i2 hi2
            simp only [WP.spec_ok]
            and_intros
            all_goals try scalar_tac
            intro j hj hji
            by_cases hlt'' : j < i.val
            · exact hprefix j hj hlt''
            · have : j = i.val := by scalar_tac
              subst this
              rw [← hm]
              exact hnot
      · have hnot : ¬ Names inv.manifests.val[i.val] pruned d :=
          fun h => hkept (hfl_spec.1.mpr h.1)
        apply WP.spec_bind (Usize.add_spec (by scalar_tac))
        intro i2 hi2
        simp only [WP.spec_ok]
        and_intros
        all_goals try scalar_tac
        intro j hj hji
        by_cases hlt'' : j < i.val
        · exact hprefix j hj hlt''
        · have : j = i.val := by scalar_tac
          subst this
          exact hnot
    · exfalso
      have h1 : i.val < inv.manifests.val.length := by scalar_tac
      have h2 : ¬ i.val < flags.val.length := by scalar_tac
      rw [hvalid.1] at h2
      exact h2 h1
    · simp only [WP.spec_ok, Bool.false_eq_true, false_iff]
      rintro ⟨m, hmem, hnames⟩
      obtain ⟨j, hj, rfl⟩ := List.getElem_of_mem hmem
      exact hprefix j hj (by scalar_tac) hnames
  · exact ⟨hi, hprefix⟩

theorem pinned_fast_spec (inv : retention.Inventory) (pruned : List generation.GenerationId)
    (flags : Slice retention.ManifestFlags) (hvalid : FlagsValid inv pruned flags.val)
    (d : ids.Digest) :
    retention.pinned_fast inv flags d ⦃ r => r ↔ Pinned inv pruned d ⦄ := by
  unfold retention.pinned_fast
  apply pinned_fast_loop_spec inv pruned flags hvalid d
  · simp
  · intro j _ hj; simp at hj

theorem live_fast_spec (inv : retention.Inventory) (pruned : List generation.GenerationId)
    (flags : Slice retention.ManifestFlags) (roots_sorted : Bool)
    (hvalid : FlagsValid inv pruned flags.val)
    (hroots : roots_sorted = true → SortedDigests inv.roots.val) (d : ids.Digest) :
    retention.live_fast inv flags roots_sorted d ⦃ r =>
      r ↔ (d ∈ inv.roots.val ∨ Pinned inv pruned d) ⦄ := by
  unfold retention.live_fast
  try dsimp only
  have hrs : roots_sorted = true → SortedDigests (alloc.vec.Vec.deref inv.roots).val := by
    intro h; rw [deref_val]; exact hroots h
  apply WP.spec_bind (contains_digest_fast_spec (alloc.vec.Vec.deref inv.roots) d roots_sorted hrs)
  intro b hb
  rw [deref_val] at hb
  split_ifs with h
  · simp only [WP.spec_ok, true_iff]
    exact Or.inl (hb.mp h)
  · refine WP.spec_mono (pinned_fast_spec inv pruned flags hvalid d) ?_
    intro r hr
    constructor
    · intro h'; exact Or.inr (hr.mp h')
    · rintro (h' | h')
      · exact absurd (hb.mpr h') h
      · exact hr.mpr h'

/-- The search of `newest` from position `i`, knowing no earlier position
holds the candidate among the newest `keep`. -/
theorem newest_loop_spec (gs : Slice generation.GenerationId) (keep : Usize)
    (c : generation.GenerationId) (n i : Usize) (hn : n.val = gs.val.length)
    (hi : i.val ≤ n.val)
    (hprefix : ∀ j (h : j < gs.val.length), j < i.val →
      ¬ (gs.val[j] = c ∧ gs.val.length - j ≤ keep.val)) :
    retention.newest_loop gs keep c n i ⦃ r => r ↔ Newest gs.val keep c ⦄ := by
  unfold retention.newest_loop
  apply loop.spec_decr_nat (fun i : Usize => n.val - i.val)
    (fun i : Usize => i.val ≤ n.val ∧ ∀ j (h : j < gs.val.length), j < i.val →
      ¬ (gs.val[j] = c ∧ gs.val.length - j ≤ keep.val))
  · intro i ⟨hi, hprefix⟩
    unfold retention.newest_loop.body
    try dsimp only
    split_ifs with hlt
    · have hlt' : i.val < gs.val.length := by scalar_tac
      apply WP.spec_bind (Usize.sub_spec (by scalar_tac))
      intro d hd
      split_ifs with hle
      · step as ⟨ x, hx ⟩
        apply WP.spec_bind (GenerationId.same_spec x c)
        intro b hb
        split_ifs with hsame
        · simp only [WP.spec_ok, true_iff]
          refine ⟨i.val, hlt', ?_, by scalar_tac⟩
          rw [← hb.mp hsame]; exact hx.symm
        · apply WP.spec_bind (Usize.add_spec (by scalar_tac))
          intro i2 hi2
          simp only [WP.spec_ok]
          and_intros
          all_goals try scalar_tac
          rintro j hj hji ⟨heq, hk⟩
          by_cases hlt'' : j < i.val
          · exact hprefix j hj hlt'' ⟨heq, hk⟩
          · have : j = i.val := by scalar_tac
            subst this
            exact hsame (hb.mpr (by rw [hx, heq]))
      · apply WP.spec_bind (Usize.add_spec (by scalar_tac))
        intro i2 hi2
        simp only [WP.spec_ok]
        and_intros
        all_goals try scalar_tac
    · simp only [WP.spec_ok, Bool.false_eq_true, false_iff]
      rintro ⟨j, hj, heq, hk⟩
      exact hprefix j hj (by scalar_tac) ⟨heq, hk⟩
  · exact ⟨hi, hprefix⟩

/-- `newest` decides `Newest`. -/
theorem newest_spec (gs : Slice generation.GenerationId) (keep : Usize)
    (c : generation.GenerationId) :
    retention.newest gs keep c ⦃ r => r ↔ Newest gs.val keep c ⦄ := by
  unfold retention.newest
  apply newest_loop_spec
  · simp
  · simp
  · intro j _ hj; simp at hj

/-- `retained` decides `Retained`. -/
theorem retained_spec (inv : retention.Inventory) (keep : Usize) (c : generation.GenerationId) :
    retention.retained inv keep c ⦃ r => r ↔ Retained inv keep c ⦄ := by
  unfold retention.retained
  simp only [generation.GenerationList.as_slice, bind_ok]
  apply WP.spec_bind (newest_spec (alloc.vec.Vec.deref inv.generations.ids) keep c)
  intro b hb
  rw [deref_val] at hb
  split_ifs with h1
  · simp only [WP.spec_ok, true_iff]
    exact Or.inl (hb.mp h1)
  · apply WP.spec_bind (names_generation_spec inv.current c)
    intro b1 hb1
    split_ifs with h2
    · simp only [WP.spec_ok, true_iff]
      exact Or.inr (Or.inl (hb1.mp h2))
    · refine WP.spec_mono (names_generation_spec inv.pending c) ?_
      intro r hr
      constructor
      · intro h; exact Or.inr (Or.inr (hr.mp h))
      · rintro (h | h | h)
        · exact absurd (hb.mpr h) h1
        · exact absurd (hb1.mpr h) h2
        · exact hr.mpr h

/-- The pruning loop from position `i`: everything it collects is a
generation of the inventory that is not retained. -/
theorem prune_loop_spec (inv : retention.Inventory) (keep : Usize)
    (gs : Slice generation.GenerationId) (hgs : gs.val = inv.generations.ids.val)
    (out : alloc.vec.Vec generation.GenerationId) (i : Usize)
    (hi : i.val ≤ gs.val.length) (hlen : out.val.length ≤ i.val)
    (hout : ∀ g ∈ out.val, g ∈ gs.val ∧ ¬ Retained inv keep g) :
    retention.prune_loop inv.generations inv.current inv.pending inv.manifests inv.roots
      inv.objects keep gs out i
      ⦃ v => ∀ g ∈ v.val, g ∈ gs.val ∧ ¬ Retained inv keep g ⦄ := by
  unfold retention.prune_loop
  apply loop.spec_decr_nat
    (fun s : alloc.vec.Vec generation.GenerationId × Usize => gs.val.length - s.2.val)
    (fun s : alloc.vec.Vec generation.GenerationId × Usize => s.2.val ≤ gs.val.length ∧
      s.1.val.length ≤ s.2.val ∧ ∀ g ∈ s.1.val, g ∈ gs.val ∧ ¬ Retained inv keep g)
  · rintro ⟨out, i⟩ ⟨hi, hlen, hout⟩
    dsimp only at hi hlen hout
    unfold retention.prune_loop.body
    try dsimp only
    split_ifs with hlt
    · have hlt' : i.val < gs.val.length := by scalar_tac
      step as ⟨ c, hc ⟩
      apply WP.spec_bind (retained_spec inv keep c)
      intro b hb
      split_ifs with hret
      · simp only [bind_ok]
        apply WP.spec_bind (Usize.add_spec (by scalar_tac))
        intro i' hi'
        simp only [WP.spec_ok]
        and_intros
        all_goals try scalar_tac
        all_goals exact hout
      · have hmax : out.val.length < Usize.max := by
          have := gs.property
          scalar_tac
        apply WP.spec_bind (alloc.vec.Vec.push_spec out c hmax)
        intro out' hout'
        have hlen' : out'.val.length = out.val.length + 1 := by rw [hout']; simp
        apply WP.spec_bind (Usize.add_spec (by scalar_tac))
        intro i' hi'
        simp only [WP.spec_ok]
        and_intros
        all_goals try scalar_tac
        intro g hg
        rw [hout'] at hg
        rcases List.mem_append.mp hg with h | h
        · exact hout g h
        · simp only [List.mem_singleton] at h
          subst h
          refine ⟨?_, fun hr => hret (hb.mpr hr)⟩
          rw [hc]
          exact List.getElem_mem _
    · simp only [WP.spec_ok]
      exact hout
  · exact ⟨hi, hlen, hout⟩

/-- `prune` collects only generations of the inventory that are not
retained. -/
theorem prune_spec (inv : retention.Inventory) (keep : Usize) :
    retention.prune inv keep ⦃ v =>
      ∀ g ∈ v.val, g ∈ inv.generations.ids.val ∧ ¬ Retained inv keep g ⦄ := by
  unfold retention.prune
  simp only [generation.GenerationList.as_slice, bind_ok]
  refine WP.spec_mono (prune_loop_spec inv keep (alloc.vec.Vec.deref inv.generations.ids)
    (by simp) (alloc.vec.Vec.new _) 0#usize (by simp) (by simp) (by simp)) ?_
  intro v hv g hg
  have := hv g hg
  rw [deref_val] at this
  exact this

/-- The search of `pinned` from position `i`, knowing no manifest before `i`
names `d`. -/
theorem pinned_loop_spec (inv : retention.Inventory) (pruned : Slice generation.GenerationId)
    (d : ids.Digest) (i : Usize) (hi : i.val ≤ inv.manifests.val.length)
    (hprefix : ∀ j (h : j < inv.manifests.val.length), j < i.val →
      ¬ Names inv.manifests.val[j] pruned.val d) :
    retention.pinned_loop inv pruned d i ⦃ r => r ↔ Pinned inv pruned.val d ⦄ := by
  unfold retention.pinned_loop
  apply loop.spec_decr_nat (fun i : Usize => inv.manifests.val.length - i.val)
    (fun i : Usize => i.val ≤ inv.manifests.val.length ∧
      ∀ j (h : j < inv.manifests.val.length), j < i.val → ¬ Names inv.manifests.val[j] pruned.val d)
  · intro i ⟨hi, hprefix⟩
    unfold retention.pinned_loop.body
    try dsimp only
    split_ifs with hlt
    · have hlt' : i.val < inv.manifests.val.length := by scalar_tac
      step as ⟨ m, hm ⟩
      have hmem : m ∈ inv.manifests.val := by rw [hm]; exact List.getElem_mem _
      apply WP.spec_bind (contains_generation_spec pruned m.generation)
      intro b hb
      split_ifs with hp
      · have hnot : ¬ Names m pruned.val d := fun h => h.1 (hb.mp hp)
        apply WP.spec_bind (Usize.add_spec (by scalar_tac))
        intro i2 hi2
        simp only [WP.spec_ok]
        and_intros
        all_goals try scalar_tac
        intro j hj hji
        by_cases hlt'' : j < i.val
        · exact hprefix j hj hlt''
        · have : j = i.val := by scalar_tac
          subst this
          rw [← hm]
          exact hnot
      · apply WP.spec_bind (contains_digest_spec (alloc.vec.Vec.deref m.entries) d)
        intro b1 hb1
        rw [deref_val] at hb1
        split_ifs with he
        · simp only [WP.spec_ok, true_iff]
          exact ⟨m, hmem, fun h => hp (hb.mpr h), Or.inl (hb1.mp he)⟩
        · apply WP.spec_bind (contains_digest_spec (alloc.vec.Vec.deref m.displaced) d)
          intro b2 hb2
          rw [deref_val] at hb2
          split_ifs with hd
          · simp only [WP.spec_ok, true_iff]
            exact ⟨m, hmem, fun h => hp (hb.mpr h), Or.inr (hb2.mp hd)⟩
          · have hnot : ¬ Names m pruned.val d :=
              fun ⟨_, h⟩ => h.elim (fun h => he (hb1.mpr h)) (fun h => hd (hb2.mpr h))
            apply WP.spec_bind (Usize.add_spec (by scalar_tac))
            intro i2 hi2
            simp only [WP.spec_ok]
            and_intros
            all_goals try scalar_tac
            intro j hj hji
            by_cases hlt'' : j < i.val
            · exact hprefix j hj hlt''
            · have : j = i.val := by scalar_tac
              subst this
              rw [← hm]
              exact hnot
    · simp only [WP.spec_ok, Bool.false_eq_true, false_iff]
      rintro ⟨m, hmem, hnames⟩
      obtain ⟨j, hj, rfl⟩ := List.getElem_of_mem hmem
      exact hprefix j hj (by scalar_tac) hnames
  · exact ⟨hi, hprefix⟩

/-- `pinned` decides `Pinned`. -/
theorem pinned_spec (inv : retention.Inventory) (pruned : Slice generation.GenerationId)
    (d : ids.Digest) :
    retention.pinned inv pruned d ⦃ r => r ↔ Pinned inv pruned.val d ⦄ := by
  unfold retention.pinned
  apply pinned_loop_spec
  · simp
  · intro j _ hj; simp at hj

/-- `live`: a root or a manifest that is not pruned names `d`. -/
theorem live_spec (inv : retention.Inventory) (pruned : Slice generation.GenerationId)
    (d : ids.Digest) :
    retention.live inv pruned d ⦃ r => r ↔ (d ∈ inv.roots.val ∨ Pinned inv pruned.val d) ⦄ := by
  unfold retention.live
  try dsimp only
  apply WP.spec_bind (contains_digest_spec (alloc.vec.Vec.deref inv.roots) d)
  intro b hb
  rw [deref_val] at hb
  split_ifs with h
  · simp only [WP.spec_ok, true_iff]
    exact Or.inl (hb.mp h)
  · refine WP.spec_mono (pinned_spec inv pruned d) ?_
    intro r hr
    constructor
    · intro h'; exact Or.inr (hr.mp h')
    · rintro (h' | h')
      · exact absurd (hb.mpr h') h
      · exact hr.mpr h'

/-- The deletion loop from position `i`: everything it collects is an
object of the inventory that is not live. -/
theorem unreferenced_loop_spec (inv : retention.Inventory) (pruned : List generation.GenerationId)
    (roots_sorted : Bool) (flags : alloc.vec.Vec retention.ManifestFlags)
    (hvalid : FlagsValid inv pruned flags.val)
    (hroots : roots_sorted = true → SortedDigests inv.roots.val)
    (out : alloc.vec.Vec ids.Digest) (i : Usize)
    (hi : i.val ≤ inv.objects.val.length) (hlen : out.val.length ≤ i.val)
    (hout : ∀ d ∈ out.val, d ∈ inv.objects.val ∧ ¬ (d ∈ inv.roots.val ∨ Pinned inv pruned d)) :
    retention.unreferenced_loop inv.generations inv.current inv.pending inv.manifests inv.roots
      inv.objects roots_sorted flags out i ⦃ v =>
      ∀ d ∈ v.val, d ∈ inv.objects.val ∧ ¬ (d ∈ inv.roots.val ∨ Pinned inv pruned d) ⦄ := by
  unfold retention.unreferenced_loop
  apply loop.spec_decr_nat
    (fun s : alloc.vec.Vec ids.Digest × Usize => inv.objects.val.length - s.2.val)
    (fun s : alloc.vec.Vec ids.Digest × Usize => s.2.val ≤ inv.objects.val.length ∧
      s.1.val.length ≤ s.2.val ∧
      ∀ d ∈ s.1.val, d ∈ inv.objects.val ∧ ¬ (d ∈ inv.roots.val ∨ Pinned inv pruned d))
  · rintro ⟨out, i⟩ ⟨hi, hlen, hout⟩
    dsimp only at hi hlen hout
    unfold retention.unreferenced_loop.body
    try dsimp only
    split_ifs with hlt
    · have hlt' : i.val < inv.objects.val.length := by scalar_tac
      step as ⟨ c, hc ⟩
      have hvalid_s : FlagsValid inv pruned (alloc.vec.Vec.deref flags).val := by
        simpa [deref_val] using hvalid
      apply WP.spec_bind (live_fast_spec inv pruned (alloc.vec.Vec.deref flags) roots_sorted hvalid_s hroots c)
      intro b hb
      split_ifs with hlive
      · simp only [bind_ok]
        apply WP.spec_bind (Usize.add_spec (by scalar_tac))
        intro i' hi'
        simp only [WP.spec_ok]
        and_intros
        all_goals try scalar_tac
        all_goals exact hout
      · have hmax : out.val.length < Usize.max := by
          have := inv.objects.property
          scalar_tac
        apply WP.spec_bind (alloc.vec.Vec.push_spec out c hmax)
        intro out' hout'
        have hlen' : out'.val.length = out.val.length + 1 := by rw [hout']; simp
        apply WP.spec_bind (Usize.add_spec (by scalar_tac))
        intro i' hi'
        simp only [WP.spec_ok]
        and_intros
        all_goals try scalar_tac
        intro g hg
        rw [hout'] at hg
        rcases List.mem_append.mp hg with h | h
        · exact hout g h
        · simp only [List.mem_singleton] at h
          subst h
          refine ⟨?_, fun hr => hlive (hb.mpr hr)⟩
          rw [hc]
          exact List.getElem_mem _
    · simp only [WP.spec_ok]
      exact hout
  · exact ⟨hi, hlen, hout⟩

/-- `unreferenced` collects only objects of the inventory that are not
live. -/
theorem unreferenced_spec (inv : retention.Inventory) (pruned : Slice generation.GenerationId) :
    retention.unreferenced inv pruned ⦃ v =>
      ∀ d ∈ v.val, d ∈ inv.objects.val ∧ ¬ (d ∈ inv.roots.val ∨ Pinned inv pruned.val d) ⦄ := by
  unfold retention.unreferenced
  apply WP.spec_bind (is_sorted_digests_spec (alloc.vec.Vec.deref inv.roots))
  intro roots_sorted hroots
  rw [deref_val] at hroots
  apply WP.spec_bind (compute_manifest_flags_spec inv pruned)
  intro flags hflags
  exact unreferenced_loop_spec inv pruned.val roots_sorted flags hflags hroots.mp _ 0#usize
    (by simp) (by simp) (by simp)

/-- What `plan` returns: pruned generations are in the inventory and not
retained; deleted digests are objects that no root and no manifest of a
generation that stays names. -/
theorem plan_spec (inv : retention.Inventory) (keep : Usize) :
    retention.plan inv keep ⦃ p =>
      (∀ g ∈ p.prune.val, g ∈ inv.generations.ids.val ∧ ¬ Retained inv keep g) ∧
      (∀ d ∈ p.delete.val, d ∈ inv.objects.val ∧
        ¬ (d ∈ inv.roots.val ∨ Pinned inv p.prune.val d)) ⦄ := by
  unfold retention.plan
  apply WP.spec_bind (prune_spec inv keep)
  intro pruned hp
  try dsimp only
  apply WP.spec_bind (unreferenced_spec inv (alloc.vec.Vec.deref pruned))
  intro deleted hd
  simp only [WP.spec_ok]
  refine ⟨hp, fun d h => ?_⟩
  have := hd d h
  rw [deref_val] at this
  exact this

/-- `T5`: nothing a retained manifest names, as an entry or as displaced,
and nothing a root names is deleted. -/
theorem plan_deletes_nothing_live (inv : retention.Inventory) (keep : Usize) :
    retention.plan inv keep ⦃ p => ∀ d ∈ p.delete.val, d ∉ inv.roots.val ∧
      ∀ m ∈ inv.manifests.val, Retained inv keep m.generation →
        d ∉ m.entries.val ∧ d ∉ m.displaced.val ⦄ := by
  refine WP.spec_mono (plan_spec inv keep) ?_
  rintro p ⟨hprune, hdelete⟩ d hd
  obtain ⟨_, hlive⟩ := hdelete d hd
  refine ⟨fun h => hlive (Or.inl h), fun m hm hret => ?_⟩
  have hnot : m.generation ∉ p.prune.val := fun h => (hprune _ h).2 hret
  exact ⟨fun h => hlive (Or.inr ⟨m, hm, hnot, Or.inl h⟩),
    fun h => hlive (Or.inr ⟨m, hm, hnot, Or.inr h⟩)⟩

/-- `GC-1`: a pruned generation is one of the inventory's, and none of
`current`, `pending` and the newest `keep`. -/
theorem plan_prunes_only_old (inv : retention.Inventory) (keep : Usize) :
    retention.plan inv keep ⦃ p => ∀ g ∈ p.prune.val, g ∈ inv.generations.ids.val ∧
      inv.current ≠ some g ∧ inv.pending ≠ some g ∧
      ∀ i (h : i < inv.generations.ids.val.length), inv.generations.ids.val[i] = g →
        keep.val < inv.generations.ids.val.length - i ⦄ := by
  refine WP.spec_mono (plan_spec inv keep) ?_
  rintro p ⟨hprune, _⟩ g hg
  obtain ⟨hmem, hret⟩ := hprune g hg
  refine ⟨hmem, fun h => hret (Or.inr (Or.inl h)), fun h => hret (Or.inr (Or.inr h)),
    fun i hi heq => ?_⟩
  by_contra hk
  exact hret (Or.inl ⟨i, hi, heq, by omega⟩)

/-- `GC-2`: every deleted digest is an object of the inventory, and with
`keep` at least the number of generations nothing is pruned. -/
theorem plan_within_inventory (inv : retention.Inventory) (keep : Usize) :
    retention.plan inv keep ⦃ p => (∀ d ∈ p.delete.val, d ∈ inv.objects.val) ∧
      (inv.generations.ids.val.length ≤ keep.val → p.prune.val = []) ⦄ := by
  refine WP.spec_mono (plan_spec inv keep) ?_
  rintro p ⟨hprune, hdelete⟩
  refine ⟨fun d hd => (hdelete d hd).1, fun hn => ?_⟩
  apply List.eq_nil_iff_forall_not_mem.mpr
  intro g hg
  obtain ⟨hmem, hret⟩ := hprune g hg
  obtain ⟨i, hi, rfl⟩ := List.getElem_of_mem hmem
  exact hret (Or.inl ⟨i, hi, rfl, by omega⟩)

end Gripsack.Kernel.Retention
