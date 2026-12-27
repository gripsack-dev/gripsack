import Extracted.GripsackKernel.Glob
import Extracted.GripsackKernel.Select
import Extracted.GripsackKernel.Select.Types
import Kernel.Retention
import Kernel.Block
import Kernel.Glob
import Kernel.Scan

/-!
# The asset rule (docs/spec/select.md)

Theorems over the Aeneas translation of `gripsack_kernel::select`. The rule
classifies each name once (`classify`, total: `classify_total`), and
everything after it is stated over the facts of the names, `factsOf`.

- `beats` is asymmetric, so at most one candidate beats all others
  (`beats_asymm`, `winner_unique`, `SEL-1`);
- `beats` is transitive (`beats_trans`, `SEL-12`), so a release with a
  candidate has an open one: `Infer` returns `None` exactly when no name is a
  candidate (`select_none_iff_no_candidate`), and `Many` is never empty
  (`select_many_nonempty`, `SEL-13`);
- `Infer` returns `One i` exactly when `i` is a candidate that beats every
  other candidate (`select_one_iff`, `SEL-2`), and such a pick is linux, x64
  and not junk (`select_sound`, `SEL-3`);
- the picked name does not depend on the order of the names (`select_perm`,
  `SEL-4`);
- `Named` returns `One i` exactly when `names[i]` is the only name the glob
  matches, and consults nothing else (`select_named_iff`, `SEL-5`);
- when a candidate states the preferred libc, the pick states it
  (`select_prefers_libc`, `SEL-6`);
- a name that is not a candidate changes no inferred result
  (`select_ignores_noncandidate`, `SEL-7`).

`select_infer_spec` is the whole decision: the open candidates (those no other
candidate beats), `None` when there are none, `One` when the only one beats
every other candidate, `Many` otherwise.
-/

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Kernel.Select

attribute [local step] same_bytes_spec contains_bytes_spec Glob.matches_total Block.extend_spec

/-! ## Classification is total -/

@[step]
theorem between_spec (byte low high : U8) :
    select.between byte low high ⦃ r => r = true ↔ low.val ≤ byte.val ∧ byte.val ≤ high.val ⦄ := by
  unfold select.between
  split_ifs <;> simp only [WP.spec_ok] <;> scalar_tac

@[step]
theorem lower_total (byte : U8) : select.lower byte ⦃ _ => True ⦄ := by
  unfold select.lower
  step*

@[step]
theorem pair_total (body : Slice (alloc.vec.Vec U8)) (i : Usize) (first second : Slice U8)
    (h1 : 1 ≤ i.val) (h2 : i.val < body.val.length) :
    select.pair body i first second ⦃ _ => True ⦄ := by
  unfold select.pair
  step*

@[step]
theorem version_total (token : Slice U8) : select.version token ⦃ _ => True ⦄ := by
  unfold select.version
  step*

@[step]
theorem tokens_total (nm : Slice U8) : select.tokens nm ⦃ _ => True ⦄ := by
  unfold select.tokens
  have hloop : select.tokens_loop nm (alloc.vec.Vec.new (alloc.vec.Vec U8))
      (alloc.vec.Vec.new U8) 0#usize ⦃ r => r.1.val.length + r.2.val.length ≤ nm.val.length ⦄ := by
    unfold select.tokens_loop
    apply loop.spec_decr_nat
      (fun s : alloc.vec.Vec (alloc.vec.Vec U8) × alloc.vec.Vec U8 × Usize =>
        nm.val.length - s.2.2.val)
      (fun s : alloc.vec.Vec (alloc.vec.Vec U8) × alloc.vec.Vec U8 × Usize =>
        s.1.val.length + s.2.1.val.length ≤ s.2.2.val ∧ s.2.2.val ≤ nm.val.length)
    · rintro ⟨acc, run, i⟩ ⟨hlen, hi⟩
      dsimp only at hlen hi
      unfold select.tokens_loop.body
      dsimp only
      by_cases hlt : i < nm.len
      · simp only [hlt, ↓reduceIte]
        have hlt' : i.val < nm.val.length := by scalar_tac
        step as ⟨ raw, hraw ⟩
        step as ⟨ byte ⟩
        by_cases hb : (byte != 0#u8) = true
        · simp only [hb, ↓reduceIte]
          step*
          all_goals scalar_tac
        · by_cases he : run.val.length = 0
          · simp [hb, alloc.vec.Vec.is_empty, he]
            step*
          · simp [hb, alloc.vec.Vec.is_empty, he]
            step*
            all_goals (simp_all; scalar_tac)
      · simp only [hlt, ↓reduceIte, WP.spec_ok]
        scalar_tac
    · simp
  step*

@[step]
theorem listed_total (list token : Slice U8) : select.listed list token ⦃ _ => True ⦄ := by
  unfold select.listed select.listed_loop
  apply loop.spec_decr_nat (fun s : Usize × Usize => list.val.length - s.2.val)
    (fun s : Usize × Usize => s.1.val ≤ s.2.val ∧ s.2.val ≤ list.val.length)
  · rintro ⟨start, i⟩ ⟨hs, hi⟩
    dsimp only at hs hi
    unfold select.listed_loop.body
    dsimp only
    by_cases hlt : i < list.len
    · simp only [hlt, ↓reduceIte]
      have hlt' : i.val < list.val.length := by scalar_tac
      step*
    · simp only [hlt, ↓reduceIte]
      step*
  · simp

@[step]
theorem adjacent_total (body : Slice (alloc.vec.Vec U8)) (first second : Slice U8) :
    select.adjacent body first second ⦃ _ => True ⦄ := by
  unfold select.adjacent select.adjacent_loop
  apply loop.spec_decr_nat (fun i : Usize => body.val.length - i.val) (fun i : Usize => 1 ≤ i.val)
  · intro i hi
    unfold select.adjacent_loop.body
    dsimp only
    by_cases hlt : i < body.len
    · simp only [hlt, ↓reduceIte]
      have hlt' : i.val < body.val.length := by scalar_tac
      step*
      all_goals scalar_tac
    · simp only [hlt, ↓reduceIte, WP.spec_ok]
  · simp

@[step]
theorem prefix_total (tokens : Slice (alloc.vec.Vec U8)) (keep : Usize) :
    select.prefix tokens keep ⦃ _ => True ⦄ := by
  unfold select.prefix select.prefix_loop
  apply loop.spec_decr_nat
    (fun s : alloc.vec.Vec (alloc.vec.Vec U8) × Usize => tokens.val.length - s.2.val)
    (fun s : alloc.vec.Vec (alloc.vec.Vec U8) × Usize => s.1.val.length ≤ s.2.val)
  · rintro ⟨acc, i⟩ hlen
    dsimp only at hlen
    unfold select.prefix_loop.body
    dsimp only
    by_cases hlt : i < tokens.len
    · simp only [hlt, ↓reduceIte]
      have hlt' : i.val < tokens.val.length := by scalar_tac
      by_cases hk : i < keep
      · simp only [hk, ↓reduceIte]
        step*
        all_goals scalar_tac
      · simp only [hk, ↓reduceIte]
        step*
    · simp only [hlt, ↓reduceIte, WP.spec_ok]
  · simp

@[step]
theorem tarball_total (last : Slice U8) : select.tarball last ⦃ _ => True ⦄ := by
  unfold select.tarball
  step*

@[step]
theorem packed_total (last : Slice U8) : select.packed last ⦃ _ => True ⦄ := by
  unfold select.packed
  step*

@[step]
theorem format_total (tokens : Slice (alloc.vec.Vec U8)) : select.format tokens ⦃ _ => True ⦄ := by
  unfold select.format
  step*

@[step]
theorem junk_total (tokens body : Slice (alloc.vec.Vec U8)) (format : U8) :
    select.junk tokens body format ⦃ _ => True ⦄ := by
  unfold select.junk
  step*

@[step]
theorem linux_total (body : Slice (alloc.vec.Vec U8)) : select.linux body ⦃ _ => True ⦄ := by
  unfold select.linux
  step*

@[step]
theorem x64_total (body : Slice (alloc.vec.Vec U8)) : select.x64 body ⦃ _ => True ⦄ := by
  unfold select.x64
  step*

@[step]
theorem libc_total (body : Slice (alloc.vec.Vec U8)) : select.libc body ⦃ _ => True ⦄ := by
  unfold select.libc
  step*

/-- Every name has facts. -/
theorem classify_total (nm : Slice U8) : select.classify nm ⦃ _ => True ⦄ := by
  unfold select.classify
  step*

/-! ## Facts, candidates and the preference -/

instance : Inhabited select.Facts :=
  ⟨{ format := 0#u8, body := alloc.vec.Vec.new _, linux := false, x64 := false, junk := false,
     libc := .Unknown }⟩

/-- The facts of a name: what `classify` returns for it. -/
noncomputable def factsOf (nm : alloc.vec.Vec U8) : select.Facts :=
  out (select.classify (alloc.vec.Vec.deref nm))

theorem classify_eq (nm : alloc.vec.Vec U8) :
    select.classify (alloc.vec.Vec.deref nm) = ok (factsOf nm) :=
  (eq_ok_out (classify_total _)).1

/-- Step 3: linux, x64 and not junk. -/
def Cand (f : select.Facts) : Bool := f.linux && f.x64 && !f.junk

@[step]
theorem candidate_spec (f : select.Facts) : select.candidate f ⦃ r => r = Cand f ⦄ := by
  unfold select.candidate Cand
  cases f.linux <;> cases f.x64 <;> cases f.junk <;> simp

/-- The asset states the preferred libc. -/
def Pref : select.Linkage → select.Libc → Bool
  | .Musl, .Musl => true
  | .Gnu, .Gnu => true
  | _, _ => false

@[step]
theorem preferred_spec (l : select.Linkage) (p : select.Libc) :
    select.preferred l p ⦃ r => r = Pref l p ⦄ := by
  unfold select.preferred
  cases l <;> cases p <;> simp [Pref]

/-- P1 as one number: the preferred libc first, then an archive before a bare file. -/
def Rank (f : select.Facts) (p : select.Libc) : Nat :=
  (if Pref f.libc p then 0 else 2) + (if f.format = select.BARE then 1 else 0)

@[step]
theorem rank_spec (f : select.Facts) (p : select.Libc) :
    select.rank f p ⦃ r => r.val = Rank f p ⦄ := by
  unfold select.rank
  step as ⟨ b, hb ⟩
  subst hb
  by_cases h1 : Pref f.libc p = true <;> by_cases h2 : f.format = select.BARE <;>
    simp [h1, h2, Rank] <;> step*

@[step]
theorem word_total (token : Slice U8) : select.word token ⦃ _ => True ⦄ := by
  unfold select.word
  step*

@[step]
theorem stray_total (token : Slice U8) (b : Slice (alloc.vec.Vec U8)) :
    select.stray token b ⦃ _ => True ⦄ := by
  unfold select.stray
  step*

theorem within_total (a b : Slice (alloc.vec.Vec U8)) : select.within a b ⦃ _ => True ⦄ := by
  unfold select.within select.within_loop
  apply loop.spec_decr_nat (fun i : Usize => a.val.length - i.val) (fun _ => True)
  · intro i _
    unfold select.within_loop.body
    dsimp only
    by_cases hlt : i < a.len
    · simp only [hlt, ↓reduceIte]
      have hlt' : i.val < a.val.length := by scalar_tac
      step*
    · simp only [hlt, ↓reduceIte, WP.spec_ok]
  · trivial

/-- Token for token. -/
theorem same_tokens_spec (a b : Slice (alloc.vec.Vec U8)) :
    select.same_tokens a b ⦃ r => r = true → a.val = b.val ⦄ := by
  unfold select.same_tokens
  dsimp only
  by_cases hne : (a.len != b.len) = true
  · simp [hne]
  · simp only [hne, Bool.false_eq_true, ↓reduceIte]
    have hlen : a.val.length = b.val.length := by
      rw [bne_iff_ne, not_not] at hne
      have := congrArg UScalar.val hne
      simpa [Slice.len_val] using this
    unfold select.same_tokens_loop
    refine WP.spec_mono (scan_spec a.val.length false (fun j => a.val[j]? ≠ b.val[j]?) _ _ ?_) ?_
    · intro i _
      unfold select.same_tokens_loop.body
      dsimp only
      by_cases hlt : i < a.len
      · simp only [hlt, ↓reduceIte]
        have hlt' : i.val < a.val.length := by scalar_tac
        step as ⟨ v, hv ⟩
        step as ⟨ v1, hv1 ⟩
        step as ⟨ same, hsame ⟩
        have hiff : same = true ↔ a.val[i.val]? = b.val[i.val]? := by
          rw [hsame, List.getElem?_eq_getElem hlt', List.getElem?_eq_getElem (by omega), ← hv, ← hv1]
          simp [alloc.vec.Vec.eq_iff]
        by_cases hs : same = true
        · simp only [hs, ↓reduceIte]
          step as ⟨ i2, hi2 ⟩
          right
          exact ⟨hlt', Or.inr ⟨not_not.mpr (hiff.mp hs), i2, rfl, hi2⟩⟩
        · simp only [hs, Bool.false_eq_true, ↓reduceIte]
          refine (WP.spec_ok _).mpr (Or.inr ⟨hlt', Or.inl ⟨fun h => hs (hiff.mpr h), rfl⟩⟩)
      · simp only [hlt, ↓reduceIte]
        exact (WP.spec_ok _).mpr (Or.inl ⟨by scalar_tac, rfl⟩)
    · intro r hr htrue
      apply List.ext_getElem? 
      intro j
      by_cases hj : j < a.val.length
      · by_contra hne'
        have : r = false := hr.mpr ⟨j, by simp, hj, hne'⟩
        simp [this] at htrue
      · rw [List.getElem?_eq_none (by omega), List.getElem?_eq_none (by omega)]

/-- Every word of `a` is a token of `b`, as `within` computes it. -/
noncomputable def Within (a b : select.Facts) : Bool :=
  out (select.within (alloc.vec.Vec.deref a.body) (alloc.vec.Vec.deref b.body))

/-- The bodies are equal token for token, as `same_tokens` computes it. -/
noncomputable def Same (a b : select.Facts) : Bool :=
  out (select.same_tokens (alloc.vec.Vec.deref a.body) (alloc.vec.Vec.deref b.body))

theorem same_body {a b : select.Facts} (h : Same a b = true) : a.body = b.body := by
  have := (eq_ok_out (same_tokens_spec (alloc.vec.Vec.deref a.body) (alloc.vec.Vec.deref b.body))).2 h
  apply alloc.vec.Vec.ext
  simpa using this

/-- Step 4: `a` beats `b` by P1, P2 or P3. -/
noncomputable def BeatsB (p : select.Libc) (a b : select.Facts) : Bool :=
  if Rank a p ≠ Rank b p then decide (Rank a p < Rank b p)
  else (decide (a.format.val < b.format.val) && Same a b) || (Within a b && !Within b a)

/-- `beats` is total and is `BeatsB`. -/
theorem beats_eq (a b : select.Facts) (p : select.Libc) :
    select.beats a b p = ok (BeatsB p a b) := by
  obtain ⟨w1, hw1, -⟩ := spec_exists_ok (within_total (alloc.vec.Vec.deref a.body) (alloc.vec.Vec.deref b.body))
  obtain ⟨w2, hw2, -⟩ := spec_exists_ok (within_total (alloc.vec.Vec.deref b.body) (alloc.vec.Vec.deref a.body))
  obtain ⟨sm, hs, -⟩ := spec_exists_ok (same_tokens_spec (alloc.vec.Vec.deref a.body) (alloc.vec.Vec.deref b.body))
  obtain ⟨ra, hra, hra'⟩ := spec_exists_ok (rank_spec a p)
  obtain ⟨rb, hrb, hrb'⟩ := spec_exists_ok (rank_spec b p)
  have e1 : Within a b = w1 := out_eq hw1
  have e2 : Within b a = w2 := out_eq hw2
  have e3 : Same a b = sm := out_eq hs
  unfold select.beats BeatsB
  simp only [hra, hrb, hw1, hw2, hs, e1, e2, e3, ← hra', ← hrb']
  have hne : (ra != rb) = true ↔ ra.val ≠ rb.val := by
    rw [bne_iff_ne]
    constructor
    · intro h hv; exact h (UScalar.eq_of_val_eq hv)
    · intro h he; exact h (by rw [he])
  have hlt : ra < rb ↔ ra.val < rb.val := by scalar_tac
  have hfl : a.format < b.format ↔ a.format.val < b.format.val := by scalar_tac
  by_cases h1 : ra.val = rb.val <;> by_cases h2 : a.format.val < b.format.val <;>
    cases sm <;> cases w1 <;> cases w2 <;> simp [h1, h2, hne, hlt, hfl]

@[step]
theorem beats_spec (a b : select.Facts) (p : select.Libc) :
    select.beats a b p ⦃ r => r = BeatsB p a b ⦄ := by
  rw [beats_eq]
  exact (WP.spec_ok _).mpr rfl

theorem within_swap {a b : select.Facts} (h : a.body = b.body) : Within a b = Within b a := by
  unfold Within
  rw [h]

/-- The preference is asymmetric, on facts. -/
theorem beatsB_asymm (p : select.Libc) (a b : select.Facts) (h : BeatsB p a b = true) :
    BeatsB p b a = false := by
  unfold BeatsB at *
  by_cases hr : Rank a p = Rank b p
  · simp only [hr, ne_eq, not_true_eq_false, ↓reduceIte] at h ⊢
    have e1 : Same a b = true → Within a b = Within b a := fun hs => within_swap (same_body hs)
    have e2 : Same b a = true → Within b a = Within a b := fun hs => within_swap (same_body hs)
    revert h e1 e2
    generalize Same a b = s1
    generalize Same b a = s2
    generalize Within a b = x
    generalize Within b a = y
    intro h e1 e2
    cases s1 <;> cases s2 <;> cases x <;> cases y <;>
      first
        | (simp at e1; done)
        | (simp at e2; done)
        | (simp at h ⊢; omega)
        | (simp at h ⊢)
  · have hr' : ¬ Rank b p = Rank a p := fun e => hr e.symm
    simp only [ne_eq, hr, hr', not_false_eq_true, ↓reduceIte, decide_eq_true_eq,
      decide_eq_false_iff_not] at h ⊢
    omega

/-- `SEL-1`: `beats` is asymmetric, so it is irreflexive and at most one
candidate beats all others (`winner_unique`). -/
theorem beats_asymm (a b : select.Facts) (p : select.Libc)
    (h : select.beats a b p = ok true) : select.beats b a p = ok false := by
  rw [beats_eq] at h ⊢
  rw [Result.ok.injEq] at h ⊢
  exact beatsB_asymm p a b h

/-- A winner's rank is not worse: P2 and P3 only decide between equal ranks. -/
theorem beatsB_rank {p : select.Libc} {a b : select.Facts} (h : BeatsB p a b = true) :
    Rank a p ≤ Rank b p := by
  unfold BeatsB at h
  by_cases hr : Rank a p = Rank b p
  · omega
  · simp only [ne_eq, hr, not_false_eq_true, ↓reduceIte, decide_eq_true_eq] at h
    omega

/-! ## The order is transitive -/

/-- A token that names the tool, as `word` computes it. -/
noncomputable def Word (t : alloc.vec.Vec U8) : Bool := out (select.word (alloc.vec.Vec.deref t))

theorem word_eq (t : alloc.vec.Vec U8) : select.word (alloc.vec.Vec.deref t) = ok (Word t) :=
  (eq_ok_out (word_total _)).1

/-- `stray` is a word of the tool that `b` lacks. -/
theorem stray_spec (v : alloc.vec.Vec U8) (b : Slice (alloc.vec.Vec U8)) :
    select.stray (alloc.vec.Vec.deref v) b ⦃ r => r = true ↔ Word v = true ∧ v ∉ b.val ⦄ := by
  unfold select.stray
  rw [word_eq]
  simp only [Std.bind_ok]
  cases hw : Word v
  · simp
  · simp only [↓reduceIte, true_and]
    step with contains_bytes_spec as ⟨ c, hc ⟩
    have hmem : (∃ x ∈ b.val, x.val = (alloc.vec.Vec.deref v).val) ↔ v ∈ b.val := by
      constructor
      · rintro ⟨x, hx, he⟩
        have : x = v := alloc.vec.Vec.ext x v (by simpa using he)
        rw [← this]
        exact hx
      · intro h
        exact ⟨v, h, by simp⟩
    rw [← hmem, ← hc]
    cases c <;> simp

/-- `within`: every word of `a` is a token of `b`. -/
theorem within_spec (a b : Slice (alloc.vec.Vec U8)) :
    select.within a b ⦃ r => r = true ↔ ∀ t ∈ a.val, Word t = true → t ∈ b.val ⦄ := by
  unfold select.within select.within_loop
  refine WP.spec_mono (scan_spec a.val.length false
    (fun j => ∃ hj : j < a.val.length, Word a.val[j] = true ∧ a.val[j] ∉ b.val) _ _ ?_) ?_
  · intro i _
    unfold select.within_loop.body
    dsimp only
    by_cases hlt : i < a.len
    · simp only [hlt, ↓reduceIte]
      have hlt' : i.val < a.val.length := by scalar_tac
      step as ⟨ v, hv ⟩
      step with stray_spec as ⟨ s, hs ⟩
      by_cases hst : s = true
      · simp only [hst, ↓reduceIte]
        refine (WP.spec_ok _).mpr (Or.inr ⟨hlt', Or.inl ⟨⟨hlt', ?_⟩, rfl⟩⟩)
        rw [← hv]
        exact hs.mp hst
      · simp only [hst, Bool.false_eq_true, ↓reduceIte]
        step as ⟨ i2, hi2 ⟩
        refine Or.inr ⟨hlt', Or.inr ⟨?_, i2, rfl, hi2⟩⟩
        rintro ⟨_, h⟩
        apply hst
        apply hs.mpr
        rw [hv]
        exact h
    · simp only [hlt, ↓reduceIte]
      exact (WP.spec_ok _).mpr (Or.inl ⟨by scalar_tac, rfl⟩)
  · intro r hr
    constructor
    · intro hrt t ht hw
      by_contra hn
      obtain ⟨j, hj, hjt⟩ := List.getElem_of_mem ht
      have : r = false := hr.mpr ⟨j, by simp, hj, hj, by rw [hjt]; exact hw, by rw [hjt]; exact hn⟩
      simp [this] at hrt
    · intro hall
      by_contra hrf
      have : r = false := by simpa using hrf
      obtain ⟨j, _, hj, _, hw, hn⟩ := hr.mp this
      exact hn (hall _ (List.getElem_mem _) hw)

theorem within_iff (a b : select.Facts) :
    Within a b = true ↔ ∀ t ∈ a.body.val, Word t = true → t ∈ b.body.val := by
  unfold Within
  simpa [deref_val] using
    (eq_ok_out (within_spec (alloc.vec.Vec.deref a.body) (alloc.vec.Vec.deref b.body))).2

theorem within_trans {a b c : select.Facts} (h1 : Within a b = true) (h2 : Within b c = true) :
    Within a c = true := by
  rw [within_iff] at h1 h2 ⊢
  intro t ht hw
  exact h2 t (h1 t ht hw) hw

theorem within_left {a b : select.Facts} (x : select.Facts) (h : a.body = b.body) :
    Within a x = Within b x := by
  unfold Within
  rw [h]

theorem within_right {a b : select.Facts} (x : select.Facts) (h : a.body = b.body) :
    Within x a = Within x b := by
  unfold Within
  rw [h]

theorem same_left {a b : select.Facts} (x : select.Facts) (h : a.body = b.body) :
    Same a x = Same b x := by
  unfold Same
  rw [h]

/-- The preference is transitive, on facts. -/
theorem beatsB_trans (p : select.Libc) {a b c : select.Facts} (h1 : BeatsB p a b = true)
    (h2 : BeatsB p b c = true) : BeatsB p a c = true := by
  have r1 := beatsB_rank h1
  have r2 := beatsB_rank h2
  by_cases hac : Rank a p = Rank c p
  · have hab : Rank a p = Rank b p := by omega
    have hbc : Rank b p = Rank c p := by omega
    unfold BeatsB at h1 h2 ⊢
    rw [ite_cond_eq_false _ _ (by simp [hab])] at h1
    rw [ite_cond_eq_false _ _ (by simp [hbc])] at h2
    rw [ite_cond_eq_false _ _ (by simp [hac])]
    simp only [Bool.or_eq_true, Bool.and_eq_true, decide_eq_true_eq, Bool.not_eq_true'] at h1 h2 ⊢
    rcases h1 with ⟨f1, s1⟩ | ⟨w1, n1⟩ <;> rcases h2 with ⟨f2, s2⟩ | ⟨w2, n2⟩
    · left
      refine ⟨by omega, ?_⟩
      rw [same_left c (same_body s1)]
      exact s2
    · right
      have e := same_body s1
      rw [within_left c e, within_right c e]
      exact ⟨w2, n2⟩
    · right
      have e := same_body s2
      rw [← within_right a e, ← within_left a e]
      exact ⟨w1, n1⟩
    · right
      refine ⟨within_trans w1 w2, ?_⟩
      cases hca : Within c a
      · rfl
      · have := within_trans hca w1
        rw [n2] at this
        exact absurd this (by simp)
  · unfold BeatsB
    rw [ite_cond_eq_true _ _ (by simp [hac])]
    simp only [decide_eq_true_eq]
    omega

/-- `SEL-12`: `beats` is transitive. With `SEL-1` it is a strict partial
order, so every release with a candidate has an unbeaten one
(`exists_open`). -/
theorem beats_trans (a b c : select.Facts) (p : select.Libc)
    (h1 : select.beats a b p = ok true) (h2 : select.beats b c p = ok true) :
    select.beats a c p = ok true := by
  rw [beats_eq] at h1 h2 ⊢
  rw [Result.ok.injEq] at h1 h2 ⊢
  exact beatsB_trans p h1 h2

/-! ## The decision over a release -/

/-- `i` is a candidate that beats every other candidate. -/
def Winner (p : select.Libc) (F : List select.Facts) (i : Nat) : Prop :=
  ∃ h : i < F.length, Cand F[i] = true ∧
    ∀ j (hj : j < F.length), j ≠ i → Cand F[j] = true → BeatsB p F[i] F[j] = true

/-- Some other candidate beats `i`. -/
def Beaten (p : select.Libc) (F : List select.Facts) (i : Nat) : Prop :=
  ∃ (j : Nat) (hj : j < F.length) (hi : i < F.length),
    j ≠ i ∧ Cand F[j] = true ∧ BeatsB p F[j] F[i] = true

/-- `i` is a candidate no other candidate beats. -/
noncomputable def Open (p : select.Libc) (F : List select.Facts) (i : Nat) : Bool :=
  open Classical in decide (∃ h : i < F.length, Cand F[i] = true ∧ ¬ Beaten p F i)

theorem open_iff {p : select.Libc} {F : List select.Facts} {i : Nat} :
    Open p F i = true ↔ ∃ h : i < F.length, Cand F[i] = true ∧ ¬ Beaten p F i := by
  unfold Open
  simp only [decide_eq_true_eq]

/-- `SEL-1`, the consequence: at most one candidate beats all others. -/
theorem winner_unique {p : select.Libc} {F : List select.Facts} {i j : Nat}
    (hi : Winner p F i) (hj : Winner p F j) : i = j := by
  by_contra hne
  obtain ⟨hil, hic, hib⟩ := hi
  obtain ⟨hjl, hjc, hjb⟩ := hj
  have h1 := hib j hjl (fun e => hne e.symm) hjc
  have h2 := hjb i hil hne hic
  rw [beatsB_asymm p _ _ h1] at h2
  exact absurd h2 (by simp)

@[step]
theorem outranks_spec (facts : Slice select.Facts) (p : select.Libc) (j i : Usize)
    (hj : j.val < facts.val.length) (hi : i.val < facts.val.length) :
    select.outranks facts p j i ⦃ r => r = true ↔
      (j.val ≠ i.val ∧ Cand facts.val[j.val] = true ∧
        BeatsB p facts.val[j.val] facts.val[i.val] = true) ⦄ := by
  unfold select.outranks
  by_cases hne : j = i
  · subst hne
    simp
  · have hne' : j.val ≠ i.val := fun e => hne (UScalar.eq_of_val_eq e)
    simp only [bne_iff_ne, ne_eq, hne, not_false_eq_true, ↓reduceIte]
    step as ⟨ f, hf ⟩
    step as ⟨ c, hc ⟩
    by_cases hcand : Cand f = true
    · simp only [hc, hcand, ↓reduceIte]
      step as ⟨ f1, hf1 ⟩
      step as ⟨ b, hb ⟩
      simp [hne', ← hf, ← hf1, hcand, hb]
    · simp only [hc, hcand, Bool.false_eq_true, ↓reduceIte]
      simp [← hf, hcand]

@[step]
theorem unanswered_spec (facts : Slice select.Facts) (p : select.Libc) (i j : Usize)
    (hj : j.val < facts.val.length) (hi : i.val < facts.val.length) :
    select.unanswered facts p i j ⦃ r => r = true ↔
      (j.val ≠ i.val ∧ Cand facts.val[j.val] = true ∧
        BeatsB p facts.val[i.val] facts.val[j.val] = false) ⦄ := by
  unfold select.unanswered
  by_cases hne : j = i
  · subst hne
    simp
  · have hne' : j.val ≠ i.val := fun e => hne (UScalar.eq_of_val_eq e)
    simp only [bne_iff_ne, ne_eq, hne, not_false_eq_true, ↓reduceIte]
    step as ⟨ f, hf ⟩
    step as ⟨ c, hc ⟩
    by_cases hcand : Cand f = true
    · simp only [hc, hcand, ↓reduceIte]
      step as ⟨ f1, hf1 ⟩
      step as ⟨ b, hb ⟩
      simp [hne', ← hf, ← hf1, hcand, hb]
    · simp only [hc, hcand, Bool.false_eq_true, ↓reduceIte]
      simp [← hf, hcand]

/-- `beaten` decides `Beaten`. -/
@[step]
theorem beaten_spec (facts : Slice select.Facts) (p : select.Libc) (i : Usize)
    (hi : i.val < facts.val.length) :
    select.beaten facts p i ⦃ r => r = true ↔ Beaten p facts.val i.val ⦄ := by
  unfold select.beaten select.beaten_loop
  refine WP.spec_mono (scan_spec facts.val.length true
    (fun j => ∃ hj : j < facts.val.length, j ≠ i.val ∧ Cand facts.val[j] = true ∧
      BeatsB p facts.val[j] facts.val[i.val] = true) _ _ ?_) ?_
  · intro j _
    unfold select.beaten_loop.body
    dsimp only
    by_cases hlt : j < facts.len
    · simp only [hlt, ↓reduceIte]
      have hlt' : j.val < facts.val.length := by scalar_tac
      step as ⟨ b, hb ⟩
      by_cases hbt : b = true
      · simp only [hbt, ↓reduceIte]
        exact (WP.spec_ok _).mpr (Or.inr ⟨hlt', Or.inl ⟨⟨hlt', hb.mp hbt⟩, rfl⟩⟩)
      · simp only [hbt, Bool.false_eq_true, ↓reduceIte]
        step as ⟨ j1, hj1 ⟩
        exact Or.inr ⟨hlt', Or.inr ⟨fun ⟨_, h⟩ => hbt (hb.mpr h), j1, rfl, hj1⟩⟩
    · simp only [hlt, ↓reduceIte]
      exact (WP.spec_ok _).mpr (Or.inl ⟨by scalar_tac, rfl⟩)
  · intro r hr
    rw [hr]
    constructor
    · rintro ⟨j, _, hj, hj', h⟩
      exact ⟨j, hj, hi, h⟩
    · rintro ⟨j, hj, _, h⟩
      exact ⟨j, by simp, hj, hj, h⟩

/-- `beats_every` decides the second half of `Winner`. -/
@[step]
theorem beats_every_spec (facts : Slice select.Facts) (p : select.Libc) (i : Usize)
    (hi : i.val < facts.val.length) :
    select.beats_every facts p i ⦃ r => r = true ↔
      ∀ j (hj : j < facts.val.length), j ≠ i.val → Cand facts.val[j] = true →
        BeatsB p facts.val[i.val] facts.val[j] = true ⦄ := by
  unfold select.beats_every select.beats_every_loop
  refine WP.spec_mono (scan_spec facts.val.length false
    (fun j => ∃ hj : j < facts.val.length, j ≠ i.val ∧ Cand facts.val[j] = true ∧
      BeatsB p facts.val[i.val] facts.val[j] = false) _ _ ?_) ?_
  · intro j _
    unfold select.beats_every_loop.body
    dsimp only
    by_cases hlt : j < facts.len
    · simp only [hlt, ↓reduceIte]
      have hlt' : j.val < facts.val.length := by scalar_tac
      step as ⟨ b, hb ⟩
      by_cases hbt : b = true
      · simp only [hbt, ↓reduceIte]
        exact (WP.spec_ok _).mpr (Or.inr ⟨hlt', Or.inl ⟨⟨hlt', hb.mp hbt⟩, rfl⟩⟩)
      · simp only [hbt, Bool.false_eq_true, ↓reduceIte]
        step as ⟨ j1, hj1 ⟩
        exact Or.inr ⟨hlt', Or.inr ⟨fun ⟨_, h⟩ => hbt (hb.mpr h), j1, rfl, hj1⟩⟩
    · simp only [hlt, ↓reduceIte]
      exact (WP.spec_ok _).mpr (Or.inl ⟨by scalar_tac, rfl⟩)
  · intro r hr
    constructor
    · intro hrt j hj hne hc
      by_contra hb
      have : r = false := hr.mpr ⟨j, by simp, hj, hj, hne, hc, by simpa using hb⟩
      simp [this] at hrt
    · intro hall
      by_contra hrf
      have : r = false := by simpa using hrf
      obtain ⟨j, _, hj, _, hne, hc, hb⟩ := hr.mp this
      rw [hall j hj hne hc] at hb
      exact absurd hb (by simp)

@[step]
theorem open_spec (facts : Slice select.Facts) (p : select.Libc) (i : Usize)
    (hi : i.val < facts.val.length) :
    select.open facts p i ⦃ r => r = Open p facts.val i.val ⦄ := by
  unfold select.open
  step as ⟨ f, hf ⟩
  step as ⟨ c, hc ⟩
  by_cases hcand : Cand f = true
  · simp only [hc, hcand, ↓reduceIte]
    step as ⟨ b, hb ⟩
    by_cases hbt : b = true
    · have : Open p facts.val i.val = false := by
        rw [Bool.eq_false_iff]
        intro ho
        exact (open_iff.mp ho).2.2 (hb.mp hbt)
      simp [hbt, this]
    · have : Open p facts.val i.val = true :=
        open_iff.mpr ⟨hi, by rw [← hf]; exact hcand, fun h => hbt (hb.mpr h)⟩
      simp [hbt, this]
  · have : Open p facts.val i.val = false := by
      rw [Bool.eq_false_iff]
      intro ho
      obtain ⟨_, h, _⟩ := open_iff.mp ho
      rw [← hf] at h
      exact hcand h
    simp [hc, hcand, this]

/-- `unbeaten` is the open candidates, ascending. -/
@[step]
theorem unbeaten_spec (facts : Slice select.Facts) (p : select.Libc) :
    select.unbeaten facts p ⦃ v =>
      v.val.map (·.val) = (List.range facts.val.length).filter (Open p facts.val) ⦄ := by
  unfold select.unbeaten select.unbeaten_loop
  apply collect_spec
  intro acc i hlen
  dsimp only
  unfold select.unbeaten_loop.body
  dsimp only
  by_cases hlt : i < facts.len
  · simp only [hlt, ↓reduceIte]
    have hlt' : i.val < facts.val.length := by scalar_tac
    step as ⟨ b, hb ⟩
    by_cases hbt : Open p facts.val i.val = true
    · simp only [hb, hbt, ↓reduceIte]
      step as ⟨ acc1, hacc1 ⟩
      step as ⟨ i1, hi1 ⟩
      exact Or.inr ⟨hlt', acc1, i1, rfl, hi1, by simp [hacc1]⟩
    · simp only [hb, hbt, Bool.false_eq_true, ↓reduceIte]
      step as ⟨ i1, hi1 ⟩
      exact Or.inr ⟨hlt', acc, i1, rfl, hi1, by simp⟩
  · simp only [hlt, ↓reduceIte]
    exact (WP.spec_ok _).mpr (Or.inl ⟨by scalar_tac, rfl⟩)

@[step]
theorem classify_spec (nm : alloc.vec.Vec U8) :
    select.classify (alloc.vec.Vec.deref nm) ⦃ f => f = factsOf nm ⦄ := by
  rw [classify_eq]
  exact (WP.spec_ok _).mpr rfl

/-- `classify_all` is `classify` on each name, in order. -/
@[step]
theorem classify_all_spec (names : Slice (alloc.vec.Vec U8)) :
    select.classify_all names ⦃ v => v.val = names.val.map factsOf ⦄ := by
  unfold select.classify_all select.classify_all_loop
  apply loop.spec_decr_nat
    (fun s : alloc.vec.Vec select.Facts × Usize => names.val.length - s.2.val)
    (fun s : alloc.vec.Vec select.Facts × Usize => s.2.val ≤ names.val.length ∧
      s.1.val = (names.val.take s.2.val).map factsOf)
  · rintro ⟨acc, i⟩ ⟨hi, hacc⟩
    dsimp only at hi hacc
    unfold select.classify_all_loop.body
    dsimp only
    by_cases hlt : i < names.len
    · simp only [hlt, ↓reduceIte]
      have hlt' : i.val < names.val.length := by scalar_tac
      step as ⟨ v, hv ⟩
      step as ⟨ f, hf ⟩
      have hlen : acc.val.length < Usize.max := by
        rw [hacc]
        simp only [List.length_map, List.length_take]
        scalar_tac
      step as ⟨ acc1, hacc1 ⟩
      step as ⟨ i1, hi1 ⟩
      refine ⟨by scalar_tac, ?_, by scalar_tac⟩
      rw [hacc1, hi1, List.take_succ_eq_append_getElem hlt', List.map_append, hacc, hf, hv]
      simp
    · simp only [hlt, ↓reduceIte]
      refine (WP.spec_ok _).mpr ?_
      have : i.val = names.val.length := by scalar_tac
      dsimp only
      rw [hacc, this, List.take_length]
  · simp

/-- The name matches the `asset` line, as `glob::matches` computes it. -/
noncomputable def Matches (g : glob.Glob) (nm : alloc.vec.Vec U8) : Bool :=
  out (glob.matches (alloc.vec.Vec.deref g.pattern) (alloc.vec.Vec.deref nm))

@[step]
theorem matches_spec (g : glob.Glob) (nm : alloc.vec.Vec U8) :
    glob.matches (alloc.vec.Vec.deref g.pattern) (alloc.vec.Vec.deref nm) ⦃ b => b = Matches g nm ⦄ := by
  obtain ⟨b, hb, -⟩ := spec_exists_ok
    (Glob.matches_total (alloc.vec.Vec.deref g.pattern) (alloc.vec.Vec.deref nm))
  rw [hb]
  exact (WP.spec_ok _).mpr (out_eq hb).symm

/-- The name at `i` matches. -/
noncomputable def MatchesAt (g : glob.Glob) (names : List (alloc.vec.Vec U8)) (i : Nat) : Bool :=
  if h : i < names.length then Matches g names[i] else false

/-- `matching` is the indexes of the matching names, ascending. -/
@[step]
theorem matching_spec (names : Slice (alloc.vec.Vec U8)) (g : glob.Glob) :
    select.matching names g ⦃ v =>
      v.val.map (·.val) = (List.range names.val.length).filter (MatchesAt g names.val) ⦄ := by
  unfold select.matching select.matching_loop
  apply collect_spec
  intro acc i hlen
  dsimp only
  unfold select.matching_loop.body
  dsimp only
  by_cases hlt : i < names.len
  · simp only [hlt, ↓reduceIte]
    have hlt' : i.val < names.val.length := by scalar_tac
    step as ⟨ v, hv ⟩
    step with matches_spec as ⟨ b, hb ⟩
    have hm : MatchesAt g names.val i.val = b := by
      unfold MatchesAt
      simp only [hlt', ↓reduceDIte, ← hv, hb]
    by_cases hbt : b = true
    · simp only [hbt, ↓reduceIte]
      step as ⟨ acc1, hacc1 ⟩
      step as ⟨ i1, hi1 ⟩
      exact Or.inr ⟨hlt', acc1, i1, rfl, hi1, by simp [hm, hbt, hacc1]⟩
    · simp only [hbt, Bool.false_eq_true, ↓reduceIte]
      step as ⟨ i1, hi1 ⟩
      exact Or.inr ⟨hlt', acc, i1, rfl, hi1, by simp [hm, hbt]⟩
  · simp only [hlt, ↓reduceIte]
    exact (WP.spec_ok _).mpr (Or.inl ⟨by scalar_tac, rfl⟩)

/-- Exactly one is a pick; none and several are refusals. -/
@[step]
theorem settle_spec (found : alloc.vec.Vec Usize) :
    select.settle found ⦃ r =>
      (∀ i, found.val = [i] → r = .One i) ∧
      (found.val = [] → r = .None) ∧
      (2 ≤ found.val.length → r = .Many found) ⦄ := by
  unfold select.settle
  dsimp only
  by_cases h1 : found.len = 1#usize
  · have hlen : found.val.length = 1 := by
      have := congrArg UScalar.val h1
      simpa using this
    simp only [h1, ↓reduceIte]
    step as ⟨ i1, hi1 ⟩
    refine ⟨?_, ?_, ?_⟩
    · intro i hi
      simp [hi] at hi1
      rw [hi1]
    · intro h; simp [h] at hlen
    · intro h; omega
  · have hlen : found.val.length ≠ 1 := by
      intro h
      apply h1
      apply UScalar.eq_of_val_eq
      simp [h]
    simp only [h1, ↓reduceIte, alloc.vec.Vec.is_empty]
    by_cases h0 : found.val.length = 0
    · have hnil : found.val = [] := List.length_eq_zero_iff.mp h0
      simp [hnil]
    · have hne : found.val ≠ [] := fun h => h0 (by simp [h])
      simp [h0, hne]
      intro i hi
      simp [hi] at hlen

/-- What `Infer` returns, over the facts of the names: the open candidates
`U`, and the refusal or the pick they give. -/
def Verdict (p : select.Libc) (F : List select.Facts) (r : select.Pick) : Prop :=
  ∃ U : alloc.vec.Vec Usize,
    U.val.map (·.val) = (List.range F.length).filter (Open p F) ∧
    (U.val = [] → r = .None) ∧
    (∀ i, U.val = [i] → (Winner p F i.val → r = .One i) ∧ (¬ Winner p F i.val → r = .Many U)) ∧
    (2 ≤ U.val.length → r = .Many U)

/-- An index the collection holds is an open candidate. -/
theorem mem_open {p : select.Libc} {F : List select.Facts} {U : alloc.vec.Vec Usize}
    (hU : U.val.map (·.val) = (List.range F.length).filter (Open p F)) {i : Usize}
    (hi : i ∈ U.val) : Open p F i.val = true := by
  have : i.val ∈ U.val.map (·.val) := List.mem_map_of_mem hi
  rw [hU, List.mem_filter] at this
  exact this.2

/-- `select` with no `asset` line returns the verdict of the rule. -/
theorem select_infer_spec (names : Slice (alloc.vec.Vec U8)) (p : select.Libc) :
    select.select names (.Infer p) ⦃ r => Verdict p (names.val.map factsOf) r ⦄ := by
  unfold select.select
  simp only
  step as ⟨ facts, hfacts ⟩
  step as ⟨ U, hU ⟩
  simp only [deref_val, hfacts] at hU
  by_cases h1 : U.len = 1#usize
  · have hlen : U.val.length = 1 := by
      have := congrArg UScalar.val h1
      simpa using this
    obtain ⟨u, hu⟩ := List.length_eq_one_iff.mp hlen
    simp only [h1, ↓reduceIte]
    step as ⟨ i1, hi1 ⟩
    have hi1' : i1 = u := by simpa [hu] using hi1
    subst hi1'
    obtain ⟨hlt, hcand, -⟩ := open_iff.mp (mem_open hU (i := i1) (by rw [hu]; simp))
    step as ⟨ b, hb ⟩
    · simp [hfacts]; simpa using hlt
    simp only [deref_val, hfacts] at hb
    have hw : b = true ↔ Winner p (names.val.map factsOf) i1.val :=
      ⟨fun h => ⟨hlt, hcand, hb.mp h⟩, fun ⟨_, _, h⟩ => hb.mpr h⟩
    by_cases hbt : b = true
    · simp only [hbt, ↓reduceIte]
      step as ⟨ r, h1, h2, h3 ⟩
      refine ⟨U, hU, h2, ?_, h3⟩
      intro i hi
      have : i = i1 := by rw [hu] at hi; simpa using hi.symm
      subst this
      exact ⟨fun _ => h1 i hi, fun hn => absurd (hw.mp hbt) hn⟩
    · simp only [hbt, Bool.false_eq_true, ↓reduceIte]
      refine (WP.spec_ok _).mpr ⟨U, hU, ?_, ?_, fun _ => rfl⟩
      · intro h; rw [h] at hlen; simp at hlen
      · intro i hi
        have : i = i1 := by rw [hu] at hi; simpa using hi.symm
        subst this
        exact ⟨fun hwin => absurd (hw.mpr hwin) hbt, fun _ => rfl⟩
  · have hlen : U.val.length ≠ 1 := by
      intro h
      apply h1
      apply UScalar.eq_of_val_eq
      simp [h]
    simp only [h1, ↓reduceIte]
    step as ⟨ r, h1, h2, h3 ⟩
    refine ⟨U, hU, h2, ?_, h3⟩
    intro i hi
    rw [hi] at hlen
    simp at hlen

/-! ## The claims -/

/-- A duplicate-free list whose only member is `i` is `[i]`. -/
theorem nodup_singleton {l : List Nat} {i : Nat} (hn : l.Nodup) (hm : ∀ x, x ∈ l ↔ x = i) :
    l = [i] := by
  match l, hn, hm with
  | [], _, hm => exact absurd ((hm i).mpr rfl) (by simp)
  | a :: t, hn, hm =>
    have ha : a = i := (hm a).mp (by simp)
    have ht : t = [] := by
      apply List.eq_nil_iff_forall_not_mem.mpr
      intro y hy
      have : y = i := (hm y).mp (List.mem_cons_of_mem _ hy)
      rw [List.nodup_cons] at hn
      exact hn.1 (by rw [ha, ← this]; exact hy)
    rw [ha, ht]

/-- If one index alone has the property, the collection is that index. -/
theorem collected_nat {n : Nat} {P : Nat → Bool} {U : alloc.vec.Vec Usize}
    (hU : U.val.map (·.val) = (List.range n).filter P) {k : Nat}
    (h : k < n ∧ P k = true ∧ ∀ j, j < n → P j = true → j = k) :
    ∃ u : Usize, u.val = k ∧ U.val = [u] := by
  obtain ⟨hi, hp, huniq⟩ := h
  have hl : (List.range n).filter P = [k] := by
    apply nodup_singleton (List.Nodup.filter _ List.nodup_range)
    intro j
    rw [List.mem_filter, List.mem_range]
    exact ⟨fun ⟨hj, hpj⟩ => huniq j hj hpj, fun h => by rw [h]; exact ⟨hi, hp⟩⟩
  rw [hl, List.map_eq_singleton_iff] at hU
  obtain ⟨u, hu, hval⟩ := hU
  exact ⟨u, hval, hu⟩

/-- A collection is one index exactly when that index alone has the property. -/
theorem collected_one {n : Nat} {P : Nat → Bool} {U : alloc.vec.Vec Usize}
    (hU : U.val.map (·.val) = (List.range n).filter P) (i : Usize) :
    U.val = [i] ↔ (i.val < n ∧ P i.val = true ∧ ∀ k, k < n → P k = true → k = i.val) := by
  constructor
  · intro h
    rw [h] at hU
    have hmem : ∀ k, k ∈ (List.range n).filter P ↔ k = i.val := by
      intro k; rw [← hU]; simp
    have hi := (hmem i.val).mpr rfl
    rw [List.mem_filter, List.mem_range] at hi
    refine ⟨hi.1, hi.2, fun k hk hp => (hmem k).mp ?_⟩
    rw [List.mem_filter, List.mem_range]
    exact ⟨hk, hp⟩
  · intro h
    obtain ⟨u, hval, hu⟩ := collected_nat hU h
    rw [hu]
    congr
    exact UScalar.eq_of_val_eq hval

/-- A winner is the only open candidate. -/
theorem winner_open {p : select.Libc} {F : List select.Facts} {i : Nat} (hw : Winner p F i) :
    i < F.length ∧ Open p F i = true ∧ ∀ k, k < F.length → Open p F k = true → k = i := by
  obtain ⟨hi, hc, hb⟩ := hw
  refine ⟨hi, open_iff.mpr ⟨hi, hc, ?_⟩, ?_⟩
  · rintro ⟨j, hj, _, hne, hjc, hji⟩
    have := hb j hj hne hjc
    rw [beatsB_asymm p _ _ hji] at this
    exact absurd this (by simp)
  · intro k hk ho
    by_contra hne
    obtain ⟨_, hkc, hnb⟩ := open_iff.mp ho
    exact hnb ⟨i, hi, hk, fun e => hne e.symm, hc, hb k hk hne hkc⟩

/-- The verdict picks exactly the winner. -/
theorem verdict_one_iff {p : select.Libc} {F : List select.Facts} {r : select.Pick}
    (h : Verdict p F r) (i : Usize) : r = .One i ↔ Winner p F i.val := by
  obtain ⟨U, hU, h0, h1, h2⟩ := h
  constructor
  · intro hr
    match hUv : U.val with
    | [] => rw [h0 hUv] at hr; exact absurd hr (by simp)
    | [u] =>
      by_cases hw : Winner p F u.val
      · rw [(h1 u hUv).1 hw] at hr
        simp only [select.Pick.One.injEq] at hr
        rw [← hr]; exact hw
      · rw [(h1 u hUv).2 hw] at hr; exact absurd hr (by simp)
    | a :: b :: t =>
      rw [h2 (by rw [hUv]; simp)] at hr; exact absurd hr (by simp)
  · intro hw
    have hone : U.val = [i] := (collected_one hU i).mpr (winner_open hw)
    exact (h1 i hone).1 hw

/-- A winner is picked, whatever its index is called. -/
theorem verdict_of_winner {p : select.Libc} {F : List select.Facts} {r : select.Pick}
    (h : Verdict p F r) {k : Nat} (hw : Winner p F k) : ∃ u : Usize, u.val = k ∧ r = .One u := by
  obtain ⟨U, hU, _, h1, _⟩ := h
  obtain ⟨u, hu, hone⟩ := collected_nat hU (winner_open hw)
  exact ⟨u, hu, (h1 u hone).1 (by rw [hu]; exact hw)⟩

/-- `SEL-2`, unique or refuse: `Infer` returns `One i` exactly when `i` is a
candidate that beats every other candidate. -/
theorem select_one_iff (names : Slice (alloc.vec.Vec U8)) (p : select.Libc) :
    select.select names (.Infer p) ⦃ r =>
      ∀ i : Usize, r = .One i ↔ Winner p (names.val.map factsOf) i.val ⦄ :=
  WP.spec_mono (select_infer_spec names p) fun _ h i => verdict_one_iff h i

/-- `SEL-3`, soundness: an inferred pick is linux, x64 and not junk. -/
theorem select_sound (names : Slice (alloc.vec.Vec U8)) (p : select.Libc) :
    select.select names (.Infer p) ⦃ r =>
      ∀ i : Usize, r = .One i → ∃ nm, names.val[i.val]? = some nm ∧
        (factsOf nm).linux = true ∧ (factsOf nm).x64 = true ∧ (factsOf nm).junk = false ⦄ := by
  refine WP.spec_mono (select_one_iff names p) ?_
  intro r h i hr
  obtain ⟨hi, hc, -⟩ := (h i).mp hr
  have hi' : i.val < names.val.length := by simpa using hi
  refine ⟨names.val[i.val], List.getElem?_eq_getElem hi', ?_⟩
  simpa [Cand] using hc

/-- `SEL-6`, libc preference: if a candidate states the preferred libc, an
inferred pick states it. -/
theorem select_prefers_libc (names : Slice (alloc.vec.Vec U8)) (p : select.Libc) :
    select.select names (.Infer p) ⦃ r =>
      ∀ i : Usize, r = .One i →
        (∃ other ∈ names.val, Cand (factsOf other) = true ∧ Pref (factsOf other).libc p = true) →
        ∃ nm, names.val[i.val]? = some nm ∧ Pref (factsOf nm).libc p = true ⦄ := by
  refine WP.spec_mono (select_one_iff names p) ?_
  intro r h i hr ⟨other, hmem, hoc, hop⟩
  obtain ⟨hi, hc, hb⟩ := (h i).mp hr
  have hi' : i.val < names.val.length := by simpa using hi
  refine ⟨names.val[i.val], List.getElem?_eq_getElem hi', ?_⟩
  obtain ⟨j, hj, hjeq⟩ := List.getElem_of_mem hmem
  by_cases hji : j = i.val
  · subst hji; rw [hjeq]; exact hop
  · have hbeat := hb j (by simpa using hj) hji (by simpa [hjeq] using hoc)
    have hrank := beatsB_rank hbeat
    simp only [List.getElem_map, hjeq] at hrank
    by_contra hnp
    simp only [Rank, hop, hnp] at hrank
    simp at hrank
    split_ifs at hrank <;> omega

/-- `Winner`, over the other entries rather than the other indexes. -/
theorem winner_iff {p : select.Libc} {F : List select.Facts} {i : Nat} :
    Winner p F i ↔ ∃ a, F[i]? = some a ∧ Cand a = true ∧
      ∀ b ∈ F.eraseIdx i, Cand b = true → BeatsB p a b = true := by
  constructor
  · rintro ⟨h, hc, hb⟩
    refine ⟨F[i], List.getElem?_eq_getElem h, hc, ?_⟩
    intro b hmem hbc
    obtain ⟨j, hj, hne, rfl⟩ := List.mem_eraseIdx_iff_getElem.mp hmem
    exact hb j hj hne hbc
  · rintro ⟨a, ha, hc, hb⟩
    obtain ⟨h, rfl⟩ := List.getElem?_eq_some_iff.mp ha
    refine ⟨h, hc, ?_⟩
    intro j hj hne hjc
    exact hb _ (List.mem_eraseIdx_iff_getElem.mpr ⟨j, hj, hne, rfl⟩) hjc

/-- `Open`, over the other entries rather than the other indexes. -/
theorem open_iff' {p : select.Libc} {F : List select.Facts} {i : Nat} :
    Open p F i = true ↔ ∃ a, F[i]? = some a ∧ Cand a = true ∧
      ∀ b ∈ F.eraseIdx i, Cand b = true → BeatsB p b a = false := by
  rw [open_iff]
  constructor
  · rintro ⟨h, hc, hnb⟩
    refine ⟨F[i], List.getElem?_eq_getElem h, hc, ?_⟩
    intro b hmem hbc
    obtain ⟨j, hj, hne, rfl⟩ := List.mem_eraseIdx_iff_getElem.mp hmem
    by_contra hbe
    exact hnb ⟨j, hj, h, hne, hbc, by simpa using hbe⟩
  · rintro ⟨a, ha, hc, hb⟩
    obtain ⟨h, rfl⟩ := List.getElem?_eq_some_iff.mp ha
    refine ⟨h, hc, ?_⟩
    rintro ⟨j, hj, _, hne, hjc, hbe⟩
    rw [hb _ (List.mem_eraseIdx_iff_getElem.mpr ⟨j, hj, hne, rfl⟩) hjc] at hbe
    exact absurd hbe (by simp)

/-- A winner stays the winner when the names are reordered. -/
theorem winner_perm {p : select.Libc} {N N' : List (alloc.vec.Vec U8)} (hp : N.Perm N') {i : Nat}
    (hw : Winner p (N.map factsOf) i) :
    ∃ i', Winner p (N'.map factsOf) i' ∧ N'[i']? = N[i]? := by
  obtain ⟨a, ha, hc, hb⟩ := winner_iff.mp hw
  rw [List.getElem?_map] at ha
  obtain ⟨nm, hnm, rfl⟩ := Option.map_eq_some_iff.mp ha
  obtain ⟨hi, hnm'⟩ := List.getElem?_eq_some_iff.mp hnm
  have hmem : nm ∈ N' := hp.mem_iff.mp (hnm' ▸ List.getElem_mem hi)
  obtain ⟨i', hi', heq⟩ := List.getElem_of_mem hmem
  refine ⟨i', winner_iff.mpr ⟨factsOf nm, ?_, hc, ?_⟩, ?_⟩
  · rw [List.getElem?_map, List.getElem?_eq_getElem hi', heq]; rfl
  · intro b hbmem hbc
    rw [List.eraseIdx_map, List.mem_map] at hbmem
    obtain ⟨y, hy, rfl⟩ := hbmem
    have h1 : (nm :: N'.eraseIdx i').Perm (nm :: N.eraseIdx i) := by
      have a1 := List.getElem_cons_eraseIdx_perm hi'
      have a2 := List.getElem_cons_eraseIdx_perm hi
      rw [heq] at a1
      rw [hnm'] at a2
      exact a1.trans (hp.symm.trans a2.symm)
    have hy' : y ∈ N.eraseIdx i := h1.cons_inv.mem_iff.mp hy
    apply hb _ _ hbc
    rw [List.eraseIdx_map]
    exact List.mem_map_of_mem hy'
  · rw [hnm, List.getElem?_eq_getElem hi', heq]

/-- `SEL-4`, determinism: the picked name does not depend on the order of
the names. -/
theorem select_perm (names names' : Slice (alloc.vec.Vec U8)) (hp : names.val.Perm names'.val)
    (p : select.Libc) (i : Usize) (h : select.select names (.Infer p) = ok (.One i)) :
    ∃ i' : Usize, select.select names' (.Infer p) = ok (.One i') ∧
      names'.val[i'.val]? = names.val[i.val]? := by
  obtain ⟨r, hr, hv⟩ := spec_exists_ok (select_infer_spec names p)
  rw [hr, Result.ok.injEq] at h
  subst h
  obtain ⟨k, hk, hget⟩ := winner_perm hp ((verdict_one_iff hv i).mp rfl)
  obtain ⟨r', hr', hv'⟩ := spec_exists_ok (select_infer_spec names' p)
  obtain ⟨u, hu, hru⟩ := verdict_of_winner hv' hk
  exact ⟨u, by rw [hr', hru], by rw [hu]; exact hget⟩

/-- `SEL-5`, override precedence: `Named(g)` returns `One i` exactly when
`names[i]` is the only name matching `g`. Neither the libc preference nor
`classify` appears: nothing else is consulted. -/
theorem select_named_iff (names : Slice (alloc.vec.Vec U8)) (g : glob.Glob) :
    select.select names (.Named g) ⦃ r =>
      ∀ i : Usize, r = .One i ↔
        (MatchesAt g names.val i.val = true ∧
          ∀ j, MatchesAt g names.val j = true → j = i.val) ⦄ := by
  unfold select.select
  simp only
  step as ⟨ U, hU ⟩
  step as ⟨ r, h1, h2, h3 ⟩
  rename_i i
  have hlt : ∀ j, MatchesAt g names.val j = true → j < names.val.length := by
    intro j hj
    by_contra hge
    simp [MatchesAt, hge] at hj
  have hone : r = .One i ↔ U.val = [i] := by
    constructor
    · intro hr
      match hUv : U.val with
      | [] => rw [h2 hUv] at hr; exact absurd hr (by simp)
      | [u] =>
        rw [h1 u hUv] at hr
        simp only [select.Pick.One.injEq] at hr
        rw [hr]
      | a :: b :: t => rw [h3 (by rw [hUv]; simp)] at hr; exact absurd hr (by simp)
    · exact h1 i
  rw [hone, collected_one hU i]
  constructor
  · rintro ⟨_, hm, huniq⟩
    exact ⟨hm, fun j hj => huniq j (hlt j hj) hj⟩
  · rintro ⟨hm, huniq⟩
    exact ⟨hlt _ hm, hm, fun j _ hj => huniq j hj⟩

/-- A name that is not a candidate changes no candidate's standing. -/
theorem open_append {p : select.Libc} {F : List select.Facts} {x : select.Facts}
    (hx : Cand x = false) (k : Nat) : Open p (F ++ [x]) k = Open p F k := by
  rw [Bool.eq_iff_iff, open_iff', open_iff']
  by_cases hk : k < F.length
  · rw [List.getElem?_append_left hk, List.eraseIdx_append_of_lt_length hk]
    constructor
    · rintro ⟨a, ha, hc, hb⟩
      exact ⟨a, ha, hc, fun b hmem => hb b (List.mem_append_left _ hmem)⟩
    · rintro ⟨a, ha, hc, hb⟩
      refine ⟨a, ha, hc, ?_⟩
      intro b hmem hbc
      rcases List.mem_append.mp hmem with hmem | hmem
      · exact hb b hmem hbc
      · rw [List.mem_singleton] at hmem
        rw [hmem, hx] at hbc
        exact absurd hbc (by simp)
  · constructor
    · rintro ⟨a, ha, hc, -⟩
      rw [List.getElem?_append_right (by omega)] at ha
      have : a = x := by
        rcases Nat.lt_or_ge (k - F.length) 1 with h | h
        · have : k - F.length = 0 := by omega
          simp [this] at ha
          exact ha.symm
        · simp [List.getElem?_eq_none (show [x].length ≤ k - F.length by simpa using h)] at ha
      rw [this, hx] at hc
      exact absurd hc (by simp)
    · rintro ⟨a, ha, -⟩
      rw [List.getElem?_eq_none (by omega)] at ha
      exact absurd ha (by simp)

theorem winner_append {p : select.Libc} {F : List select.Facts} {x : select.Facts}
    (hx : Cand x = false) {k : Nat} (hk : k < F.length) :
    Winner p (F ++ [x]) k ↔ Winner p F k := by
  rw [winner_iff, winner_iff, List.getElem?_append_left hk, List.eraseIdx_append_of_lt_length hk]
  constructor
  · rintro ⟨a, ha, hc, hb⟩
    exact ⟨a, ha, hc, fun b hmem => hb b (List.mem_append_left _ hmem)⟩
  · rintro ⟨a, ha, hc, hb⟩
    refine ⟨a, ha, hc, ?_⟩
    intro b hmem hbc
    rcases List.mem_append.mp hmem with hmem | hmem
    · exact hb b hmem hbc
    · rw [List.mem_singleton] at hmem
      rw [hmem, hx] at hbc
      exact absurd hbc (by simp)

/-- `SEL-7`, contraction: adding a name that is not a candidate does not
change an inferred result. -/
theorem select_ignores_noncandidate (names names' : Slice (alloc.vec.Vec U8))
    (x : alloc.vec.Vec U8) (hn : names'.val = names.val ++ [x])
    (hx : Cand (factsOf x) = false) (p : select.Libc) :
    select.select names' (.Infer p) = select.select names (.Infer p) := by
  obtain ⟨r, hr, U, hU, h0, h1, h2⟩ := spec_exists_ok (select_infer_spec names p)
  obtain ⟨r', hr', U', hU', h0', h1', h2'⟩ := spec_exists_ok (select_infer_spec names' p)
  rw [hr, hr', Result.ok.injEq]
  rw [hn, List.map_append, List.map_singleton] at hU' h1'
  have hsame : U' = U := by
    apply alloc.vec.Vec.ext
    apply (List.map_inj_right (f := fun u : Usize => u.val)
      (fun a b h => UScalar.eq_of_val_eq h)).mp
    rw [hU, hU', List.length_append, List.length_singleton, List.range_succ, List.filter_append]
    have hlast : Open p (names.val.map factsOf ++ [factsOf x]) (names.val.map factsOf).length
        = false := by
      rw [open_append hx, Bool.eq_false_iff]
      intro ho
      exact absurd (open_iff.mp ho).1 (by omega)
    simp only [List.filter_singleton, hlast, Bool.cond_false, List.append_nil]
    apply List.filter_congr
    intro k _
    exact open_append hx k
  subst hsame
  match hUv : U'.val with
  | [] => rw [h0 hUv, h0' hUv]
  | [u] =>
    have hu : u.val < (names.val.map factsOf).length := by
      have : u.val ∈ U'.val.map (·.val) := by rw [hUv]; simp
      rw [hU, List.mem_filter, List.mem_range] at this
      exact this.1
    by_cases hw : Winner p (names.val.map factsOf) u.val
    · rw [(h1 u hUv).1 hw, (h1' u hUv).1 ((winner_append hx hu).mpr hw)]
    · rw [(h1 u hUv).2 hw, (h1' u hUv).2 (fun h => hw ((winner_append hx hu).mp h))]
  | a :: b :: t =>
    have : 2 ≤ U'.val.length := by rw [hUv]; simp
    rw [h2 this, h2' this]

/-! ## None and Many -/

/-- The other candidates that beat `i`, as a decision on `k`. -/
noncomputable def BeatenBy (p : select.Libc) (F : List select.Facts) (i k : Nat) : Bool :=
  open Classical in
  decide (∃ (hk : k < F.length) (hi : i < F.length), k ≠ i ∧ Cand F[k] = true ∧
    BeatsB p F[k] F[i] = true)

/-- A release with a candidate has an open one: a candidate beaten by fewer
candidates than any other is beaten by none, since what beats a candidate
that beats `i` beats `i` too. -/
theorem exists_open {p : select.Libc} {F : List select.Facts} {i : Nat} (hi : i < F.length)
    (hc : Cand F[i] = true) : ∃ k, Open p F k = true := by
  suffices H : ∀ m, ∀ i (hi : i < F.length), Cand F[i] = true →
      ((Finset.range F.length).filter (fun k => BeatenBy p F i k = true)).card = m →
      ∃ k, Open p F k = true from H _ i hi hc rfl
  intro m
  induction m using Nat.strong_induction_on with
  | _ m ih =>
    intro i hi hc hm
    by_cases hb : Beaten p F i
    · obtain ⟨j, hj, _, hne, hjc, hji⟩ := hb
      have hsub : (Finset.range F.length).filter (fun k => BeatenBy p F j k = true) ⊆
          (Finset.range F.length).filter (fun k => BeatenBy p F i k = true) := by
        intro k hk
        rw [Finset.mem_filter] at hk ⊢
        obtain ⟨hkr, hkb'⟩ := hk
        unfold BeatenBy at hkb' ⊢
        rw [decide_eq_true_eq] at hkb' ⊢
        obtain ⟨hk', hj', hkj, hkc, hkb⟩ := hkb'
        refine ⟨hkr, hk', hi, ?_, hkc, beatsB_trans p hkb hji⟩
        intro hki
        subst hki
        have := beatsB_asymm p _ _ hji
        simp_all
      have hjin : j ∈ (Finset.range F.length).filter (fun k => BeatenBy p F i k = true) := by
        rw [Finset.mem_filter, Finset.mem_range]
        refine ⟨hj, ?_⟩
        unfold BeatenBy
        rw [decide_eq_true_eq]
        exact ⟨hj, hi, hne, hjc, hji⟩
      have hjout : j ∉ (Finset.range F.length).filter (fun k => BeatenBy p F j k = true) := by
        intro h
        rw [Finset.mem_filter] at h
        have h2 := h.2
        unfold BeatenBy at h2
        rw [decide_eq_true_eq] at h2
        obtain ⟨_, _, hjj, -⟩ := h2
        exact hjj rfl
      have hlt := Finset.card_lt_card ((Finset.ssubset_iff_of_subset hsub).mpr ⟨j, hjin, hjout⟩)
      exact ih _ (by rw [← hm]; exact hlt) j hj hjc rfl
    · exact ⟨i, open_iff.mpr ⟨hi, hc, hb⟩⟩

/-- `SEL-13`, first half: `Infer` returns `None` exactly when no name is a
candidate. -/
theorem select_none_iff_no_candidate (names : Slice (alloc.vec.Vec U8)) (p : select.Libc) :
    select.select names (.Infer p) ⦃ r =>
      r = .None ↔ ∀ nm ∈ names.val, Cand (factsOf nm) = false ⦄ := by
  refine WP.spec_mono (select_infer_spec names p) ?_
  rintro r ⟨U, hU, h0, h1, h2⟩
  have hnone : r = .None ↔ U.val = [] := by
    constructor
    · intro hr
      match hUv : U.val with
      | [] => rfl
      | [u] =>
        by_cases hw : Winner p (names.val.map factsOf) u.val
        · rw [(h1 u hUv).1 hw] at hr
          exact absurd hr (by simp)
        · rw [(h1 u hUv).2 hw] at hr
          exact absurd hr (by simp)
      | a :: b :: t =>
        rw [h2 (by rw [hUv]; simp)] at hr
        exact absurd hr (by simp)
    · exact h0
  have hempty : U.val = [] ↔ ∀ k, Open p (names.val.map factsOf) k = false := by
    rw [← List.map_eq_nil_iff (f := fun u : Usize => u.val), hU, List.filter_eq_nil_iff]
    constructor
    · intro h k
      by_cases hk : k < (names.val.map factsOf).length
      · simpa using h k (List.mem_range.mpr hk)
      · rw [Bool.eq_false_iff]
        intro ho
        exact hk (open_iff.mp ho).1
    · intro h k _
      simp [h k]
  rw [hnone, hempty]
  constructor
  · intro h nm hmem
    rw [Bool.eq_false_iff]
    intro hc
    obtain ⟨i, hi, hie⟩ := List.getElem_of_mem hmem
    obtain ⟨k, hk⟩ := exists_open (p := p) (F := names.val.map factsOf) (i := i)
      (by simpa using hi) (by simpa [hie] using hc)
    rw [h k] at hk
    exact absurd hk (by simp)
  · intro h k
    rw [Bool.eq_false_iff]
    intro ho
    obtain ⟨hk, hc, -⟩ := open_iff.mp ho
    have hk' : k < names.val.length := by simpa using hk
    have := h names.val[k] (List.getElem_mem hk')
    simp only [List.getElem_map] at hc
    rw [this] at hc
    exact absurd hc (by simp)

/-- `SEL-13`, second half: `Many` is never empty, under either request. -/
theorem select_many_nonempty (names : Slice (alloc.vec.Vec U8)) (req : select.Request) :
    select.select names req ⦃ r => ∀ U : alloc.vec.Vec Usize, r = .Many U → U.val ≠ [] ⦄ := by
  cases req with
  | Infer p =>
    refine WP.spec_mono (select_infer_spec names p) ?_
    rintro r ⟨U, hU, h0, h1, h2⟩ V hV
    match hUv : U.val with
    | [] =>
      rw [h0 hUv] at hV
      exact absurd hV (by simp)
    | [u] =>
      by_cases hw : Winner p (names.val.map factsOf) u.val
      · rw [(h1 u hUv).1 hw] at hV
        exact absurd hV (by simp)
      · rw [(h1 u hUv).2 hw, select.Pick.Many.injEq] at hV
        subst hV
        simp [hUv]
    | a :: b :: t =>
      rw [h2 (by rw [hUv]; simp), select.Pick.Many.injEq] at hV
      subst hV
      simp [hUv]
  | Named g =>
    unfold select.select
    simp only
    step as ⟨ U, hU ⟩
    step as ⟨ r, h1, h2, h3 ⟩
    rename_i V hV
    intro hnil
    match hUv : U.val with
    | [] =>
      rw [h2 hUv] at hV
      exact absurd hV (by simp)
    | [u] =>
      rw [h1 u hUv] at hV
      exact absurd hV (by simp)
    | a :: b :: t =>
      rw [h3 (by rw [hUv]; simp), select.Pick.Many.injEq] at hV
      subst hV
      simp [hUv] at hnil

end Gripsack.Kernel.Select
