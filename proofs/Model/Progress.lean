import Model.World

/-!
# Per-step progress helpers for the closed deployment model (#490)

Connects the extracted `converge::turns`, `converge::start`, and `converge::step`
to the world state predicates (`EntryOf`, `cmdDest`, per-turn settlement, and
record tracking) without duplicating any kernel decision logic.
-/

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Model

open Classical
open Gripsack.Kernel.Deploy
open Gripsack.Kernel.Converge

private theorem entryOf_some_at (m : deploy.Manifest) (hm : (Dests m).Nodup)
    {j : Nat} (hj : j < m.slots.val.length) :
    EntryOf m m.slots.val[j].dest = some m.slots.val[j].entry := by
  have hmem : m.slots.val[j].dest ∈ Dests m :=
    List.mem_map.mpr ⟨m.slots.val[j], List.getElem_mem hj, rfl⟩
  have hne : EntryOf m m.slots.val[j].dest ≠ none := fun hn =>
    ((entryOf_none_iff m _).mp hn) hmem
  cases he : EntryOf m m.slots.val[j].dest with
  | none => exact absurd he hne
  | some e =>
    have hspec := (Kernel.spec_exists_ok (Kernel.Deploy.Manifest.entry_spec m m.slots.val[j].dest)).choose_spec.2.2 e he
    obtain ⟨k, hk, hkeq⟩ := List.getElem_of_mem hspec
    have hdest : m.slots.val[k].dest = m.slots.val[j].dest := by rw [hkeq]
    have hkj : k = j := by
      have hnd := List.pairwise_iff_getElem.mp hm
      by_contra hne_kj
      rcases Nat.lt_or_gt_of_ne hne_kj with hlt | hgt
      · exact hnd k j (by simpa [Dests] using hk) (by simpa [Dests] using hj) hlt (by simpa [Dests] using hdest)
      · exact hnd j k (by simpa [Dests] using hj) (by simpa [Dests] using hk) hgt (by simpa [Dests] using hdest.symm)
    subst hkj
    have : e = m.slots.val[k].entry := by rw [hkeq]
    rw [this]

private theorem turns_sorted_spec (f t : deploy.Manifest)
    (hf : ValidManifest f) (ht : ValidManifest t)
    (haf : Ascending f.slots.val) (hat : Ascending t.slots.val) :
    converge.list.turns_sorted (alloc.vec.Vec.deref f.slots) (alloc.vec.Vec.deref t.slots) ⦃ out =>
      (∀ turn ∈ out.val, turn.from = EntryOf f turn.dest ∧ turn.to = EntryOf t turn.dest) ∧
      (out.val.map (·.dest)).Nodup ∧
      (∀ d, EntryOf f d ≠ none ∨ EntryOf t d ≠ none → ∃ turn ∈ out.val, turn.dest = d) ⦄ := by
  have hroom : f.slots.val.length + t.slots.val.length ≤ Usize.max := by
    obtain ⟨_, hf2⟩ := hf; obtain ⟨_, ht2⟩ := ht; omega
  unfold converge.list.turns_sorted
  have h0 : converge.list.turns_sorted_loop0 (alloc.vec.Vec.deref f.slots) (alloc.vec.Vec.deref t.slots)
      (alloc.vec.Vec.new converge.Turn) 0#usize 0#usize ⦃ out =>
        out.val.map (·.dest) = Removed f t ∧
        ∀ turn ∈ out.val, turn.from = EntryOf f turn.dest ∧ turn.to = EntryOf t turn.dest ⦄ := by
    unfold converge.list.turns_sorted_loop0
    apply loop.spec_decr_nat
      (fun s : alloc.vec.Vec converge.Turn × Usize × Usize => f.slots.val.length - s.2.1.val)
      (fun s : alloc.vec.Vec converge.Turn × Usize × Usize =>
        s.2.1.val ≤ f.slots.val.length ∧ s.2.2.val ≤ t.slots.val.length ∧
        s.1.val.length ≤ s.2.1.val ∧
        s.1.val.map (·.dest) = ((f.slots.val.take s.2.1.val).filter (fun x => decide (x.dest ∉ Dests t))).map (·.dest) ∧
        (∀ turn ∈ s.1.val, turn.from = EntryOf f turn.dest ∧ turn.to = EntryOf t turn.dest) ∧
        (∀ k (hk : k < t.slots.val.length), k < s.2.2.val →
          ∀ (hi : s.2.1.val < f.slots.val.length), t.slots.val[k].dest.index.val < f.slots.val[s.2.1.val].dest.index.val))
    · rintro ⟨out, i, j⟩ ⟨hi, hj, hlen, hmap, hent, hjpre⟩
      dsimp only at hi hj hlen hmap hent hjpre
      unfold converge.list.turns_sorted_loop0.body
      dsimp only
      have hfl : (alloc.vec.Vec.deref f.slots).len.val = f.slots.val.length := by simp
      have htl : (alloc.vec.Vec.deref t.slots).len.val = t.slots.val.length := by simp
      by_cases hlt : i < (alloc.vec.Vec.deref f.slots).len
      · simp only [hlt, ↓reduceIte]
        have hlt' : i.val < f.slots.val.length := by scalar_tac
        step as ⟨ s, hs ⟩
        step as ⟨ v, hv ⟩
        have hs' : s = f.slots.val[i.val] := by simpa [deref_val] using hs
        have hpre_i : ∀ k (hk : k < (alloc.vec.Vec.deref t.slots).val.length), k < j.val →
            (alloc.vec.Vec.deref t.slots).val[k].dest.index.val < v.val := by
          intro k hk hkj
          simp only [deref_val] at hk ⊢
          rw [hv, hs']
          exact hjpre k hk hkj hlt'
        apply WP.spec_bind (advance_slot_index_spec (alloc.vec.Vec.deref t.slots) j v (by simpa using hj) hpre_i)
        intro j1 ⟨hj_le, hj1_len, hbefore1, hat1⟩
        simp only [deref_val] at hj1_len hbefore1 hat1
        have hbefore_d : ∀ k (hk : k < t.slots.val.length), k < j1.val →
            t.slots.val[k].dest.index.val < s.dest.index.val := by
          intro k hk hkj; rw [← hv]; exact hbefore1 k hk hkj
        have hat_d : ∀ (h : j1.val < t.slots.val.length),
            s.dest.index.val ≤ t.slots.val[j1.val].dest.index.val := by
          intro h; rw [← hv]; exact hat1 h
        have hmem_iff := ascending_mem_iff_at hat hj1_len s.dest hbefore_d hat_d
        have habs_step :
            (if j1 < (alloc.vec.Vec.deref t.slots).len then
              do
              let s1 ← Slice.index_usize (alloc.vec.Vec.deref t.slots) j1
              let b ← ids.DestId.same s1.dest s.dest
              ok (!b)
            else ok true) ⦃ absent => absent = true ↔ s.dest ∉ Dests t ⦄ := by
          by_cases hj1lt : j1 < (alloc.vec.Vec.deref t.slots).len
          · simp only [hj1lt, ↓reduceIte]
            have hj1lt' : j1.val < t.slots.val.length := by scalar_tac
            step as ⟨ s1, hs1 ⟩
            step as ⟨ b, hb ⟩
            simp only [WP.spec_ok, Bool.not_eq_true', Dests]
            rw [hmem_iff]
            have hs1' : s1 = t.slots.val[j1.val] := by simpa [deref_val] using hs1
            constructor
            · rintro hbf ⟨_, hdest⟩
              have hbtrue : b = true := hb.mpr (by rw [hs1', hdest])
              rw [hbtrue] at hbf; cases hbf
            · intro hnot
              cases hbval : b with
              | false => rfl
              | true =>
                exfalso; apply hnot
                exact ⟨hj1lt', by rw [← hs1']; exact hb.mp hbval⟩
          · simp only [hj1lt, ↓reduceIte, WP.spec_ok, true_iff, Dests]
            have hge : t.slots.val.length ≤ j1.val := by scalar_tac
            rw [hmem_iff]
            rintro ⟨h, _⟩; omega
        apply WP.spec_bind habs_step
        intro absent habs
        have hroom' : out.val.length < Usize.max := by scalar_tac
        let newTurn : converge.Turn := { dest := s.dest, «from» := some s.entry, «to» := none }
        have hpush_step :
            (if absent = true then alloc.vec.Vec.push out newTurn else ok out) ⦃ out1 =>
              out1.val.length ≤ i.val + 1 ∧
              out1.val.map (·.dest) = ((f.slots.val.take (i.val + 1)).filter (fun x => decide (x.dest ∉ Dests t))).map (·.dest) ∧
              ∀ turn ∈ out1.val, turn.from = EntryOf f turn.dest ∧ turn.to = EntryOf t turn.dest ⦄ := by
          by_cases ha : absent = true
          · simp only [ha, ↓reduceIte]
            step as ⟨ out1, hout1 ⟩
            have hnot : s.dest ∉ Dests t := habs.mp ha
            refine ⟨by rw [hout1]; simp; omega, ?_, ?_⟩
            · rw [hout1, List.map_append, hmap, List.take_succ_eq_append_getElem hlt',
                List.filter_append, List.map_append]
              have hnot' : f.slots.val[i.val].dest ∉ Dests t := by rw [← hs']; exact hnot
              simp [hnot', hs', newTurn]
            · intro turn hturn
              rw [hout1, List.mem_append, List.mem_singleton] at hturn
              rcases hturn with hturn | rfl
              · exact hent turn hturn
              · refine ⟨?_, ?_⟩
                · dsimp only [newTurn]; rw [hs']; exact (entryOf_some_at f hf.1 hlt').symm
                · dsimp only [newTurn]; exact ((entryOf_none_iff t s.dest).mpr hnot).symm
          · simp only [ha, ↓reduceIte]
            exact (WP.spec_ok _).mpr ⟨by omega, by
              rw [hmap, List.take_succ_eq_append_getElem hlt', List.filter_append, List.map_append]
              have hin : f.slots.val[i.val].dest ∈ Dests t := by
                by_contra hn; exact ha (habs.mpr (by rw [hs']; exact hn))
              simp [hin], hent⟩
        apply WP.spec_bind hpush_step
        intro out1 ⟨hlen1, hmap1, hent1⟩
        step as ⟨ i4, hi4 ⟩
        have hi4v : i4.val = i.val + 1 := by scalar_tac
        refine ⟨by omega, hj1_len, by omega, by rw [hi4v]; exact hmap1, hent1, ?_, by omega⟩
        intro k hk hkj hi'
        have hlt_s : f.slots.val[i.val].dest.index.val < f.slots.val[i4.val].dest.index.val :=
          ascending_lt haf hlt' hi' (by omega)
        rw [hs'] at hbefore_d
        exact Nat.lt_trans (hbefore_d k hk hkj) hlt_s
      · simp only [hlt, ↓reduceIte, WP.spec_ok]
        have heq : i.val = f.slots.val.length := by scalar_tac
        rw [heq, List.take_length] at hmap
        exact ⟨by simpa [Removed] using hmap, hent⟩
    · exact ⟨Nat.zero_le _, Nat.zero_le _, by simp, by simp, by simp, fun _ _ h _ => by simp at h⟩
  apply WP.spec_bind h0
  rintro out0 ⟨hmap0, hent0⟩
  have hlen0 : out0.val.length ≤ f.slots.val.length := by
    have := congrArg List.length hmap0
    simp only [List.length_map, Removed] at this
    rw [this]; exact List.length_filter_le _ _
  have h1 : converge.list.turns_sorted_loop1 (alloc.vec.Vec.deref f.slots) (alloc.vec.Vec.deref t.slots)
      out0 0#usize 0#usize ⦃ out =>
        out.val.map (·.dest) = Removed f t ++ Dests t ∧
        ∀ turn ∈ out.val, turn.from = EntryOf f turn.dest ∧ turn.to = EntryOf t turn.dest ⦄ := by
    unfold converge.list.turns_sorted_loop1
    apply loop.spec_decr_nat
      (fun s : alloc.vec.Vec converge.Turn × Usize × Usize => t.slots.val.length - s.2.2.val)
      (fun s : alloc.vec.Vec converge.Turn × Usize × Usize =>
        s.2.1.val ≤ f.slots.val.length ∧ s.2.2.val ≤ t.slots.val.length ∧
        s.1.val.length ≤ out0.val.length + s.2.2.val ∧
        s.1.val.map (·.dest) = Removed f t ++ (t.slots.val.take s.2.2.val).map (·.dest) ∧
        (∀ turn ∈ s.1.val, turn.from = EntryOf f turn.dest ∧ turn.to = EntryOf t turn.dest) ∧
        (∀ k (hk : k < f.slots.val.length), k < s.2.1.val →
          ∀ (htj : s.2.2.val < t.slots.val.length), f.slots.val[k].dest.index.val < t.slots.val[s.2.2.val].dest.index.val))
    · rintro ⟨out, fi, tj⟩ ⟨hfi, htj, hlen, hmap, hent, hfpre⟩
      dsimp only at hfi htj hlen hmap hent hfpre
      unfold converge.list.turns_sorted_loop1.body
      dsimp only
      have hfl : (alloc.vec.Vec.deref f.slots).len.val = f.slots.val.length := by simp
      have htl : (alloc.vec.Vec.deref t.slots).len.val = t.slots.val.length := by simp
      by_cases hlt : tj < (alloc.vec.Vec.deref t.slots).len
      · simp only [hlt, ↓reduceIte]
        have hlt' : tj.val < t.slots.val.length := by scalar_tac
        step as ⟨ s, hs ⟩
        step as ⟨ v, hv ⟩
        have hs' : s = t.slots.val[tj.val] := by simpa [deref_val] using hs
        have hpre_tj : ∀ k (hk : k < (alloc.vec.Vec.deref f.slots).val.length), k < fi.val →
            (alloc.vec.Vec.deref f.slots).val[k].dest.index.val < v.val := by
          intro k hk hkfi
          simp only [deref_val] at hk ⊢
          rw [hv, hs']
          exact hfpre k hk hkfi hlt'
        apply WP.spec_bind (advance_slot_index_spec (alloc.vec.Vec.deref f.slots) fi v (by simpa using hfi) hpre_tj)
        intro fi1 ⟨hfi_le, hfi1_len, hbefore1, hat1⟩
        simp only [deref_val] at hfi1_len hbefore1 hat1
        have hbefore_d : ∀ k (hk : k < f.slots.val.length), k < fi1.val →
            f.slots.val[k].dest.index.val < s.dest.index.val := by
          intro k hk hkf; rw [← hv]; exact hbefore1 k hk hkf
        have hat_d : ∀ (h : fi1.val < f.slots.val.length),
            s.dest.index.val ≤ f.slots.val[fi1.val].dest.index.val := by
          intro h; rw [← hv]; exact hat1 h
        have hmem_iff := ascending_mem_iff_at haf hfi1_len s.dest hbefore_d hat_d
        have hfe_step :
            (if fi1 < (alloc.vec.Vec.deref f.slots).len then
              do
              let s1 ← Slice.index_usize (alloc.vec.Vec.deref f.slots) fi1
              let b ← ids.DestId.same s1.dest s.dest
              if b then ok (some s1.entry) else ok none
            else ok none) ⦃ fe => fe = EntryOf f s.dest ⦄ := by
          by_cases hfi1lt : fi1 < (alloc.vec.Vec.deref f.slots).len
          · simp only [hfi1lt, ↓reduceIte]
            have hfi1lt' : fi1.val < f.slots.val.length := by scalar_tac
            step as ⟨ s1, hs1 ⟩
            step as ⟨ b, hb ⟩
            have hs1' : s1 = f.slots.val[fi1.val] := by simpa [deref_val] using hs1
            by_cases hbt : b = true
            · simp only [hbt, ↓reduceIte, WP.spec_ok]
              have hdeq : f.slots.val[fi1.val].dest = s.dest := by rw [← hs1']; exact hb.mp hbt
              rw [hs1', ← hdeq]
              exact (entryOf_some_at f hf.1 hfi1lt').symm
            · simp only [hbt, Bool.false_eq_true, ↓reduceIte, WP.spec_ok]
              have hnot : s.dest ∉ Dests f := by
                rw [Dests, hmem_iff]
                rintro ⟨_, hdeq⟩
                exact hbt (hb.mpr (by rw [hs1', hdeq]))
              exact ((entryOf_none_iff f s.dest).mpr hnot).symm
          · simp only [hfi1lt, ↓reduceIte, WP.spec_ok]
            have hge : f.slots.val.length ≤ fi1.val := by scalar_tac
            have hnot : s.dest ∉ Dests f := by
              rw [Dests, hmem_iff]
              rintro ⟨h, _⟩; omega
            exact ((entryOf_none_iff f s.dest).mpr hnot).symm
        apply WP.spec_bind hfe_step
        intro fe hfe
        have hroom' : out.val.length < Usize.max := by scalar_tac
        step as ⟨ out1, hout1 ⟩
        step as ⟨ tj1, htj1 ⟩
        have htj1v : tj1.val = tj.val + 1 := by scalar_tac
        refine ⟨hfi1_len, by omega, by rw [hout1]; simp; omega, ?_, ?_, ?_, by omega⟩
        · rw [hout1, List.map_append, hmap, htj1v, List.take_succ_eq_append_getElem hlt',
            List.map_append, List.append_assoc, hs']
          simp
        · intro turn hturn
          rw [hout1, List.mem_append, List.mem_singleton] at hturn
          rcases hturn with hturn | rfl
          · exact hent turn hturn
          · refine ⟨hfe, ?_⟩
            rw [hs']; exact (entryOf_some_at t ht.1 hlt').symm
        · intro k hk hkf htj'
          have hlt_s : t.slots.val[tj.val].dest.index.val < t.slots.val[tj1.val].dest.index.val :=
            ascending_lt hat hlt' htj' (by omega)
          rw [hs'] at hbefore_d
          exact Nat.lt_trans (hbefore_d k hk hkf) hlt_s
      · simp only [hlt, ↓reduceIte, WP.spec_ok]
        have heq : tj.val = t.slots.val.length := by scalar_tac
        rw [heq, List.take_length] at hmap
        exact ⟨by simpa [Dests] using hmap, hent⟩
    · exact ⟨Nat.zero_le _, Nat.zero_le _, by simp, by simp [hmap0], hent0, fun _ _ h _ => by simp at h⟩
  refine WP.spec_mono h1 ?_
  rintro out ⟨hmap, hent⟩
  have hrem : (Removed f t).Nodup :=
    List.Nodup.sublist (List.Sublist.map _ List.filter_sublist) hf.1
  have hnodup : (out.val.map (·.dest)).Nodup := by
    rw [hmap]
    exact List.Nodup.append hrem ht.1 (fun d h1 h2 => ((mem_removed f t d).mp h1).2 h2)
  refine ⟨hent, hnodup, ?_⟩
  intro d hd
  have hdin : d ∈ out.val.map (·.dest) := by
    rw [hmap, List.mem_append, mem_removed]
    rcases hd with hf' | ht'
    · have hdf : d ∈ Dests f := not_not.mp ((not_iff_not.mpr (entryOf_none_iff f d)).mp hf')
      by_cases hdt : d ∈ Dests t
      · exact Or.inr hdt
      · exact Or.inl ⟨hdf, hdt⟩
    · exact Or.inr (not_not.mp ((not_iff_not.mpr (entryOf_none_iff t d)).mp ht'))
  rw [List.mem_map] at hdin
  rcases hdin with ⟨turn, hturn, hdest⟩
  exact ⟨turn, hturn, hdest⟩

private theorem turns_linear_spec (f t : deploy.Manifest) (hf : ValidManifest f) (ht : ValidManifest t) :
    converge.list.turns_linear f t ⦃ out =>
      (∀ turn ∈ out.val, turn.from = EntryOf f turn.dest ∧ turn.to = EntryOf t turn.dest) ∧
      (out.val.map (·.dest)).Nodup ∧
      (∀ d, EntryOf f d ≠ none ∨ EntryOf t d ≠ none → ∃ turn ∈ out.val, turn.dest = d) ⦄ := by
  have hroom : f.slots.val.length + t.slots.val.length ≤ Usize.max := by
    obtain ⟨_, hf2⟩ := hf; obtain ⟨_, ht2⟩ := ht; omega
  unfold converge.list.turns_linear
  step with Kernel.Deploy.worklist_complete f t hroom hf.1 ht.1 as ⟨ list, hmem, hnodup ⟩
  unfold converge.list.turns_linear_loop
  have hloop : converge.list.turns_linear_loop f t list (alloc.vec.Vec.new converge.Turn) 0#usize ⦃ out =>
      out.val.map (·.dest) = list.val ∧
      ∀ turn ∈ out.val, turn.from = EntryOf f turn.dest ∧ turn.to = EntryOf t turn.dest ⦄ := by
    apply loop.spec_decr_nat
      (fun s : alloc.vec.Vec converge.Turn × Usize => list.val.length - s.2.val)
      (fun s : alloc.vec.Vec converge.Turn × Usize =>
        s.2.val ≤ list.val.length ∧
        s.1.val.map (·.dest) = list.val.take s.2.val ∧
        ∀ turn ∈ s.1.val, turn.from = EntryOf f turn.dest ∧ turn.to = EntryOf t turn.dest)
    · rintro ⟨out, i⟩ ⟨hi, hmap, hent⟩
      dsimp only at hi hmap hent
      unfold converge.list.turns_linear_loop.body
      dsimp only
      split_ifs with hlt
      · have hlt' : i.val < list.val.length := by scalar_tac
        step as ⟨ dest, hdest ⟩
        have hfe : deploy.Manifest.entry f dest = ok (EntryOf f dest) := entryOf_eq f dest
        have hte : deploy.Manifest.entry t dest = ok (EntryOf t dest) := entryOf_eq t dest
        simp only [hfe, hte]
        step as ⟨ fo, hfo ⟩
        step as ⟨ to_, hto ⟩
        have hlen_out : out.val.length = i.val := by
          have := congrArg List.length hmap
          simp [Nat.min_eq_left hi] at this
          exact this
        have hpush : out.val.length < Usize.max := by scalar_tac
        step as ⟨ out1, hout1 ⟩
        step as ⟨ i1, hi1 ⟩
        refine ⟨by scalar_tac, ?_, ?_, by scalar_tac⟩
        · have hi1v : i1.val = i.val + 1 := by scalar_tac
          rw [hi1v, hout1, List.map_append, hmap, List.take_add_one,
            List.getElem?_eq_getElem hlt', ← hdest]
          simp
        · intro turn hturn
          rw [hout1, List.mem_append, List.mem_singleton] at hturn
          rcases hturn with hturn | rfl
          · exact hent turn hturn
          · exact ⟨hfo, hto⟩
      · simp only [WP.spec_ok]
        have heq : i.val = list.val.length := by scalar_tac
        rw [heq, List.take_length] at hmap
        exact ⟨hmap, hent⟩
    · exact ⟨Nat.zero_le _, by simp, by simp⟩
  refine WP.spec_mono hloop ?_
  rintro out ⟨hmap, hent⟩
  refine ⟨hent, by rw [hmap]; exact hnodup, ?_⟩
  intro d hd
  have hdin : d ∈ list.val := by
    rw [hmem]
    rcases hd with hf' | ht'
    · left; exact not_not.mp ((not_iff_not.mpr (entryOf_none_iff f d)).mp hf')
    · right; exact not_not.mp ((not_iff_not.mpr (entryOf_none_iff t d)).mp ht')
  rw [← hmap, List.mem_map] at hdin
  rcases hdin with ⟨turn, hturn, hdest⟩
  exact ⟨turn, hturn, hdest⟩

/-- Every turn produced by `converge.list.turns` matches `EntryOf` on both manifests,
    and when both manifests are valid, every destination in either manifest
    appears in the work list (`DEP-5`). -/
theorem turns_spec (f t : deploy.Manifest) (hf : ValidManifest f) (ht : ValidManifest t) :
    converge.list.turns f t ⦃ out =>
      (∀ turn ∈ out.val, turn.from = EntryOf f turn.dest ∧ turn.to = EntryOf t turn.dest) ∧
      (out.val.map (·.dest)).Nodup ∧
      (∀ d, EntryOf f d ≠ none ∨ EntryOf t d ≠ none → ∃ turn ∈ out.val, turn.dest = d) ⦄ := by
  unfold converge.list.turns
  simp only [deploy.Manifest.impl.slots, bind_ok]
  step with ascending_spec (alloc.vec.Vec.deref f.slots) as ⟨ bf, hbf ⟩
  split_ifs with hbf_t
  · step with ascending_spec (alloc.vec.Vec.deref t.slots) as ⟨ bt, hbt ⟩
    split_ifs with hbt_t
    · exact turns_sorted_spec f t hf ht (by simpa [Kernel.deref_val] using hbf.mp hbf_t)
        (by simpa [Kernel.deref_val] using hbt.mp hbt_t)
    · exact turns_linear_spec f t hf ht
  · exact turns_linear_spec f t hf ht

/-- `converge.start` produces a work list covering both manifests, at index 0,
    with `cmdDest cmd` matching the first turn (or `none` + `Syncing` if empty). -/
theorem start_spec (f t : deploy.Manifest) (hf : ValidManifest f) (ht : ValidManifest t) :
    converge.start f t ⦃ r =>
      r.1.next = 0#usize ∧ r.1.recorded = false ∧ r.1.retries = 0#u8 ∧
      (∀ turn ∈ r.1.work.val, turn.from = EntryOf f turn.dest ∧ turn.to = EntryOf t turn.dest) ∧
      (r.1.work.val.map (·.dest)).Nodup ∧
      (∀ d, EntryOf f d ≠ none ∨ EntryOf t d ≠ none → ∃ turn ∈ r.1.work.val, turn.dest = d) ∧
      (∀ turn, Current r.1 = some turn → r.1.phase = .Observing ∧ r.2 = .Observe turn.dest) ∧
      (Current r.1 = none → r.1.phase = .Syncing ∧ r.2 = .Sync) ⦄ := by
  unfold converge.start
  step with turns_spec f t hf ht as ⟨ work, hent, hnodup, hcov ⟩
  unfold converge.enter
  dsimp only [deploy.Manifest.is_vacant]
  split_ifs with hlt
  · have hlt' : (0#usize).val < work.val.length := by scalar_tac
    step as ⟨ turn, hturn ⟩
    refine ⟨hent, hnodup, hcov, ?_, ?_⟩
    · intro t' ht'
      unfold Current at ht'
      rw [List.getElem?_eq_getElem hlt'] at ht'
      cases ht'
      simp [hturn]
    · intro hn
      unfold Current at hn
      rw [List.getElem?_eq_getElem hlt'] at hn
      cases hn
  · step as ⟨ s', hs' ⟩
    have hge : work.val.length = 0 := by scalar_tac
    refine ⟨by simp [hs'], by simp [hs'], by simp [hs'], by simpa [hs'] using hent,
      by simpa [hs'] using hnodup, by simpa [hs'] using hcov, ?_, ?_⟩
    · intro t' ht'
      unfold Current at ht'
      rw [hs'] at ht'
      simp [hge] at ht'
    · intro _
      simp [hs']

/-- Phases after the work list has ended. -/
def EndPhase : converge.Phase → Prop
  | .Syncing | .Forgetting | .Announcing | .Clearing => True
  | _ => False

/-- Per-step phase and focus discipline of `converge.step`: tracks how the
    machine moves between phases, keeps `cmdDest` aligned with `Current`, and
    records why `next` can advance or `Reporting .Next` can be entered. -/
def StepDiscipline (s : converge.Converge) (e : converge.Event)
    (r : converge.Converge × converge.Command) : Prop :=
  (∀ turn, Current r.1 = some turn → EndPhase r.1.phase ∨ (∃ en, r.1.phase = .Halted en) ∨ cmdDest r.2 = some turn.dest) ∧
  (Current r.1 = none → cmdDest r.2 = none) ∧
  (∀ turn, Current s = some turn →
    (r.1.next ≠ s.next →
      (s.phase = .Observing ∧ ∃ live, e = .Observed live none ∧
        deploy.switch_action turn.from turn.to live = ok .Nothing) ∨
      (s.phase = .Creating ∧ e = .Created) ∨
      (s.phase = .Splicing ∧ e = .Created) ∨
      (s.phase = .Discarding .Next ∧ e = .Done) ∨
      (s.phase = .Reporting .Next ∧ e = .Done)) ∧
    (r.1.phase = .Creating ∨ r.1.phase = .Taking ∨ r.1.phase = .Splicing →
      ((∃ fill, r.2 = .Create turn.dest fill ∨ r.2 = .Exchange turn.dest fill) ∨
       r.2 = .Withdraw turn.dest ∨ (∃ cut, r.2 = .Splice turn.dest cut)) ∧
      (∀ k, Evicted turn.to k → s.recorded = true)) ∧
    (r.1.phase = .Discarding .Next ∨ r.1.phase = .Keeping .Next →
      s.phase = .Taking) ∧
    (r.1.phase = .Reporting .Next →
      (s.phase = .Observing ∧ ∃ live a, e = .Observed live none ∧
        deploy.switch_action turn.from turn.to live = ok a ∧
        (a = .Drift ∨ ∃ k, a = .Unrestored k) ∧
        (∀ k, Evicted turn.to k → s.recorded = true) ∧
        (∀ k, a = .Unrestored k → s.recorded = true)) ∨
      s.phase = .Keeping .Next ∨
      (3 ≤ s.retries.val ∧ (s.recorded = true ∨ ∀ k, ¬ Forsaken turn k) ∧
        ((s.phase = .Creating ∧ e = .Exists) ∨
         (s.phase = .Taking ∧ e = .Missing) ∨
         (s.phase = .Splicing ∧ (e = .Exists ∨ e = .Missing)) ∨
         s.phase = .Discarding .Again ∨
         s.phase = .Reporting .Again))) ∧
    (r.1.phase = .Observing ∧ r.1.next = s.next ∧ r.1.retries.val > s.retries.val →
      (s.phase = .Creating ∧ e = .Exists) ∨
      (s.phase = .Taking ∧ e = .Missing) ∨
      (s.phase = .Splicing ∧ (e = .Exists ∨ e = .Missing)) ∨
      s.phase = .Discarding .Again ∨
      s.phase = .Reporting .Again) ∧
    (r.1.next = s.next → r.1.phase = .Discarding .Again ∨ r.1.phase = .Keeping .Again ∨
        r.1.phase = .Reporting .Again →
      (s.phase = .Observing ∧ ∃ live st, e = .Observed live (some st)) ∨
      s.phase = .Splicing ∨ (∃ w, s.phase = .Reverting w) ∨ s.phase = .Keeping .Again) ∧
    (r.1.phase = .Reporting .Again → s.phase = .Keeping .Again) ∧
    (r.1.next = s.next → r.1.retries.val ≥ s.retries.val) ∧
    (r.1.next = s.next → r.1.retries.val ≠ s.retries.val →
      r.1.phase = .Observing ∧ s.retries.val < 3 ∧ r.1.retries.val = s.retries.val + 1) ∧
    (r.1.next ≠ s.next → ∀ t', Current r.1 = some t' → r.1.retries = 0#u8))

private theorem owed_evicted_spec (turn : converge.Turn) (a : deploy.Action) (live : deploy.Live) :
    converge.owed turn a live ⦃ r =>
      r = none → (∀ k, ¬ Evicted turn.to k) ∧
        ((∃ k, a = .Unrestored k) → ∀ k, ¬ Forsaken turn k) ⦄ := by
  unfold converge.owed
  cases a <;> simp only <;> step* <;> simp_all [Forsaken]

private theorem enter_disc_spec (s : converge.Converge) :
    converge.enter s ⦃ r =>
      r.1.work = s.work ∧ r.1.next = s.next ∧
      (∀ t, Current r.1 = some t → r.1.retries = 0#u8 ∧ r.1.phase = .Observing ∧ r.2 = .Observe t.dest) ∧
      (Current r.1 = none → r.1.phase = .Syncing ∧ r.2 = .Sync) ⦄ := by
  unfold converge.enter
  dsimp only
  split_ifs with hlt
  · have hlt' : s.next.val < s.work.val.length := by scalar_tac
    step as ⟨ turn, hturn ⟩
    refine ⟨?_, ?_⟩
    · intro t' ht'
      rw [Current, List.getElem?_eq_getElem hlt'] at ht'
      cases ht'
      simp [hturn]
    · intro hn
      rw [Current, List.getElem?_eq_getElem hlt'] at hn
      cases hn
  · step as ⟨ c, hc ⟩
    have hge : s.work.val.length ≤ s.next.val := by scalar_tac
    refine ⟨by simp [hc], by simp [hc], ?_, ?_⟩
    · intro t' ht'
      rw [hc] at ht'
      rw [Current, List.getElem?_eq_none hge] at ht'
      cases ht'
    · intro _
      simp [hc]

private theorem advance_disc_spec (s : converge.Converge) :
    converge.advance s ⦃ r =>
      r.1.work = s.work ∧
      (s.next.val < s.work.val.length → r.1.next.val = s.next.val + 1 ∧
        (∀ t, Current r.1 = some t → r.1.retries = 0#u8 ∧ r.1.phase = .Observing ∧ r.2 = .Observe t.dest) ∧
        (Current r.1 = none → r.1.phase = .Syncing ∧ r.2 = .Sync)) ∧
      (¬ s.next.val < s.work.val.length → r.1.next = s.next ∧ r.1.phase = .Halted .Refused ∧
        r.2 = .Halt .Refused) ⦄ := by
  unfold converge.advance
  dsimp only
  split_ifs with hlt
  · have hlt' : s.next.val < s.work.val.length := by scalar_tac
    step as ⟨ n1, hn1 ⟩
    step with enter_disc_spec as ⟨ r, hw, hnx, hsome, hnone ⟩
    refine ⟨hw, fun _ => ⟨by rw [hnx]; scalar_tac, hsome, hnone⟩, fun h => absurd hlt' h⟩
  · have hge : ¬ s.next.val < s.work.val.length := by scalar_tac
    step as ⟨ r, hr ⟩
    simp_all

private theorem leave_disc_spec (s : converge.Converge) (turn : converge.Turn)
    (hcur : Current s = some turn) :
    converge.leave s turn ⦃ r =>
      r.1.work = s.work ∧
      (r.1.next = s.next → r.1.phase = .Recording ∧ r.1.retries = s.retries ∧
        ∃ k, r.2 = .Record turn.dest k) ∧
      (r.1.next ≠ s.next → r.1.next.val = s.next.val + 1 ∧
        (∀ t, Current r.1 = some t → r.1.retries = 0#u8 ∧ r.1.phase = .Observing ∧ r.2 = .Observe t.dest) ∧
        (Current r.1 = none → r.1.phase = .Syncing ∧ r.2 = .Sync)) ⦄ := by
  have hlt : s.next.val < s.work.val.length := by
    unfold Current at hcur
    by_contra hge
    rw [List.getElem?_eq_none (Nat.le_of_not_lt hge)] at hcur
    cases hcur
  unfold converge.leave
  step as ⟨ t, ht ⟩
  step as ⟨ dr, hdr ⟩
  step as ⟨ out, hout1, hout2 ⟩
  cases out with
  | some k =>
    simp only
    step as ⟨ r, hr ⟩
    simp_all
  | none =>
    simp only
    step with advance_disc_spec as ⟨ r, hw, hlt_post, _ ⟩
    obtain ⟨hnx, hsome, hnone⟩ := hlt_post hlt
    refine ⟨hw, (fun heq => by rw [heq] at hnx; omega), fun _ => ⟨hnx, hsome, hnone⟩⟩

@[simp] theorem current_same_wn (s : converge.Converge) (r : U8) (rec fg : Bool) (ph : converge.Phase) :
    Current { work := s.work, next := s.next, retries := r, recorded := rec, forget := fg, phase := ph } =
    Current s := rfl

private theorem again_disc_spec (s : converge.Converge) (turn : converge.Turn) :
    converge.again s turn ⦃ r =>
      r.1.work = s.work ∧ r.1.next = s.next ∧ cmdDest r.2 = some turn.dest ∧
      ((s.retries.val < 3 ∧ r.1.retries.val = s.retries.val + 1 ∧ r.1.phase = .Observing ∧
        r.2 = .Observe turn.dest) ∨
       (3 ≤ s.retries.val ∧ r.1.retries = s.retries ∧
        (r.1.phase = .Recording ∨ (r.1.phase = .Reporting .Next ∧ (s.recorded = true ∨ ∀ k, ¬ Forsaken turn k))))) ⦄ := by
  unfold converge.again
  split_ifs with hlt
  · have hlt' : s.retries.val < 3 := by
      have : converge.RETRIES.val = 3 := by simp [converge.RETRIES]
      scalar_tac
    step as ⟨ r1, hr1 ⟩
    exact ⟨rfl, Or.inl ⟨hlt', hr1⟩⟩
  · have hge : 3 ≤ s.retries.val := by
      have : converge.RETRIES.val = 3 := by simp [converge.RETRIES]
      scalar_tac
    step as ⟨ f, hf1, hf2 ⟩
    step as ⟨ o, ho1, ho2 ⟩
    cases o with
    | some k =>
      simp only
      step as ⟨ r, hr ⟩
      simp_all [cmdDest]
    | none =>
      simp only
      step as ⟨ r, hr ⟩
      have hfor : s.recorded = true ∨ ∀ k, ¬ Forsaken turn k := by
        cases ho2 rfl with
        | inl h => exact Or.inl h
        | inr h => exact Or.inr (hf2 h)
      simp_all [cmdDest]

private theorem follow_disc_spec (s : converge.Converge) (turn : converge.Turn)
    (t : converge.Then) (hcur : Current s = some turn) :
    converge.follow s turn t ⦃ r =>
      r.1.work = s.work ∧
      (t = .Next →
        (r.1.next = s.next → r.1.phase = .Recording ∧ r.1.retries = s.retries ∧
          ∃ k, r.2 = .Record turn.dest k) ∧
        (r.1.next ≠ s.next → r.1.next.val = s.next.val + 1 ∧
          (∀ t', Current r.1 = some t' → r.1.retries = 0#u8 ∧ r.1.phase = .Observing ∧ r.2 = .Observe t'.dest) ∧
          (Current r.1 = none → r.1.phase = .Syncing ∧ r.2 = .Sync))) ∧
      (t = .Again →
        r.1.next = s.next ∧ cmdDest r.2 = some turn.dest ∧
        ((s.retries.val < 3 ∧ r.1.retries.val = s.retries.val + 1 ∧ r.1.phase = .Observing ∧
          r.2 = .Observe turn.dest) ∨
         (3 ≤ s.retries.val ∧ r.1.retries = s.retries ∧
          (r.1.phase = .Recording ∨ (r.1.phase = .Reporting .Next ∧ (s.recorded = true ∨ ∀ k, ¬ Forsaken turn k)))))) ⦄ := by
  unfold converge.follow
  cases t with
  | Next =>
    step with leave_disc_spec s turn hcur as ⟨ r, hw, h1, h2 ⟩
    exact ⟨hw, h1, h2, fun h => (by cases h)⟩
  | Again =>
    step with again_disc_spec s turn as ⟨ r, hw, h1, h2, h3 ⟩
    exact ⟨hw, fun h => (by cases h), h1, h2, h3⟩

private theorem examine_disc_spec (s : converge.Converge) (turn : converge.Turn)
    (out : deploy.Live) (t : converge.Then) :
    converge.examine s turn out t ⦃ r =>
      r.1.work = s.work ∧ r.1.next = s.next ∧ r.1.retries = s.retries ∧
      cmdDest r.2 = some turn.dest ∧
      (r.1.phase = .Discarding t ∨ r.1.phase = .Keeping t) ⦄ := by
  converge_walk [converge.examine] using [cmdDest]

private theorem install_disc_spec (s : converge.Converge) (d : ids.DestId)
    (t : deploy.Entry) (live : deploy.Live) :
    converge.install s d t live ⦃ r =>
      r.1.work = s.work ∧ r.1.next = s.next ∧ r.1.retries = s.retries ∧
      cmdDest r.2 = some d ∧
      ((r.1.phase = .Creating ∧ ∃ fill, r.2 = .Create d fill) ∨
       (r.1.phase = .Taking ∧ ∃ fill, r.2 = .Exchange d fill) ∨
       (r.1.phase = .Taking ∧ r.2 = .Withdraw d) ∨
       (r.1.phase = .Splicing ∧ r.2 = .Splice d .Upsert)) ⦄ := by
  converge_walk [converge.install, converge.put] using [cmdDest]

private theorem act_disc_spec (s : converge.Converge) (turn : converge.Turn) (live : deploy.Live)
    (hcur : Current s = some turn) :
    converge.act s turn live ⦃ r =>
      r.1.work = s.work ∧
      (∀ t', Current r.1 = some t' → (∃ en, r.1.phase = .Halted en) ∨ cmdDest r.2 = some t'.dest) ∧
      (Current r.1 = none → cmdDest r.2 = none) ∧
      (r.1.next ≠ s.next → deploy.switch_action turn.from turn.to live = ok .Nothing ∧
        ∀ t', Current r.1 = some t' → r.1.retries = 0#u8) ∧
      (r.1.phase = .Creating ∨ r.1.phase = .Taking ∨ r.1.phase = .Splicing →
        ((∃ fill, r.2 = .Create turn.dest fill ∨ r.2 = .Exchange turn.dest fill) ∨
         r.2 = .Withdraw turn.dest ∨ (∃ cut, r.2 = .Splice turn.dest cut)) ∧
        (∀ k, Evicted turn.to k → s.recorded = true)) ∧
      r.1.phase ≠ .Discarding .Next ∧ r.1.phase ≠ .Keeping .Next ∧
      r.1.phase ≠ .Discarding .Again ∧ r.1.phase ≠ .Keeping .Again ∧ r.1.phase ≠ .Reporting .Again ∧
      (r.1.phase = .Reporting .Next →
        ∃ a, deploy.switch_action turn.from turn.to live = ok a ∧
          (a = .Drift ∨ ∃ k, a = .Unrestored k) ∧
          (∀ k, Evicted turn.to k → s.recorded = true) ∧
          (∀ k, a = .Unrestored k → s.recorded = true)) ∧
      (r.1.next = s.next → r.1.retries = s.retries) ⦄ := by
  have hcur_eq : ∀ t', Current s = some t' → t' = turn := fun t' ht' => by
    rw [hcur] at ht'; exact Option.some.inj ht'.symm
  unfold converge.act
  step as ⟨ f, hf ⟩
  step as ⟨ t, ht ⟩
  step as ⟨ act, hact, _, _, _, _ ⟩
  step with owed_evicted_spec turn act live as ⟨ ow, how ⟩
  step as ⟨ out, hout1, hout2 ⟩
  cases out with
  | some k =>
    simp only
    step as ⟨ r, hr ⟩
    subst hr
    refine ⟨rfl, fun t' ht' => Or.inr (by simp [cmdDest, hcur_eq t' ht']),
      (fun hn => by simp [hcur] at hn),
      fun h => absurd rfl h,
      (fun h => by rcases h with h | h | h <;> cases h),
      by simp, by simp, by simp, by simp, by simp,
      (fun h => by cases h), fun _ => rfl⟩
  | none =>
    simp only
    have hrec_drop : ∀ k, Evicted turn.to k → s.recorded = true := by
      intro k hk
      cases hout2 rfl with
      | inl hr => exact hr
      | inr hn => exact absurd hk ((how hn).1 k)
    have hrec_unr : ∀ k, act = .Unrestored k → s.recorded = true := by
      intro k hk
      cases hout2 rfl with
      | inl hr => exact hr
      | inr hn =>
        obtain ⟨a', ha', _, hru, _, _, _⟩ := Kernel.spec_exists_ok (Kernel.Converge.switch_action_spec f t live)
        rw [hact, Result.ok.injEq] at ha'; subst ha'
        obtain ⟨hto, e, hfr, hdis⟩ := hru k (Or.inr hk)
        have hfk : Forsaken turn k := Or.inr ⟨by rwa [← ht], e, by rwa [← hf], hdis⟩
        exact absurd hfk ((how hn).2 k hk k)
    unfold converge.perform
    cases act with
    | Nothing =>
      simp only
      step with leave_disc_spec s turn hcur as ⟨ r, hw, hsame, hdiff ⟩
      by_cases hnx : r.1.next = s.next
      · obtain ⟨hph, hret, k, hcmd⟩ := hsame hnx
        refine ⟨hw, fun t' ht' => Or.inr ?_, fun hn => ?_, fun h => absurd hnx h,
          (fun h => by rw [hph] at h; rcases h with h | h | h <;> cases h),
          by simp [hph], by simp [hph], by simp [hph], by simp [hph], by simp [hph],
          (fun h => by rw [hph] at h; cases h), fun _ => hret⟩
        · have : Current s = some t' := by unfold Current at ht' ⊢; rw [← hw, ← hnx]; exact ht'
          rw [hcmd, cmdDest, hcur_eq t' this]
        · have : Current s = none := by unfold Current at hn ⊢; rw [← hw, ← hnx]; exact hn
          rw [hcur] at this; cases this
      · obtain ⟨_, hsome, hnone⟩ := hdiff hnx
        refine ⟨hw, fun t' ht' => Or.inr (by rw [(hsome t' ht').2.2]; rfl),
          (fun hn => by rw [(hnone hn).2]; rfl),
          fun _ => ⟨by simpa [hf, ht] using hact, fun t' ht' => (hsome t' ht').1⟩,
          fun h => ?_, ?_, ?_, ?_, ?_, ?_, fun h => ?_, fun h => absurd h hnx⟩
        all_goals
          (cases hc : Current r.1 with
           | some t' => have hp := (hsome t' hc).2.1; simp_all
           | none => have hp := (hnone hc).1; simp_all)
    | Drift =>
      simp only
      step as ⟨ r, hr ⟩
      subst hr
      refine ⟨rfl, fun t' ht' => Or.inr (by simp [cmdDest, hcur_eq t' ht']),
        (fun hn => by simp [hcur] at hn),
        fun h => absurd rfl h,
        (fun h => by rcases h with h | h | h <;> cases h),
        by simp, by simp, by simp, by simp, by simp,
        fun _ => ⟨.Drift, by simpa [hf, ht] using hact, Or.inl rfl, hrec_drop, fun _ h => by cases h⟩, fun _ => rfl⟩
    | Unrestored k =>
      simp only
      step as ⟨ r, hr ⟩
      subst hr
      refine ⟨rfl, fun t' ht' => Or.inr (by simp [cmdDest, hcur_eq t' ht']),
        (fun hn => by simp [hcur] at hn),
        fun h => absurd rfl h,
        (fun h => by rcases h with h | h | h <;> cases h),
        by simp, by simp, by simp, by simp, by simp,
        fun _ => ⟨.Unrestored k, by simpa [hf, ht] using hact, Or.inr ⟨k, rfl⟩, hrec_drop, fun k' hk' => hrec_unr k' (by cases hk'; rfl)⟩, fun _ => rfl⟩
    | Install | Displace =>
      simp only
      cases hto : turn.to with
      | none =>
        simp only
        step as ⟨ r, hr ⟩
        subst hr
        refine ⟨rfl, fun _ _ => Or.inl ⟨.Refused, rfl⟩,
          (fun hn => by simp [hcur] at hn),
          fun h => absurd rfl h,
          (fun h => by rcases h with h | h | h <;> cases h),
          by simp, by simp, by simp, by simp, by simp,
          (fun h => by cases h), fun _ => rfl⟩
      | some e =>
        simp only
        step with install_disc_spec s turn.dest e live as ⟨ r, hw, hnx, hret, hcd, hph ⟩
        have hcd' : ∀ t', Current r.1 = some t' → cmdDest r.2 = some t'.dest := fun t' ht' => by
          have : Current s = some t' := by unfold Current at ht' ⊢; rw [← hw, ← hnx]; exact ht'
          rw [hcd, hcur_eq t' this]
        have hnn : Current r.1 ≠ none := fun hn => by
          have : Current s = none := by unfold Current at hn ⊢; rw [← hw, ← hnx]; exact hn
          rw [hcur] at this; cases this
        rcases hph with ⟨hp, fill, hc⟩ | ⟨hp, fill, hc⟩ | ⟨hp, hc⟩ | ⟨hp, hc⟩
        · exact ⟨hw, fun t' ht' => Or.inr (hcd' t' ht'), fun hn => absurd hn hnn,
            fun h => absurd hnx h, fun _ => ⟨Or.inl ⟨fill, Or.inl hc⟩, by simpa [hto] using hrec_drop⟩,
            (by rw [hp]; simp), (by rw [hp]; simp), (by rw [hp]; simp), (by rw [hp]; simp), (by rw [hp]; simp),
            (fun h => by rw [hp] at h; cases h), fun _ => hret⟩
        · exact ⟨hw, fun t' ht' => Or.inr (hcd' t' ht'), fun hn => absurd hn hnn,
            fun h => absurd hnx h, fun _ => ⟨Or.inl ⟨fill, Or.inr hc⟩, by simpa [hto] using hrec_drop⟩,
            (by rw [hp]; simp), (by rw [hp]; simp), (by rw [hp]; simp), (by rw [hp]; simp), (by rw [hp]; simp),
            (fun h => by rw [hp] at h; cases h), fun _ => hret⟩
        · exact ⟨hw, fun t' ht' => Or.inr (hcd' t' ht'), fun hn => absurd hn hnn,
            fun h => absurd hnx h, fun _ => ⟨Or.inr (Or.inl hc), by simpa [hto] using hrec_drop⟩,
            (by rw [hp]; simp), (by rw [hp]; simp), (by rw [hp]; simp), (by rw [hp]; simp), (by rw [hp]; simp),
            (fun h => by rw [hp] at h; cases h), fun _ => hret⟩
        · exact ⟨hw, fun t' ht' => Or.inr (hcd' t' ht'), fun hn => absurd hn hnn,
            fun h => absurd hnx h, fun _ => ⟨Or.inr (Or.inr ⟨.Upsert, hc⟩), by simpa [hto] using hrec_drop⟩,
            (by rw [hp]; simp), (by rw [hp]; simp), (by rw [hp]; simp), (by rw [hp]; simp), (by rw [hp]; simp),
            (fun h => by rw [hp] at h; cases h), fun _ => hret⟩
    | Remove =>
      simp only
      cases hfr : turn.from with
      | none =>
        simp only
        step as ⟨ r, hr ⟩
        subst hr
        refine ⟨rfl, fun _ _ => Or.inl ⟨.Refused, rfl⟩,
          (fun hn => by simp [hcur] at hn),
          fun h => absurd rfl h,
          (fun h => by rcases h with h | h | h <;> cases h),
          by simp, by simp, by simp, by simp, by simp,
          (fun h => by cases h), fun _ => rfl⟩
      | some e =>
        simp only
        cases e.mode with
        | Block | Patch =>
          simp only
          step as ⟨ r, hr ⟩
          subst hr
          refine ⟨rfl, fun t' ht' => Or.inr (by simp [cmdDest, hcur_eq t' ht']),
            (fun hn => by simp [hcur] at hn),
            fun h => absurd rfl h,
            fun _ => ⟨Or.inr (Or.inr ⟨.Remove, rfl⟩), by simpa [hfr] using hrec_drop⟩,
            by simp, by simp, by simp, by simp, by simp,
            (fun h => by cases h), fun _ => rfl⟩
        | Link | Copy | Seed | Absent =>
          simp only
          step as ⟨ c, hc ⟩
          subst hc
          refine ⟨rfl, fun t' ht' => Or.inr (by simp [cmdDest, hcur_eq t' ht']),
            (fun hn => by simp [hcur] at hn),
            fun h => absurd rfl h,
            fun _ => ⟨Or.inr (Or.inl trivial), by simpa [hfr] using hrec_drop⟩,
            by simp, by simp, by simp, by simp, by simp,
            (fun h => by cases h), fun _ => rfl⟩
    | Restore k =>
      simp only
      step as ⟨ occ, hocc ⟩
      split_ifs with ho
      · step as ⟨ r, hr ⟩
        subst hr
        refine ⟨rfl, fun t' ht' => Or.inr (by simp [cmdDest, hcur_eq t' ht']),
          (fun hn => by simp [hcur] at hn),
          fun h => absurd rfl h,
          fun _ => ⟨Or.inr (Or.inr ⟨.Remove, rfl⟩), hrec_drop⟩,
          by simp, by simp, by simp, by simp, by simp,
          (fun h => by cases h), fun _ => rfl⟩
      · unfold converge.put
        step as ⟨ ab, hab ⟩
        split_ifs with ha
        · step as ⟨ c, hc ⟩
          subst hc
          refine ⟨rfl, fun t' ht' => Or.inr (by simp [cmdDest, hcur_eq t' ht']),
            (fun hn => by simp [hcur] at hn),
            fun h => absurd rfl h,
            fun _ => ⟨Or.inl ⟨.Node k.object k.perm, Or.inl rfl⟩, hrec_drop⟩,
            by simp, by simp, by simp, by simp, by simp,
            (fun h => by cases h), fun _ => rfl⟩
        · step as ⟨ c, hc ⟩
          subst hc
          refine ⟨rfl, fun t' ht' => Or.inr (by simp [cmdDest, hcur_eq t' ht']),
            (fun hn => by simp [hcur] at hn),
            fun h => absurd rfl h,
            fun _ => ⟨Or.inl ⟨.Node k.object k.perm, Or.inr rfl⟩, hrec_drop⟩,
            by simp, by simp, by simp, by simp, by simp,
            (fun h => by cases h), fun _ => rfl⟩

private theorem halt_disc (s : converge.Converge) (e : converge.Event) (en : converge.End) :
    StepDiscipline s e ({ s with phase := .Halted en }, .Halt en) := by
  refine ⟨fun _ _ => Or.inr (Or.inl ⟨en, rfl⟩), fun _ => rfl, fun turn _ => ?_⟩
  refine ⟨fun h => absurd rfl h,
    (fun h => by rcases h with h | h | h <;> cases h),
    (fun h => by rcases h with h | h <;> cases h),
    (fun h => by cases h),
    (fun h => by cases h.1),
    (fun _ h => by rcases h with h | h | h <;> cases h),
    (fun h => by cases h),
    fun _ => Nat.le_refl _, fun _ h => absurd rfl h, fun h => absurd rfl h⟩

private theorem finish_disc_spec (s : converge.Converge) (e : converge.Event) :
    converge.ending.finish s e ⦃ r => StepDiscipline s e r ⦄ := by
  unfold converge.ending.finish
  cases hph : s.phase <;> simp only <;> step* <;>
    simp_all [StepDiscipline, EndPhase, cmdDest, Current]

set_option maxHeartbeats 2000000 in
/-- `converge.step` obeys `StepDiscipline` on every state and event. -/
theorem step_discipline (s : converge.Converge) (e : converge.Event) :
    converge.step s e ⦃ r => StepDiscipline s e r ⦄ := by
  unfold converge.step
  step as ⟨ o, ho ⟩
  cases o with
  | some en =>
    simp only
    step as ⟨ r, hr ⟩
    subst hr
    exact halt_disc s e en
  | none =>
    simp only
    step as ⟨ b, hb ⟩
    split_ifs with hfail hlt
    · step as ⟨ r, hr ⟩
      subst hr
      exact halt_disc s e .Failed
    · have hlt' : s.next.val < s.work.val.length := by scalar_tac
      step as ⟨ turn, hturn ⟩
      have hcur : Current s = some turn := by
        unfold Current
        rw [List.getElem?_eq_getElem hlt', hturn]
      have hcur_eq : ∀ t', Current s = some t' → t' = turn := fun t' ht' => by
        rw [hcur] at ht'; exact Option.some.inj ht'.symm
      unfold converge.visit
      cases hph : s.phase with
      | Observing =>
        unfold converge.observed
        cases e with
        | Observed live tmp =>
          cases tmp with
          | some stale =>
            simp only
            step with examine_disc_spec s turn stale .Again as ⟨ r, hw, hnx, hret, hcd, hpr ⟩
            refine ⟨fun t' ht' => Or.inr (Or.inr ?_), fun hn => ?_, fun t0 ht0 => ?_⟩
            · have : Current s = some t' := by unfold Current at ht' ⊢; rw [← hw, ← hnx]; exact ht'
              rw [hcd, hcur_eq t' this]
            · have : Current s = none := by unfold Current at hn ⊢; rw [← hw, ← hnx]; exact hn
              rw [hcur] at this; cases this
            · obtain rfl := hcur_eq t0 ht0
              refine ⟨fun h => absurd hnx h,
                (fun h => by rcases hpr with hp | hp <;> rw [hp] at h <;> rcases h with h | h | h <;> cases h),
                (fun h => by rcases hpr with hp | hp <;> rw [hp] at h <;> rcases h with h | h <;> cases h),
                (fun h => by rcases hpr with hp | hp <;> rw [hp] at h <;> cases h),
                (fun h => by rcases hpr with hp | hp <;> rw [hp] at h <;> cases h.1),
                fun _ _ => Or.inl ⟨hph, live, stale, rfl⟩,
                (fun h => by rcases hpr with hp | hp <;> rw [hp] at h <;> cases h),
                (fun _ => by rw [hret]), fun _ h => absurd (by rw [hret]) h,
                fun h => absurd hnx h⟩
          | none =>
            simp only
            step with act_disc_spec s turn live hcur as ⟨ r, hw, h1, h2, h3, h4, h5, h6, h7, h8, h9, h10, h11 ⟩
            refine ⟨fun t' ht' => Or.inr (h1 t' ht'), h2, fun t0 ht0 => ?_⟩
            obtain rfl := hcur_eq t0 ht0
            refine ⟨fun h => Or.inl ⟨hph, live, rfl, (h3 h).1⟩, h4,
              (fun h => by rcases h with h | h; exact absurd h h5; exact absurd h h6),
              fun h => Or.inl ⟨hph, live, by obtain ⟨a, ha, hd, h1, h2⟩ := h10 h; exact ⟨a, rfl, ha, hd, h1, h2⟩⟩,
              fun ⟨_, hnx, hgt⟩ => by have := h11 hnx; rw [this] at hgt; omega,
              (fun _ h => by rcases h with h | h | h; exact absurd h h7; exact absurd h h8; exact absurd h h9),
              (fun h => absurd h h9),
              (fun hnx => by rw [h11 hnx]), fun hnx hne => absurd (by rw [h11 hnx]) hne,
              fun h => (h3 h).2⟩
        | _ =>
          simp only; step as ⟨ r, hr ⟩; subst hr; exact halt_disc s _ .Refused
      | Recording =>
        unfold converge.recorded
        cases e with
        | Stored =>
          simp only; simp only [WP.spec_ok]
          refine ⟨fun t' ht' => Or.inr (Or.inr (by simp [cmdDest, hcur_eq t' ht'])),
            (fun hn => by simp [hcur] at hn), fun t0 ht0 => ?_⟩
          obtain rfl := hcur_eq t0 ht0
          refine ⟨fun h => absurd rfl h,
            (fun h => by rcases h with h | h | h <;> cases h),
            (fun h => by rcases h with h | h <;> cases h),
            (fun h => by cases h),
            (fun h => by simp at h),
            (fun _ h => by rcases h with h | h | h <;> cases h),
            (fun h => by cases h),
            fun _ => Nat.le_refl _, fun _ h => absurd rfl h, fun h => absurd rfl h⟩
        | _ =>
          simp only; step as ⟨ r, hr ⟩; subst hr; exact halt_disc s _ .Refused
      | Creating =>
        unfold converge.created
        cases e with
        | Created =>
          simp only
          step with leave_disc_spec s turn hcur as ⟨ r, hw, hsame, hdiff ⟩
          by_cases hnx : r.1.next = s.next
          · obtain ⟨hpr, hret, k, hcmd⟩ := hsame hnx
            refine ⟨fun t' ht' => Or.inr (Or.inr ?_), fun hn => ?_, fun t0 ht0 => ?_⟩
            · have : Current s = some t' := by unfold Current at ht' ⊢; rw [← hw, ← hnx]; exact ht'
              rw [hcmd, cmdDest, hcur_eq t' this]
            · have : Current s = none := by unfold Current at hn ⊢; rw [← hw, ← hnx]; exact hn
              rw [hcur] at this; cases this
            · obtain rfl := hcur_eq t0 ht0
              refine ⟨fun h => absurd hnx h,
                (fun h => by rw [hpr] at h; rcases h with h | h | h <;> cases h),
                (fun h => by rw [hpr] at h; rcases h with h | h <;> cases h),
                (fun h => by rw [hpr] at h; cases h),
                (fun h => by rw [hpr] at h; cases h.1),
                (fun _ h => by rw [hpr] at h; rcases h with h | h | h <;> cases h),
                (fun h => by rw [hpr] at h; cases h),
                (fun _ => by rw [hret]), fun _ h => absurd (by rw [hret]) h, fun h => absurd hnx h⟩
          · obtain ⟨_, hsome, hnone⟩ := hdiff hnx
            refine ⟨fun t' ht' => Or.inr (Or.inr (by rw [(hsome t' ht').2.2]; rfl)),
              (fun hn => by rw [(hnone hn).2]; rfl), fun t0 ht0 => ?_⟩
            obtain rfl := hcur_eq t0 ht0
            refine ⟨fun _ => Or.inr (Or.inl ⟨hph, rfl⟩), ?_, ?_, ?_, fun h => absurd h.2.1 hnx,
              fun h => absurd h hnx, ?_, fun h => absurd h hnx, fun h => absurd h hnx,
              fun _ t' ht' => (hsome t' ht').1⟩
            all_goals
              (cases hc : Current r.1 with
               | some t' => have hp := (hsome t' hc).2.1; intro h; rw [hp] at h; rcases h with h | h | h <;> cases h
               | none => have hp := (hnone hc).1; intro h; rw [hp] at h; rcases h with h | h | h <;> cases h)
        | Exists =>
          simp only
          step with again_disc_spec s turn as ⟨ r, hw, hnx, hcd, hor ⟩
          refine ⟨fun t' ht' => Or.inr (Or.inr ?_), fun hn => ?_, fun t0 ht0 => ?_⟩
          · have : Current s = some t' := by unfold Current at ht' ⊢; rw [← hw, ← hnx]; exact ht'
            rw [hcd, hcur_eq t' this]
          · have : Current s = none := by unfold Current at hn ⊢; rw [← hw, ← hnx]; exact hn
            rw [hcur] at this; cases this
          · obtain rfl := hcur_eq t0 ht0
            rcases hor with ⟨hlt3, hinc, hpr, _⟩ | ⟨hge3, hret, hpr⟩
            · refine ⟨fun h => absurd hnx h,
                (fun h => by rw [hpr] at h; rcases h with h | h | h <;> cases h),
                (fun h => by rw [hpr] at h; rcases h with h | h <;> cases h),
                (fun h => by rw [hpr] at h; cases h),
                fun _ => Or.inl ⟨hph, rfl⟩,
                (fun _ h => by rw [hpr] at h; rcases h with h | h | h <;> cases h),
                (fun h => by rw [hpr] at h; cases h),
                (fun _ => by omega), fun _ _ => ⟨hpr, hlt3, hinc⟩, fun h => absurd hnx h⟩
            · refine ⟨fun h => absurd hnx h,
                (fun h => by rcases hpr with hp | ⟨hp, _⟩ <;> rw [hp] at h <;> rcases h with h | h | h <;> cases h),
                (fun h => by rcases hpr with hp | ⟨hp, _⟩ <;> rw [hp] at h <;> rcases h with h | h <;> cases h),
                (fun h => by rcases hpr with hp | ⟨_, hfor⟩; rw [hp] at h; cases h; exact Or.inr (Or.inr ⟨hge3, hfor, Or.inl ⟨hph, rfl⟩⟩)),
                (fun h => by rcases hpr with hp | ⟨hp, _⟩ <;> rw [hp] at h <;> cases h.1),
                (fun _ h => by rcases hpr with hp | ⟨hp, _⟩ <;> rw [hp] at h <;> rcases h with h | h | h <;> cases h),
                (fun h => by rcases hpr with hp | ⟨hp, _⟩ <;> rw [hp] at h <;> cases h),
                (fun _ => by rw [hret]), fun _ h => absurd (by rw [hret]) h, fun h => absurd hnx h⟩
        | _ =>
          simp only; step as ⟨ r, hr ⟩; subst hr; exact halt_disc s _ .Refused
      | Taking =>
        unfold converge.took
        cases e with
        | Exchanged out =>
          simp only
          step with examine_disc_spec s turn out .Next as ⟨ r, hw, hnx, hret, hcd, hpr ⟩
          refine ⟨fun t' ht' => Or.inr (Or.inr ?_), fun hn => ?_, fun t0 ht0 => ?_⟩
          · have : Current s = some t' := by unfold Current at ht' ⊢; rw [← hw, ← hnx]; exact ht'
            rw [hcd, hcur_eq t' this]
          · have : Current s = none := by unfold Current at hn ⊢; rw [← hw, ← hnx]; exact hn
            rw [hcur] at this; cases this
          · obtain rfl := hcur_eq t0 ht0
            refine ⟨fun h => absurd hnx h,
              (fun h => by rcases hpr with hp | hp <;> rw [hp] at h <;> rcases h with h | h | h <;> cases h),
              fun _ => hph,
              (fun h => by rcases hpr with hp | hp <;> rw [hp] at h <;> cases h),
              (fun h => by rcases hpr with hp | hp <;> rw [hp] at h <;> cases h.1),
              (fun _ h => by rcases hpr with hp | hp <;> rw [hp] at h <;> rcases h with h | h | h <;> cases h),
              (fun h => by rcases hpr with hp | hp <;> rw [hp] at h <;> cases h),
              (fun _ => by rw [hret]), fun _ h => absurd (by rw [hret]) h, fun h => absurd hnx h⟩
        | Withdrawn out =>
          simp only
          step with examine_disc_spec s turn out .Next as ⟨ r, hw, hnx, hret, hcd, hpr ⟩
          refine ⟨fun t' ht' => Or.inr (Or.inr ?_), fun hn => ?_, fun t0 ht0 => ?_⟩
          · have : Current s = some t' := by unfold Current at ht' ⊢; rw [← hw, ← hnx]; exact ht'
            rw [hcd, hcur_eq t' this]
          · have : Current s = none := by unfold Current at hn ⊢; rw [← hw, ← hnx]; exact hn
            rw [hcur] at this; cases this
          · obtain rfl := hcur_eq t0 ht0
            refine ⟨fun h => absurd hnx h,
              (fun h => by rcases hpr with hp | hp <;> rw [hp] at h <;> rcases h with h | h | h <;> cases h),
              fun _ => hph,
              (fun h => by rcases hpr with hp | hp <;> rw [hp] at h <;> cases h),
              (fun h => by rcases hpr with hp | hp <;> rw [hp] at h <;> cases h.1),
              (fun _ h => by rcases hpr with hp | hp <;> rw [hp] at h <;> rcases h with h | h | h <;> cases h),
              (fun h => by rcases hpr with hp | hp <;> rw [hp] at h <;> cases h),
              (fun _ => by rw [hret]), fun _ h => absurd (by rw [hret]) h, fun h => absurd hnx h⟩
        | Missing =>
          simp only
          step with again_disc_spec s turn as ⟨ r, hw, hnx, hcd, hor ⟩
          refine ⟨fun t' ht' => Or.inr (Or.inr ?_), fun hn => ?_, fun t0 ht0 => ?_⟩
          · have : Current s = some t' := by unfold Current at ht' ⊢; rw [← hw, ← hnx]; exact ht'
            rw [hcd, hcur_eq t' this]
          · have : Current s = none := by unfold Current at hn ⊢; rw [← hw, ← hnx]; exact hn
            rw [hcur] at this; cases this
          · obtain rfl := hcur_eq t0 ht0
            rcases hor with ⟨hlt3, hinc, hpr, _⟩ | ⟨hge3, hret, hpr⟩
            · refine ⟨fun h => absurd hnx h,
                (fun h => by rw [hpr] at h; rcases h with h | h | h <;> cases h),
                (fun h => by rw [hpr] at h; rcases h with h | h <;> cases h),
                (fun h => by rw [hpr] at h; cases h),
                fun _ => Or.inr (Or.inl ⟨hph, rfl⟩),
                (fun _ h => by rw [hpr] at h; rcases h with h | h | h <;> cases h),
                (fun h => by rw [hpr] at h; cases h),
                (fun _ => by omega), fun _ _ => ⟨hpr, hlt3, hinc⟩, fun h => absurd hnx h⟩
            · refine ⟨fun h => absurd hnx h,
                (fun h => by rcases hpr with hp | ⟨hp, _⟩ <;> rw [hp] at h <;> rcases h with h | h | h <;> cases h),
                (fun h => by rcases hpr with hp | ⟨hp, _⟩ <;> rw [hp] at h <;> rcases h with h | h <;> cases h),
                (fun h => by rcases hpr with hp | ⟨_, hfor⟩; rw [hp] at h; cases h; exact Or.inr (Or.inr ⟨hge3, hfor, Or.inr (Or.inl ⟨hph, rfl⟩)⟩)),
                (fun h => by rcases hpr with hp | ⟨hp, _⟩ <;> rw [hp] at h <;> cases h.1),
                (fun _ h => by rcases hpr with hp | ⟨hp, _⟩ <;> rw [hp] at h <;> rcases h with h | h | h <;> cases h),
                (fun h => by rcases hpr with hp | ⟨hp, _⟩ <;> rw [hp] at h <;> cases h),
                (fun _ => by rw [hret]), fun _ h => absurd (by rw [hret]) h, fun h => absurd hnx h⟩
        | _ =>
          simp only; step as ⟨ r, hr ⟩; subst hr; exact halt_disc s _ .Refused
      | Splicing =>
        unfold converge.spliced
        cases e with
        | Created =>
          simp only
          step with leave_disc_spec s turn hcur as ⟨ r, hw, hsame, hdiff ⟩
          by_cases hnx : r.1.next = s.next
          · obtain ⟨hpr, hret, k, hcmd⟩ := hsame hnx
            refine ⟨fun t' ht' => Or.inr (Or.inr ?_), fun hn => ?_, fun t0 ht0 => ?_⟩
            · have : Current s = some t' := by unfold Current at ht' ⊢; rw [← hw, ← hnx]; exact ht'
              rw [hcmd, cmdDest, hcur_eq t' this]
            · have : Current s = none := by unfold Current at hn ⊢; rw [← hw, ← hnx]; exact hn
              rw [hcur] at this; cases this
            · obtain rfl := hcur_eq t0 ht0
              refine ⟨fun h => absurd hnx h,
                (fun h => by rw [hpr] at h; rcases h with h | h | h <;> cases h),
                (fun h => by rw [hpr] at h; rcases h with h | h <;> cases h),
                (fun h => by rw [hpr] at h; cases h),
                (fun h => by rw [hpr] at h; cases h.1),
                (fun _ h => by rw [hpr] at h; rcases h with h | h | h <;> cases h),
                (fun h => by rw [hpr] at h; cases h),
                (fun _ => by rw [hret]), fun _ h => absurd (by rw [hret]) h, fun h => absurd hnx h⟩
          · obtain ⟨_, hsome, hnone⟩ := hdiff hnx
            refine ⟨fun t' ht' => Or.inr (Or.inr (by rw [(hsome t' ht').2.2]; rfl)),
              (fun hn => by rw [(hnone hn).2]; rfl), fun t0 ht0 => ?_⟩
            obtain rfl := hcur_eq t0 ht0
            refine ⟨fun _ => Or.inr (Or.inr (Or.inl ⟨hph, rfl⟩)), ?_, ?_, ?_, fun h => absurd h.2.1 hnx,
              fun h => absurd h hnx, ?_, fun h => absurd h hnx, fun h => absurd h hnx,
              fun _ t' ht' => (hsome t' ht').1⟩
            all_goals
              (cases hc : Current r.1 with
               | some t' => have hp := (hsome t' hc).2.1; intro h; rw [hp] at h; rcases h with h | h | h <;> cases h
               | none => have hp := (hnone hc).1; intro h; rw [hp] at h; rcases h with h | h | h <;> cases h)
        | Exists =>
          simp only
          step with again_disc_spec s turn as ⟨ r, hw, hnx, hcd, hor ⟩
          refine ⟨fun t' ht' => Or.inr (Or.inr ?_), fun hn => ?_, fun t0 ht0 => ?_⟩
          · have : Current s = some t' := by unfold Current at ht' ⊢; rw [← hw, ← hnx]; exact ht'
            rw [hcd, hcur_eq t' this]
          · have : Current s = none := by unfold Current at hn ⊢; rw [← hw, ← hnx]; exact hn
            rw [hcur] at this; cases this
          · obtain rfl := hcur_eq t0 ht0
            rcases hor with ⟨hlt3, hinc, hpr, _⟩ | ⟨hge3, hret, hpr⟩
            · refine ⟨fun h => absurd hnx h,
                (fun h => by rw [hpr] at h; rcases h with h | h | h <;> cases h),
                (fun h => by rw [hpr] at h; rcases h with h | h <;> cases h),
                (fun h => by rw [hpr] at h; cases h),
                fun _ => Or.inr (Or.inr (Or.inl ⟨hph, Or.inl rfl⟩)),
                (fun _ h => by rw [hpr] at h; rcases h with h | h | h <;> cases h),
                (fun h => by rw [hpr] at h; cases h),
                (fun _ => by omega), fun _ _ => ⟨hpr, hlt3, hinc⟩, fun h => absurd hnx h⟩
            · refine ⟨fun h => absurd hnx h,
                (fun h => by rcases hpr with hp | ⟨hp, _⟩ <;> rw [hp] at h <;> rcases h with h | h | h <;> cases h),
                (fun h => by rcases hpr with hp | ⟨hp, _⟩ <;> rw [hp] at h <;> rcases h with h | h <;> cases h),
                (fun h => by rcases hpr with hp | ⟨_, hfor⟩; rw [hp] at h; cases h; exact Or.inr (Or.inr ⟨hge3, hfor, Or.inr (Or.inr (Or.inl ⟨hph, Or.inl rfl⟩))⟩)),
                (fun h => by rcases hpr with hp | ⟨hp, _⟩ <;> rw [hp] at h <;> cases h.1),
                (fun _ h => by rcases hpr with hp | ⟨hp, _⟩ <;> rw [hp] at h <;> rcases h with h | h | h <;> cases h),
                (fun h => by rcases hpr with hp | ⟨hp, _⟩ <;> rw [hp] at h <;> cases h),
                (fun _ => by rw [hret]), fun _ h => absurd (by rw [hret]) h, fun h => absurd hnx h⟩
        | Missing =>
          simp only
          step with again_disc_spec s turn as ⟨ r, hw, hnx, hcd, hor ⟩
          refine ⟨fun t' ht' => Or.inr (Or.inr ?_), fun hn => ?_, fun t0 ht0 => ?_⟩
          · have : Current s = some t' := by unfold Current at ht' ⊢; rw [← hw, ← hnx]; exact ht'
            rw [hcd, hcur_eq t' this]
          · have : Current s = none := by unfold Current at hn ⊢; rw [← hw, ← hnx]; exact hn
            rw [hcur] at this; cases this
          · obtain rfl := hcur_eq t0 ht0
            rcases hor with ⟨hlt3, hinc, hpr, _⟩ | ⟨hge3, hret, hpr⟩
            · refine ⟨fun h => absurd hnx h,
                (fun h => by rw [hpr] at h; rcases h with h | h | h <;> cases h),
                (fun h => by rw [hpr] at h; rcases h with h | h <;> cases h),
                (fun h => by rw [hpr] at h; cases h),
                fun _ => Or.inr (Or.inr (Or.inl ⟨hph, Or.inr rfl⟩)),
                (fun _ h => by rw [hpr] at h; rcases h with h | h | h <;> cases h),
                (fun h => by rw [hpr] at h; cases h),
                (fun _ => by omega), fun _ _ => ⟨hpr, hlt3, hinc⟩, fun h => absurd hnx h⟩
            · refine ⟨fun h => absurd hnx h,
                (fun h => by rcases hpr with hp | ⟨hp, _⟩ <;> rw [hp] at h <;> rcases h with h | h | h <;> cases h),
                (fun h => by rcases hpr with hp | ⟨hp, _⟩ <;> rw [hp] at h <;> rcases h with h | h <;> cases h),
                (fun h => by rcases hpr with hp | ⟨_, hfor⟩; rw [hp] at h; cases h; exact Or.inr (Or.inr ⟨hge3, hfor, Or.inr (Or.inr (Or.inl ⟨hph, Or.inr rfl⟩))⟩)),
                (fun h => by rcases hpr with hp | ⟨hp, _⟩ <;> rw [hp] at h <;> cases h.1),
                (fun _ h => by rcases hpr with hp | ⟨hp, _⟩ <;> rw [hp] at h <;> rcases h with h | h | h <;> cases h),
                (fun h => by rcases hpr with hp | ⟨hp, _⟩ <;> rw [hp] at h <;> cases h),
                (fun _ => by rw [hret]), fun _ h => absurd (by rw [hret]) h, fun h => absurd hnx h⟩
        | Spliced read wrote out =>
          simp only
          step as ⟨ ex, _ ⟩
          split_ifs with hx
          · step as ⟨ c, hc ⟩
            subst hc
            refine ⟨fun t' ht' => Or.inr (Or.inr (by simp [cmdDest, hcur_eq t' ht'])),
              (fun hn => by simp [hcur] at hn), fun t0 ht0 => ?_⟩
            obtain rfl := hcur_eq t0 ht0
            refine ⟨fun h => absurd rfl h,
              (fun h => by rcases h with h | h | h <;> cases h),
              (fun h => by rcases h with h | h <;> cases h),
              (fun h => by cases h), (fun h => by cases h.1),
              fun _ _ => Or.inr (Or.inl hph),
              (fun h => by cases h),
              fun _ => Nat.le_refl _, fun _ h => absurd rfl h, fun h => absurd rfl h⟩
          · step as ⟨ c, hc ⟩
            subst hc
            refine ⟨fun t' ht' => Or.inr (Or.inr (by simp [cmdDest, hcur_eq t' ht'])),
              (fun hn => by simp [hcur] at hn), fun t0 ht0 => ?_⟩
            obtain rfl := hcur_eq t0 ht0
            refine ⟨fun h => absurd rfl h,
              (fun h => by rcases h with h | h | h <;> cases h),
              (fun h => by rcases h with h | h <;> cases h),
              (fun h => by cases h), (fun h => by cases h.1),
              (fun _ h => by rcases h with h | h | h <;> cases h),
              (fun h => by cases h),
              fun _ => Nat.le_refl _, fun _ h => absurd rfl h, fun h => absurd rfl h⟩
        | _ =>
          simp only; step as ⟨ r, hr ⟩; subst hr; exact halt_disc s _ .Refused
      | Reverting wrote =>
        unfold converge.reverted
        cases e with
        | Reverted out ours =>
          simp only
          split_ifs with ho
          · step as ⟨ ex, _ ⟩
            split_ifs with hx
            · step as ⟨ c, hc ⟩
              subst hc
              refine ⟨fun t' ht' => Or.inr (Or.inr (by simp [cmdDest, hcur_eq t' ht'])),
                (fun hn => by simp [hcur] at hn), fun t0 ht0 => ?_⟩
              obtain rfl := hcur_eq t0 ht0
              refine ⟨fun h => absurd rfl h,
                (fun h => by rcases h with h | h | h <;> cases h),
                (fun h => by rcases h with h | h <;> cases h),
                (fun h => by cases h), (fun h => by cases h.1),
                fun _ _ => Or.inr (Or.inr (Or.inl ⟨wrote, hph⟩)),
                (fun h => by cases h),
                fun _ => Nat.le_refl _, fun _ h => absurd rfl h, fun h => absurd rfl h⟩
            · step as ⟨ c, hc ⟩
              subst hc
              refine ⟨fun t' ht' => Or.inr (Or.inr (by simp [cmdDest, hcur_eq t' ht'])),
                (fun hn => by simp [hcur] at hn), fun t0 ht0 => ?_⟩
              obtain rfl := hcur_eq t0 ht0
              refine ⟨fun h => absurd rfl h,
                (fun h => by rcases h with h | h | h <;> cases h),
                (fun h => by rcases h with h | h <;> cases h),
                (fun h => by cases h), (fun h => by cases h.1),
                fun _ _ => Or.inr (Or.inr (Or.inl ⟨wrote, hph⟩)),
                (fun h => by cases h),
                fun _ => Nat.le_refl _, fun _ h => absurd rfl h, fun h => absurd rfl h⟩
          · step as ⟨ c, hc ⟩
            subst hc
            refine ⟨fun t' ht' => Or.inr (Or.inr (by simp [cmdDest, hcur_eq t' ht'])),
              (fun hn => by simp [hcur] at hn), fun t0 ht0 => ?_⟩
            obtain rfl := hcur_eq t0 ht0
            refine ⟨fun h => absurd rfl h,
              (fun h => by rcases h with h | h | h <;> cases h),
              (fun h => by rcases h with h | h <;> cases h),
              (fun h => by cases h), (fun h => by cases h.1),
              fun _ _ => Or.inr (Or.inr (Or.inl ⟨wrote, hph⟩)),
              (fun h => by cases h),
              fun _ => Nat.le_refl _, fun _ h => absurd rfl h, fun h => absurd rfl h⟩
        | Missing =>
          simp only
          step as ⟨ c, hc ⟩
          subst hc
          refine ⟨fun t' ht' => Or.inr (Or.inr (by simp [cmdDest, hcur_eq t' ht'])),
            (fun hn => by simp [hcur] at hn), fun t0 ht0 => ?_⟩
          obtain rfl := hcur_eq t0 ht0
          refine ⟨fun h => absurd rfl h,
            (fun h => by rcases h with h | h | h <;> cases h),
            (fun h => by rcases h with h | h <;> cases h),
            (fun h => by cases h), (fun h => by cases h.1),
            fun _ _ => Or.inr (Or.inr (Or.inl ⟨wrote, hph⟩)),
            (fun h => by cases h),
            fun _ => Nat.le_refl _, fun _ h => absurd rfl h, fun h => absurd rfl h⟩
        | _ =>
          simp only; step as ⟨ r, hr ⟩; subst hr; exact halt_disc s _ .Refused
      | Discarding th =>
        unfold converge.acknowledged
        cases e with
        | Done =>
          have hed : converge.Event.Done = .Done := rfl
          simp only
          step with follow_disc_spec s turn th hcur as ⟨ r, hw, hnext, hagain ⟩
          cases th with
          | Next =>
            obtain ⟨hsame, hdiff⟩ := hnext rfl
            by_cases hnx : r.1.next = s.next
            · obtain ⟨hpr, hret, k, hcmd⟩ := hsame hnx
              refine ⟨fun t' ht' => Or.inr (Or.inr ?_), fun hn => ?_, fun t0 ht0 => ?_⟩
              · have : Current s = some t' := by unfold Current at ht' ⊢; rw [← hw, ← hnx]; exact ht'
                rw [hcmd, cmdDest, hcur_eq t' this]
              · have : Current s = none := by unfold Current at hn ⊢; rw [← hw, ← hnx]; exact hn
                rw [hcur] at this; cases this
              · obtain rfl := hcur_eq t0 ht0
                refine ⟨fun h => absurd hnx h,
                  (fun h => by rw [hpr] at h; rcases h with h | h | h <;> cases h),
                  (fun h => by rw [hpr] at h; rcases h with h | h <;> cases h),
                  (fun h => by rw [hpr] at h; cases h),
                  (fun h => by rw [hpr] at h; cases h.1),
                  (fun _ h => by rw [hpr] at h; rcases h with h | h | h <;> cases h),
                  (fun h => by rw [hpr] at h; cases h),
                  (fun _ => by rw [hret]), fun _ h => absurd (by rw [hret]) h, fun h => absurd hnx h⟩
            · obtain ⟨_, hsome, hnone⟩ := hdiff hnx
              refine ⟨fun t' ht' => Or.inr (Or.inr (by rw [(hsome t' ht').2.2]; rfl)),
                (fun hn => by rw [(hnone hn).2]; rfl), fun t0 ht0 => ?_⟩
              obtain rfl := hcur_eq t0 ht0
              refine ⟨fun _ => Or.inr (Or.inr (Or.inr (Or.inl ⟨hph, hed⟩))), ?_, ?_, ?_, fun h => absurd h.2.1 hnx,
                fun h => absurd h hnx, ?_, fun h => absurd h hnx, fun h => absurd h hnx,
                fun _ t' ht' => (hsome t' ht').1⟩
              all_goals
                (cases hc : Current r.1 with
                 | some t' => have hp := (hsome t' hc).2.1; intro h; rw [hp] at h; rcases h with h | h | h <;> cases h
                 | none => have hp := (hnone hc).1; intro h; rw [hp] at h; rcases h with h | h | h <;> cases h)
          | Again =>
            obtain ⟨hnx, hcd, hor⟩ := hagain rfl
            refine ⟨fun t' ht' => Or.inr (Or.inr ?_), fun hn => ?_, fun t0 ht0 => ?_⟩
            · have : Current s = some t' := by unfold Current at ht' ⊢; rw [← hw, ← hnx]; exact ht'
              rw [hcd, hcur_eq t' this]
            · have : Current s = none := by unfold Current at hn ⊢; rw [← hw, ← hnx]; exact hn
              rw [hcur] at this; cases this
            · obtain rfl := hcur_eq t0 ht0
              rcases hor with ⟨hlt3, hinc, hpr, _⟩ | ⟨hge3, hret, hpr⟩
              · refine ⟨fun h => absurd hnx h,
                  (fun h => by rw [hpr] at h; rcases h with h | h | h <;> cases h),
                  (fun h => by rw [hpr] at h; rcases h with h | h <;> cases h),
                  (fun h => by rw [hpr] at h; cases h),
                  fun _ => Or.inr (Or.inr (Or.inr (Or.inl hph))),
                  (fun _ h => by rw [hpr] at h; rcases h with h | h | h <;> cases h),
                  (fun h => by rw [hpr] at h; cases h),
                  (fun _ => by omega), fun _ _ => ⟨hpr, hlt3, hinc⟩, fun h => absurd hnx h⟩
              · refine ⟨fun h => absurd hnx h,
                  (fun h => by rcases hpr with hp | ⟨hp, _⟩ <;> rw [hp] at h <;> rcases h with h | h | h <;> cases h),
                  (fun h => by rcases hpr with hp | ⟨hp, _⟩ <;> rw [hp] at h <;> rcases h with h | h <;> cases h),
                  (fun h => by rcases hpr with hp | ⟨_, hfor⟩; rw [hp] at h; cases h; exact Or.inr (Or.inr ⟨hge3, hfor, Or.inr (Or.inr (Or.inr (Or.inl hph)))⟩)),
                  (fun h => by rcases hpr with hp | ⟨hp, _⟩ <;> rw [hp] at h <;> cases h.1),
                  (fun _ h => by rcases hpr with hp | ⟨hp, _⟩ <;> rw [hp] at h <;> rcases h with h | h | h <;> cases h),
                  (fun h => by rcases hpr with hp | ⟨hp, _⟩ <;> rw [hp] at h <;> cases h),
                  (fun _ => by rw [hret]), fun _ h => absurd (by rw [hret]) h, fun h => absurd hnx h⟩
        | _ => simp only; step as ⟨ r, hr ⟩; subst hr; exact halt_disc s _ .Refused
      | Reporting th =>
        unfold converge.acknowledged
        cases e with
        | Done =>
          have hed : converge.Event.Done = .Done := rfl
          simp only
          step with follow_disc_spec s turn th hcur as ⟨ r, hw, hnext, hagain ⟩
          cases th with
          | Next =>
            obtain ⟨hsame, hdiff⟩ := hnext rfl
            by_cases hnx : r.1.next = s.next
            · obtain ⟨hpr, hret, k, hcmd⟩ := hsame hnx
              refine ⟨fun t' ht' => Or.inr (Or.inr ?_), fun hn => ?_, fun t0 ht0 => ?_⟩
              · have : Current s = some t' := by unfold Current at ht' ⊢; rw [← hw, ← hnx]; exact ht'
                rw [hcmd, cmdDest, hcur_eq t' this]
              · have : Current s = none := by unfold Current at hn ⊢; rw [← hw, ← hnx]; exact hn
                rw [hcur] at this; cases this
              · obtain rfl := hcur_eq t0 ht0
                refine ⟨fun h => absurd hnx h,
                  (fun h => by rw [hpr] at h; rcases h with h | h | h <;> cases h),
                  (fun h => by rw [hpr] at h; rcases h with h | h <;> cases h),
                  (fun h => by rw [hpr] at h; cases h),
                  (fun h => by rw [hpr] at h; cases h.1),
                  (fun _ h => by rw [hpr] at h; rcases h with h | h | h <;> cases h),
                  (fun h => by rw [hpr] at h; cases h),
                  (fun _ => by rw [hret]), fun _ h => absurd (by rw [hret]) h, fun h => absurd hnx h⟩
            · obtain ⟨_, hsome, hnone⟩ := hdiff hnx
              refine ⟨fun t' ht' => Or.inr (Or.inr (by rw [(hsome t' ht').2.2]; rfl)),
                (fun hn => by rw [(hnone hn).2]; rfl), fun t0 ht0 => ?_⟩
              obtain rfl := hcur_eq t0 ht0
              refine ⟨fun _ => Or.inr (Or.inr (Or.inr (Or.inr ⟨hph, hed⟩))), ?_, ?_, ?_, fun h => absurd h.2.1 hnx,
                fun h => absurd h hnx, ?_, fun h => absurd h hnx, fun h => absurd h hnx,
                fun _ t' ht' => (hsome t' ht').1⟩
              all_goals
                (cases hc : Current r.1 with
                 | some t' => have hp := (hsome t' hc).2.1; intro h; rw [hp] at h; rcases h with h | h | h <;> cases h
                 | none => have hp := (hnone hc).1; intro h; rw [hp] at h; rcases h with h | h | h <;> cases h)
          | Again =>
            obtain ⟨hnx, hcd, hor⟩ := hagain rfl
            refine ⟨fun t' ht' => Or.inr (Or.inr ?_), fun hn => ?_, fun t0 ht0 => ?_⟩
            · have : Current s = some t' := by unfold Current at ht' ⊢; rw [← hw, ← hnx]; exact ht'
              rw [hcd, hcur_eq t' this]
            · have : Current s = none := by unfold Current at hn ⊢; rw [← hw, ← hnx]; exact hn
              rw [hcur] at this; cases this
            · obtain rfl := hcur_eq t0 ht0
              rcases hor with ⟨hlt3, hinc, hpr, _⟩ | ⟨hge3, hret, hpr⟩
              · refine ⟨fun h => absurd hnx h,
                  (fun h => by rw [hpr] at h; rcases h with h | h | h <;> cases h),
                  (fun h => by rw [hpr] at h; rcases h with h | h <;> cases h),
                  (fun h => by rw [hpr] at h; cases h),
                  fun _ => Or.inr (Or.inr (Or.inr (Or.inr hph))),
                  (fun _ h => by rw [hpr] at h; rcases h with h | h | h <;> cases h),
                  (fun h => by rw [hpr] at h; cases h),
                  (fun _ => by omega), fun _ _ => ⟨hpr, hlt3, hinc⟩, fun h => absurd hnx h⟩
              · refine ⟨fun h => absurd hnx h,
                  (fun h => by rcases hpr with hp | ⟨hp, _⟩ <;> rw [hp] at h <;> rcases h with h | h | h <;> cases h),
                  (fun h => by rcases hpr with hp | ⟨hp, _⟩ <;> rw [hp] at h <;> rcases h with h | h <;> cases h),
                  (fun h => by rcases hpr with hp | ⟨_, hfor⟩; rw [hp] at h; cases h; exact Or.inr (Or.inr ⟨hge3, hfor, Or.inr (Or.inr (Or.inr (Or.inr hph)))⟩)),
                  (fun h => by rcases hpr with hp | ⟨hp, _⟩ <;> rw [hp] at h <;> cases h.1),
                  (fun _ h => by rcases hpr with hp | ⟨hp, _⟩ <;> rw [hp] at h <;> rcases h with h | h | h <;> cases h),
                  (fun h => by rcases hpr with hp | ⟨hp, _⟩ <;> rw [hp] at h <;> cases h),
                  (fun _ => by rw [hret]), fun _ h => absurd (by rw [hret]) h, fun h => absurd hnx h⟩
        | _ => simp only; step as ⟨ r, hr ⟩; subst hr; exact halt_disc s _ .Refused
      | Keeping th =>
        unfold converge.kept
        cases e with
        | Stored =>
          simp only
          step as ⟨ r, hr ⟩
          subst hr
          refine ⟨fun t' ht' => Or.inr (Or.inr (by simp [cmdDest, hcur_eq t' ht'])),
            (fun hn => by simp [hcur] at hn), fun t0 ht0 => ?_⟩
          obtain rfl := hcur_eq t0 ht0
          cases th with
          | Next =>
            refine ⟨fun h => absurd rfl h,
              (fun h => by rcases h with h | h | h <;> cases h),
              (fun h => by rcases h with h | h <;> cases h),
              fun _ => Or.inr (Or.inl hph),
              (fun h => by cases h.1),
              (fun _ h => by rcases h with h | h | h <;> cases h),
              (fun h => by cases h),
              fun _ => Nat.le_refl _, fun _ h => absurd rfl h, fun h => absurd rfl h⟩
          | Again =>
            refine ⟨fun h => absurd rfl h,
              (fun h => by rcases h with h | h | h <;> cases h),
              (fun h => by rcases h with h | h <;> cases h),
              (fun h => by cases h), (fun h => by cases h.1),
              fun _ _ => Or.inr (Or.inr (Or.inr hph)),
              fun _ => hph,
              fun _ => Nat.le_refl _, fun _ h => absurd rfl h, fun h => absurd rfl h⟩
        | _ =>
          simp only; step as ⟨ r, hr ⟩; subst hr; exact halt_disc s _ .Refused
      | Syncing | Forgetting | Announcing | Clearing | Halted _ =>
        exact finish_disc_spec s e
    · exact finish_disc_spec s e

/-- Every command emitted by `converge.step` determines the next phase uniquely. -/
def CmdMatchesPhase (c : converge.Command) (p : converge.Phase) : Prop :=
  match c with
  | .Observe _ => p = .Observing
  | .Record _ _ => p = .Recording
  | .Report _ _ => ∃ t, p = .Reporting t
  | .Create _ _ => p = .Creating
  | .Exchange _ _ | .Withdraw _ => p = .Taking
  | .Splice _ _ => p = .Splicing
  | .Revert _ => ∃ w, p = .Reverting w
  | .Discard _ => ∃ t, p = .Discarding t
  | .Keep _ => ∃ t, p = .Keeping t
  | .Sync => p = .Syncing
  | .ForgetHooks => p = .Forgetting
  | .Announce => p = .Announcing
  | .ClearPending => p = .Clearing
  | .Halt en => p = .Halted en

set_option maxHeartbeats 2000000 in
/-- Every call of `converge.step` returns a command matching the new phase. -/
theorem step_cmd_matches_phase (s : converge.Converge) (e : converge.Event) :
    converge.step s e ⦃ r => CmdMatchesPhase r.2 r.1.phase ⦄ := by
  have enter_ : ∀ (s : converge.Converge), converge.enter s ⦃ r => CmdMatchesPhase r.2 r.1.phase ⦄ := by
    intro s; converge_walk [converge.enter] using [CmdMatchesPhase]
  have advance_ : ∀ (s : converge.Converge), converge.advance s ⦃ r => CmdMatchesPhase r.2 r.1.phase ⦄ := by
    intro s; unfold converge.advance; step*; all_goals (clear enter_; simp_all [CmdMatchesPhase])
  have leave_ : ∀ (s : converge.Converge) (t : converge.Turn), converge.leave s t ⦃ r => CmdMatchesPhase r.2 r.1.phase ⦄ := by
    intro s t; unfold converge.leave; step*; all_goals (clear enter_ advance_; simp_all [CmdMatchesPhase])
  have again_ : ∀ (s : converge.Converge) (t : converge.Turn), converge.again s t ⦃ r => CmdMatchesPhase r.2 r.1.phase ⦄ := by
    intro s t; unfold converge.again; step*; all_goals (clear enter_ advance_ leave_; simp_all [CmdMatchesPhase])
  have follow_ : ∀ (s : converge.Converge) (t : converge.Turn) (th : converge.Then), converge.follow s t th ⦃ r => CmdMatchesPhase r.2 r.1.phase ⦄ := by
    intro s t th; unfold converge.follow; step*
  have examine_ : ∀ (s : converge.Converge) (t : converge.Turn) (o : deploy.Live) (th : converge.Then), converge.examine s t o th ⦃ r => CmdMatchesPhase r.2 r.1.phase ⦄ := by
    intro s t o th; converge_walk [converge.examine] using [CmdMatchesPhase]
  have install_ : ∀ (s : converge.Converge) (d : ids.DestId) (t : deploy.Entry) (l : deploy.Live), converge.install s d t l ⦃ r => CmdMatchesPhase r.2 r.1.phase ⦄ := by
    intro s d t l; converge_walk [converge.install, converge.put] using [CmdMatchesPhase]
  have act_ : ∀ (s : converge.Converge) (t : converge.Turn) (l : deploy.Live), converge.act s t l ⦃ r => CmdMatchesPhase r.2 r.1.phase ⦄ := by
    intro s t l; unfold converge.act converge.perform converge.put; step*; all_goals (clear enter_ advance_; converge_forget; simp_all [CmdMatchesPhase])
  have observed_ : ∀ (s : converge.Converge) (t : converge.Turn) (ev : converge.Event), converge.observed s t ev ⦃ r => CmdMatchesPhase r.2 r.1.phase ⦄ := by
    intro s t ev; unfold converge.observed; step*; all_goals (clear enter_ advance_; converge_forget; simp_all [CmdMatchesPhase])
  have recorded_ : ∀ (s : converge.Converge) (t : converge.Turn) (ev : converge.Event), converge.recorded s t ev ⦃ r => CmdMatchesPhase r.2 r.1.phase ⦄ := by
    intro s t ev; unfold converge.recorded; step*; all_goals (clear enter_ advance_; converge_forget; simp_all [CmdMatchesPhase])
  have created_ : ∀ (s : converge.Converge) (t : converge.Turn) (ev : converge.Event), converge.created s t ev ⦃ r => CmdMatchesPhase r.2 r.1.phase ⦄ := by
    intro s t ev; unfold converge.created; step*; all_goals (clear enter_ advance_; converge_forget; simp_all [CmdMatchesPhase])
  have took_ : ∀ (s : converge.Converge) (t : converge.Turn) (ev : converge.Event), converge.took s t ev ⦃ r => CmdMatchesPhase r.2 r.1.phase ⦄ := by
    intro s t ev; unfold converge.took; step*; all_goals (clear enter_ advance_; converge_forget; simp_all [CmdMatchesPhase])
  have spliced_ : ∀ (s : converge.Converge) (t : converge.Turn) (ev : converge.Event), converge.spliced s t ev ⦃ r => CmdMatchesPhase r.2 r.1.phase ⦄ := by
    intro s t ev; unfold converge.spliced; step*; all_goals (clear enter_ advance_; converge_forget; simp_all [CmdMatchesPhase])
  have reverted_ : ∀ (s : converge.Converge) (t : converge.Turn) (w : deploy.Kept) (ev : converge.Event), converge.reverted s t w ev ⦃ r => CmdMatchesPhase r.2 r.1.phase ⦄ := by
    intro s t w ev; unfold converge.reverted; step*; all_goals (clear enter_ advance_; converge_forget; simp_all [CmdMatchesPhase])
  have acknowledged_ : ∀ (s : converge.Converge) (t : converge.Turn) (th : converge.Then) (ev : converge.Event), converge.acknowledged s t th ev ⦃ r => CmdMatchesPhase r.2 r.1.phase ⦄ := by
    intro s t th ev; unfold converge.acknowledged; step*; all_goals (clear enter_ advance_; converge_forget; simp_all [CmdMatchesPhase])
  have kept_ : ∀ (s : converge.Converge) (t : converge.Turn) (th : converge.Then) (ev : converge.Event), converge.kept s t th ev ⦃ r => CmdMatchesPhase r.2 r.1.phase ⦄ := by
    intro s t th ev; unfold converge.kept; step*; all_goals (clear enter_ advance_; converge_forget; simp_all [CmdMatchesPhase])
  have finish_ : ∀ (s : converge.Converge) (ev : converge.Event), converge.ending.finish s ev ⦃ r => CmdMatchesPhase r.2 r.1.phase ⦄ := by
    intro s ev; unfold converge.ending.finish; step*; all_goals (clear enter_ advance_; converge_forget; simp_all [CmdMatchesPhase])
  have visit_ : ∀ (s : converge.Converge) (t : converge.Turn) (ev : converge.Event), converge.visit s t ev ⦃ r => CmdMatchesPhase r.2 r.1.phase ⦄ := by
    intro s t ev; unfold converge.visit; step*
  unfold converge.step
  step*
  all_goals (clear enter_ advance_; converge_forget; simp_all [CmdMatchesPhase])

set_option maxHeartbeats 2000000 in
/-- `Reverting` is entered only from `Splicing`. -/
theorem step_reverting_from_splicing (s : converge.Converge) (e : converge.Event) :
    converge.step s e ⦃ r => ∀ w0, r.1.phase = .Reverting w0 → s.phase = .Splicing ⦄ := by
  have enter_ : ∀ (s : converge.Converge), converge.enter s ⦃ r => ∀ w0, r.1.phase ≠ .Reverting w0 ⦄ := by
    intro s; unfold converge.enter; step*; all_goals simp_all
  have advance_ : ∀ (s : converge.Converge), converge.advance s ⦃ r => ∀ w0, r.1.phase ≠ .Reverting w0 ⦄ := by
    intro s; unfold converge.advance; step*; all_goals (clear enter_; simp_all)
  have leave_ : ∀ (s : converge.Converge) (t : converge.Turn), converge.leave s t ⦃ r => ∀ w0, r.1.phase ≠ .Reverting w0 ⦄ := by
    intro s t; unfold converge.leave; step*; all_goals (clear enter_ advance_; simp_all)
  have again_ : ∀ (s : converge.Converge) (t : converge.Turn), converge.again s t ⦃ r => ∀ w0, r.1.phase ≠ .Reverting w0 ⦄ := by
    intro s t; unfold converge.again; step*; all_goals (clear enter_ advance_ leave_; simp_all)
  have follow_ : ∀ (s : converge.Converge) (t : converge.Turn) (th : converge.Then), converge.follow s t th ⦃ r => ∀ w0, r.1.phase ≠ .Reverting w0 ⦄ := by
    intro s t th; unfold converge.follow; step*
  have examine_ : ∀ (s : converge.Converge) (t : converge.Turn) (o : deploy.Live) (th : converge.Then), converge.examine s t o th ⦃ r => ∀ w0, r.1.phase ≠ .Reverting w0 ⦄ := by
    intro s t o th; converge_walk [converge.examine]
  have install_ : ∀ (s : converge.Converge) (d : ids.DestId) (t : deploy.Entry) (l : deploy.Live), converge.install s d t l ⦃ r => ∀ w0, r.1.phase ≠ .Reverting w0 ⦄ := by
    intro s d t l; converge_walk [converge.install, converge.put]
  have act_ : ∀ (s : converge.Converge) (t : converge.Turn) (l : deploy.Live), converge.act s t l ⦃ r => ∀ w0, r.1.phase ≠ .Reverting w0 ⦄ := by
    intro s t l; unfold converge.act converge.perform converge.put; step*; all_goals (clear enter_ advance_; converge_forget; simp_all)
  have observed_ : ∀ (s : converge.Converge) (t : converge.Turn) (ev : converge.Event), converge.observed s t ev ⦃ r => ∀ w0, r.1.phase ≠ .Reverting w0 ⦄ := by
    intro s t ev; unfold converge.observed; step*; all_goals (clear enter_ advance_; converge_forget; simp_all)
  have recorded_ : ∀ (s : converge.Converge) (t : converge.Turn) (ev : converge.Event), converge.recorded s t ev ⦃ r => ∀ w0, r.1.phase ≠ .Reverting w0 ⦄ := by
    intro s t ev; unfold converge.recorded; step*; all_goals (clear enter_ advance_; converge_forget; simp_all)
  have created_ : ∀ (s : converge.Converge) (t : converge.Turn) (ev : converge.Event), converge.created s t ev ⦃ r => ∀ w0, r.1.phase ≠ .Reverting w0 ⦄ := by
    intro s t ev; unfold converge.created; step*; all_goals (clear enter_ advance_; converge_forget; simp_all)
  have took_ : ∀ (s : converge.Converge) (t : converge.Turn) (ev : converge.Event), converge.took s t ev ⦃ r => ∀ w0, r.1.phase ≠ .Reverting w0 ⦄ := by
    intro s t ev; unfold converge.took; step*; all_goals (clear enter_ advance_; converge_forget; simp_all)
  have spliced_ : ∀ (s : converge.Converge) (t : converge.Turn) (ev : converge.Event), converge.spliced s t ev ⦃ _ => True ⦄ := by
    intro s t ev; unfold converge.spliced; step*; all_goals trivial
  have reverted_ : ∀ (s : converge.Converge) (t : converge.Turn) (w : deploy.Kept) (ev : converge.Event), converge.reverted s t w ev ⦃ r => ∀ w0, r.1.phase ≠ .Reverting w0 ⦄ := by
    intro s t w ev; unfold converge.reverted; step*; all_goals (clear enter_ advance_; converge_forget; simp_all)
  have acknowledged_ : ∀ (s : converge.Converge) (t : converge.Turn) (th : converge.Then) (ev : converge.Event), converge.acknowledged s t th ev ⦃ r => ∀ w0, r.1.phase ≠ .Reverting w0 ⦄ := by
    intro s t th ev; unfold converge.acknowledged; step*; all_goals (clear enter_ advance_; converge_forget; simp_all)
  have kept_ : ∀ (s : converge.Converge) (t : converge.Turn) (th : converge.Then) (ev : converge.Event), converge.kept s t th ev ⦃ r => ∀ w0, r.1.phase ≠ .Reverting w0 ⦄ := by
    intro s t th ev; unfold converge.kept; step*; all_goals (clear enter_ advance_; converge_forget; simp_all)
  have finish_ : ∀ (s : converge.Converge) (ev : converge.Event), converge.ending.finish s ev ⦃ r => ∀ w0, r.1.phase ≠ .Reverting w0 ⦄ := by
    intro s ev; unfold converge.ending.finish; step*; all_goals (clear enter_ advance_; converge_forget; simp_all)
  have visit_ : ∀ (s : converge.Converge) (t : converge.Turn) (ev : converge.Event), converge.visit s t ev ⦃ r => ∀ w0, r.1.phase = .Reverting w0 → s.phase = .Splicing ⦄ := by
    intro s t ev
    unfold converge.visit
    cases hph : s.phase with
    | Observing => step with observed_ as ⟨ r, hr ⟩; exact absurd ‹_› (hr _)
    | Recording => step with recorded_ as ⟨ r, hr ⟩; exact absurd ‹_› (hr _)
    | Creating => step with created_ as ⟨ r, hr ⟩; exact absurd ‹_› (hr _)
    | Taking => step with took_ as ⟨ r, hr ⟩; exact absurd ‹_› (hr _)
    | Splicing => step with spliced_ as ⟨ r, _ ⟩
    | Reverting w => step with reverted_ as ⟨ r, hr ⟩; exact absurd ‹_› (hr _)
    | Discarding th => step with acknowledged_ as ⟨ r, hr ⟩; exact absurd ‹_› (hr _)
    | Keeping th => step with kept_ as ⟨ r, hr ⟩; exact absurd ‹_› (hr _)
    | Reporting th => step with acknowledged_ as ⟨ r, hr ⟩; exact absurd ‹_› (hr _)
    | Syncing | Forgetting | Announcing | Clearing | Halted _ =>
      step with finish_ as ⟨ r, hr ⟩; exact absurd ‹_› (hr _)
  unfold converge.step
  step*
  all_goals (clear enter_ advance_; converge_forget; simp_all)

end Gripsack.Model
