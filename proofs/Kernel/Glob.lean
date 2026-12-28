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

/-!
## Component-wise path globbing (`HOOK-4`)

`glob::path`, `glob::can_enter_below`, and `glob::requires_literal_dir`.
-/

/-- The recursive wildcard component `**` as raw bytes. -/
def dstarBytes : List U8 := [42#u8, 42#u8]

/-- Component-wise path glob specification: `**` matches zero or more
    components, any other component matches one component via `Match`. -/
inductive PathMatch : List (List U8) → List (List U8) → Prop where
  | nil : PathMatch [] []
  | dstar_zero {ps cs} : PathMatch ps cs → PathMatch (dstarBytes :: ps) cs
  | dstar_more {ps c cs} : PathMatch (dstarBytes :: ps) cs → PathMatch (dstarBytes :: ps) (c :: cs)
  | comp {p ps c cs} : p ≠ dstarBytes → Match p c → PathMatch ps cs → PathMatch (p :: ps) (c :: cs)

theorem pathMatch_nil_left {cs : List (List U8)} : PathMatch [] cs ↔ cs = [] := by
  constructor
  · intro h; cases h; rfl
  · rintro rfl; exact PathMatch.nil

theorem pathMatch_dstar_nil {ps : List (List U8)} :
    PathMatch (dstarBytes :: ps) [] ↔ PathMatch ps [] := by
  constructor
  · intro h; cases h with
    | dstar_zero h => exact h
  · exact PathMatch.dstar_zero

theorem pathMatch_dstar_cons {ps : List (List U8)} {c : List U8} {cs : List (List U8)} :
    PathMatch (dstarBytes :: ps) (c :: cs) ↔
      PathMatch ps (c :: cs) ∨ PathMatch (dstarBytes :: ps) cs := by
  constructor
  · intro h; cases h with
    | dstar_zero h => exact Or.inl h
    | dstar_more h => exact Or.inr h
    | comp hne _ _ => exact absurd rfl hne
  · rintro (h | h)
    · exact PathMatch.dstar_zero h
    · exact PathMatch.dstar_more h

theorem pathMatch_comp_cons {p : List U8} {ps : List (List U8)} {c : List U8} {cs : List (List U8)}
    (h1 : p ≠ dstarBytes) (h2 : Match p c) :
    PathMatch (p :: ps) (c :: cs) ↔ PathMatch ps cs := by
  constructor
  · intro h; cases h with
    | dstar_zero _ => exact absurd rfl h1
    | dstar_more _ => exact absurd rfl h1
    | comp _ _ h => exact h
  · intro h; exact PathMatch.comp h1 h2 h

theorem pathMatch_stuck_cons {p : List U8} {ps : List (List U8)} {c : List U8} {cs : List (List U8)}
    (h1 : p ≠ dstarBytes) (h2 : ¬ Match p c) :
    ¬ PathMatch (p :: ps) (c :: cs) := by
  intro h; cases h with
  | dstar_zero _ => exact h1 rfl
  | dstar_more _ => exact h1 rfl
  | comp _ hm _ => exact h2 hm

theorem pathMatch_dstar_exists {ps cs : List (List U8)} (h : PathMatch (dstarBytes :: ps) cs) :
    ∃ k, k ≤ cs.length ∧ PathMatch ps (cs.drop k) := by
  induction cs with
  | nil =>
    exact ⟨0, Nat.le_refl 0, pathMatch_dstar_nil.mp h⟩
  | cons c cs ih =>
    rcases pathMatch_dstar_cons.mp h with h0 | hmore
    · exact ⟨0, Nat.zero_le _, h0⟩
    · rcases ih hmore with ⟨k, hk, hm⟩
      exact ⟨k + 1, Nat.succ_le_succ hk, hm⟩

theorem pathMatch_dstar_prepend {ps : List (List U8)} (pref cs : List (List U8))
    (h : PathMatch (dstarBytes :: ps) cs) : PathMatch (dstarBytes :: ps) (pref ++ cs) := by
  induction pref with
  | nil => exact h
  | cons c pref ih => exact PathMatch.dstar_more ih

theorem pathMatch_dstar_of_drop {ps cs : List (List U8)} (k : Nat)
    (h : PathMatch (dstarBytes :: ps) (cs.drop k)) : PathMatch (dstarBytes :: ps) cs := by
  rw [← List.take_append_drop k cs]
  exact pathMatch_dstar_prepend (cs.take k) (cs.drop k) h

theorem nodstar_consumes : ∀ (d : Nat) (xs ys : List (List U8)),
    d ≤ xs.length →
    (∀ j, j < d → xs[j]? ≠ some dstarBytes) →
    PathMatch xs ys →
    d ≤ ys.length ∧ PathMatch (xs.drop d) (ys.drop d)
  | 0, _, _, _, _, hm => ⟨Nat.zero_le _, hm⟩
  | d + 1, [], _, hle, _, _ => by simp at hle
  | d + 1, p :: xs, ys, hle, hns, hm => by
    have hp : p ≠ dstarBytes := by
      have h0 := hns 0 (Nat.zero_lt_succ d)
      intro heq
      exact h0 (by simp [heq])
    cases ys with
    | nil =>
      cases hm with
      | dstar_zero _ => exact absurd rfl hp
    | cons c ys =>
      have htail : PathMatch xs ys := by
        cases hm with
        | dstar_zero _ => exact absurd rfl hp
        | dstar_more _ => exact absurd rfl hp
        | comp _ _ h => exact h
      have hns' : ∀ j, j < d → xs[j]? ≠ some dstarBytes := by
        intro j hj
        have h := hns (j + 1) (Nat.succ_lt_succ hj)
        simpa using h
      have ⟨hdy, hdrop⟩ := nodstar_consumes d xs ys (Nat.le_of_succ_le_succ hle) hns' htail
      exact ⟨Nat.succ_le_succ hdy, hdrop⟩

/-- Bytes view of a slice of path components. -/
def pathBytes (s : Slice (alloc.vec.Vec U8)) : List (List U8) :=
  s.val.map (fun v => v.val)

@[simp]
private theorem deref_val {α : Type} (v : alloc.vec.Vec α) :
    (alloc.vec.Vec.deref v).val = v.val := by
  simp [alloc.vec.Vec.deref]

theorem pathBytes_length (s : Slice (alloc.vec.Vec U8)) :
    (pathBytes s).length = s.val.length := by
  simp [pathBytes]

theorem is_doublestar_spec (part : Slice U8) :
    glob.is_doublestar part ⦃ b => b = true ↔ part.val = dstarBytes ⦄ := by
  unfold glob.is_doublestar
  dsimp only
  split_ifs with hlen
  · have hlen2 : part.val.length = 2 := by scalar_tac
    step as ⟨ c0, hc0 ⟩
    split_ifs with h0
    · step as ⟨ c1, hc1 ⟩
      simp only [decide_eq_true_eq]
      cases hval : part.val with
      | nil => simp [hval] at hlen2
      | cons a rest =>
        cases rest with
        | nil => simp [hval] at hlen2
        | cons b tail =>
          cases tail with
          | nil =>
            simp only [hval, List.getElem_cons_zero, List.getElem_cons_succ] at hc0 hc1
            subst hc0; subst hc1; subst h0
            simp [dstarBytes]
          | cons _ _ => simp [hval] at hlen2
    · simp only [WP.spec_ok]
      constructor
      · intro h; cases h
      · intro heq
        have : part.val[0]'(by omega) = 42#u8 := by simp [heq, dstarBytes]
        rw [hc0] at h0
        exact absurd this h0
  · simp only [WP.spec_ok]
    constructor
    · intro h; cases h
    · intro heq
      have : part.val.length = 2 := by simp [heq, dstarBytes]
      scalar_tac

theorem path_step_spec (pattern : Slice (alloc.vec.Vec U8)) (p : Usize) (comp : Slice U8) :
    glob.path_step pattern p comp ⦃ s =>
      match s with
      | .DoubleStar => p.val < pattern.val.length ∧
          (pathBytes pattern)[p.val]? = some dstarBytes
      | .Comp => p.val < pattern.val.length ∧
          ∃ a, (pathBytes pattern)[p.val]? = some a ∧ a ≠ dstarBytes ∧ Match a comp.val
      | .Stuck => pattern.val.length ≤ p.val ∨
          ∃ a, (pathBytes pattern)[p.val]? = some a ∧ a ≠ dstarBytes ∧ ¬ Match a comp.val ⦄ := by
  unfold glob.path_step
  dsimp only
  split_ifs with hlt
  · have hlt' : p.val < pattern.val.length := by scalar_tac
    step as ⟨ v, hv ⟩
    have hget : (pathBytes pattern)[p.val]? = some v.val := by
      simp only [pathBytes, List.getElem?_map, List.getElem?_eq_getElem hlt', Option.map_some, hv]
    step with is_doublestar_spec as ⟨ bd, hbd ⟩
    simp only [deref_val] at hbd
    split_ifs with hds
    · simp only [WP.spec_ok]
      exact ⟨hlt', by rw [hget, hbd.mp hds]⟩
    · have hne : v.val ≠ dstarBytes := fun heq => hds (hbd.mpr heq)
      step with matches_iff as ⟨ bm, hbm ⟩
      simp only [deref_val] at hbm
      split_ifs with hm
      · simp only [WP.spec_ok]
        exact ⟨hlt', v.val, hget, hne, hbm.mp hm⟩
      · simp only [WP.spec_ok]
        exact Or.inr ⟨v.val, hget, hne, fun h => hm (hbm.mpr h)⟩
  · simp only [WP.spec_ok]
    left; scalar_tac

theorem only_doublestars_spec (pattern : Slice (alloc.vec.Vec U8)) (p : Usize) :
    glob.only_doublestars pattern p ⦃ b =>
      b = true ↔ PathMatch ((pathBytes pattern).drop p.val) [] ⦄ := by
  unfold glob.only_doublestars glob.only_doublestars_loop
  apply loop.spec_decr_nat
    (fun q : Usize => pattern.val.length - q.val)
    (fun q : Usize =>
      PathMatch ((pathBytes pattern).drop p.val) [] ↔
      PathMatch ((pathBytes pattern).drop q.val) [])
  · intro q hinv
    unfold glob.only_doublestars_loop.body
    dsimp only
    split_ifs with hlt
    · have hlt' : q.val < pattern.val.length := by scalar_tac
      have hlt_pb : q.val < (pathBytes pattern).length := by rw [pathBytes_length]; exact hlt'
      step as ⟨ v, hv ⟩
      have hdrop : (pathBytes pattern).drop q.val =
          v.val :: (pathBytes pattern).drop (q.val + 1) := by
        rw [List.drop_eq_getElem_cons hlt_pb]
        simp only [pathBytes, List.getElem_map]
        rw [← hv]
      step with is_doublestar_spec as ⟨ b, hb ⟩
      simp only [deref_val] at hb
      split_ifs with hds
      · step as ⟨ q1, hq1 ⟩
        refine ⟨?_, ?_⟩
        · rw [hinv, hdrop, hb.mp hds, pathMatch_dstar_nil]
          have : q1.val = q.val + 1 := by scalar_tac
          rw [this]
        · scalar_tac
      · simp only [WP.spec_ok]
        have hne : v.val ≠ dstarBytes := fun heq => hds (hb.mpr heq)
        rw [hinv, hdrop]
        constructor
        · intro h; cases h
        · intro hm
          generalize hx : v.val = x at hne hm
          cases hm with
          | dstar_zero _ => exact False.elim (hne rfl)
    · simp only [WP.spec_ok]
      have hge : (pathBytes pattern).length ≤ q.val := by rw [pathBytes_length]; scalar_tac
      rw [hinv, List.drop_eq_nil_of_le hge]
      exact ⟨fun _ => PathMatch.nil, fun _ => trivial⟩
  · exact Iff.rfl

private def PathLoopInv (P C : List (List U8)) (s : Usize × Usize × Usize × Usize) : Prop :=
  let (p, c, resume, mark) := s
  p.val ≤ P.length ∧ c.val ≤ C.length ∧ mark.val ≤ c.val ∧
  (if resume.val = 0 then
    PathMatch P C ↔ PathMatch (P.drop p.val) (C.drop c.val)
  else
    resume.val ≤ p.val ∧
    p.val - resume.val = c.val - mark.val ∧
    (∀ k, resume.val ≤ k → k < p.val → P[k]? ≠ some dstarBytes) ∧
    (PathMatch P C ↔ PathMatch (dstarBytes :: P.drop resume.val) (C.drop mark.val)) ∧
    (PathMatch (P.drop resume.val) (C.drop mark.val) ↔ PathMatch (P.drop p.val) (C.drop c.val)))

/-- `glob::path` agrees with `PathMatch` on every pattern and candidate (`HOOK-4`). -/
theorem path_iff (pattern candidate : Slice (alloc.vec.Vec U8)) :
    glob.path pattern candidate ⦃ b =>
      b = true ↔ PathMatch (pathBytes pattern) (pathBytes candidate) ⦄ := by
  unfold glob.path glob.path_loop
  apply loop.spec
    (fun s : Usize × Usize × Usize × Usize =>
      (candidate.val.length - s.2.2.2.val,
        (candidate.val.length - s.2.1.val) + (pattern.val.length - s.1.val)))
    (PathLoopInv (pathBytes pattern) (pathBytes candidate))
  · rintro ⟨p, c, resume, mark⟩ hinv
    rcases hinv with ⟨hp_le, hc_le, hmc, hspec⟩
    rw [pathBytes_length] at hp_le hc_le
    unfold glob.path_loop.body
    dsimp only
    by_cases hlt : c < candidate.len
    · simp only [hlt, ↓reduceIte]
      have hlt' : c.val < candidate.val.length := by scalar_tac
      have hlt_c : c.val < (pathBytes candidate).length := by rw [pathBytes_length]; exact hlt'
      step as ⟨ v, hv ⟩
      have hCdrop : (pathBytes candidate).drop c.val =
          v.val :: (pathBytes candidate).drop (c.val + 1) := by
        rw [List.drop_eq_getElem_cons hlt_c]
        simp only [pathBytes, List.getElem_map]
        rw [← hv]
      step with path_step_spec as ⟨ ps, hps ⟩
      simp only [deref_val] at hps
      cases ps with
      | DoubleStar =>
        rcases hps with ⟨hp_lt, hp_ds⟩
        have hp_lt' : p.val < (pathBytes pattern).length := by rw [pathBytes_length]; exact hp_lt
        have hPdrop : (pathBytes pattern).drop p.val =
            dstarBytes :: (pathBytes pattern).drop (p.val + 1) := by
          rw [List.drop_eq_getElem_cons hp_lt']
          rw [List.getElem?_eq_getElem hp_lt'] at hp_ds
          rw [Option.some.inj hp_ds]
        dsimp only
        step as ⟨ p1, hp1 ⟩
        have hp1v : p1.val = p.val + 1 := by scalar_tac
        have hiff : PathMatch (pathBytes pattern) (pathBytes candidate) ↔
            PathMatch (dstarBytes :: (pathBytes pattern).drop p1.val)
              ((pathBytes candidate).drop c.val) := by
          rw [hp1v, ← hPdrop]
          by_cases hr : resume.val = 0
          · simp only [hr, ↓reduceIte] at hspec
            exact hspec
          · simp only [hr, ↓reduceIte] at hspec
            rcases hspec with ⟨hrp, hdiff, hns, hmain, hseg⟩
            rw [hmain]
            constructor
            · intro h
              rcases pathMatch_dstar_exists h with ⟨k, hk, hmk⟩
              rw [List.drop_drop] at hmk
              have hlen_rem : p.val - resume.val ≤
                  ((pathBytes pattern).drop resume.val).length := by
                simp [pathBytes_length]; omega
              have hns' : ∀ j, j < p.val - resume.val →
                  ((pathBytes pattern).drop resume.val)[j]? ≠ some dstarBytes := by
                intro j hj
                rw [List.getElem?_drop]
                exact hns (resume.val + j) (by omega) (by omega)
              have ⟨_, hdrop⟩ := nodstar_consumes (p.val - resume.val)
                ((pathBytes pattern).drop resume.val)
                ((pathBytes candidate).drop (mark.val + k)) hlen_rem hns' hmk
              rw [List.drop_drop, List.drop_drop] at hdrop
              have hidx1 : resume.val + (p.val - resume.val) = p.val := by omega
              have hidx2 : mark.val + k + (p.val - resume.val) = c.val + k := by omega
              rw [hidx1, hidx2, hPdrop] at hdrop
              rw [hPdrop]
              have hdrop' : PathMatch (dstarBytes :: (pathBytes pattern).drop (p.val + 1))
                  (((pathBytes candidate).drop c.val).drop k) := by
                rwa [List.drop_drop]
              exact pathMatch_dstar_of_drop k hdrop'
            · intro h
              exact PathMatch.dstar_zero (hseg.mpr h)
        refine ⟨?_, ?_⟩
        · refine ⟨by rw [pathBytes_length]; scalar_tac,
                  by rw [pathBytes_length]; exact hc_le, le_refl _, ?_⟩
          have hp1_nz : p1.val ≠ 0 := by omega
          simp only [hp1_nz, ↓reduceIte]
          exact ⟨le_refl _, by omega, fun k h1 h2 => by omega, hiff, trivial⟩
        · by_cases heq : mark.val = c.val
          · rw [heq]
            apply Prod.Lex.right
            apply nat_rel
            scalar_tac
          · apply Prod.Lex.left
            apply nat_rel
            scalar_tac
      | Comp =>
        rcases hps with ⟨hp_lt, a, ha_get, ha_ds, ha_match⟩
        have hp_lt' : p.val < (pathBytes pattern).length := by rw [pathBytes_length]; exact hp_lt
        have hPdrop : (pathBytes pattern).drop p.val =
            a :: (pathBytes pattern).drop (p.val + 1) := by
          rw [List.drop_eq_getElem_cons hp_lt']
          rw [List.getElem?_eq_getElem hp_lt'] at ha_get
          rw [Option.some.inj ha_get]
        have hstep_iff : PathMatch ((pathBytes pattern).drop p.val) ((pathBytes candidate).drop c.val) ↔
            PathMatch ((pathBytes pattern).drop (p.val + 1)) ((pathBytes candidate).drop (c.val + 1)) := by
          rw [hPdrop, hCdrop]
          exact pathMatch_comp_cons ha_ds ha_match
        dsimp only
        step as ⟨ p1, hp1 ⟩
        step as ⟨ c1, hc1 ⟩
        have hp1v : p1.val = p.val + 1 := by scalar_tac
        have hc1v : c1.val = c.val + 1 := by scalar_tac
        refine ⟨?_, ?_⟩
        · refine ⟨by rw [pathBytes_length]; omega, by rw [pathBytes_length]; omega, by omega, ?_⟩
          by_cases hr : resume.val = 0
          · simp only [hr, ↓reduceIte] at hspec ⊢
            rw [hp1v, hc1v]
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
                exact ha_ds (Option.some.inj heq)
            · rw [hp1v, hc1v]
              exact hseg.trans hstep_iff
        · apply Prod.Lex.right
          apply nat_rel
          scalar_tac
      | Stuck =>
        have hnot : ¬ PathMatch ((pathBytes pattern).drop p.val) ((pathBytes candidate).drop c.val) := by
          rw [hCdrop]
          rcases hps with hge | ⟨a, ha_get, ha_ds, ha_nm⟩
          · have hge' : (pathBytes pattern).length ≤ p.val := by rw [pathBytes_length]; exact hge
            rw [List.drop_eq_nil_of_le hge', pathMatch_nil_left]
            simp
          · have hp_lt' : p.val < (pathBytes pattern).length := by
              by_contra hge'
              have : (pathBytes pattern)[p.val]? = none :=
                List.getElem?_eq_none (Nat.le_of_not_lt hge')
              rw [this] at ha_get; cases ha_get
            have hPdrop : (pathBytes pattern).drop p.val =
                a :: (pathBytes pattern).drop (p.val + 1) := by
              rw [List.drop_eq_getElem_cons hp_lt']
              rw [List.getElem?_eq_getElem hp_lt'] at ha_get
              rw [Option.some.inj ha_get]
            rw [hPdrop]
            exact pathMatch_stuck_cons ha_ds ha_nm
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
          have hnot_res : ¬ PathMatch ((pathBytes pattern).drop resume.val)
              ((pathBytes candidate).drop mark.val) :=
            fun h => hnot (hseg.mp h)
          have hmark_lt : mark.val < (pathBytes candidate).length := by
            rw [pathBytes_length]; omega
          have hCmark : (pathBytes candidate).drop mark.val =
              (pathBytes candidate)[mark.val] :: (pathBytes candidate).drop (mark.val + 1) :=
            List.drop_eq_getElem_cons hmark_lt
          step as ⟨ mark1, hmark1 ⟩
          have hm1v : mark1.val = mark.val + 1 := by scalar_tac
          refine ⟨?_, ?_⟩
          · refine ⟨by rw [pathBytes_length]; omega, by rw [pathBytes_length]; omega, le_refl _, ?_⟩
            simp only [hr_nz, ↓reduceIte]
            refine ⟨le_refl _, by omega, fun k h1 h2 => by omega, ?_, trivial⟩
            rw [hmain, hCmark, pathMatch_dstar_cons, hm1v]
            constructor
            · rintro (h0 | hmore)
              · rw [← hCmark] at h0; exact absurd h0 hnot_res
              · exact hmore
            · exact Or.inr
          · apply Prod.Lex.left
            apply nat_rel
            scalar_tac
    · simp only [hlt, ↓reduceIte]
      have hc_eq : c.val = (pathBytes candidate).length := by rw [pathBytes_length]; scalar_tac
      have hCnil : (pathBytes candidate).drop c.val = [] := by
        rw [hc_eq]; exact List.drop_length
      step with only_doublestars_spec as ⟨ b, hb ⟩
      rw [hb]
      by_cases hr : resume.val = 0
      · simp only [hr, ↓reduceIte] at hspec
        rw [hCnil] at hspec
        exact hspec.symm
      · simp only [hr, ↓reduceIte] at hspec
        rcases hspec with ⟨hrp, hdiff, hns, hmain, hseg⟩
        rw [hCnil] at hseg
        rw [hmain]
        constructor
        · intro h
          exact PathMatch.dstar_zero (hseg.mpr h)
        · intro h
          rcases pathMatch_dstar_exists h with ⟨k, hk, hmk⟩
          rw [List.drop_drop] at hmk
          have hlen_rem : p.val - resume.val ≤ ((pathBytes pattern).drop resume.val).length := by
            simp [pathBytes_length]; omega
          have hns' : ∀ j, j < p.val - resume.val →
              ((pathBytes pattern).drop resume.val)[j]? ≠ some dstarBytes := by
            intro j hj
            rw [List.getElem?_drop]
            exact hns (resume.val + j) (by omega) (by omega)
          have ⟨hdy, _⟩ := nodstar_consumes (p.val - resume.val)
            ((pathBytes pattern).drop resume.val)
            ((pathBytes candidate).drop (mark.val + k)) hlen_rem hns' hmk
          simp only [List.length_drop, pathBytes_length] at hk hdy
          rw [pathBytes_length] at hc_eq
          have hk0 : k = 0 := by omega
          subst hk0
          simp only [Nat.add_zero] at hmk
          exact hseg.mp hmk
  · refine ⟨Nat.zero_le _, Nat.zero_le _, le_refl _, ?_⟩
    simp

/-- Literal bytes (no `*` or `?`) match iff equal. -/
theorem match_literal_iff_eq : ∀ (p c : List U8),
    (∀ x ∈ p, x ≠ 42#u8 ∧ x ≠ 63#u8) →
    (Match p c ↔ p = c)
  | [], c, _ => match_nil_left.trans (by simp [eq_comm])
  | a :: ps, c, hlit => by
    have ⟨ha42, ha63⟩ := hlit a (by simp)
    have hrest : ∀ x ∈ ps, x ≠ 42#u8 ∧ x ≠ 63#u8 := fun x hx => hlit x (by simp [hx])
    cases c with
    | nil =>
      constructor
      · intro h; cases h with
        | star_zero _ => exact absurd rfl ha42
      · intro h; cases h
    | cons b cs =>
      constructor
      · intro h
        cases h with
        | star_zero _ => exact absurd rfl ha42
        | star_more _ => exact absurd rfl ha42
        | qmark _ => exact absurd rfl ha63
        | lit _ _ htail =>
          congr 1
          exact (match_literal_iff_eq ps cs hrest).mp htail
      · intro h
        cases h
        exact Match.lit ha42 ha63 ((match_literal_iff_eq ps ps hrest).mpr rfl)

/-- Literal path patterns (no `*` or `?` in any component) match iff equal (`HOOK-4`). -/
theorem path_literal_iff_eq (pattern candidate : Slice (alloc.vec.Vec U8))
    (hlit : ∀ comp ∈ pathBytes pattern, ∀ x ∈ comp, x ≠ 42#u8 ∧ x ≠ 63#u8) :
    glob.path pattern candidate ⦃ b => b = true ↔ pathBytes pattern = pathBytes candidate ⦄ := by
  step with path_iff as ⟨ b, hb ⟩
  rw [hb]
  suffices ∀ (ps cs : List (List U8)),
      (∀ comp ∈ ps, ∀ x ∈ comp, x ≠ 42#u8 ∧ x ≠ 63#u8) →
      (PathMatch ps cs ↔ ps = cs) by
    exact this (pathBytes pattern) (pathBytes candidate) hlit
  intro ps
  induction ps with
  | nil =>
    intro cs _
    exact pathMatch_nil_left.trans (by simp [eq_comm])
  | cons p ps ih =>
    intro cs hpl
    have hp_lit : ∀ x ∈ p, x ≠ 42#u8 ∧ x ≠ 63#u8 := hpl p (by simp)
    have hp_nds : p ≠ dstarBytes := by
      intro heq
      have hmem : (42#u8) ∈ p := by simp [heq, dstarBytes]
      exact (hp_lit 42#u8 hmem).1 rfl
    have hrest : ∀ comp ∈ ps, ∀ x ∈ comp, x ≠ 42#u8 ∧ x ≠ 63#u8 :=
      fun comp hc => hpl comp (by simp [hc])
    cases cs with
    | nil =>
      constructor
      · intro h; cases h with
        | dstar_zero _ => exact absurd rfl hp_nds
      · intro h; cases h
    | cons c cs =>
      constructor
      · intro h
        cases h with
        | dstar_zero _ => exact absurd rfl hp_nds
        | dstar_more _ => exact absurd rfl hp_nds
        | comp _ hmc htail =>
          have hpc := (match_literal_iff_eq p c hp_lit).mp hmc
          have hps := (ih cs hrest).mp htail
          rw [hpc, hps]
      · intro h
        cases h
        exact PathMatch.comp hp_nds ((match_literal_iff_eq p p hp_lit).mpr rfl)
          ((ih ps hrest).mpr rfl)

/-- A trailing `**` matches zero components (`HOOK-4`, whole-directory slots). -/
theorem path_doublestar_zero (pattern candidate : Slice (alloc.vec.Vec U8))
    (hpat : pathBytes pattern = pathBytes candidate ++ [dstarBytes])
    (hlit : ∀ comp ∈ pathBytes candidate, ∀ x ∈ comp, x ≠ 42#u8 ∧ x ≠ 63#u8) :
    glob.path pattern candidate ⦃ b => b = true ⦄ := by
  step with path_iff as ⟨ b, hb ⟩
  rw [hb, hpat]
  suffices ∀ (cs : List (List U8)),
      (∀ comp ∈ cs, ∀ x ∈ comp, x ≠ 42#u8 ∧ x ≠ 63#u8) →
      PathMatch (cs ++ [dstarBytes]) cs by
    exact this (pathBytes candidate) hlit
  intro cs
  induction cs with
  | nil =>
    intro _
    exact PathMatch.dstar_zero PathMatch.nil
  | cons c cs ih =>
    intro hc
    have hc_lit := hc c (by simp)
    have hc_nds : c ≠ dstarBytes := by
      intro heq
      have : (42#u8) ∈ c := by simp [heq, dstarBytes]
      exact (hc_lit 42#u8 this).1 rfl
    exact PathMatch.comp hc_nds ((match_literal_iff_eq c c hc_lit).mpr rfl)
      (ih (fun comp h => hc comp (by simp [h])))

/-- `can_enter_below` is total and sound: if any strict descendant `dir ++ rest`
    matches `pattern`, `can_enter_below` returns `true` (`HOOK-4`). -/
theorem can_enter_below_sound (pattern dir : Slice (alloc.vec.Vec U8)) :
    glob.can_enter_below pattern dir ⦃ b =>
      ∀ rest : List (List U8), rest ≠ [] →
        PathMatch (pathBytes pattern) (pathBytes dir ++ rest) → b = true ⦄ := by
  unfold glob.can_enter_below glob.can_enter_below_loop
  apply loop.spec_decr_nat
    (fun i : Usize => dir.val.length - i.val)
    (fun i : Usize =>
      i.val ≤ dir.val.length ∧
      i.val ≤ pattern.val.length ∧
      (∀ j, j < i.val → (pathBytes pattern)[j]? ≠ some dstarBytes))
  · intro i ⟨hi_dir, hi_pat, hnds⟩
    unfold glob.can_enter_below_loop.body
    dsimp only
    by_cases hlt : i < dir.len
    · simp only [hlt, ↓reduceIte]
      have hlt' : i.val < dir.val.length := by scalar_tac
      by_cases hge : i ≥ pattern.len
      · simp only [hge, ↓reduceIte, WP.spec_ok]
        intro rest hne hpm
        have hlen_le : i.val ≤ (pathBytes pattern).length := by rw [pathBytes_length]; exact hi_pat
        have hpat_eq : (pathBytes pattern).length = i.val := by rw [pathBytes_length]; scalar_tac
        have ⟨_, hdrop⟩ := nodstar_consumes i.val (pathBytes pattern)
          (pathBytes dir ++ rest) hlen_le hnds hpm
        have hdrop_nil : (pathBytes dir ++ rest).drop i.val = [] := by
          have hpnil : (pathBytes pattern).drop i.val = [] := by
            rw [← hpat_eq, List.drop_length]
          rwa [hpnil, pathMatch_nil_left] at hdrop
        have hpos : i.val < (pathBytes dir ++ rest).length := by
          rw [List.length_append, pathBytes_length]; omega
        have hne_drop : ((pathBytes dir ++ rest).drop i.val).length > 0 := by
          rw [List.length_drop]; omega
        rw [hdrop_nil] at hne_drop
        exact False.elim (Nat.not_lt_zero 0 hne_drop)
      · simp only [hge, ↓reduceIte]
        have hip : i.val < pattern.val.length := by scalar_tac
        have hip_pb : i.val < (pathBytes pattern).length := by rw [pathBytes_length]; exact hip
        have hid_pb : i.val < (pathBytes dir).length := by rw [pathBytes_length]; exact hlt'
        step as ⟨ v, hv ⟩
        step with is_doublestar_spec as ⟨ bd, hbd ⟩
        simp only [deref_val] at hbd
        split_ifs with hds
        · simp only [WP.spec_ok]
          intro _ _ _; trivial
        · step as ⟨ v1, hv1 ⟩
          step with matches_iff as ⟨ bm, hbm ⟩
          simp only [deref_val] at hbm
          split_ifs with hm
          · step as ⟨ i3, hi3 ⟩
            have hi3v : i3.val = i.val + 1 := by scalar_tac
            refine ⟨by omega, by omega, ?_, by scalar_tac⟩
            intro j hj
            by_cases hji : j < i.val
            · exact hnds j hji
            · have hjeq : j = i.val := by omega
              subst hjeq
              rw [List.getElem?_eq_getElem hip_pb]
              intro heq
              have hval : v.val = dstarBytes := by
                have := Option.some.inj heq
                simp only [pathBytes, List.getElem_map] at this
                rw [hv]
                exact this
              exact hds (hbd.mpr hval)
          · simp only [WP.spec_ok]
            intro rest _ hpm
            have hlen_le : i.val ≤ (pathBytes pattern).length := by rw [pathBytes_length]; omega
            have ⟨_, hdrop⟩ := nodstar_consumes i.val (pathBytes pattern)
              (pathBytes dir ++ rest) hlen_le hnds hpm
            have hPdrop : (pathBytes pattern).drop i.val =
                v.val :: (pathBytes pattern).drop (i.val + 1) := by
              rw [List.drop_eq_getElem_cons hip_pb]
              simp only [pathBytes, List.getElem_map]
              rw [← hv]
            have hDdrop : (pathBytes dir ++ rest).drop i.val =
                v1.val :: ((pathBytes dir ++ rest).drop (i.val + 1)) := by
              have hlt_app : i.val < (pathBytes dir ++ rest).length := by
                rw [List.length_append, pathBytes_length]; omega
              rw [List.drop_eq_getElem_cons hlt_app, List.getElem_append_left hid_pb]
              simp only [pathBytes, List.getElem_map]
              rw [← hv1]
            rw [hPdrop, hDdrop] at hdrop
            have hne_ds : v.val ≠ dstarBytes := fun heq => hds (hbd.mpr heq)
            have hnm : ¬ Match v.val v1.val := fun h => hm (hbm.mpr h)
            exact False.elim (pathMatch_stuck_cons hne_ds hnm hdrop)
    · simp only [hlt, ↓reduceIte, WP.spec_ok]
      intro rest hne hpm
      have hi_eq : i.val = dir.val.length := by scalar_tac
      have hlen_le : i.val ≤ (pathBytes pattern).length := by rw [pathBytes_length]; exact hi_pat
      have ⟨_, hdrop⟩ := nodstar_consumes i.val (pathBytes pattern)
        (pathBytes dir ++ rest) hlen_le hnds hpm
      have hDdrop : (pathBytes dir ++ rest).drop i.val = rest := by
        rw [List.drop_append_of_le_length (by rw [pathBytes_length]; omega)]
        have : (pathBytes dir).length = i.val := by rw [pathBytes_length]; exact hi_eq.symm
        rw [← this, List.drop_length, List.nil_append]
      rw [hDdrop] at hdrop
      have hne_pat : i.val < pattern.val.length := by
        by_contra hge
        have hpat_le : (pathBytes pattern).length ≤ i.val := by rw [pathBytes_length]; omega
        rw [List.drop_eq_nil_of_le hpat_le, pathMatch_nil_left] at hdrop
        exact hne hdrop
      simp only [decide_eq_true_eq]
      scalar_tac
  · exact ⟨Nat.zero_le _, Nat.zero_le _, fun _ hj => by scalar_tac⟩

theorem has_wildcard_spec (part : Slice U8) :
    glob.has_wildcard part ⦃ b =>
      b = true ↔ ∃ x ∈ part.val, x = 42#u8 ∨ x = 63#u8 ⦄ := by
  unfold glob.has_wildcard glob.has_wildcard_loop
  apply loop.spec_decr_nat
    (fun i : Usize => part.val.length - i.val)
    (fun i : Usize =>
      ∃ hi : i.val ≤ part.val.length,
      ∀ j (hj : j < i.val),
        let x := part.val[j]'(Nat.lt_of_lt_of_le hj hi)
        x ≠ 42#u8 ∧ x ≠ 63#u8)
  · intro i ⟨hi_le, hprev⟩
    unfold glob.has_wildcard_loop.body
    dsimp only
    split_ifs with hlt
    · have hlt' : i.val < part.val.length := by scalar_tac
      step as ⟨ c, hc ⟩
      split_ifs with h42 h63
      · simp only [WP.spec_ok]
        exact ⟨fun _ => ⟨c, hc ▸ List.getElem_mem hlt', Or.inl h42⟩, fun _ => trivial⟩
      · simp only [WP.spec_ok]
        exact ⟨fun _ => ⟨c, hc ▸ List.getElem_mem hlt', Or.inr h63⟩, fun _ => trivial⟩
      · step as ⟨ i3, hi3 ⟩
        have hi3v : i3.val = i.val + 1 := by scalar_tac
        refine ⟨⟨by omega, ?_⟩, by scalar_tac⟩
        intro j hj
        by_cases hji : j < i.val
        · exact hprev j hji
        · have hjeq : j = i.val := by omega
          subst hjeq
          simpa [hc] using And.intro h42 h63
    · simp only [WP.spec_ok]
      have hi_eq : i.val = part.val.length := by scalar_tac
      constructor
      · intro h; cases h
      · rintro ⟨x, hx, hwc⟩
        rcases List.getElem_of_mem hx with ⟨j, hj, rfl⟩
        have ⟨h1, h2⟩ := hprev j (by omega)
        rcases hwc with h | h
        · exact False.elim (h1 h)
        · exact False.elim (h2 h)
  · exact ⟨Nat.zero_le _, fun _ hj => by scalar_tac⟩

theorem bytes_same_spec (a b : Slice U8) :
    glob.bytes_same a b ⦃ r => r = true ↔ a.val = b.val ⦄ := by
  unfold glob.bytes_same
  dsimp only
  split_ifs with hne
  · simp only [WP.spec_ok]
    constructor
    · intro h; cases h
    · intro heq
      have hlen : a.val.length = b.val.length := by rw [heq]
      have : a.len = b.len := by scalar_tac
      simp [this] at hne
  · simp only [bne_iff_ne, ne_eq, not_not] at hne
    have hlen : a.val.length = b.val.length := by scalar_tac
    unfold glob.bytes_same_loop
    apply loop.spec_decr_nat
      (fun i : Usize => a.val.length - i.val)
      (fun i : Usize =>
        ∃ hi : i.val ≤ a.val.length,
        ∀ j (hj : j < i.val),
          a.val[j]'(Nat.lt_of_lt_of_le hj hi) =
          b.val[j]'(by rw [← hlen]; exact Nat.lt_of_lt_of_le hj hi))
    · intro i ⟨hi_le, hprev⟩
      unfold glob.bytes_same_loop.body
      dsimp only
      split_ifs with hlt
      · have hlt' : i.val < a.val.length := by scalar_tac
        step as ⟨ x, hx ⟩
        step as ⟨ y, hy ⟩
        split_ifs with hxy
        · simp only [WP.spec_ok]
          constructor
          · intro h; cases h
          · intro heq
            have : x = y := by rw [hx, hy]; simp [heq]
            simp [this] at hxy
        · simp only [bne_iff_ne, ne_eq, not_not] at hxy
          step as ⟨ i4, hi4 ⟩
          have hi4v : i4.val = i.val + 1 := by scalar_tac
          refine ⟨⟨by omega, ?_⟩, by scalar_tac⟩
          intro j hj
          by_cases hji : j < i.val
          · exact hprev j hji
          · have hjeq : j = i.val := by omega
            subst hjeq
            rw [← hx, ← hy, hxy]
      · simp only [WP.spec_ok]
        have hi_eq : i.val = a.val.length := by scalar_tac
        constructor
        · intro _
          exact List.ext_getElem hlen (fun j hj _ => hprev j (by omega))
        · intro _; trivial
    · exact ⟨Nat.zero_le _, fun _ hj => by scalar_tac⟩

/-- `requires_literal_dir` is total and holds iff `pattern` matches `dir`
    literally (no `*` or `?`) and continues strictly below `dir` (`HOOK-4`). -/
theorem requires_literal_dir_spec (pattern dir : Slice (alloc.vec.Vec U8)) :
    glob.requires_literal_dir pattern dir ⦃ b =>
      b = true ↔
        ∃ hdl : dir.val.length < pattern.val.length,
        ∀ i (hi : i < dir.val.length),
          (∀ x ∈ (pattern.val[i]'(Nat.lt_trans hi hdl)).val, x ≠ 42#u8 ∧ x ≠ 63#u8) ∧
          (pattern.val[i]'(Nat.lt_trans hi hdl)).val = (dir.val[i]'hi).val ⦄ := by
  unfold glob.requires_literal_dir
  dsimp only
  split_ifs with hle
  · simp only [WP.spec_ok]
    constructor
    · intro h; cases h
    · rintro ⟨hlt, _⟩; scalar_tac
  · have hdl : dir.val.length < pattern.val.length := by scalar_tac
    unfold glob.requires_literal_dir_loop
    apply loop.spec_decr_nat
      (fun i : Usize => dir.val.length - i.val)
      (fun i : Usize =>
        ∃ hi : i.val ≤ dir.val.length,
        ∀ j (hj : j < i.val),
          (∀ x ∈ (pattern.val[j]'(Nat.lt_trans (Nat.lt_of_lt_of_le hj hi) hdl)).val,
            x ≠ 42#u8 ∧ x ≠ 63#u8) ∧
          (pattern.val[j]'(Nat.lt_trans (Nat.lt_of_lt_of_le hj hi) hdl)).val =
            (dir.val[j]'(Nat.lt_of_lt_of_le hj hi)).val)
    · intro i ⟨hi_le, hprev⟩
      unfold glob.requires_literal_dir_loop.body
      dsimp only
      split_ifs with hlt
      · have hlt' : i.val < dir.val.length := by scalar_tac
        step as ⟨ v, hv ⟩
        step with has_wildcard_spec as ⟨ bwc, hbwc ⟩
        simp only [deref_val] at hbwc
        split_ifs with hwc
        · simp only [WP.spec_ok]
          constructor
          · intro h; cases h
          · rintro ⟨_, hall⟩
            rcases hbwc.mp hwc with ⟨x, hx, h4263⟩
            have hx' : x ∈ (pattern.val[i.val]'(Nat.lt_trans hlt' hdl)).val := by
              rwa [hv] at hx
            have ⟨h1, h2⟩ := (hall i.val hlt').1 x hx'
            rcases h4263 with h | h
            · exact False.elim (h1 h)
            · exact False.elim (h2 h)
        · step as ⟨ v1, hv1 ⟩
          step with bytes_same_spec as ⟨ bsame, hbsame ⟩
          simp only [deref_val] at hbsame
          split_ifs with hsame
          · step as ⟨ i2, hi2 ⟩
            have hi2v : i2.val = i.val + 1 := by scalar_tac
            refine ⟨⟨by omega, ?_⟩, by scalar_tac⟩
            intro j hj
            by_cases hji : j < i.val
            · exact hprev j hji
            · have hjeq : j = i.val := by omega
              subst hjeq
              constructor
              · intro x hx
                have hx' : x ∈ v.val := by rwa [hv]
                constructor
                · intro h42; exact hwc (hbwc.mpr ⟨x, hx', Or.inl h42⟩)
                · intro h63; exact hwc (hbwc.mpr ⟨x, hx', Or.inr h63⟩)
              · have heq := hbsame.mp hsame
                rw [hv, hv1] at heq
                exact heq
          · simp only [WP.spec_ok]
            constructor
            · intro h; cases h
            · rintro ⟨_, hall⟩
              have heq := (hall i.val hlt').2
              have : v.val = v1.val := by rw [hv, hv1]; exact heq
              exact False.elim (hsame (hbsame.mpr this))
      · simp only [WP.spec_ok]
        have hi_eq : i.val = dir.val.length := by scalar_tac
        constructor
        · intro _
          exact ⟨hdl, fun j hj => hprev j (by omega)⟩
        · intro _; trivial
    · exact ⟨Nat.zero_le _, fun _ hj => by scalar_tac⟩

end Gripsack.Kernel.Glob
