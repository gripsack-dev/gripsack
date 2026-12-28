import Extracted.GripsackKernel.Discover

/-!
# Workspace discovery (docs/spec/cli.md, #511, CLI-5)

Theorems over the Aeneas translation of `gripsack_kernel::discover`:

* `choose_spec`: `choose` is total (`Tauten.Total`), `Scope.Home` selects only
  the home workspace (never a project ancestor), `Scope.HomeOrProject` prefers
  an existing home workspace before ancestors, and `Scope.ProjectOrHome`
  selects the nearest ancestor holding a manifest (classified as `Home` iff
  its index equals `home_at`), falling back to `Home` or `Nothing`.
* `home_never_picks_project`: under `Scope.Home`, `choose` never returns a
  project ancestor.
-/

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Kernel.Discover

/-- The workspace kind assigned to ancestor index `i`. -/
def KindAt (home_at : Option Usize) (i : Usize) : discover.Kind :=
  match home_at with
  | some a => if a = i then .Home else .Project
  | none => .Project

/-- Specification of `nearest`: either no ancestor holds a manifest and the
    result is `fallback`, or `i` is the least index with `ancestors[i]? = some true`
    and the result is `Ancestor i (KindAt home_at i)`. -/
def NearestSpec (ancestors : List Bool) (home_at : Option Usize)
    (fallback r : discover.Choice) : Prop :=
  ((∀ j, j < ancestors.length → ancestors[j]? = some false) ∧ r = fallback) ∨
  (∃ i : Usize, i.val < ancestors.length ∧
    ancestors[i.val]? = some true ∧
    (∀ j, j < i.val → ancestors[j]? = some false) ∧
    r = .Ancestor i (KindAt home_at i))

theorem nearest_loop_spec (ancestors : Slice Bool) (home_at : Option Usize)
    (fallback : discover.Choice) :
    discover.nearest_loop ancestors home_at fallback 0#usize
      ⦃ r => NearestSpec ancestors.val home_at fallback r ⦄ := by
  unfold discover.nearest_loop
  apply loop.spec_decr_nat (fun i : Usize => ancestors.val.length - i.val)
    (fun i : Usize => i.val ≤ ancestors.val.length ∧
      ∀ j, j < i.val → ancestors.val[j]? = some false)
  · intro i ⟨hi, hprev⟩
    unfold discover.nearest_loop.body
    dsimp only
    by_cases hlt : i < ancestors.len
    · simp only [hlt, ↓reduceIte]
      have hlt' : i.val < ancestors.val.length := by scalar_tac
      step as ⟨ b, hb ⟩
      have hb' : ancestors.val[i.val]? = some b := by
        rw [List.getElem?_eq_getElem hlt', hb]
      cases hb_val : b
      · simp only [Bool.false_eq_true, ↓reduceIte]
        step as ⟨ i2, hi2 ⟩
        refine ⟨by scalar_tac, ?_, by scalar_tac⟩
        intro j hj
        by_cases hji : j < i.val
        · exact hprev j hji
        · have heq : j = i.val := by scalar_tac
          subst heq
          rw [hb', hb_val]
      · simp only [↓reduceIte]
        cases home_at with
        | none =>
          simp only [WP.spec_ok]
          right
          exact ⟨i, hlt', by rw [hb', hb_val], hprev, rfl⟩
        | some a =>
          by_cases heq : a = i
          · simp only [heq, ↓reduceIte, WP.spec_ok]
            right
            exact ⟨i, hlt', by rw [hb', hb_val], hprev, by simp [KindAt]⟩
          · simp only [heq, ↓reduceIte, WP.spec_ok]
            right
            exact ⟨i, hlt', by rw [hb', hb_val], hprev, by simp [KindAt, heq]⟩
    · simp only [hlt, ↓reduceIte, WP.spec_ok]
      left
      have heq : i.val = ancestors.val.length := by scalar_tac
      refine ⟨?_, rfl⟩
      intro j hj
      exact hprev j (by omega)
  · exact ⟨Nat.zero_le _, fun j hj => by scalar_tac⟩

/-- `choose` is total and satisfies the workspace discovery table (`CLI-5`). -/
theorem choose_spec (scope : discover.Scope) (ancestors : Slice Bool) (home : Bool)
    (home_at : Option Usize) :
    discover.choose scope ancestors home home_at ⦃ r =>
      let fallback := if home then discover.Choice.Home else discover.Choice.Nothing
      match scope with
      | .Home => r = fallback
      | .HomeOrProject =>
          if home then r = .Home else NearestSpec ancestors.val home_at fallback r
      | .ProjectOrHome => NearestSpec ancestors.val home_at fallback r ⦄ := by
  unfold discover.choose discover.nearest
  cases home
  · simp only [Bool.false_eq_true, ↓reduceIte, bind_ok]
    cases scope
    · exact nearest_loop_spec ancestors home_at .Nothing
    · simp [WP.spec_ok]
    · exact nearest_loop_spec ancestors home_at .Nothing
  · simp only [↓reduceIte, bind_ok]
    cases scope
    · exact nearest_loop_spec ancestors home_at .Home
    · simp [WP.spec_ok]
    · simp [WP.spec_ok]

/-- Home-scoped commands never select a project ancestor (`CLI-5`). -/
theorem home_never_picks_project (ancestors : Slice Bool) (home : Bool)
    (home_at : Option Usize) :
    discover.choose .Home ancestors home home_at ⦃ r =>
      ∀ i, r ≠ .Ancestor i .Project ⦄ := by
  refine WP.spec_mono (choose_spec .Home ancestors home home_at) ?_
  intro r hr i
  dsimp only at hr
  cases home <;> simp_all

end Gripsack.Kernel.Discover
