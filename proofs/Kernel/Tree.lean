import Extracted.GripsackKernel.Tree
import Extracted.GripsackKernel.Tree.Types
import Kernel.Retention
import Kernel.Scan

/-!
# The tree rule (docs/spec/select.md)

Theorems over the Aeneas translation of `gripsack_kernel::tree`:

- `strip` is 1 exactly when every entry lies under one top-level directory
  and one of them lies below it (`strip_iff`, `TREE-1`);
- every command is a program or a script, so a library is never a command
  (`commands_executable`, `TREE-2`);
- the commands are exactly the executables of the first tier that has any,
  and which entries those are is decided entry by entry, so it does not
  depend on their order (`commands_one_tier`, `commands_perm`, `TREE-3`).
-/

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Kernel.Tree

attribute [local step] same_bytes_spec

/-! ## The archive root -/

/-- Every entry lies under one top-level directory, and one lies below it. -/
def Rooted (es : List tree.Entry) : Prop :=
  (∃ top : alloc.vec.Vec U8, ∀ e ∈ es, e.path.val[0]? = some top) ∧
    ∃ e ∈ es, 2 ≤ e.path.val.length

theorem rooted_spec (entries : Slice tree.Entry) (top : alloc.vec.Vec U8) :
    tree.rooted entries (alloc.vec.Vec.deref top) ⦃ r => r = true ↔
      (∀ e ∈ entries.val, e.path.val[0]? = some top) ∧
        ∃ e ∈ entries.val, 2 ≤ e.path.val.length ⦄ := by
  unfold tree.rooted tree.rooted_loop
  apply loop.spec_decr_nat (fun s : Bool × Usize => entries.val.length - s.2.val)
    (fun s : Bool × Usize => s.2.val ≤ entries.val.length ∧
      (∀ j (hj : j < entries.val.length), j < s.2.val →
        entries.val[j].path.val[0]? = some top) ∧
      (s.1 = true ↔ ∃ j, ∃ hj : j < entries.val.length, j < s.2.val ∧
        2 ≤ entries.val[j].path.val.length))
  · rintro ⟨below, i⟩ ⟨hi, hunder, hbelow⟩
    dsimp only at hi hunder hbelow
    unfold tree.rooted_loop.body
    dsimp only
    by_cases hlt : i < entries.len
    · simp only [hlt, ↓reduceIte]
      have hlt' : i.val < entries.val.length := by scalar_tac
      step as ⟨ e, he ⟩
      have hstop : ¬ e.path.val[0]? = some top →
          ¬ ((∀ e ∈ entries.val, e.path.val[0]? = some top) ∧
            ∃ e ∈ entries.val, 2 ≤ e.path.val.length) := by
        intro hne ⟨hall, _⟩
        exact hne (hall e (by rw [he]; exact List.getElem_mem _))
      by_cases hemp : e.path.val.length = 0
      · simp only [alloc.vec.Vec.is_empty, hemp, decide_true, Std.bind_ok, ↓reduceIte]
        refine (WP.spec_ok _).mpr ?_
        simp only [Bool.false_eq_true, false_iff]
        apply hstop
        rw [List.getElem?_eq_none (by omega)]
        exact fun h => absurd h (by simp)
      · simp only [alloc.vec.Vec.is_empty, hemp, decide_false, Std.bind_ok, Bool.false_eq_true,
          ↓reduceIte]
        step as ⟨ v, hv ⟩
        step as ⟨ same, hsame ⟩
        have hiff : same = true ↔ e.path.val[0]? = some top := by
          rw [hsame, List.getElem?_eq_getElem (by omega)]
          simp only [Option.some.injEq, alloc.vec.Vec.eq_iff, deref_val]
          rw [hv]
        by_cases hs : same = true
        · simp only [hs, ↓reduceIte]
          have hcont : ∀ below1 : Bool,
              (below1 = true ↔ (below = true ∨ 2 ≤ e.path.val.length)) →
              ∀ i1 : Usize, i1.val = i.val + 1 →
              i1.val ≤ entries.val.length ∧
              (∀ j (hj : j < entries.val.length), j < i1.val →
                entries.val[j].path.val[0]? = some top) ∧
              (below1 = true ↔ ∃ j, ∃ hj : j < entries.val.length, j < i1.val ∧
                2 ≤ entries.val[j].path.val.length) := by
            intro below1 hb1 i1 hi1
            refine ⟨by omega, ?_, ?_⟩
            · intro j hj hji
              by_cases hlt'' : j < i.val
              · exact hunder j hj hlt''
              · have : j = i.val := by omega
                subst this
                rw [← he]
                exact hiff.mp hs
            · rw [hb1, hbelow]
              constructor
              · rintro (⟨j, hj, hji, h2⟩ | h2)
                · exact ⟨j, hj, by omega, h2⟩
                · exact ⟨i.val, hlt', by omega, by rw [← he]; exact h2⟩
              · rintro ⟨j, hj, hji, h2⟩
                by_cases hlt'' : j < i.val
                · exact Or.inl ⟨j, hj, hlt'', h2⟩
                · have : j = i.val := by omega
                  subst this
                  rw [← he] at h2
                  exact Or.inr h2
          by_cases hdeep : e.path.len > 1#usize
          · have hdeep' : 2 ≤ e.path.val.length := by scalar_tac
            simp only [hdeep, ↓reduceIte, Std.bind_ok]
            step as ⟨ i1, hi1 ⟩
            obtain ⟨c1, c2, c3⟩ := hcont true (by simp [hdeep']) i1 hi1
            exact ⟨c1, c2, by simpa using c3, by scalar_tac⟩
          · have hdeep' : ¬ 2 ≤ e.path.val.length := by scalar_tac
            simp only [hdeep, ↓reduceIte, Std.bind_ok]
            step as ⟨ i1, hi1 ⟩
            obtain ⟨c1, c2, c3⟩ := hcont below (by simp [hdeep']) i1 hi1
            exact ⟨c1, c2, c3, by scalar_tac⟩
        · simp only [hs, Bool.false_eq_true, ↓reduceIte]
          refine (WP.spec_ok _).mpr ?_
          simp only [Bool.false_eq_true, false_iff]
          exact hstop (fun h => hs (hiff.mpr h))
    · simp only [hlt, ↓reduceIte]
      refine (WP.spec_ok _).mpr ?_
      have hlen : i.val = entries.val.length := by scalar_tac
      dsimp only
      rw [hbelow]
      constructor
      · rintro ⟨j, hj, _, h2⟩
        refine ⟨?_, entries.val[j], List.getElem_mem _, h2⟩
        intro e hmem
        obtain ⟨k, hk, rfl⟩ := List.getElem_of_mem hmem
        exact hunder k hk (by omega)
      · rintro ⟨_, e, hmem, h2⟩
        obtain ⟨k, hk, rfl⟩ := List.getElem_of_mem hmem
        exact ⟨k, hk, by omega, h2⟩
  · simp

/-- `TREE-1`: `strip` is 1 exactly when all entries share one first component
and one of them lies below it; otherwise it is 0. -/
theorem strip_iff (entries : Slice tree.Entry) :
    tree.strip entries ⦃ r =>
      (r.val = 1 ↔ Rooted entries.val) ∧ (r.val = 0 ∨ r.val = 1) ⦄ := by
  unfold tree.strip
  by_cases hemp : entries.val.length = 0
  · have hnil : entries.val = [] := List.length_eq_zero_iff.mp hemp
    simp [core.slice.Slice.is_empty, Rooted, hnil]
  · simp only [core.slice.Slice.is_empty, Slice.length, hemp, decide_false, Std.bind_ok,
      Bool.false_eq_true, ↓reduceIte]
    step as ⟨ e, he ⟩
    have hmem : e ∈ entries.val := by rw [he]; exact List.getElem_mem _
    by_cases hpath : e.path.val.length = 0
    · simp only [alloc.vec.Vec.is_empty, hpath, decide_true, Std.bind_ok, ↓reduceIte]
      refine (WP.spec_ok _).mpr ⟨⟨fun h => absurd h (by simp), ?_⟩, Or.inl rfl⟩
      rintro ⟨⟨top, hall⟩, _⟩
      have := hall e hmem
      rw [List.getElem?_eq_none (by omega)] at this
      exact absurd this (by simp)
    · simp only [alloc.vec.Vec.is_empty, hpath, decide_false, Std.bind_ok, Bool.false_eq_true,
        ↓reduceIte]
      step as ⟨ top, htop ⟩
      step with rooted_spec as ⟨ b, hb ⟩
      have hfirst : e.path.val[0]? = some top := by
        rw [List.getElem?_eq_getElem (by omega)]
        exact congrArg some htop.symm
      have hiff : b = true ↔ Rooted entries.val := by
        rw [hb]
        constructor
        · rintro ⟨hall, hbelow⟩
          exact ⟨⟨top, hall⟩, hbelow⟩
        · rintro ⟨⟨top', hall⟩, hbelow⟩
          have := hall e hmem
          rw [hfirst, Option.some.injEq] at this
          subst this
          exact ⟨hall, hbelow⟩
      by_cases hbt : b = true
      · simp only [hbt, ↓reduceIte]
        exact (WP.spec_ok _).mpr ⟨by simp [← hiff, hbt], Or.inr rfl⟩
      · simp only [hbt, Bool.false_eq_true, ↓reduceIte]
        exact (WP.spec_ok _).mpr ⟨by simp [← hiff, hbt], Or.inl rfl⟩

/-! ## Commands -/

/-- A file that can be run. -/
def Exec : tree.Kind → Bool
  | .Program => true
  | .Script => true
  | _ => false

@[step]
theorem executable_spec (k : tree.Kind) : tree.executable k ⦃ r => r = Exec k ⦄ := by
  unfold tree.executable
  cases k <;> simp [Exec]

theorem placed_total (path : Slice (alloc.vec.Vec U8)) (strip : Usize) (t : tree.Tier) :
    tree.placed path strip t ⦃ _ => True ⦄ := by
  unfold tree.placed
  cases t <;> step*

/-- The path lies directly in the tier, as `placed` computes it. -/
noncomputable def Placed (strip : Usize) (t : tree.Tier) (path : alloc.vec.Vec (alloc.vec.Vec U8)) :
    Bool :=
  out (tree.placed (alloc.vec.Vec.deref path) strip t)

/-- An executable directly in the tier. This is a property of one entry. -/
noncomputable def Member (strip : Usize) (t : tree.Tier) (e : tree.Entry) : Bool :=
  Exec e.kind && Placed strip t e.path

@[step]
theorem member_spec (e : tree.Entry) (strip : Usize) (t : tree.Tier) :
    tree.member e strip t ⦃ r => r = Member strip t e ⦄ := by
  unfold tree.member
  obtain ⟨b, hb, -⟩ := spec_exists_ok (placed_total (alloc.vec.Vec.deref e.path) strip t)
  have hp : Placed strip t e.path = b := out_eq hb
  step as ⟨ x, hx ⟩
  cases hk : Exec e.kind <;> simp [hx, hk, Member, hb, hp]

/-- The entry at `i` is a member of the tier. -/
noncomputable def MemberAt (strip : Usize) (t : tree.Tier) (es : List tree.Entry) (i : Nat) : Bool :=
  if h : i < es.length then Member strip t es[i] else false

/-- `tier` is the indexes of the tier's members, ascending. -/
@[step]
theorem tier_spec (entries : Slice tree.Entry) (strip : Usize) (t : tree.Tier) :
    tree.tier entries strip t ⦃ v =>
      v.val.map (·.val) = (List.range entries.val.length).filter (MemberAt strip t entries.val) ⦄ := by
  unfold tree.tier tree.tier_loop
  apply collect_spec
  intro acc i hlen
  dsimp only
  unfold tree.tier_loop.body
  dsimp only
  by_cases hlt : i < entries.len
  · simp only [hlt, ↓reduceIte]
    have hlt' : i.val < entries.val.length := by scalar_tac
    step as ⟨ e, he ⟩
    step as ⟨ b, hb ⟩
    have hm : MemberAt strip t entries.val i.val = b := by
      unfold MemberAt
      simp only [hlt', ↓reduceDIte, ← he, hb]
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

/-- The collection holds exactly the members, and is empty exactly when the
tier has none. -/
theorem tier_mem {strip : Usize} {t : tree.Tier} {es : List tree.Entry} {v : alloc.vec.Vec Usize}
    (hv : v.val.map (·.val) = (List.range es.length).filter (MemberAt strip t es)) :
    (∀ i : Usize, i ∈ v.val ↔ MemberAt strip t es i.val = true) ∧
      (v.val = [] ↔ ∀ e ∈ es, Member strip t e = false) := by
  have hlt : ∀ k, MemberAt strip t es k = true → k < es.length := by
    intro k hk
    by_contra hge
    simp [MemberAt, hge] at hk
  have hmem : ∀ i : Usize, i ∈ v.val ↔ MemberAt strip t es i.val = true := by
    intro i
    have : i ∈ v.val ↔ i.val ∈ v.val.map (·.val) := by
      rw [List.mem_map]
      exact ⟨fun h => ⟨i, h, rfl⟩, fun ⟨u, hu, he⟩ => UScalar.eq_of_val_eq he ▸ hu⟩
    rw [this, hv, List.mem_filter, List.mem_range]
    exact ⟨fun h => h.2, fun h => ⟨hlt _ h, h⟩⟩
  refine ⟨hmem, ?_⟩
  have hnil : v.val = [] ↔ (List.range es.length).filter (MemberAt strip t es) = [] := by
    rw [← hv]; simp
  rw [hnil, List.filter_eq_nil_iff]
  constructor
  · intro h e he
    obtain ⟨k, hk, rfl⟩ := List.getElem_of_mem he
    have := h k (List.mem_range.mpr hk)
    simpa [MemberAt, hk] using this
  · intro h k hk
    rw [List.mem_range] at hk
    simp [MemberAt, hk, h _ (List.getElem_mem hk)]

/-- The order in which the tiers are tried. -/
def order : tree.Tier → Nat
  | .Bin => 0
  | .Root => 1
  | .UsrBin => 2

/-- `t` is the first tier with a member, or the last tier when none has one. -/
def Chosen (strip : Usize) (es : List tree.Entry) (t : tree.Tier) : Prop :=
  (∀ t', order t' < order t → ∀ e ∈ es, Member strip t' e = false) ∧
    ((∃ e ∈ es, Member strip t e = true) ∨ t = .UsrBin)

/-- `commands` returns the members of the chosen tier. -/
theorem commands_spec (entries : Slice tree.Entry) (strip : Usize) :
    tree.commands entries strip ⦃ v => ∃ t, Chosen strip entries.val t ∧
      v.val.map (·.val) =
        (List.range entries.val.length).filter (MemberAt strip t entries.val) ⦄ := by
  unfold tree.commands
  have some_of_ne : ∀ (t : tree.Tier) (v : alloc.vec.Vec Usize),
      v.val.map (·.val) = (List.range entries.val.length).filter (MemberAt strip t entries.val) →
      v.val ≠ [] → ∃ e ∈ entries.val, Member strip t e = true := by
    intro t v hv hne
    by_contra hnone
    apply hne
    apply (tier_mem hv).2.mpr
    intro e he
    by_contra hm
    exact hnone ⟨e, he, by simpa using hm⟩
  step as ⟨ bin, hbin ⟩
  by_cases hb : bin.val = []
  · have hb' : bin.val.length = 0 := by simp [hb]
    simp only [alloc.vec.Vec.is_empty, hb', decide_true, Std.bind_ok, ↓reduceIte]
    step as ⟨ root, hroot ⟩
    by_cases hr : root.val = []
    · have hr' : root.val.length = 0 := by simp [hr]
      simp only [hr', decide_true, ↓reduceIte]
      step as ⟨ usr, husr ⟩
      refine ⟨.UsrBin, ⟨?_, Or.inr rfl⟩, husr⟩
      intro t' ht'
      cases t' with
      | Bin => exact (tier_mem hbin).2.mp hb
      | Root => exact (tier_mem hroot).2.mp hr
      | UsrBin => simp [order] at ht'
    · have hr' : root.val.length ≠ 0 := by simpa using hr
      simp only [hr', decide_false]
      refine (WP.spec_ok _).mpr ⟨.Root, ⟨?_, Or.inl (some_of_ne _ _ hroot hr)⟩, hroot⟩
      intro t' ht'
      cases t' with
      | Bin => exact (tier_mem hbin).2.mp hb
      | Root => simp [order] at ht'
      | UsrBin => simp [order] at ht'
  · have hb' : bin.val.length ≠ 0 := by simpa using hb
    simp only [alloc.vec.Vec.is_empty, hb', decide_false, Std.bind_ok]
    refine (WP.spec_ok _).mpr ⟨.Bin, ⟨?_, Or.inl (some_of_ne _ _ hbin hb)⟩, hbin⟩
    intro t' ht'
    cases t' <;> simp [order] at ht'

/-- `TREE-2`: every command is a `Program` or a `Script`; a `Library` is
never a command. -/
theorem commands_executable (entries : Slice tree.Entry) (strip : Usize) :
    tree.commands entries strip ⦃ v => ∀ i ∈ v.val, ∃ e, entries.val[i.val]? = some e ∧
      (e.kind = .Program ∨ e.kind = .Script) ⦄ := by
  refine WP.spec_mono (commands_spec entries strip) ?_
  rintro v ⟨t, -, hv⟩ i hi
  have hm := ((tier_mem hv).1 i).mp hi
  unfold MemberAt at hm
  by_cases hlt : i.val < entries.val.length
  · simp only [hlt, ↓reduceDIte, Member, Bool.and_eq_true] at hm
    refine ⟨entries.val[i.val], List.getElem?_eq_getElem hlt, ?_⟩
    have hk := hm.1
    cases hkind : entries.val[i.val].kind <;> simp [hkind, Exec] at hk ⊢
  · simp [hlt] at hm

/-- `TREE-3`: all commands come from one tier, the first of `bin/`, the root
and `usr/bin/` that has an executable, and they are all of its executables.
Membership is a property of one entry, so the answer does not depend on the
order of the entries (`commands_perm`). -/
theorem commands_one_tier (entries : Slice tree.Entry) (strip : Usize) :
    tree.commands entries strip ⦃ v => ∃ t, Chosen strip entries.val t ∧
      ∀ i : Usize, i ∈ v.val ↔ MemberAt strip t entries.val i.val = true ⦄ := by
  refine WP.spec_mono (commands_spec entries strip) ?_
  rintro v ⟨t, hc, hv⟩
  exact ⟨t, hc, (tier_mem hv).1⟩

/-- The chosen tier is unique. -/
theorem chosen_unique {strip : Usize} {es : List tree.Entry} {t t' : tree.Tier}
    (h : Chosen strip es t) (h' : Chosen strip es t') : t = t' := by
  obtain ⟨hbefore, hsome⟩ := h
  obtain ⟨hbefore', hsome'⟩ := h'
  have key : ∀ {a b : tree.Tier}, order a < order b →
      ((∃ e ∈ es, Member strip a e = true) ∨ a = .UsrBin) →
      (∀ t', order t' < order b → ∀ e ∈ es, Member strip t' e = false) → False := by
    intro a b hab ha hb
    rcases ha with ⟨e, he, hm⟩ | ha
    · rw [hb a hab e he] at hm
      exact absurd hm (by simp)
    · subst ha
      cases b <;> simp [order] at hab
  rcases Nat.lt_trichotomy (order t) (order t') with hlt | heq | hgt
  · exact (key hlt hsome hbefore').elim
  · cases t <;> cases t' <;> simp [order] at heq <;> rfl
  · exact (key hgt hsome' hbefore).elim

/-- The entries the collection names are the members of the tier. -/
theorem tier_entries {strip : Usize} {t : tree.Tier} {es : List tree.Entry}
    {v : alloc.vec.Vec Usize}
    (hv : v.val.map (·.val) = (List.range es.length).filter (MemberAt strip t es))
    (e : tree.Entry) :
    (∃ i ∈ v.val, es[i.val]? = some e) ↔ (e ∈ es ∧ Member strip t e = true) := by
  constructor
  · rintro ⟨i, hi, hget⟩
    have hm := ((tier_mem hv).1 i).mp hi
    obtain ⟨hlt, rfl⟩ := List.getElem?_eq_some_iff.mp hget
    simp only [MemberAt, hlt, ↓reduceDIte] at hm
    exact ⟨List.getElem_mem hlt, hm⟩
  · rintro ⟨hmem, hm⟩
    obtain ⟨k, hk, rfl⟩ := List.getElem_of_mem hmem
    have : k ∈ v.val.map (·.val) := by
      rw [hv, List.mem_filter, List.mem_range]
      exact ⟨hk, by simp [MemberAt, hk, hm]⟩
    obtain ⟨u, hu, rfl⟩ := List.mem_map.mp this
    exact ⟨u, hu, List.getElem?_eq_getElem hk⟩

/-- `TREE-3`, order: reordering the entries changes neither the tier nor
which entries are commands. -/
theorem commands_perm (entries entries' : Slice tree.Entry) (strip : Usize)
    (hp : entries.val.Perm entries'.val) :
    ∃ v v', tree.commands entries strip = ok v ∧ tree.commands entries' strip = ok v' ∧
      ∀ e, (∃ i ∈ v.val, entries.val[i.val]? = some e) ↔
        (∃ i ∈ v'.val, entries'.val[i.val]? = some e) := by
  obtain ⟨v, hv, t, hc, hmap⟩ := spec_exists_ok (commands_spec entries strip)
  obtain ⟨v', hv', t', hc', hmap'⟩ := spec_exists_ok (commands_spec entries' strip)
  have hc'' : Chosen strip entries'.val t := by
    obtain ⟨h1, h2⟩ := hc
    refine ⟨fun a ha e he => h1 a ha e (hp.mem_iff.mpr he), ?_⟩
    rcases h2 with ⟨e, he, hm⟩ | h2
    · exact Or.inl ⟨e, hp.mem_iff.mp he, hm⟩
    · exact Or.inr h2
  have ht : t' = t := chosen_unique hc' hc''
  subst ht
  refine ⟨v, v', hv, hv', fun e => ?_⟩
  rw [tier_entries hmap, tier_entries hmap', hp.mem_iff]

end Gripsack.Kernel.Tree
