import Extracted.GripsackKernel.Layer
import Kernel.Ids

/-!
# The layer fold (docs/spec/machines.md)

Theorems over the Aeneas translation of `gripsack_kernel::layer`.

* `winners_once` (`MACH-1`): the result is strictly ascending by key, so no
  key is given twice, and its keys are exactly the keys some claim names.
* `winners_latest` (`MACH-2`): every claim of the result is one of the claims
  given, and no claim on its key has a later layer.
* `winners_order_free` (`MACH-3`): two listings of the same claims have the
  same result.

`placed` and `folded` are the fold as plain list functions; `place_spec` and
`winners_spec` show the Rust computes them, and `Latest` is what the fold
keeps true of the claims read so far.
-/

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Kernel.Layer

/-- Of two claims on one key, the one of the later layer. -/
def laterOf (a b : layer.Claim) : layer.Claim := if a.layer < b.layer then b else a

/-- `place` as a list function: `c` put into a list ascending by key. -/
def placed (c : layer.Claim) : List layer.Claim → List layer.Claim
  | [] => [c]
  | h :: t =>
    if h.key < c.key then h :: placed c t
    else if h.key = c.key then laterOf h c :: t
    else c :: h :: t

/-- `winners` as a list function. -/
def folded (claims : List layer.Claim) : List layer.Claim :=
  claims.foldl (fun won c => placed c won) []

/-- Strictly ascending by key. -/
def Ascending (l : List layer.Claim) : Prop := l.Pairwise (fun a b => a.key.val < b.key.val)

/-- `won` holds, once per key, the latest claim of `claims`. -/
def Latest (claims won : List layer.Claim) : Prop :=
  Ascending won ∧
  (∀ w ∈ won, w ∈ claims ∧ ∀ c ∈ claims, c.key = w.key → c.layer.val ≤ w.layer.val) ∧
  (∀ c ∈ claims, ∃ w ∈ won, w.key = c.key)

/-! ## The list functions -/

theorem laterOf_key {a b : layer.Claim} (h : a.key = b.key) : (laterOf a b).key = b.key := by
  unfold laterOf; split <;> simp [h]

theorem length_placed (c : layer.Claim) (l : List layer.Claim) :
    (placed c l).length ≤ l.length + 1 := by
  induction l with
  | nil => simp [placed]
  | cons h t ih =>
    unfold placed
    split_ifs <;> simp
    omega

/-- What `placed` holds: the claims of other keys, and one claim of `c`'s key
that is `c` or a later one. -/
theorem mem_placed {c x : layer.Claim} {l : List layer.Claim} (hl : Ascending l)
    (hx : x ∈ placed c l) :
    (x ∈ l ∧ x.key ≠ c.key) ∨
    (x.key = c.key ∧ (x = c ∨ x ∈ l) ∧ c.layer.val ≤ x.layer.val ∧
      ∀ y ∈ l, y.key = c.key → y.layer.val ≤ x.layer.val) := by
  induction l with
  | nil =>
    simp only [placed, List.mem_singleton] at hx
    subst hx
    simp
  | cons h t ih =>
    have ⟨hh, ht⟩ := List.pairwise_cons.mp hl
    unfold placed at hx
    split_ifs at hx with hlt heq
    · rcases List.mem_cons.mp hx with rfl | hx
      · left
        exact ⟨List.mem_cons_self, by intro h; rw [h] at hlt; scalar_tac⟩
      · rcases ih ht hx with ⟨hm, hk⟩ | ⟨hk, hm, hle, hall⟩
        · exact Or.inl ⟨List.mem_cons_of_mem _ hm, hk⟩
        · right
          refine ⟨hk, hm.imp id (List.mem_cons_of_mem _), hle, ?_⟩
          intro y hy hyk
          rcases List.mem_cons.mp hy with rfl | hy
          · rw [hyk] at hlt; scalar_tac
          · exact hall y hy hyk
    · rcases List.mem_cons.mp hx with rfl | hx
      · right
        refine ⟨laterOf_key heq, ?_, ?_, ?_⟩
        · unfold laterOf; split <;> simp
        · unfold laterOf; split <;> scalar_tac
        · intro y hy hyk
          rcases List.mem_cons.mp hy with rfl | hy
          · unfold laterOf; split <;> scalar_tac
          · have := hh y hy
            rw [hyk, heq] at this
            scalar_tac
      · left
        refine ⟨List.mem_cons_of_mem _ hx, ?_⟩
        intro hk
        have := hh x hx
        rw [hk, heq] at this
        scalar_tac
    · have hgt : c.key.val < h.key.val := by
        have : h.key.val ≠ c.key.val := fun e => heq (by scalar_tac)
        scalar_tac
      rcases List.mem_cons.mp hx with rfl | hx
      · right
        refine ⟨rfl, Or.inl rfl, le_refl _, ?_⟩
        intro y hy hyk
        rcases List.mem_cons.mp hy with rfl | hy
        · rw [hyk] at hgt; omega
        · have := hh y hy
          rw [hyk] at this
          omega
      · left
        refine ⟨hx, ?_⟩
        intro hk
        rcases List.mem_cons.mp hx with rfl | hx
        · rw [hk] at hgt; omega
        · have := hh x hx
          rw [hk] at this
          omega

/-- Nothing is removed: every key of the list is still there, and `c`'s is. -/
theorem placed_keeps (c : layer.Claim) (l : List layer.Claim) :
    (∃ x ∈ placed c l, x.key = c.key) ∧ ∀ y ∈ l, ∃ x ∈ placed c l, x.key = y.key := by
  induction l with
  | nil => simp [placed]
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
    · refine ⟨⟨c, List.mem_cons_self, rfl⟩, ?_⟩
      intro y hy
      exact ⟨y, List.mem_cons_of_mem _ hy, rfl⟩

theorem ascending_placed {c : layer.Claim} {l : List layer.Claim} (hl : Ascending l) :
    Ascending (placed c l) := by
  induction l with
  | nil => simp [placed, Ascending]
  | cons h t ih =>
    have ⟨hh, ht⟩ := List.pairwise_cons.mp hl
    unfold placed
    split_ifs with hlt heq
    · refine List.pairwise_cons.mpr ⟨?_, ih ht⟩
      intro x hx
      rcases mem_placed ht hx with ⟨hm, _⟩ | ⟨hk, _⟩
      · exact hh x hm
      · rw [hk]; scalar_tac
    · refine List.pairwise_cons.mpr ⟨?_, ht⟩
      intro x hx
      rw [laterOf_key heq, ← heq]
      exact hh x hx
    · have hgt : c.key.val < h.key.val := by
        have : h.key.val ≠ c.key.val := fun e => heq (by scalar_tac)
        scalar_tac
      refine List.pairwise_cons.mpr ⟨?_, hl⟩
      intro x hx
      rcases List.mem_cons.mp hx with rfl | hx
      · exact hgt
      · exact lt_trans hgt (hh x hx)

/-- One more claim keeps `Latest`. -/
theorem latest_placed {claims won : List layer.Claim} (c : layer.Claim)
    (h : Latest claims won) : Latest (claims ++ [c]) (placed c won) := by
  obtain ⟨hasc, hmax, hall⟩ := h
  refine ⟨ascending_placed hasc, ?_, ?_⟩
  · intro w hw
    rcases mem_placed hasc hw with ⟨hm, hk⟩ | ⟨hk, hm, hle, hrest⟩
    · obtain ⟨hin, hle⟩ := hmax w hm
      refine ⟨List.mem_append_left _ hin, ?_⟩
      intro d hd hdk
      rcases List.mem_append.mp hd with hd | hd
      · exact hle d hd hdk
      · rw [List.mem_singleton.mp hd] at hdk
        exact absurd hdk.symm hk
    · refine ⟨?_, ?_⟩
      · rcases hm with rfl | hm
        · simp
        · exact List.mem_append_left _ (hmax w hm).1
      · intro d hd hdk
        rcases List.mem_append.mp hd with hd | hd
        · obtain ⟨y, hy, hyk⟩ := hall d hd
          have := (hmax y hy).2 d hd hyk.symm
          have := hrest y hy (by rw [hyk, hdk, hk])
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

theorem latest_folded (claims : List layer.Claim) : Latest claims (folded claims) := by
  induction claims using List.reverseRecOn with
  | nil => simp [folded, Latest, Ascending]
  | append_singleton l c ih =>
    have : folded (l ++ [c]) = placed c (folded l) := by simp [folded]
    rw [this]
    exact latest_placed c ih

/-- `Latest` names one list: the claims may be listed in any order. -/
theorem latest_unique {claims claims' won won' : List layer.Claim}
    (hperm : claims.Perm claims') (h : Latest claims won) (h' : Latest claims' won') :
    won = won' := by
  have sub : ∀ {a a' w w' : List layer.Claim}, (∀ x, x ∈ a → x ∈ a') → Latest a w →
      Latest a' w' → (∀ x, x ∈ a' → x ∈ a) → ∀ x ∈ w, x ∈ w' := by
    intro a a' w w' hsub hw hw' hsup x hx
    obtain ⟨hin, hle⟩ := hw.2.1 x hx
    obtain ⟨y, hy, hyk⟩ := hw'.2.2 x (hsub x hin)
    obtain ⟨hin', hle'⟩ := hw'.2.1 y hy
    have h1 := hle y (hsup y hin') hyk
    have h2 := hle' x (hsub x hin) hyk.symm
    have : y = x := by
      obtain ⟨yk, yl⟩ := y
      obtain ⟨xk, xl⟩ := x
      simp only at hyk h1 h2
      subst hyk
      have : yl = xl := by scalar_tac
      rw [this]
    exact this ▸ hy
  have hmem : ∀ x, x ∈ won ↔ x ∈ won' :=
    fun x => ⟨sub (fun _ => hperm.mem_iff.mp) h h' (fun _ => hperm.mem_iff.mpr) x,
      sub (fun _ => hperm.mem_iff.mpr) h' h (fun _ => hperm.mem_iff.mp) x⟩
  have nodup : ∀ {l : List layer.Claim}, Ascending l → l.Nodup := by
    intro l hl
    exact hl.imp (fun {a b} hab e => by rw [e] at hab; omega)
  have hp : won.Perm won' := (List.perm_ext_iff_of_nodup (nodup h.1) (nodup h'.1)).mpr hmem
  have h1 : Ascending won := h.1
  have h2 : Ascending won' := h'.1
  unfold Ascending at h1 h2
  exact hp.eq_of_pairwise (fun a b _ _ hab hba => by omega) h1 h2

/-! ## The translation computes them -/

theorem later_spec (a b : layer.Claim) : layer.later a b ⦃ r => r = laterOf a b ⦄ := by
  unfold layer.later laterOf
  split_ifs <;> simp

/-- The loop of `place`: before the claim is placed, `out` is the claims read
so far, all of smaller keys; after, `out` and the claims still to read are the
answer. -/
def PlaceInv (won : List layer.Claim) (claim : layer.Claim)
    (s : layer.Claim × alloc.vec.Vec layer.Claim × Bool) (i : Nat) : Prop :=
  s.1 = claim ∧ i ≤ won.length ∧
  if s.2.2 then s.2.1.val.length ≤ i + 1 ∧ s.2.1.val ++ won.drop i = placed claim won
  else s.2.1.val.length ≤ i ∧ s.2.1.val ++ placed claim (won.drop i) = placed claim won

theorem place_loop_spec (won : Slice layer.Claim) (claim : layer.Claim)
    (out : alloc.vec.Vec layer.Claim) (done : Bool) (i : Usize)
    (hlen : won.val.length < Usize.max)
    (hinv : PlaceInv won.val claim (claim, out, done) i.val) :
    layer.place_loop won claim out done i ⦃ r =>
      PlaceInv won.val claim r won.val.length ⦄ := by
  unfold layer.place_loop
  apply loop.spec_decr_nat
    (fun s : layer.Claim × alloc.vec.Vec layer.Claim × Bool × Usize =>
      won.val.length - s.2.2.2.val)
    (fun s => PlaceInv won.val claim (s.1, s.2.1, s.2.2.1) s.2.2.2.val)
  · rintro ⟨c, out, done, i⟩ ⟨hc, hi, hinv⟩
    dsimp only at hc hi hinv
    subst hc
    unfold layer.place_loop.body
    try dsimp only
    by_cases hlt : i < won.len
    · simp only [hlt, ↓reduceIte]
      have hlt' : i.val < won.val.length := by scalar_tac
      step as ⟨ held, hheld ⟩
      have hdrop : won.val.drop i.val = held :: won.val.drop (i.val + 1) := by
        rw [List.drop_eq_getElem_cons hlt', hheld]
      rcases Bool.eq_false_or_eq_true done with hd | hd
      · simp only [hd, ↓reduceIte] at hinv ⊢
        step as ⟨ out', hout' ⟩
        step as ⟨ i', hi' ⟩
        have hlen' := congrArg List.length hout'
        simp only [List.length_append, List.length_singleton] at hlen'
        refine ⟨⟨rfl, by scalar_tac, ?_⟩, by scalar_tac⟩
        simp only [↓reduceIte]
        refine ⟨by scalar_tac, ?_⟩
        rw [hi', hout', List.append_assoc, List.singleton_append, ← hdrop]
        exact hinv.2
      · simp only [hd, Bool.false_eq_true, ↓reduceIte] at hinv ⊢
        split_ifs with hless hsame
        · step as ⟨ out', hout' ⟩
          step as ⟨ i', hi' ⟩
          have hlen' := congrArg List.length hout'
          simp only [List.length_append, List.length_singleton] at hlen'
          refine ⟨⟨rfl, by scalar_tac, ?_⟩, by scalar_tac⟩
          simp only [Bool.false_eq_true, ↓reduceIte]
          refine ⟨by scalar_tac, ?_⟩
          rw [← hinv.2, hdrop, hi', hout']
          simp [placed, hless]
        · step with later_spec as ⟨ l, hl ⟩
          step as ⟨ out', hout' ⟩
          step as ⟨ i', hi' ⟩
          have hlen' := congrArg List.length hout'
          simp only [List.length_append, List.length_singleton] at hlen'
          refine ⟨⟨rfl, by scalar_tac, ?_⟩, by scalar_tac⟩
          simp only [↓reduceIte]
          refine ⟨by scalar_tac, ?_⟩
          rw [← hinv.2, hdrop, hi', hout', hl]
          simp [placed, hsame]
        · step as ⟨ out1, hout1 ⟩
          have hlen1 := congrArg List.length hout1
          simp only [List.length_append, List.length_singleton] at hlen1
          step as ⟨ out', hout' ⟩
          step as ⟨ i', hi' ⟩
          have hlen' := congrArg List.length hout'
          simp only [hout1, List.length_append, List.length_singleton] at hlen'
          refine ⟨⟨rfl, by scalar_tac, ?_⟩, by scalar_tac⟩
          simp only [↓reduceIte]
          refine ⟨by scalar_tac, ?_⟩
          rw [← hinv.2, hdrop, hi', hout', hout1]
          simp [placed, hless, hsame]
    · simp only [hlt, ↓reduceIte]
      refine (WP.spec_ok _).mpr ?_
      have : i.val = won.val.length := by scalar_tac
      rw [← this]
      exact ⟨rfl, hi, hinv⟩
  · exact hinv

theorem place_spec (won : Slice layer.Claim) (claim : layer.Claim)
    (hlen : won.val.length < Usize.max) :
    layer.place won claim ⦃ r => r.val = placed claim won.val ⦄ := by
  unfold layer.place
  apply WP.spec_bind (place_loop_spec won claim _ false 0#usize hlen (by simp [PlaceInv]))
  rintro ⟨c, out, done⟩ ⟨hc, _, hinv⟩
  dsimp only at hc hinv
  subst hc
  show (if done = true then ok out else out.push c) ⦃ r => r.val = placed c won.val ⦄
  split_ifs with hdone
  · simp only [hdone, ↓reduceIte, List.drop_length, List.append_nil] at hinv
    simp [hinv.2]
  · simp only [hdone, Bool.false_eq_true, ↓reduceIte, List.drop_length, placed] at hinv
    apply WP.spec_mono (alloc.vec.Vec.push_spec out c (by scalar_tac))
    intro r hr
    rw [hr, hinv.2]

theorem winners_loop_spec (claims : Slice layer.Claim) (won : alloc.vec.Vec layer.Claim)
    (i : Usize) (hi : i.val ≤ claims.val.length) (hlen : won.val.length ≤ i.val)
    (hwon : won.val = folded (claims.val.take i.val)) :
    layer.winners_loop claims won i ⦃ r => r.val = folded claims.val ⦄ := by
  unfold layer.winners_loop
  apply loop.spec_decr_nat
    (fun s : alloc.vec.Vec layer.Claim × Usize => claims.val.length - s.2.val)
    (fun s => s.2.val ≤ claims.val.length ∧ s.1.val.length ≤ s.2.val ∧
      s.1.val = folded (claims.val.take s.2.val))
  · rintro ⟨won, i⟩ ⟨hi, hlen, hwon⟩
    dsimp only at hi hlen hwon
    unfold layer.winners_loop.body
    try dsimp only
    split_ifs with hlt
    · have hlt' : i.val < claims.val.length := by scalar_tac
      have hmax := claims.property
      step as ⟨ c, hc ⟩
      apply WP.spec_bind (place_spec (alloc.vec.Vec.deref won) c (by
        simp only [alloc.vec.Vec.deref, Slice.from_val]; scalar_tac))
      intro won' hwon'
      apply WP.spec_bind (Usize.add_spec (by scalar_tac))
      intro i' hi'
      have hi'' : i'.val = i.val + 1 := by scalar_tac
      simp only [WP.spec_ok]
      simp only [alloc.vec.Vec.deref, Slice.from_val] at hwon'
      refine ⟨by scalar_tac, ?_, ?_, by scalar_tac⟩
      · have := length_placed c won.val
        rw [hwon']; scalar_tac
      · rw [hi'', hwon', hwon, List.take_add_one, List.getElem?_eq_getElem hlt', ← hc]
        simp [folded]
    · simp only [WP.spec_ok]
      have : i.val = claims.val.length := by scalar_tac
      rw [hwon, this, List.take_length]
  · exact ⟨hi, hlen, hwon⟩

/-- `winners` is the fold of `placed` over the claims. -/
theorem winners_spec (claims : Slice layer.Claim) :
    layer.winners claims ⦃ r => r.val = folded claims.val ⦄ := by
  unfold layer.winners
  apply winners_loop_spec <;> simp [folded]

/-! ## The claims of machines.md -/

/-- `MACH-1`: one claim for every key some layer claims and for no other key,
ascending, so no key is given twice. -/
theorem winners_once (claims : Slice layer.Claim) :
    layer.winners claims ⦃ r =>
      r.val.Pairwise (fun a b => a.key.val < b.key.val) ∧
      ∀ key, (∃ w ∈ r.val, w.key = key) ↔ ∃ c ∈ claims.val, c.key = key ⦄ := by
  apply WP.spec_mono (winners_spec claims)
  intro r hr
  obtain ⟨hasc, hmax, hall⟩ := hr ▸ latest_folded claims.val
  refine ⟨hasc, fun key => ⟨?_, ?_⟩⟩
  · rintro ⟨w, hw, rfl⟩
    exact ⟨w, (hmax w hw).1, rfl⟩
  · rintro ⟨c, hc, rfl⟩
    exact hall c hc

/-- `MACH-2`: a claim of the result was made, and no claim on its key is of a
later layer. -/
theorem winners_latest (claims : Slice layer.Claim) :
    layer.winners claims ⦃ r =>
      ∀ w ∈ r.val, w ∈ claims.val ∧
        ∀ c ∈ claims.val, c.key = w.key → c.layer.val ≤ w.layer.val ⦄ := by
  apply WP.spec_mono (winners_spec claims)
  intro r hr
  exact (hr ▸ latest_folded claims.val).2.1

/-- `MACH-3`: the result does not depend on the order in which the claims are
listed. -/
theorem winners_order_free (claims claims' : Slice layer.Claim)
    (hperm : claims.val.Perm claims'.val) :
    ∃ r, layer.winners claims = ok r ∧ layer.winners claims' = ok r := by
  obtain ⟨r, hr, hv⟩ := spec_exists_ok (winners_spec claims)
  obtain ⟨r', hr', hv'⟩ := spec_exists_ok (winners_spec claims')
  have : r = r' := by
    apply alloc.vec.Vec.ext
    rw [hv, hv']
    exact latest_unique hperm (latest_folded _) (latest_folded _)
  exact ⟨r, hr, this ▸ hr'⟩

end Gripsack.Kernel.Layer
