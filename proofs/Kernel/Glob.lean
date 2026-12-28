import Extracted.GripsackKernel.Glob

/-!
# The `asset` glob (docs/spec/select.md)

`glob::matches` is total and agrees with its specification (`SEL-10`, `SEL-11`):
`*` matches any run of bytes, `?` matches one byte, and every other byte
matches itself. The star may backtrack, so termination is not by one counter:
each round either moves the star's mark forward, or keeps it and consumes
pattern or name.
-/

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Kernel.Glob

/-- The glob specification: `*` (42) matches any run of bytes, `?` (63) matches
    one byte, and every other byte matches itself. -/
inductive Match : List U8 → List U8 → Prop where
  | nil : Match [] []
  | star_zero {ps ns} : Match ps ns → Match (42#u8 :: ps) ns
  | star_more {ps b ns} : Match (42#u8 :: ps) ns → Match (42#u8 :: ps) (b :: ns)
  | qmark {ps b ns} : Match ps ns → Match (63#u8 :: ps) (b :: ns)
  | lit {ps b ns} : b ≠ 42#u8 → b ≠ 63#u8 → Match ps ns → Match (b :: ps) (b :: ns)

theorem match_nil_left {ns : List U8} : Match [] ns ↔ ns = [] := by
  constructor
  · intro h; cases h; rfl
  · rintro rfl; exact Match.nil

theorem match_star_nil {ps : List U8} : Match (42#u8 :: ps) [] ↔ Match ps [] := by
  constructor
  · intro h; cases h with
    | star_zero h => exact h
  · exact Match.star_zero

theorem match_star_cons {ps : List U8} {b : U8} {ns : List U8} :
    Match (42#u8 :: ps) (b :: ns) ↔ Match ps (b :: ns) ∨ Match (42#u8 :: ps) ns := by
  constructor
  · intro h; cases h with
    | star_zero h => exact Or.inl h
    | star_more h => exact Or.inr h
    | lit hne _ _ => exact absurd rfl hne
  · rintro (h | h)
    · exact Match.star_zero h
    · exact Match.star_more h

theorem match_byte_cons {a : U8} {ps : List U8} {b : U8} {ns : List U8}
    (h1 : a ≠ 42#u8) (h2 : a = 63#u8 ∨ a = b) :
    Match (a :: ps) (b :: ns) ↔ Match ps ns := by
  constructor
  · intro h; cases h with
    | star_zero _ => exact absurd rfl h1
    | star_more _ => exact absurd rfl h1
    | qmark h => exact h
    | lit _ _ h => exact h
  · intro h
    rcases h2 with rfl | rfl
    · exact Match.qmark h
    · by_cases hq : a = 63#u8
      · subst hq; exact Match.qmark h
      · exact Match.lit h1 hq h

theorem match_stuck_cons {a : U8} {ps : List U8} {b : U8} {ns : List U8}
    (h1 : a ≠ 42#u8) (h2 : a ≠ 63#u8) (h3 : a ≠ b) :
    ¬ Match (a :: ps) (b :: ns) := by
  intro h; cases h with
  | star_zero _ => exact h1 rfl
  | star_more _ => exact h1 rfl
  | qmark _ => exact h2 rfl
  | lit _ _ _ => exact h3 rfl

theorem match_star_exists {ps ns : List U8} (h : Match (42#u8 :: ps) ns) :
    ∃ k, k ≤ ns.length ∧ Match ps (ns.drop k) := by
  induction ns with
  | nil =>
    exact ⟨0, Nat.le_refl 0, match_star_nil.mp h⟩
  | cons b ns ih =>
    rcases match_star_cons.mp h with h0 | hmore
    · exact ⟨0, Nat.zero_le _, h0⟩
    · rcases ih hmore with ⟨k, hk, hm⟩
      exact ⟨k + 1, Nat.succ_le_succ hk, hm⟩

theorem match_star_prepend {ps : List U8} (pref ns : List U8)
    (h : Match (42#u8 :: ps) ns) : Match (42#u8 :: ps) (pref ++ ns) := by
  induction pref with
  | nil => exact h
  | cons b pref ih => exact Match.star_more ih

theorem match_star_of_drop {ps ns : List U8} (k : Nat)
    (h : Match (42#u8 :: ps) (ns.drop k)) : Match (42#u8 :: ps) ns := by
  rw [← List.take_append_drop k ns]
  exact match_star_prepend (ns.take k) (ns.drop k) h

theorem nostar_consumes : ∀ (d : Nat) (xs ys : List U8),
    d ≤ xs.length →
    (∀ j, j < d → xs[j]? ≠ some 42#u8) →
    Match xs ys →
    d ≤ ys.length ∧ Match (xs.drop d) (ys.drop d)
  | 0, _, _, _, _, hm => ⟨Nat.zero_le _, hm⟩
  | d + 1, [], _, hle, _, _ => by simp at hle
  | d + 1, a :: xs, ys, hle, hns, hm => by
    have ha : a ≠ 42#u8 := by
      have h0 := hns 0 (Nat.zero_lt_succ d)
      intro heq
      exact h0 (by simp [heq])
    cases ys with
    | nil =>
      cases hm with
      | star_zero _ => exact absurd rfl ha
    | cons b ys =>
      have htail : Match xs ys := by
        cases hm with
        | star_zero _ => exact absurd rfl ha
        | star_more _ => exact absurd rfl ha
        | qmark h => exact h
        | lit _ _ h => exact h
      have hns' : ∀ j, j < d → xs[j]? ≠ some 42#u8 := by
        intro j hj
        have h := hns (j + 1) (Nat.succ_lt_succ hj)
        simpa using h
      have ⟨hdy, hdrop⟩ := nostar_consumes d xs ys (Nat.le_of_succ_le_succ hle) hns' htail
      exact ⟨Nat.succ_le_succ hdy, hdrop⟩

theorem match_nil_right_iff (xs : List U8) :
    Match xs [] ↔ ∀ i, i < xs.length → xs[i]? = some 42#u8 := by
  induction xs with
  | nil =>
    constructor
    · intro _ i hi; simp at hi
    · intro _; exact Match.nil
  | cons a xs ih =>
    constructor
    · intro h i hi
      cases h with
      | star_zero hxs =>
        cases i with
        | zero => rfl
        | succ j =>
          simpa using (ih.mp hxs) j (Nat.lt_of_succ_lt_succ hi)
    · intro hall
      have h0 : a = 42#u8 := by
        have := hall 0 (Nat.zero_lt_succ _)
        simpa using this
      subst h0
      apply Match.star_zero
      apply ih.mpr
      intro j hj
      simpa using hall (j + 1) (Nat.succ_lt_succ hj)

/-- The order on a loop's counter is `<`. -/
theorem nat_rel {a b : Nat} (h : a < b) : WellFoundedRelation.rel a b := h

/-- Exact semantics of one `glob::step`. -/
theorem step_spec (pattern : Slice U8) (p : Usize) (byte : U8) :
    glob.step pattern p byte ⦃ s =>
      match s with
      | .Star => p.val < pattern.val.length ∧ pattern.val[p.val]? = some 42#u8
      | .Byte => p.val < pattern.val.length ∧
          ∃ a, pattern.val[p.val]? = some a ∧ a ≠ 42#u8 ∧ (a = 63#u8 ∨ a = byte)
      | .Stuck => pattern.val.length ≤ p.val ∨
          ∃ a, pattern.val[p.val]? = some a ∧ a ≠ 42#u8 ∧ a ≠ 63#u8 ∧ a ≠ byte ⦄ := by
  unfold glob.step
  dsimp only
  split_ifs with hlt
  · have hlt' : p.val < pattern.val.length := by scalar_tac
    step as ⟨ wanted, hw ⟩
    have hget : pattern.val[p.val]? = some wanted := by
      rw [List.getElem?_eq_getElem hlt']; congr 1; exact hw.symm
    split_ifs with h1 h2 h3
    · simp only [WP.spec_ok]; exact ⟨hlt', by rw [hget, h1]⟩
    · simp only [WP.spec_ok]; exact ⟨hlt', wanted, hget, h1, Or.inl h2⟩
    · simp only [WP.spec_ok]; exact ⟨hlt', wanted, hget, h1, Or.inr h3⟩
    · simp only [WP.spec_ok]; exact Or.inr ⟨wanted, hget, h1, h2, h3⟩
  · simp only [WP.spec_ok]
    left; scalar_tac

/-- `only_stars` decides whether the suffix of `pattern` from `p` matches `[]`. -/
theorem only_stars_spec (pattern : Slice U8) (p : Usize) :
    glob.only_stars pattern p ⦃ b => b = true ↔ Match (pattern.val.drop p.val) [] ⦄ := by
  unfold glob.only_stars glob.only_stars_loop
  apply loop.spec_decr_nat
    (fun q : Usize => pattern.val.length - q.val)
    (fun q : Usize => Match (pattern.val.drop p.val) [] ↔ Match (pattern.val.drop q.val) [])
  · intro q hinv
    unfold glob.only_stars_loop.body
    dsimp only
    split_ifs with hlt
    · have hlt' : q.val < pattern.val.length := by scalar_tac
      step as ⟨ x, hx ⟩
      have hdrop : pattern.val.drop q.val = x :: pattern.val.drop (q.val + 1) := by
        rw [List.drop_eq_getElem_cons hlt', hx]
      split_ifs with hne
      · simp only [WP.spec_ok]
        have hx42 : x ≠ 42#u8 := by
          intro heq; subst heq; simp at hne
        rw [hinv, hdrop]
        constructor
        · intro h; cases h
        · intro hm
          cases hm with
          | star_zero _ => exact absurd rfl hx42
      · simp only [bne_iff_ne, ne_eq, not_not] at hne
        step as ⟨ q1, hq1 ⟩
        refine ⟨?_, ?_⟩
        · rw [hinv, hdrop, hne, match_star_nil]
          have : q1.val = q.val + 1 := by scalar_tac
          rw [this]
        · scalar_tac
    · simp only [WP.spec_ok]
      have hge : pattern.val.length ≤ q.val := by scalar_tac
      rw [hinv, List.drop_eq_nil_of_le hge]
      exact ⟨fun _ => Match.nil, fun _ => trivial⟩
  · exact Iff.rfl

/-- The trailing-stars check returns from any position. -/
theorem only_stars_total (pattern : Slice U8) (p : Usize) :
    glob.only_stars pattern p ⦃ _ => True ⦄ := by
  step with only_stars_spec as ⟨ b, _ ⟩

private def LoopInv (P N : List U8) (s : Usize × Usize × Usize × Usize) : Prop :=
  let (p, n, resume, mark) := s
  p.val ≤ P.length ∧ n.val ≤ N.length ∧ mark.val ≤ n.val ∧
  (if resume.val = 0 then
    Match P N ↔ Match (P.drop p.val) (N.drop n.val)
  else
    resume.val ≤ p.val ∧
    p.val - resume.val = n.val - mark.val ∧
    (∀ k, resume.val ≤ k → k < p.val → P[k]? ≠ some 42#u8) ∧
    (Match P N ↔ Match (42#u8 :: P.drop resume.val) (N.drop mark.val)) ∧
    (Match (P.drop resume.val) (N.drop mark.val) ↔ Match (P.drop p.val) (N.drop n.val)))

/-- `matches` agrees with the glob specification: `*` matches any run of bytes,
    `?` matches one byte, and every other byte matches itself (`SEL-10`). -/
theorem matches_iff (pattern nm : Slice U8) :
    glob.matches pattern nm ⦃ b => b = true ↔ Match pattern.val nm.val ⦄ := by
  unfold glob.matches glob.matches_loop
  apply loop.spec
    (fun s : Usize × Usize × Usize × Usize =>
      (nm.val.length - s.2.2.2.val,
        (nm.val.length - s.2.1.val) + (pattern.val.length - s.1.val)))
    (LoopInv pattern.val nm.val)
  · rintro ⟨p, n, resume, mark⟩ hinv
    rcases hinv with ⟨hp_le, hn_le, hmn, hspec⟩
    unfold glob.matches_loop.body
    dsimp only
    by_cases hlt : n < nm.len
    · simp only [hlt, ↓reduceIte]
      have hlt' : n.val < nm.val.length := by scalar_tac
      step as ⟨ byte, hbyte ⟩
      have hNdrop : nm.val.drop n.val = byte :: nm.val.drop (n.val + 1) := by
        rw [List.drop_eq_getElem_cons hlt', hbyte]
      step with step_spec as ⟨ s, hs ⟩
      cases s with
      | Star =>
        rcases hs with ⟨hp_lt, hp_star⟩
        have hPdrop : pattern.val.drop p.val = 42#u8 :: pattern.val.drop (p.val + 1) := by
          rw [List.drop_eq_getElem_cons hp_lt]
          have : pattern.val[p.val] = 42#u8 := by
            rw [List.getElem?_eq_getElem hp_lt] at hp_star
            exact Option.some.inj hp_star
          rw [this]
        dsimp only
        step as ⟨ p1, hp1 ⟩
        have hp1v : p1.val = p.val + 1 := by scalar_tac
        have hiff : Match pattern.val nm.val ↔
            Match (42#u8 :: pattern.val.drop p1.val) (nm.val.drop n.val) := by
          rw [hp1v, ← hPdrop]
          by_cases hr : resume.val = 0
          · simp only [hr, ↓reduceIte] at hspec
            exact hspec
          · simp only [hr, ↓reduceIte] at hspec
            rcases hspec with ⟨hrp, hdiff, hns, hmain, hseg⟩
            rw [hmain]
            constructor
            · intro h
              rcases match_star_exists h with ⟨k, hk, hmk⟩
              rw [List.drop_drop] at hmk
              have hlen_rem : p.val - resume.val ≤ (pattern.val.drop resume.val).length := by
                simp; omega
              have hns' : ∀ j, j < p.val - resume.val →
                  (pattern.val.drop resume.val)[j]? ≠ some 42#u8 := by
                intro j hj
                rw [List.getElem?_drop]
                exact hns (resume.val + j) (by omega) (by omega)
              have ⟨_, hdrop⟩ := nostar_consumes (p.val - resume.val)
                (pattern.val.drop resume.val) (nm.val.drop (mark.val + k)) hlen_rem hns' hmk
              rw [List.drop_drop, List.drop_drop] at hdrop
              have hidx1 : resume.val + (p.val - resume.val) = p.val := by omega
              have hidx2 : mark.val + k + (p.val - resume.val) = n.val + k := by omega
              rw [hidx1, hidx2, hPdrop] at hdrop
              rw [hPdrop]
              have hdrop' : Match (42#u8 :: pattern.val.drop (p.val + 1))
                  ((nm.val.drop n.val).drop k) := by
                rwa [List.drop_drop]
              exact match_star_of_drop k hdrop'
            · intro h
              exact Match.star_zero (hseg.mpr h)
        refine ⟨?_, ?_⟩
        · refine ⟨by scalar_tac, hn_le, le_refl _, ?_⟩
          have hp1_nz : p1.val ≠ 0 := by omega
          simp only [hp1_nz, ↓reduceIte]
          exact ⟨le_refl _, by omega, fun k h1 h2 => by omega, hiff, trivial⟩
        · by_cases heq : mark.val = n.val
          · rw [heq]
            apply Prod.Lex.right
            apply nat_rel
            scalar_tac
          · apply Prod.Lex.left
            apply nat_rel
            scalar_tac
      | Byte =>
        rcases hs with ⟨hp_lt, a, ha_get, ha42, ha_match⟩
        have hPdrop : pattern.val.drop p.val = a :: pattern.val.drop (p.val + 1) := by
          rw [List.drop_eq_getElem_cons hp_lt]
          have : pattern.val[p.val] = a := by
            rw [List.getElem?_eq_getElem hp_lt] at ha_get
            exact Option.some.inj ha_get
          rw [this]
        have hstep_iff : Match (pattern.val.drop p.val) (nm.val.drop n.val) ↔
            Match (pattern.val.drop (p.val + 1)) (nm.val.drop (n.val + 1)) := by
          rw [hPdrop, hNdrop]
          exact match_byte_cons ha42 ha_match
        dsimp only
        step as ⟨ p1, hp1 ⟩
        step as ⟨ n1, hn1 ⟩
        have hp1v : p1.val = p.val + 1 := by scalar_tac
        have hn1v : n1.val = n.val + 1 := by scalar_tac
        refine ⟨?_, ?_⟩
        · refine ⟨by omega, by omega, by omega, ?_⟩
          by_cases hr : resume.val = 0
          · simp only [hr, ↓reduceIte] at hspec ⊢
            rw [hp1v, hn1v]
            exact hspec.trans hstep_iff
          · simp only [hr, ↓reduceIte] at hspec ⊢
            rcases hspec with ⟨hrp, hdiff, hns, hmain, hseg⟩
            refine ⟨by omega, by omega, ?_, hmain, ?_⟩
            · intro k hk1 hk2
              by_cases hkp : k < p.val
              · exact hns k hk1 hkp
              · have hkeq : k = p.val := by omega
                subst hkeq
                rw [ha_get]
                intro heq
                exact ha42 (Option.some.inj heq)
            · rw [hp1v, hn1v]
              exact hseg.trans hstep_iff
        · apply Prod.Lex.right
          apply nat_rel
          scalar_tac
      | Stuck =>
        have hnot : ¬ Match (pattern.val.drop p.val) (nm.val.drop n.val) := by
          rw [hNdrop]
          rcases hs with hge | ⟨a, ha_get, ha42, ha63, hab⟩
          · rw [List.drop_eq_nil_of_le hge, match_nil_left]
            simp
          · have hp_lt : p.val < pattern.val.length := by
              by_contra hge'
              have : pattern.val[p.val]? = none := List.getElem?_eq_none (Nat.le_of_not_lt hge')
              rw [this] at ha_get; cases ha_get
            have hPdrop : pattern.val.drop p.val = a :: pattern.val.drop (p.val + 1) := by
              rw [List.drop_eq_getElem_cons hp_lt]
              rw [List.getElem?_eq_getElem hp_lt] at ha_get
              rw [Option.some.inj ha_get]
            rw [hPdrop]
            exact match_stuck_cons ha42 ha63 hab
        dsimp only
        split_ifs with hres
        · simp only [WP.spec_ok]
          have hr0 : resume.val = 0 := by scalar_tac
          simp only [hr0, ↓reduceIte] at hspec
          constructor
          · intro h; cases h
          · intro hm; exact absurd (hspec.mp hm) hnot
        · have hr_nz : resume.val ≠ 0 := by scalar_tac
          simp only [hr_nz, ↓reduceIte] at hspec
          rcases hspec with ⟨hrp, hdiff, hns, hmain, hseg⟩
          have hnot_res : ¬ Match (pattern.val.drop resume.val) (nm.val.drop mark.val) :=
            fun h => hnot (hseg.mp h)
          have hmark_lt : mark.val < nm.val.length := by omega
          have hNmark : nm.val.drop mark.val = nm.val[mark.val] :: nm.val.drop (mark.val + 1) :=
            List.drop_eq_getElem_cons hmark_lt
          step as ⟨ mark1, hmark1 ⟩
          have hm1v : mark1.val = mark.val + 1 := by scalar_tac
          refine ⟨?_, ?_⟩
          · refine ⟨by omega, by omega, le_refl _, ?_⟩
            simp only [hr_nz, ↓reduceIte]
            refine ⟨le_refl _, by omega, fun k h1 h2 => by omega, ?_, trivial⟩
            rw [hmain, hNmark, match_star_cons, hm1v]
            constructor
            · rintro (h0 | hmore)
              · rw [← hNmark] at h0; exact absurd h0 hnot_res
              · exact hmore
            · exact Or.inr
          · apply Prod.Lex.left
            apply nat_rel
            scalar_tac
    · simp only [hlt, ↓reduceIte]
      have hn_eq : n.val = nm.val.length := by scalar_tac
      have hNnil : nm.val.drop n.val = [] := by
        rw [hn_eq]; exact List.drop_length
      step with only_stars_spec as ⟨ b, hb ⟩
      rw [hb]
      by_cases hr : resume.val = 0
      · simp only [hr, ↓reduceIte] at hspec
        rw [hNnil] at hspec
        exact hspec.symm
      · simp only [hr, ↓reduceIte] at hspec
        rcases hspec with ⟨hrp, hdiff, hns, hmain, hseg⟩
        rw [hNnil] at hseg
        rw [hmain]
        constructor
        · intro h
          exact Match.star_zero (hseg.mpr h)
        · intro h
          rcases match_star_exists h with ⟨k, hk, hmk⟩
          rw [List.drop_drop] at hmk
          have hlen_rem : p.val - resume.val ≤ (pattern.val.drop resume.val).length := by
            simp; omega
          have hns' : ∀ j, j < p.val - resume.val →
              (pattern.val.drop resume.val)[j]? ≠ some 42#u8 := by
            intro j hj
            rw [List.getElem?_drop]
            exact hns (resume.val + j) (by omega) (by omega)
          have ⟨hdy, _⟩ := nostar_consumes (p.val - resume.val)
            (pattern.val.drop resume.val) (nm.val.drop (mark.val + k)) hlen_rem hns' hmk
          simp only [List.length_drop] at hk hdy
          have hk0 : k = 0 := by omega
          subst hk0
          simp only [Nat.add_zero] at hmk
          exact hseg.mp hmk
  · refine ⟨Nat.zero_le _, Nat.zero_le _, le_refl _, ?_⟩
    simp

/-- `matches` returns on every pattern and every name (`SEL-11`). -/
theorem matches_total (pattern nm : Slice U8) :
    glob.matches pattern nm ⦃ _ => True ⦄ := by
  step with matches_iff as ⟨ b, _ ⟩

end Gripsack.Kernel.Glob
