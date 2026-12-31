import Extracted.GripsackKernel.EnvExpr
import Kernel.Ids

/-!
# One variable over the layers (docs/spec/env.md, #942)

Theorems over the Aeneas translation of `gripsack_kernel::env_expr`. The
kernel's vectors hold fewer than `Usize.max` atoms, so each theorem about
`compose` and `compose_env` asks that the atoms of its input do.

* `compose_spec`, `compose_env_spec`: the two functions are `Expr.then` and
  its fold.
* `env_expr_compose_meaning`: an expression is a function of the value before
  it, and `compose` composes those functions.
* `env_expr_assoc`, `env_expr_id`: layers associate, and an empty extension
  changes nothing.
* `env_expr_unset_clears`: nothing before an `Unset` is left.
* `env_expr_prepend_order`: what a later layer adds lies outside.
-/

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Kernel.EnvExpr

/-- An expression, its vectors as lists. -/
inductive Expr where
  | set (atoms : List U32)
  | extend (prepend append : List U32)
  | unset

def model : env_expr.EnvExpr → Expr
  | .Set atoms => .set atoms.val
  | .Extend prepend append => .extend prepend.val append.val
  | .Unset => .unset

/-- `p`, then `q` of a later layer. -/
def Expr.then : Expr → Expr → Expr
  | _, .set atoms => .set atoms
  | _, .unset => .unset
  | .set atoms, .extend p a => .set (p ++ atoms ++ a)
  | .extend p₀ a₀, .extend p a => .extend (p ++ p₀) (a₀ ++ a)
  | .unset, .extend p a => if p ++ a = [] then .unset else .set (p ++ a)

/-- What an expression makes of the value before it; `none` is no variable. -/
def Expr.meaning : Expr → Option (List U32) → Option (List U32)
  | .set atoms, _ => some atoms
  | .unset, _ => none
  | .extend p a, some v => some (p ++ v ++ a)
  | .extend p a, none => if p ++ a = [] then none else some (p ++ a)

/-- How many atoms an expression holds. -/
def Expr.size : Expr → Nat
  | .set atoms => atoms.length
  | .extend p a => p.length + a.length
  | .unset => 0

def Expr.id : Expr := .extend [] []

theorem then_assoc (p q r : Expr) : (p.then q).then r = p.then (q.then r) := by
  cases r with
  | set => rfl
  | unset => rfl
  | extend rp ra =>
    cases q with
    | set => rfl
    | unset =>
      by_cases h : rp ++ ra = []
      · simp only [Expr.then, h, ↓reduceIte]
      · simp only [Expr.then, h, ↓reduceIte]
    | extend qp qa =>
      cases p with
      | set => simp [Expr.then]
      | extend => simp [Expr.then]
      | unset =>
        by_cases h : qp ++ qa = []
        · obtain ⟨rfl, rfl⟩ := List.append_eq_nil_iff.mp h
          simp [Expr.then]
        · have h2 : ¬ (rp ++ (qp ++ (qa ++ ra)) = []) := by
            intro h2
            simp only [List.append_eq_nil_iff] at h2
            exact h (by rw [h2.2.1, h2.2.2.1]; rfl)
          simp only [Expr.then, h, h2, ↓reduceIte, List.append_assoc]

theorem id_then (p : Expr) : Expr.id.then p = p := by
  cases p <;> simp [Expr.id, Expr.then]

theorem then_id (p : Expr) : p.then Expr.id = p := by
  cases p <;> simp [Expr.id, Expr.then]

theorem size_then (p q : Expr) : (p.then q).size ≤ p.size + q.size := by
  cases q with
  | set => simp [Expr.then, Expr.size]
  | unset => simp [Expr.then, Expr.size]
  | extend qp qa =>
    cases p with
    | set => simp only [Expr.then, Expr.size, List.length_append]; omega
    | extend => simp only [Expr.then, Expr.size, List.length_append]; omega
    | unset =>
      by_cases h : qp ++ qa = []
      · simp [Expr.then, h, Expr.size]
      · simp only [Expr.then, h, ↓reduceIte, Expr.size, List.length_append]; omega

@[simp]
private theorem deref_val {α : Type} (v : alloc.vec.Vec α) :
    (alloc.vec.Vec.deref v).val = v.val := by
  simp [alloc.vec.Vec.deref]

@[step]
theorem push_all_spec (out : alloc.vec.Vec U32) (atoms : Slice U32)
    (h : out.val.length + atoms.val.length ≤ Usize.max) :
    env_expr.push_all out atoms ⦃ r => r.val = out.val ++ atoms.val ⦄ := by
  unfold env_expr.push_all env_expr.push_all_loop
  apply loop.spec_decr_nat
    (fun (p : alloc.vec.Vec U32 × Usize) => atoms.val.length - p.2.val)
    (fun (p : alloc.vec.Vec U32 × Usize) => p.2.val ≤ atoms.val.length ∧
      p.1.val = out.val ++ atoms.val.take p.2.val)
  · rintro ⟨acc, i⟩ ⟨hi, hacc⟩
    dsimp only at hi hacc
    unfold env_expr.push_all_loop.body
    dsimp only
    split_ifs with hlt
    · have hlt' : i.val < atoms.val.length := by scalar_tac
      step as ⟨ x, hx ⟩
      have hpush : acc.val.length < Usize.max := by
        rw [hacc, List.length_append, List.length_take]; omega
      step as ⟨ acc1, hacc1 ⟩
      step as ⟨ i2, hi2 ⟩
      refine ⟨by scalar_tac, ?_, by scalar_tac⟩
      rw [hacc1, hacc, hi2, List.take_succ_eq_append_getElem hlt', hx, List.append_assoc]
    · simp only [WP.spec_ok]
      rw [hacc, List.take_of_length_le (by scalar_tac)]
  · exact ⟨Nat.zero_le _, by simp⟩

@[step]
theorem concat_spec (a b : Slice U32) (h : a.val.length + b.val.length ≤ Usize.max) :
    env_expr.concat a b ⦃ r => r.val = a.val ++ b.val ⦄ := by
  unfold env_expr.concat
  step as ⟨ v, hv ⟩
  have hv' : v.val = a.val := by simpa using hv
  step as ⟨ w, hw ⟩
  rw [hw, hv']

@[step]
theorem copy_spec (e : env_expr.EnvExpr) (h : (model e).size ≤ Usize.max) :
    env_expr.copy e ⦃ r => model r = model e ⦄ := by
  unfold env_expr.copy
  cases e with
  | Set atoms =>
    step as ⟨ v, hv ⟩
    simp [model, hv]
  | Extend p a =>
    simp only [model, Expr.size] at h
    step as ⟨ v, hv ⟩
    step as ⟨ w, hw ⟩
    simp [model, hv, hw]
  | Unset => simp [WP.spec_ok]

@[step]
theorem extend_spec (e : env_expr.EnvExpr) (p a : Slice U32)
    (h : (model e).size + p.val.length + a.val.length ≤ Usize.max) :
    env_expr.extend e p a ⦃ r => model r = (model e).then (.extend p.val a.val) ⦄ := by
  unfold env_expr.extend
  cases e with
  | Set atoms =>
    simp only [model, Expr.size] at h
    step with concat_spec as ⟨ v, hv ⟩
    · simp; omega
    have hv' : v.val = p.val ++ atoms.val := by simpa using hv
    step with concat_spec as ⟨ w, hw ⟩
    · simp [hv']; omega
    simp [model, Expr.then, hw, hv']
  | Extend ip ia =>
    simp only [model, Expr.size] at h
    step with concat_spec as ⟨ v, hv ⟩
    · simp; omega
    step with concat_spec as ⟨ w, hw ⟩
    · simp; omega
    simp [model, Expr.then, hv, hw]
  | Unset =>
    simp only [model, Expr.size] at h
    step with concat_spec as ⟨ v, hv ⟩
    step as ⟨ b, hb ⟩
    by_cases hnil : p.val ++ a.val = []
    · have hbt : b = true := by rw [hb]; simp [hv, hnil]
      simp [hbt, model, Expr.then, hnil]
    · have hbf : b = false := by
        rw [Bool.eq_false_iff]
        intro hbt
        apply hnil
        rw [hb] at hbt
        rw [← hv]
        exact List.length_eq_zero_iff.mp (by simpa using hbt)
      simp [hbf, model, Expr.then, hnil, hv]

/-- `compose` is `then` of the model. -/
@[step]
theorem compose_spec (first second : env_expr.EnvExpr)
    (h : (model first).size + (model second).size ≤ Usize.max) :
    env_expr.compose first second ⦃ r => model r = (model first).then (model second) ⦄ := by
  unfold env_expr.compose
  cases second with
  | Set atoms =>
    step with copy_spec as ⟨ r, hr ⟩
    rw [hr]; cases model first <;> rfl
  | Unset =>
    step with copy_spec as ⟨ r, hr ⟩
    rw [hr]; cases model first <;> rfl
  | Extend p a =>
    change (model first).size + (p.val.length + a.val.length) ≤ Usize.max at h
    step with extend_spec as ⟨ r, hr ⟩
    · simp; omega
    rw [hr]; simp [model]

/-- The atoms of all layers. -/
def total (layers : List env_expr.EnvExpr) : Nat := (layers.map (fun e => (model e).size)).sum

/-- The layers of a list, folded first to last. -/
def folded (layers : List env_expr.EnvExpr) : Expr :=
  layers.foldl (fun e layer => e.then (model layer)) Expr.id

theorem folded_append (a b : List env_expr.EnvExpr) :
    folded (a ++ b) = (folded a).then (folded b) := by
  have h : ∀ (b : List env_expr.EnvExpr) (e : Expr),
      b.foldl (fun e layer => e.then (model layer)) e = e.then (folded b) := by
    intro b
    induction b with
    | nil => intro e; exact (then_id e).symm
    | cons x t ih =>
      intro e
      unfold folded
      rw [List.foldl_cons, List.foldl_cons, ih, ih, id_then, then_assoc]
  unfold folded
  rw [List.foldl_append, h]
  rfl

theorem size_folded (layers : List env_expr.EnvExpr) : (folded layers).size ≤ total layers := by
  induction layers using List.reverseRecOn with
  | nil => simp [folded, Expr.id, Expr.size]
  | append_singleton t x ih =>
    have h1 := size_then (folded t) (model x)
    have h2 : folded (t ++ [x]) = (folded t).then (model x) := by simp [folded]
    have h3 : total (t ++ [x]) = total t + (model x).size := by simp [total]
    rw [h2, h3]; omega

/-- `compose_env` is the fold of `then`. -/
theorem compose_env_spec (layers : Slice env_expr.EnvExpr) (h : total layers.val ≤ Usize.max) :
    env_expr.compose_env layers ⦃ r => model r = folded layers.val ⦄ := by
  unfold env_expr.compose_env env_expr.compose_env_loop
  apply loop.spec_decr_nat
    (fun (p : env_expr.EnvExpr × Usize) => layers.val.length - p.2.val)
    (fun (p : env_expr.EnvExpr × Usize) => p.2.val ≤ layers.val.length ∧
      model p.1 = folded (layers.val.take p.2.val))
  · rintro ⟨out, i⟩ ⟨hi, hout⟩
    dsimp only at hi hout
    unfold env_expr.compose_env_loop.body
    dsimp only
    split_ifs with hlt
    · have hlt' : i.val < layers.val.length := by scalar_tac
      step as ⟨ x, hx ⟩
      have hbound : (model out).size + (model x).size ≤ Usize.max := by
        have h1 := size_folded (layers.val.take i.val)
        have h2 : total layers.val = total (layers.val.take i.val) + (model x).size +
            total (layers.val.drop (i.val + 1)) := by
          conv_lhs => rw [← List.take_append_drop i.val layers.val, List.drop_eq_getElem_cons hlt',
            ← hx]
          simp [total]; omega
        rw [hout]; omega
      step with compose_spec as ⟨ out1, hout1 ⟩
      step as ⟨ i2, hi2 ⟩
      refine ⟨by scalar_tac, ?_, by scalar_tac⟩
      rw [hout1, hout, hi2, List.take_succ_eq_append_getElem hlt', ← hx]
      simp [folded]
    · simp only [WP.spec_ok]
      rw [hout, List.take_of_length_le (by scalar_tac)]
  · exact ⟨Nat.zero_le _, by simp [model, folded, Expr.id]⟩

/-! ## The headline theorems -/

/-- Composition is composition: what `compose p q` makes of any value is what
    `q` makes of what `p` makes of it. -/
theorem env_expr_compose_meaning (p q : env_expr.EnvExpr)
    (h : (model p).size + (model q).size ≤ Usize.max) :
    env_expr.compose p q ⦃ r => ∀ v,
      (model r).meaning v = (model q).meaning ((model p).meaning v) ⦄ := by
  refine WP.spec_mono (compose_spec p q h) ?_
  intro r hr v
  rw [hr]
  cases model q with
  | set => cases model p <;> rfl
  | unset => cases model p <;> rfl
  | extend qp qa =>
    cases model p with
    | set => rfl
    | unset => by_cases h : qp ++ qa = [] <;> simp [Expr.then, Expr.meaning, h]
    | extend pp pa =>
      cases v with
      | some v => simp [Expr.then, Expr.meaning]
      | none =>
        by_cases h1 : pp ++ pa = []
        · obtain ⟨rfl, rfl⟩ := List.append_eq_nil_iff.mp h1
          simp [Expr.then, Expr.meaning]
        · have h2 : ¬ (qp ++ (pp ++ (pa ++ qa)) = []) := by
            intro h2
            simp only [List.append_eq_nil_iff] at h2
            exact h1 (by rw [h2.2.1, h2.2.2.1]; rfl)
          simp only [Expr.then, Expr.meaning, h1, h2, ↓reduceIte, List.append_assoc]

/-- Layers associate: folding `a` and `b` apart and composing the two is
    folding them together. -/
theorem env_expr_assoc (a b ab : Slice env_expr.EnvExpr) (hab : ab.val = a.val ++ b.val)
    (h : total ab.val ≤ Usize.max) :
    ∃ x y s, env_expr.compose_env a = ok x ∧ env_expr.compose_env b = ok y ∧
      env_expr.compose_env ab = ok s ∧
      env_expr.compose x y ⦃ r => model r = model s ⦄ := by
  have ht : total ab.val = total a.val + total b.val := by rw [hab]; simp [total]
  obtain ⟨s, hs, hsm⟩ := Kernel.spec_exists_ok (compose_env_spec ab h)
  obtain ⟨x, hx, hxm⟩ := Kernel.spec_exists_ok (compose_env_spec a (by omega))
  obtain ⟨y, hy, hym⟩ := Kernel.spec_exists_ok (compose_env_spec b (by omega))
  have hbound : (model x).size + (model y).size ≤ Usize.max := by
    have h1 := size_folded a.val
    have h2 := size_folded b.val
    rw [hxm, hym]; omega
  refine ⟨x, y, s, hx, hy, hs, WP.spec_mono (compose_spec x y hbound) ?_⟩
  intro r hr
  rw [hr, hsm, hxm, hym, hab, folded_append]

/-- An extension by nothing is the identity on either side, and no layer at
    all leaves the caller's value. -/
theorem env_expr_id (e none : env_expr.EnvExpr) (hn : model none = Expr.id)
    (h : (model e).size ≤ Usize.max) :
    env_expr.compose e none ⦃ r => model r = model e ⦄ ∧
    env_expr.compose none e ⦃ r => model r = model e ⦄ := by
  have h0 : (model none).size = 0 := by rw [hn]; rfl
  constructor
  · refine WP.spec_mono (compose_spec e none (by omega)) ?_
    intro r hr; rw [hr, hn, then_id]
  · refine WP.spec_mono (compose_spec none e (by omega)) ?_
    intro r hr; rw [hr, hn, id_then]

/-- What comes before an `Unset` leaves no trace: the layers after it are
    folded as if they were laid over no variable. -/
theorem env_expr_unset_clears (layers : Slice env_expr.EnvExpr)
    (before after : List env_expr.EnvExpr)
    (hl : layers.val = before ++ .Unset :: after) (h : total layers.val ≤ Usize.max) :
    env_expr.compose_env layers ⦃ r => ∀ v,
      model r = Expr.unset.then (folded after) ∧ (after = [] → (model r).meaning v = none) ⦄ := by
  refine WP.spec_mono (compose_env_spec layers h) ?_
  intro r hr v
  have h1 : model r = Expr.unset.then (folded after) := by
    rw [hr, hl, folded_append]
    have : folded (.Unset :: after) = Expr.unset.then (folded after) := by
      have := folded_append [.Unset] after
      simpa [folded, model, Expr.then] using this
    rw [this, ← then_assoc]
    cases folded before <;> rfl
  refine ⟨h1, ?_⟩
  rintro rfl
  rw [h1]
  simp [folded, Expr.id, Expr.then, Expr.meaning]

/-- What a later layer adds lies outside what earlier ones added, on both
    sides, around the value that was set or the caller's. -/
theorem env_expr_prepend_order (first : env_expr.EnvExpr) (p a : alloc.vec.Vec U32)
    (h : (model first).size + (p.val.length + a.val.length) ≤ Usize.max) :
    env_expr.compose first (.Extend p a) ⦃ r =>
      match model first with
      | .set atoms => model r = .set (p.val ++ atoms ++ a.val)
      | .extend p₀ a₀ => model r = .extend (p.val ++ p₀) (a₀ ++ a.val)
      | .unset => p.val ++ a.val ≠ [] → model r = .set (p.val ++ a.val) ⦄ := by
  refine WP.spec_mono (compose_spec first (.Extend p a) (by simpa [model, Expr.size] using h)) ?_
  intro r hr
  rw [hr]
  cases model first with
  | set => rfl
  | extend => rfl
  | unset => intro hne; simp only [model, Expr.then, hne, ↓reduceIte]

end Gripsack.Kernel.EnvExpr
