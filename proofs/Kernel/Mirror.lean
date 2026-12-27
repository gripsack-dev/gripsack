import Extracted.GripsackKernel.Ids
import Extracted.GripsackKernel.Mirror
import Kernel.Ids
import Kernel.Block

/-!
# Download mirrors (docs/spec/store.md)

Theorems over the Aeneas translation of `gripsack_kernel::mirror`.

* `choose_longest` (`MIR-1`): the chosen rule's `from` starts the URL and no
  rule that starts it has a longer `from`; no rule is chosen exactly when none
  starts it. `choose_order_free`: listed in another order, the rules give the
  same rule.
* `rewrite_identity`, `rewrite_keeps_rest` (`MIR-2`): the URL itself when no
  rule starts it, otherwise the chosen `to` and then the URL after the chosen
  `from`.
* `route_keeps_digest` (`MIR-3`): the digest of the `Fetch` is the argument.
* `bearer_only_under_prefix` (`NET-1`): the token `bearer` names is one whose
  prefix, not empty, starts the URL, the longest of those that do; it names
  none exactly when no such prefix starts it.
* `sent_never_gains`: `sent` gives no token or the one the caller named, and
  that one only for a URL `bearer` gives it to.
-/

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Kernel.Mirror

/-- Rule `r` starts `url`. -/
def Starts (url : List U8) (r : mirror.Rule) : Prop := r.from.val <+: url

/-- `o` is the choice among the first `n` rules: a rule that starts `url`
with the longest `from` of those that do, or none when none does. -/
def Chosen (rules : List mirror.Rule) (url : List U8) (n : Nat) (o : Option Usize) : Prop :=
  match o with
  | none => ∀ j q, j < n → rules[j]? = some q → ¬ Starts url q
  | some k => k.val < n ∧ ∃ r, rules[k.val]? = some r ∧ Starts url r ∧
      ∀ j q, j < n → rules[j]? = some q → Starts url q → q.from.val.length ≤ r.from.val.length

/-! ## `starts` -/

theorem starts_loop_spec (url pre : Slice U8) (i : Usize)
    (hlen : pre.val.length ≤ url.val.length) (hi : i.val ≤ pre.val.length)
    (hsame : ∀ j, j < i.val → url.val[j]? = pre.val[j]?) :
    mirror.starts_loop url pre i ⦃ r => r ↔ pre.val <+: url.val ⦄ := by
  unfold mirror.starts_loop
  apply loop.spec_decr_nat (fun i : Usize => pre.val.length - i.val)
    (fun i : Usize => i.val ≤ pre.val.length ∧ ∀ j, j < i.val → url.val[j]? = pre.val[j]?)
  · intro i ⟨hi, hsame⟩
    unfold mirror.starts_loop.body
    try dsimp only
    split_ifs with hlt
    · have hlt' : i.val < pre.val.length := by scalar_tac
      step as ⟨ x, hx ⟩
      step as ⟨ y, hy ⟩
      split_ifs with hne
      · simp only [WP.spec_ok, Bool.false_eq_true, false_iff]
        intro hpre
        rw [bne_iff_ne] at hne
        apply hne
        rw [hx, hy]
        exact (List.IsPrefix.getElem hpre hlt').symm
      · rw [bne_iff_ne, not_not] at hne
        apply WP.spec_bind (Usize.add_spec (by scalar_tac))
        intro i' hi'
        simp only [WP.spec_ok]
        and_intros
        all_goals try scalar_tac
        intro j hj
        by_cases hji : j < i.val
        · exact hsame j hji
        · have : j = i.val := by scalar_tac
          subst this
          rw [List.getElem?_eq_getElem (by scalar_tac), List.getElem?_eq_getElem (by scalar_tac),
            ← hx, ← hy, hne]
    · simp only [WP.spec_ok, true_iff]
      have h : i.val = pre.val.length := by scalar_tac
      rw [List.prefix_iff_eq_take]
      apply List.ext_getElem?
      intro j
      by_cases hj : j < pre.val.length
      · rw [List.getElem?_take_of_lt hj]
        exact (hsame j (by omega)).symm
      · rw [List.getElem?_eq_none (by omega), List.getElem?_eq_none (by simp; omega)]
  · exact ⟨hi, hsame⟩

/-- `starts` says whether the prefix starts the URL. -/
theorem starts_spec (url pre : Slice U8) :
    mirror.starts url pre ⦃ r => r ↔ pre.val <+: url.val ⦄ := by
  unfold mirror.starts
  dsimp only
  split_ifs with hshort
  · simp only [WP.spec_ok, Bool.false_eq_true, false_iff]
    intro hpre
    have := hpre.length_le
    scalar_tac
  · apply starts_loop_spec
    · scalar_tac
    · simp
    · intro j hj; simp at hj

/-! ## `choose` -/

/-- One more rule keeps `Chosen`. -/
theorem prefer_spec (rules : Slice mirror.Rule) (url : Slice U8) (chosen : Option Usize)
    (i : Usize) (hi : i.val < rules.val.length) (h : Chosen rules.val url.val i.val chosen) :
    mirror.prefer rules url chosen i ⦃ r => Chosen rules.val url.val (i.val + 1) r ⦄ := by
  unfold mirror.prefer
  step as ⟨ c, hc ⟩
  have hci : rules.val[i.val]? = some c := by rw [List.getElem?_eq_getElem hi, hc]
  apply WP.spec_bind (starts_spec url (alloc.vec.Vec.deref c.from))
  intro b hb
  simp only [alloc.vec.Vec.deref, Slice.from_val] at hb
  -- the rules before `i`, then rule `i`
  have upto : ∀ {j : Nat} {q : mirror.Rule}, j < i.val + 1 → rules.val[j]? = some q →
      j < i.val ∨ q = c := by
    intro j q hj hq
    by_cases hji : j < i.val
    · exact Or.inl hji
    · have : j = i.val := by omega
      subst this
      rw [hci] at hq
      exact Or.inr (Option.some.inj hq).symm
  split_ifs with hstarts
  · have hcs : Starts url.val c := hb.mp hstarts
    cases chosen with
    | none =>
      simp only [WP.spec_ok]
      refine ⟨by omega, c, hci, hcs, ?_⟩
      intro j q hj hq hqs
      rcases upto hj hq with hlt | rfl
      · exact absurd hqs (h j q hlt hq)
      · exact le_refl _
    | some held =>
      obtain ⟨hheld, r, hr, hrs, hmax⟩ := h
      have hheld' : held.val < rules.val.length := by omega
      step as ⟨ r1, hr1 ⟩
      have : r1 = r := by
        rw [List.getElem?_eq_getElem hheld'] at hr
        rw [hr1]
        exact Option.some.inj hr
      subst this
      split_ifs with hlonger
      · simp only [WP.spec_ok]
        refine ⟨by omega, c, hci, hcs, ?_⟩
        intro j q hj hq hqs
        rcases upto hj hq with hlt | rfl
        · have := hmax j q hlt hq hqs
          scalar_tac
        · exact le_refl _
      · simp only [WP.spec_ok]
        refine ⟨by omega, r1, hr, hrs, ?_⟩
        intro j q hj hq hqs
        rcases upto hj hq with hlt | rfl
        · exact hmax j q hlt hq hqs
        · scalar_tac
  · have hcs : ¬ Starts url.val c := fun hs => hstarts (hb.mpr hs)
    simp only [WP.spec_ok]
    cases chosen with
    | none =>
      intro j q hj hq
      rcases upto hj hq with hlt | rfl
      · exact h j q hlt hq
      · exact hcs
    | some held =>
      obtain ⟨hheld, r, hr, hrs, hmax⟩ := h
      refine ⟨by omega, r, hr, hrs, ?_⟩
      intro j q hj hq hqs
      rcases upto hj hq with hlt | rfl
      · exact hmax j q hlt hq hqs
      · exact absurd hqs hcs

theorem choose_loop_spec (rules : Slice mirror.Rule) (url : Slice U8) (chosen : Option Usize)
    (i : Usize) (hi : i.val ≤ rules.val.length) (h : Chosen rules.val url.val i.val chosen) :
    mirror.choose_loop rules url chosen i ⦃ r =>
      Chosen rules.val url.val rules.val.length r ⦄ := by
  unfold mirror.choose_loop
  apply loop.spec_decr_nat
    (fun s : Option Usize × Usize => rules.val.length - s.2.val)
    (fun s => s.2.val ≤ rules.val.length ∧ Chosen rules.val url.val s.2.val s.1)
  · rintro ⟨chosen, i⟩ ⟨hi, h⟩
    dsimp only at hi h
    unfold mirror.choose_loop.body
    try dsimp only
    split_ifs with hlt
    · have hlt' : i.val < rules.val.length := by scalar_tac
      apply WP.spec_bind (prefer_spec rules url chosen i hlt' h)
      intro chosen' h'
      apply WP.spec_bind (Usize.add_spec (by scalar_tac))
      intro i' hi'
      have hi'' : i'.val = i.val + 1 := by scalar_tac
      simp only [WP.spec_ok]
      exact ⟨⟨by scalar_tac, hi'' ▸ h'⟩, by scalar_tac⟩
    · simp only [WP.spec_ok]
      have : i.val = rules.val.length := by scalar_tac
      exact this ▸ h
  · exact ⟨hi, h⟩

/-- `MIR-1`: `choose` returns a rule whose `from` starts the URL, and no rule
that starts it has a longer `from`; it returns none only when no rule starts
it. -/
theorem choose_longest (rules : Slice mirror.Rule) (url : Slice U8) :
    mirror.choose rules url ⦃ o =>
      match o with
      | none => ∀ q ∈ rules.val, ¬ q.from.val <+: url.val
      | some k => ∃ r, rules.val[k.val]? = some r ∧ r.from.val <+: url.val ∧
          ∀ q ∈ rules.val, q.from.val <+: url.val → q.from.val.length ≤ r.from.val.length ⦄ := by
  unfold mirror.choose
  apply WP.spec_mono (choose_loop_spec rules url none 0#usize (by simp) (by simp [Chosen]))
  intro o ho
  cases o with
  | none =>
    intro q hq
    obtain ⟨j, hj, hjq⟩ := List.getElem_of_mem hq
    exact ho j q hj (by rw [List.getElem?_eq_getElem hj, hjq])
  | some k =>
    obtain ⟨_, r, hr, hrs, hmax⟩ := ho
    refine ⟨r, hr, hrs, ?_⟩
    intro q hq hqs
    obtain ⟨j, hj, hjq⟩ := List.getElem_of_mem hq
    exact hmax j q hj (by rw [List.getElem?_eq_getElem hj, hjq]) hqs

/-- The rule `choose` names, when it names one. -/
def chosenRule (rules : Slice mirror.Rule) (o : Option Usize) : Option mirror.Rule :=
  o.bind (fun k => rules.val[k.val]?)

/-- `MIR-1`, the order: the same rules listed in another order give the same
rule. `from` is unique among the rules, as the layer fold leaves them. -/
theorem choose_order_free (rules rules' : Slice mirror.Rule) (url : Slice U8)
    (hperm : rules.val.Perm rules'.val)
    (hunique : ∀ a ∈ rules.val, ∀ b ∈ rules.val, a.from = b.from → a = b) :
    ∃ o o', mirror.choose rules url = ok o ∧ mirror.choose rules' url = ok o' ∧
      chosenRule rules o = chosenRule rules' o' := by
  obtain ⟨o, ho, h⟩ := spec_exists_ok (choose_longest rules url)
  obtain ⟨o', ho', h'⟩ := spec_exists_ok (choose_longest rules' url)
  refine ⟨o, o', ho, ho', ?_⟩
  cases o with
  | none =>
    cases o' with
    | none => rfl
    | some k' =>
      obtain ⟨r', hr', hrs', _⟩ := h'
      exact absurd hrs' (h r' (hperm.mem_iff.mpr (List.mem_of_getElem? hr')))
  | some k =>
    obtain ⟨r, hr, hrs, hmax⟩ := h
    have hin : r ∈ rules.val := List.mem_of_getElem? hr
    cases o' with
    | none => exact absurd hrs (h' r (hperm.mem_iff.mp hin))
    | some k' =>
      obtain ⟨r', hr', hrs', hmax'⟩ := h'
      have hin' : r' ∈ rules.val := hperm.mem_iff.mpr (List.mem_of_getElem? hr')
      have hlen : r.from.val.length = r'.from.val.length :=
        le_antisymm (hmax' r (hperm.mem_iff.mp hin) hrs) (hmax r' hin' hrs')
      have hfrom : r.from = r'.from := by
        apply alloc.vec.Vec.ext
        rw [List.prefix_iff_eq_take.mp hrs, List.prefix_iff_eq_take.mp hrs', hlen]
      simp only [chosenRule, Option.bind_some, hr, hr']
      rw [hunique r hin r' hin' hfrom]

/-! ## `rewrite` and `route` -/

/-- `MIR-2`, no match: `rewrite` returns the URL unchanged. -/
theorem rewrite_identity (rules : Slice mirror.Rule) (url : Slice U8)
    (hnone : ∀ q ∈ rules.val, ¬ q.from.val <+: url.val) :
    mirror.rewrite rules url ⦃ out => out.val = url.val ⦄ := by
  unfold mirror.rewrite
  apply WP.spec_bind (choose_longest rules url)
  intro o ho
  cases o with
  | none =>
    apply WP.spec_mono (Block.extend_spec _ url (by simp))
    intro out hout
    simpa using hout
  | some k =>
    obtain ⟨r, hr, hrs, _⟩ := ho
    exact absurd hrs (hnone r (List.mem_of_getElem? hr))

/-- `MIR-2`, a match: `rewrite` returns the chosen rule's `to`, then the URL
after the chosen `from`, byte for byte. The lengths are those a vector can
hold. -/
theorem rewrite_keeps_rest (rules : Slice mirror.Rule) (url : Slice U8)
    (q : mirror.Rule) (hq : q ∈ rules.val) (hqs : q.from.val <+: url.val)
    (hfits : ∀ r ∈ rules.val, r.to.val.length + url.val.length ≤ Usize.max) :
    mirror.rewrite rules url ⦃ out =>
      ∃ k r, mirror.choose rules url = ok (some k) ∧ rules.val[k.val]? = some r ∧
        out.val = r.to.val ++ url.val.drop r.from.val.length ⦄ := by
  obtain ⟨o, ho, h⟩ := spec_exists_ok (choose_longest rules url)
  unfold mirror.rewrite
  rw [ho]
  cases o with
  | none => exact absurd hqs (h q hq)
  | some k =>
    obtain ⟨r, hr, hrs, _⟩ := h
    have hk : k.val < rules.val.length := by
      by_contra hge
      rw [List.getElem?_eq_none (by omega)] at hr
      exact absurd hr (by simp)
    have hfit := hfits r (List.mem_of_getElem? hr)
    step as ⟨ r1, hr1 ⟩
    have : r1 = r := by
      rw [List.getElem?_eq_getElem hk] at hr
      rw [hr1]
      exact Option.some.inj hr
    subst this
    apply WP.spec_bind (Block.extend_spec _ (alloc.vec.Vec.deref r1.to) (by
      simp [alloc.vec.Vec.deref]))
    intro out hout
    simp only [alloc.vec.Vec.deref, Slice.from_val, alloc.vec.Vec.new,
      alloc.vec.Vec.from_val, List.nil_append] at hout
    have hle := hrs.length_le
    step as ⟨ s1, hs1 ⟩
    apply WP.spec_mono (Block.extend_spec out s1 (by scalar_tac))
    intro out' hout'
    refine ⟨k, r1, rfl, hr, ?_⟩
    rw [hout', hout, hs1]
    rfl

/-- `MIR-3`: the digest a download is checked against is the one given for
the upstream URL, whatever the rules are; the URL is the rewritten one. -/
theorem route_keeps_digest (rules : Slice mirror.Rule) (url : Slice U8) (sha256 : ids.Digest)
    (f : mirror.Fetch) (h : mirror.route rules url sha256 = ok f) :
    f.sha256 = sha256 ∧ mirror.rewrite rules url = ok f.url := by
  unfold mirror.route at h
  cases hv : mirror.rewrite rules url with
  | ret v =>
    rw [hv] at h
    simp at h
    rw [← h]
    exact ⟨rfl, rfl⟩
  | vis e k =>
    rw [hv] at h
    exact absurd h (by simp)
  | div =>
    rw [hv] at h
    exact absurd h (by simp)

/-! ## `bearer` and `sent` -/

/-- Token prefix `p` holds for `url`: it is not empty and starts it. -/
def Holds (url : List U8) (p : alloc.vec.Vec U8) : Prop := p.val ≠ [] ∧ p.val <+: url

/-- `o` is the token among the first `n`: one that holds for `url` with the
longest prefix of those that do, or none when none does. -/
def Held (holders : List (alloc.vec.Vec U8)) (url : List U8) (n : Nat) (o : Option Usize) :
    Prop :=
  match o with
  | none => ∀ j q, j < n → holders[j]? = some q → ¬ Holds url q
  | some k => k.val < n ∧ ∃ p, holders[k.val]? = some p ∧ Holds url p ∧
      ∀ j q, j < n → holders[j]? = some q → Holds url q → q.val.length ≤ p.val.length

/-- One more token keeps `Held`. -/
theorem hold_spec (holders : Slice (alloc.vec.Vec U8)) (url : Slice U8) (chosen : Option Usize)
    (i : Usize) (hi : i.val < holders.val.length) (h : Held holders.val url.val i.val chosen) :
    mirror.hold holders url chosen i ⦃ r => Held holders.val url.val (i.val + 1) r ⦄ := by
  unfold mirror.hold
  step as ⟨ c, hc ⟩
  have hci : holders.val[i.val]? = some c := by rw [List.getElem?_eq_getElem hi, hc]
  have upto : ∀ {j : Nat} {q : alloc.vec.Vec U8}, j < i.val + 1 → holders.val[j]? = some q →
      j < i.val ∨ q = c := by
    intro j q hj hq
    by_cases hji : j < i.val
    · exact Or.inl hji
    · have : j = i.val := by omega
      subst this
      rw [hci] at hq
      exact Or.inr (Option.some.inj hq).symm
  -- a candidate that does not hold changes nothing
  have skip : ¬ Holds url.val c → Held holders.val url.val (i.val + 1) chosen := by
    intro hcs
    cases chosen with
    | none =>
      intro j q hj hq
      rcases upto hj hq with hlt | rfl
      · exact h j q hlt hq
      · exact hcs
    | some held =>
      obtain ⟨hheld, r, hr, hrs, hmax⟩ := h
      refine ⟨by omega, r, hr, hrs, ?_⟩
      intro j q hj hq hqs
      rcases upto hj hq with hlt | rfl
      · exact hmax j q hlt hq hqs
      · exact absurd hqs hcs
  step as ⟨ b, hb' ⟩
  have hb : b = true ↔ c.val = [] := by rw [hb']; simp
  split_ifs with hempty
  · simp only [WP.spec_ok]
    apply skip
    rintro ⟨hne, _⟩
    exact hne (hb.mp hempty)
  · apply WP.spec_bind (starts_spec url (alloc.vec.Vec.deref c))
    intro b1 hb1
    simp only [alloc.vec.Vec.deref, Slice.from_val] at hb1
    split_ifs with hstarts
    · have hcs : Holds url.val c := by
        exact ⟨fun hnil => hempty (hb.mpr hnil), hb1.mp hstarts⟩
      cases chosen with
      | none =>
        simp only [WP.spec_ok]
        refine ⟨by omega, c, hci, hcs, ?_⟩
        intro j q hj hq hqs
        rcases upto hj hq with hlt | rfl
        · exact absurd hqs (h j q hlt hq)
        · exact le_refl _
      | some held =>
        obtain ⟨hheld, r, hr, hrs, hmax⟩ := h
        have hheld' : held.val < holders.val.length := by omega
        step as ⟨ r1, hr1 ⟩
        have : r1 = r := by
          rw [List.getElem?_eq_getElem hheld'] at hr
          rw [hr1]
          exact Option.some.inj hr
        subst this
        split_ifs with hlonger
        · simp only [WP.spec_ok]
          refine ⟨by omega, c, hci, hcs, ?_⟩
          intro j q hj hq hqs
          rcases upto hj hq with hlt | rfl
          · have := hmax j q hlt hq hqs
            scalar_tac
          · exact le_refl _
        · simp only [WP.spec_ok]
          refine ⟨by omega, r1, hr, hrs, ?_⟩
          intro j q hj hq hqs
          rcases upto hj hq with hlt | rfl
          · exact hmax j q hlt hq hqs
          · scalar_tac
    · simp only [WP.spec_ok]
      exact skip (fun hs => hstarts (hb1.mpr hs.2))

theorem bearer_loop_spec (holders : Slice (alloc.vec.Vec U8)) (url : Slice U8)
    (chosen : Option Usize) (i : Usize) (hi : i.val ≤ holders.val.length)
    (h : Held holders.val url.val i.val chosen) :
    mirror.bearer_loop holders url chosen i ⦃ r =>
      Held holders.val url.val holders.val.length r ⦄ := by
  unfold mirror.bearer_loop
  apply loop.spec_decr_nat
    (fun s : Option Usize × Usize => holders.val.length - s.2.val)
    (fun s => s.2.val ≤ holders.val.length ∧ Held holders.val url.val s.2.val s.1)
  · rintro ⟨chosen, i⟩ ⟨hi, h⟩
    dsimp only at hi h
    unfold mirror.bearer_loop.body
    try dsimp only
    split_ifs with hlt
    · have hlt' : i.val < holders.val.length := by scalar_tac
      apply WP.spec_bind (hold_spec holders url chosen i hlt' h)
      intro chosen' h'
      apply WP.spec_bind (Usize.add_spec (by scalar_tac))
      intro i' hi'
      have hi'' : i'.val = i.val + 1 := by scalar_tac
      simp only [WP.spec_ok]
      exact ⟨⟨by scalar_tac, hi'' ▸ h'⟩, by scalar_tac⟩
    · simp only [WP.spec_ok]
      have : i.val = holders.val.length := by scalar_tac
      exact this ▸ h
  · exact ⟨hi, h⟩

/-- `NET-1`: `bearer` returns a token's index only when that token's prefix,
which is not empty, starts the URL, and then no token that starts it has a
longer prefix; it returns none when no token's prefix starts it. -/
theorem bearer_only_under_prefix (holders : Slice (alloc.vec.Vec U8)) (url : Slice U8) :
    mirror.bearer holders url ⦃ o =>
      match o with
      | none => ∀ q ∈ holders.val, q.val ≠ [] → ¬ q.val <+: url.val
      | some k => ∃ p, holders.val[k.val]? = some p ∧ p.val ≠ [] ∧ p.val <+: url.val ∧
          ∀ q ∈ holders.val, q.val ≠ [] → q.val <+: url.val → q.val.length ≤ p.val.length ⦄ := by
  unfold mirror.bearer
  apply WP.spec_mono (bearer_loop_spec holders url none 0#usize (by simp) (by simp [Held]))
  intro o ho
  cases o with
  | none =>
    intro q hq hne hqs
    obtain ⟨j, hj, hjq⟩ := List.getElem_of_mem hq
    exact ho j q hj (by rw [List.getElem?_eq_getElem hj, hjq]) ⟨hne, hqs⟩
  | some k =>
    obtain ⟨_, p, hp, ⟨hne, hps⟩, hmax⟩ := ho
    refine ⟨p, hp, hne, hps, ?_⟩
    intro q hq hqne hqs
    obtain ⟨j, hj, hjq⟩ := List.getElem_of_mem hq
    exact hmax j q hj (by rw [List.getElem?_eq_getElem hj, hjq]) ⟨hqne, hqs⟩

/-- A redirect can lose a token and never gain one: `sent` gives none, or the
token the caller named, and that only for a URL `bearer` gives it to. -/
theorem sent_never_gains (holders : Slice (alloc.vec.Vec U8)) (url : Slice U8)
    (token : Option Usize) :
    mirror.sent holders url token ⦃ r =>
      r = none ∨ (r = token ∧ mirror.bearer holders url = ok token) ⦄ := by
  obtain ⟨o, ho, _⟩ := spec_exists_ok (bearer_only_under_prefix holders url)
  unfold mirror.sent
  cases token with
  | none => simp
  | some index =>
    rw [ho]
    cases o with
    | none => simp
    | some found =>
      by_cases hsame : found = index <;> simp [hsame]

end Gripsack.Kernel.Mirror
