import Extracted.GripsackKernel.LayerDag
import Kernel.Ids

/-!
# The order of layers (docs/spec/machines.md, #941)

Theorems over the Aeneas translation of `gripsack_kernel::layer_dag`:

* `linearize_spec`: `linearize` is total. What it returns ends in `target`,
  holds exactly what `target` reaches along `extends`, holds it once, and has
  every layer after all it extends; a refusal is an unknown environment or a
  real cycle that `target` reaches.
* `layer_dag_deterministic`: the order depends only on the list each
  environment extends, never on how the lists of the file are interleaved.
* `layer_dag_topological`, `layer_dag_unique`: the parts of the above.
* `layer_dag_rejects_cycles`: a cycle that `target` reaches is refused, and
  nothing else known to the file is.
* `layer_dag_depth1_compat`: one level of `extends` gives the list as written.
-/

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Kernel.LayerDag

abbrev Edges := List (U32 × U32)

/-- `a` extends `b`. -/
def Extends (E : Edges) (a b : U32) : Prop := (a, b) ∈ E

/-- What `n` extends, as written. -/
def layersOf (E : Edges) (n : U32) : List U32 :=
  (E.filter (fun e => decide (e.1 = n))).map Prod.snd

/-- Every edge joins two environments of the file. -/
def InRange (count : Nat) (E : Edges) : Prop :=
  ∀ e ∈ E, e.1.val < count ∧ e.2.val < count

/-- Every layer comes after all it extends. -/
def Topological (E : Edges) (order : List U32) : Prop :=
  ∀ k (hk : k < order.length) (b : U32), Extends E (order[k]) b → b ∈ order.take k

@[simp]
private theorem deref_val {α : Type} (v : alloc.vec.Vec α) :
    (alloc.vec.Vec.deref v).val = v.val := by
  simp [alloc.vec.Vec.deref]

theorem mem_layersOf {E : Edges} {n x : U32} : x ∈ layersOf E n ↔ Extends E n x := by
  unfold layersOf Extends
  constructor
  · intro h
    obtain ⟨⟨a, b⟩, he, rfl⟩ := List.mem_map.mp h
    obtain ⟨hin, hn⟩ := List.mem_filter.mp he
    have : a = n := by simpa using hn
    subst this; exact hin
  · intro h
    exact List.mem_map.mpr ⟨(n, x), List.mem_filter.mpr ⟨h, by simp⟩, rfl⟩

private theorem length_le_of_nodup {count : Nat} {l : List U32} (hnd : l.Nodup)
    (hlt : ∀ x ∈ l, x.val < count) : l.length ≤ count := by
  have hinj : Function.Injective (fun x : U32 => x.val) := fun a b h => UScalar.eq_of_val_eq h
  have hnd' : (l.map (fun x : U32 => x.val)).Nodup := hnd.map hinj
  have hsub : (l.map (fun x : U32 => x.val)).toFinset ⊆ Finset.range count := by
    intro y hy
    obtain ⟨x, hx, rfl⟩ := List.mem_map.mp (List.mem_toFinset.mp hy)
    exact Finset.mem_range.mpr (hlt x hx)
  have := Finset.card_le_card hsub
  rw [List.toFinset_card_of_nodup hnd', Finset.card_range, List.length_map] at this
  exact this

/-! ## The helpers -/

@[step]
theorem contains_spec (ids : Slice U32) (id : U32) :
    layer_dag.contains ids id ⦃ b => b = true ↔ id ∈ ids.val ⦄ := by
  unfold layer_dag.contains layer_dag.contains_loop
  apply loop.spec_decr_nat (fun i : Usize => ids.val.length - i.val)
    (fun i : Usize => i.val ≤ ids.val.length ∧ (id ∈ ids.val ↔ id ∈ ids.val.drop i.val))
  · intro i ⟨hi, hmem⟩
    unfold layer_dag.contains_loop.body
    dsimp only
    split_ifs with hlt
    · have hlt' : i.val < ids.val.length := by scalar_tac
      step as ⟨ x, hx ⟩
      rw [List.drop_eq_getElem_cons hlt', ← hx] at hmem
      split_ifs with heq
      · simp only [WP.spec_ok, true_iff]
        exact hmem.mpr (heq ▸ List.mem_cons_self)
      · step as ⟨ i3, hi3 ⟩
        refine ⟨by scalar_tac, ?_, by scalar_tac⟩
        rw [hmem, List.mem_cons, hi3]
        exact ⟨fun h => h.resolve_left (fun h => heq h.symm), Or.inr⟩
    · simp only [WP.spec_ok, Bool.false_eq_true, false_iff]
      rw [hmem, List.drop_eq_nil_of_le (by scalar_tac)]
      exact List.not_mem_nil
  · exact ⟨Nat.zero_le _, by simp⟩

private theorem cast_usize (x : U32) : (UScalar.cast .Usize x).val = x.val := by
  simp

@[step]
theorem in_range_spec (count : Usize) (edges : Slice (U32 × U32)) :
    layer_dag.in_range count edges ⦃ b => b = true ↔ InRange count.val edges.val ⦄ := by
  unfold layer_dag.in_range layer_dag.in_range_loop
  apply loop.spec_decr_nat (fun i : Usize => edges.val.length - i.val)
    (fun i : Usize => i.val ≤ edges.val.length ∧
      (InRange count.val edges.val ↔ InRange count.val (edges.val.drop i.val)))
  · intro i ⟨hi, hmem⟩
    unfold layer_dag.in_range_loop.body
    dsimp only
    split_ifs with hlt
    · have hlt' : i.val < edges.val.length := by scalar_tac
      step as ⟨ p, hp ⟩
      rw [List.drop_eq_getElem_cons hlt', ← hp] at hmem
      obtain ⟨a, b⟩ := p
      step as ⟨ a1, ha1 ⟩
      split_ifs with ha
      · simp only [WP.spec_ok, Bool.false_eq_true, false_iff]
        rw [hmem]
        intro h
        have := (h (a, b) List.mem_cons_self).1
        have := cast_usize a
        scalar_tac
      step as ⟨ b1, hb1 ⟩
      split_ifs with hb
      · simp only [WP.spec_ok, Bool.false_eq_true, false_iff]
        rw [hmem]
        intro h
        have := (h (a, b) List.mem_cons_self).2
        have := cast_usize b
        scalar_tac
      · step as ⟨ i4, hi4 ⟩
        refine ⟨by scalar_tac, ?_, by scalar_tac⟩
        have h1 := cast_usize a
        have h2 := cast_usize b
        rw [hmem, hi4]
        constructor
        · exact fun h e he => h e (List.mem_cons_of_mem _ he)
        · intro h e he
          rcases List.mem_cons.mp he with rfl | he
          · exact ⟨by scalar_tac, by scalar_tac⟩
          · exact h e he
    · simp only [WP.spec_ok, true_iff]
      rw [hmem, List.drop_eq_nil_of_le (by scalar_tac)]
      exact fun e he => absurd he List.not_mem_nil
  · exact ⟨Nat.zero_le _, by simp⟩

/-- The first layer of `n` that is not placed yet. -/
def nextOf (E : Edges) (n : U32) (placed : List U32) : Option U32 :=
  (layersOf E n).find? (fun x => decide (x ∉ placed))

@[step]
theorem next_layer_spec (edges : Slice (U32 × U32)) (node : U32) (placed : Slice U32) :
    layer_dag.next_layer edges node placed ⦃ r => r = nextOf edges.val node placed.val ⦄ := by
  unfold layer_dag.next_layer layer_dag.next_layer_loop
  apply loop.spec_decr_nat (fun i : Usize => edges.val.length - i.val)
    (fun i : Usize => i.val ≤ edges.val.length ∧
      nextOf edges.val node placed.val = nextOf (edges.val.drop i.val) node placed.val)
  · intro i ⟨hi, hmem⟩
    unfold layer_dag.next_layer_loop.body
    dsimp only
    split_ifs with hlt
    · have hlt' : i.val < edges.val.length := by scalar_tac
      step as ⟨ p, hp ⟩
      rw [List.drop_eq_getElem_cons hlt', ← hp] at hmem
      obtain ⟨a, b⟩ := p
      change WP.spec (if a = node then _ else _) _
      split_ifs with ha
      · step as ⟨ met, hmet ⟩
        split_ifs with hm
        · have hin := hmet.mp hm
          step as ⟨ i2, hi2 ⟩
          refine ⟨by scalar_tac, ?_, by scalar_tac⟩
          rw [hmem, hi2]
          simp [nextOf, layersOf, ha, hin]
        · have hin : b ∉ placed.val := fun h => hm (hmet.mpr h)
          simp only [WP.spec_ok]
          rw [hmem]
          simp [nextOf, layersOf, ha, hin]
      · step as ⟨ i2, hi2 ⟩
        refine ⟨by scalar_tac, ?_, by scalar_tac⟩
        rw [hmem, hi2]
        simp [nextOf, layersOf, ha]
    · simp only [WP.spec_ok]
      rw [hmem, List.drop_eq_nil_of_le (by scalar_tac)]
      rfl
  · exact ⟨Nat.zero_le _, by simp⟩

@[step]
theorem without_last_spec (ids : Slice U32) (hne : ids.val ≠ []) :
    layer_dag.without_last ids ⦃ r => r.val = ids.val.dropLast ⦄ := by
  have hpos : 0 < ids.val.length := List.length_pos_iff.mpr hne
  unfold layer_dag.without_last layer_dag.without_last_loop
  apply loop.spec_decr_nat (fun (p : alloc.vec.Vec U32 × Usize) => ids.val.length - p.2.val)
    (fun (p : alloc.vec.Vec U32 × Usize) => 1 ≤ p.2.val ∧ p.2.val ≤ ids.val.length ∧
      p.1.val = ids.val.take (p.2.val - 1))
  · rintro ⟨out, i⟩ ⟨h1, hi, hval⟩
    dsimp only at h1 hi hval
    unfold layer_dag.without_last_loop.body
    dsimp only
    split_ifs with hlt
    · have hlt' : i.val < ids.val.length := by scalar_tac
      step as ⟨ i2, hi2 ⟩
      have hi2' : i2.val < ids.val.length := by scalar_tac
      step as ⟨ x, hx ⟩
      have hpush : out.val.length < Usize.max := by
        rw [hval, List.length_take]; scalar_tac
      step as ⟨ out1, hout1 ⟩
      step as ⟨ i4, hi4 ⟩
      refine ⟨by scalar_tac, by scalar_tac, ?_, by scalar_tac⟩
      have e1 : i.val - 1 = i2.val := by scalar_tac
      have e3 : i4.val = i.val + 1 := by rw [hi4]
      have e2 : i4.val - 1 = i2.val + 1 := by omega
      rw [hout1, hval, e1, e2, List.take_succ_eq_append_getElem hi2', hx]
    · simp only [WP.spec_ok]
      have : i.val = ids.val.length := by scalar_tac
      rw [hval, this, ← List.dropLast_eq_take]
  · refine ⟨Nat.le_refl 1, hpos, rfl⟩

/-! ## The walk -/

private theorem nextOf_some {E : Edges} {n x : U32} {placed : List U32}
    (h : nextOf E n placed = some x) : Extends E n x ∧ x ∉ placed := by
  unfold nextOf at h
  exact ⟨mem_layersOf.mp (List.mem_of_find?_eq_some h), by simpa using List.find?_some h⟩

private theorem nextOf_none {E : Edges} {n : U32} {placed : List U32}
    (h : nextOf E n placed = none) : ∀ b, Extends E n b → b ∈ placed := by
  intro b hb
  unfold nextOf at h
  have := List.find?_eq_none.mp h b (mem_layersOf.mpr hb)
  simpa using this

/-- What holds of the layers placed and the walk to the one being placed. -/
structure Walk (count : Nat) (E : Edges) (target : U32) (placed path : List U32) : Prop where
  nodup : (path ++ placed).Nodup
  range : ∀ x ∈ path ++ placed, x.val < count
  topo : Topological E placed
  chain : path.IsChain (Extends E)
  start : path.head? = some target ∨ (path = [] ∧ placed.getLast? = some target)
  reach : ∀ x ∈ path ++ placed, Relation.ReflTransGen (Extends E) target x

private theorem Walk.pop {count : Nat} {E : Edges} {target node : U32} {placed l : List U32}
    (w : Walk count E target placed (l ++ [node]))
    (hall : ∀ b, Extends E node b → b ∈ placed) :
    Walk count E target (placed ++ [node]) l := by
  have hperm : (l ++ (placed ++ [node])).Perm (l ++ [node] ++ placed) := by
    rw [List.append_assoc]
    exact List.Perm.append_left l List.perm_append_comm
  refine ⟨hperm.nodup_iff.mpr w.nodup, fun x hx => w.range x (hperm.mem_iff.mp hx), ?_,
    (List.isChain_append.mp w.chain).1, ?_, fun x hx => w.reach x (hperm.mem_iff.mp hx)⟩
  · intro k hk b hb
    by_cases hlt : k < placed.length
    · rw [List.getElem_append_left hlt] at hb
      rw [List.take_append_of_le_length (by omega)]
      exact w.topo k hlt b hb
    · have hk' : k = placed.length := by
        rw [List.length_append, List.length_singleton] at hk; omega
      subst hk'
      rw [List.getElem_concat_length rfl] at hb
      rw [List.take_left]
      exact hall b hb
  · rcases w.start with h | ⟨h, _⟩
    · cases l with
      | nil => right; simpa using h
      | cons a t => left; simpa using h
    · simp at h

private theorem Walk.push {count : Nat} {E : Edges} {target node x : U32} {placed l : List U32}
    (hr : InRange count E) (w : Walk count E target placed (l ++ [node]))
    (hx : Extends E node x) (h1 : x ∉ placed) (h2 : x ∉ l ++ [node]) :
    Walk count E target placed (l ++ [node] ++ [x]) := by
  have hperm : (l ++ [node] ++ [x] ++ placed).Perm (x :: (l ++ [node] ++ placed)) := by
    rw [List.append_assoc (l ++ [node])]
    exact List.perm_middle
  refine ⟨hperm.nodup_iff.mpr (List.nodup_cons.mpr ⟨?_, w.nodup⟩), ?_, w.topo, ?_, ?_, ?_⟩
  · intro h
    rcases List.mem_append.mp h with h | h
    · exact h2 h
    · exact h1 h
  · intro y hy
    rcases List.mem_cons.mp (hperm.mem_iff.mp hy) with rfl | hy
    · exact (hr _ hx).2
    · exact w.range y hy
  · refine List.isChain_append.mpr ⟨w.chain, List.isChain_singleton _, ?_⟩
    intro a ha b hb
    simp at ha hb
    subst ha; subst hb; exact hx
  · rcases w.start with h | ⟨h, _⟩
    · left
      rw [List.head?_append, h]; rfl
    · simp at h
  · intro y hy
    rcases List.mem_cons.mp (hperm.mem_iff.mp hy) with rfl | hy
    · exact (w.reach node (by simp)).tail hx
    · exact w.reach y hy

/-- What `linearize` answers. -/
def Answer (count : Nat) (E : Edges) (target : U32) :
    core.result.Result (alloc.vec.Vec U32) layer_dag.DagError → Prop
  | .Ok order => target.val < count ∧ InRange count E ∧ order.val.Nodup ∧
      Topological E order.val ∧ order.val.getLast? = some target ∧
      ∀ x, x ∈ order.val ↔ Relation.ReflTransGen (Extends E) target x
  | .Err .Unknown => ¬ (target.val < count ∧ InRange count E)
  | .Err (.Cycle path back) => target.val < count ∧ InRange count E ∧
      path.val.head? = some target ∧ path.val.IsChain (Extends E) ∧ back ∈ path.val ∧
      ∃ last, path.val.getLast? = some last ∧ Extends E last back

private theorem topo_closed {E : Edges} {order : List U32} (h : Topological E order)
    {a b : U32} (ha : a ∈ order) (hab : Extends E a b) : b ∈ order := by
  obtain ⟨k, hk, rfl⟩ := List.getElem_of_mem ha
  exact List.mem_of_mem_take (h k hk b hab)

theorem linearize_spec (count : Usize) (edges : Slice (U32 × U32)) (target : U32) :
    layer_dag.linearize count edges target ⦃ r => Answer count.val edges.val target r ⦄ := by
  unfold layer_dag.linearize
  have hcast := cast_usize target
  step as ⟨ t1, ht1 ⟩
  split_ifs with htgt
  · simp only [WP.spec_ok, Answer]
    intro h
    have := h.1
    scalar_tac
  have ht : target.val < count.val := by scalar_tac
  step as ⟨ b, hb ⟩
  split_ifs with hbt
  swap
  · simp only [WP.spec_ok, Answer]
    exact fun h => hbt (hb.mpr h.2)
  have hr : InRange count.val edges.val := hb.mp hbt
  step as ⟨ path0, hpath0 ⟩
  unfold layer_dag.linearize_loop
  apply loop.spec_decr_nat
    (fun (p : alloc.vec.Vec U32 × alloc.vec.Vec U32) =>
      2 * count.val - (2 * p.1.val.length + p.2.val.length))
    (fun (p : alloc.vec.Vec U32 × alloc.vec.Vec U32) =>
      Walk count.val edges.val target p.1.val p.2.val)
  · rintro ⟨placed, path⟩ w
    dsimp only at w
    unfold layer_dag.linearize_loop.body
    dsimp only
    step as ⟨ e, he ⟩
    split_ifs with hemp
    · have hnil : path.val = [] := by
        have : path.length = 0 := by simpa [he] using hemp
        exact List.length_eq_zero_iff.mp this
      simp only [WP.spec_ok, Answer]
      rw [hnil] at w
      have hlast : placed.val.getLast? = some target := by
        rcases w.start with h | ⟨_, h⟩
        · simp at h
        · exact h
      refine ⟨ht, hr, by simpa using w.nodup, w.topo, hlast, fun x => ⟨fun h => w.reach x (by simpa using h), ?_⟩⟩
      intro h
      induction h with
      | refl => exact List.mem_of_getLast? hlast
      | tail _ hab ih => exact topo_closed w.topo ih hab
    · have hne : path.val ≠ [] := by
        intro h
        apply hemp
        rw [he]; simp [h]
      have hpos : 0 < path.val.length := List.length_pos_iff.mpr hne
      have hbound := length_le_of_nodup w.nodup w.range
      rw [List.length_append] at hbound
      have hcm : count.val ≤ Usize.max := by scalar_tac
      step as ⟨ i1, hi1 ⟩
      have hi1' : i1.val = path.val.length - 1 := by scalar_tac
      step as ⟨ node, hnode ⟩
      have hsplit : path.val = path.val.dropLast ++ [node] := by
        have h := (List.dropLast_append_getLast hne).symm
        rw [List.getLast_eq_getElem] at h
        have : node = path.val[path.val.length - 1]'(by omega) := by
          rw [hnode]; simp [hi1']
        rw [this]; exact h
      step as ⟨ o, ho ⟩
      rw [deref_val] at ho
      rw [hsplit] at w
      have hlen : path.val.dropLast.length + 1 = path.val.length := by
        rw [List.length_dropLast]; omega
      cases o with
      | none =>
        dsimp only
        step as ⟨ placed1, hplaced1 ⟩
        step with without_last_spec (alloc.vec.Vec.deref path) (by simpa using hne) as ⟨ path1, hpath1 ⟩
        rw [deref_val] at hpath1
        refine ⟨?_, ?_⟩
        · rw [hplaced1, hpath1]
          exact w.pop (nextOf_none ho.symm)
        · rw [hplaced1, hpath1, List.length_append, List.length_singleton]
          omega
      | some layer =>
        dsimp only
        obtain ⟨hext, hnp⟩ := nextOf_some ho.symm
        step as ⟨ met, hmet ⟩
        rw [deref_val] at hmet
        split_ifs with hm
        · simp only [WP.spec_ok, Answer]
          have hhead : path.val.head? = some target := by
            rw [hsplit]
            rcases w.start with h | ⟨h, _⟩
            · exact h
            · simp at h
          refine ⟨ht, hr, hhead, hsplit ▸ w.chain, hmet.mp hm, node, ?_, hext⟩
          rw [hsplit]; simp
        · have hnpath : layer ∉ path.val := fun h => hm (hmet.mpr h)
          have hw := w.push hr hext hnp (hsplit ▸ hnpath)
          have hb2 := length_le_of_nodup hw.nodup hw.range
          rw [← hsplit, List.length_append, List.length_append, List.length_singleton] at hb2
          step as ⟨ path1, hpath1 ⟩
          refine ⟨?_, ?_⟩
          · rw [hpath1, hsplit]; exact hw
          · rw [hpath1, List.length_append, List.length_singleton]; omega
  · dsimp only
    rw [hpath0]
    refine ⟨by simp, by simpa using ht, ?_, by simp, by simp, ?_⟩
    · intro k hk; simp at hk
    · intro x hx
      simp at hx
      subst hx; exact .refl

/-! ## The headline theorems -/

/-- The order has every layer after all it extends, `target` last, and holds
    exactly what `target` reaches. -/
theorem layer_dag_topological (count : Usize) (edges : Slice (U32 × U32)) (target : U32) :
    layer_dag.linearize count edges target ⦃ r => ∀ order, r = .Ok order →
      Topological edges.val order.val ∧ order.val.getLast? = some target ∧
      ∀ x, x ∈ order.val ↔ Relation.ReflTransGen (Extends edges.val) target x ⦄ := by
  refine WP.spec_mono (linearize_spec count edges target) ?_
  rintro r h order rfl
  exact ⟨h.2.2.2.1, h.2.2.2.2.1, h.2.2.2.2.2⟩

/-- No layer is in the order twice. -/
theorem layer_dag_unique (count : Usize) (edges : Slice (U32 × U32)) (target : U32) :
    layer_dag.linearize count edges target ⦃ r =>
      ∀ order, r = .Ok order → order.val.Nodup ⦄ := by
  refine WP.spec_mono (linearize_spec count edges target) ?_
  rintro r h order rfl
  exact h.2.2.1

private theorem topo_index {E : Edges} {order : List U32} (h : Topological E order)
    {a b : U32} (hab : Relation.TransGen (Extends E) a b) :
    ∀ k (hk : k < order.length), order[k] = a → ∃ j, ∃ hj : j < order.length, j < k ∧ order[j] = b := by
  have one : ∀ {x y : U32}, Extends E x y → ∀ k (hk : k < order.length), order[k] = x →
      ∃ j, ∃ hj : j < order.length, j < k ∧ order[j] = y := by
    intro x y hxy k hk hx
    obtain ⟨j, hj, hjy⟩ := List.getElem_of_mem (h k hk y (hx ▸ hxy))
    rw [List.length_take] at hj
    exact ⟨j, by omega, by omega, by rw [List.getElem_take] at hjy; exact hjy⟩
  induction hab with
  | single h1 => exact one h1
  | tail _ h2 ih =>
    intro k hk hx
    obtain ⟨j, hj, hjk, hjb⟩ := ih k hk hx
    obtain ⟨i, hi, hij, hic⟩ := one h2 j hj hjb
    exact ⟨i, hi, by omega, hic⟩

/-- `linearize` refuses exactly when `target` reaches a cycle, for a graph
    whose environments the file has. -/
theorem layer_dag_rejects_cycles (count : Usize) (edges : Slice (U32 × U32)) (target : U32)
    (ht : target.val < count.val) (hr : InRange count.val edges.val) :
    layer_dag.linearize count edges target ⦃ r =>
      (∃ path back, r = .Err (.Cycle path back)) ↔
      ∃ x, Relation.ReflTransGen (Extends edges.val) target x ∧
        Relation.TransGen (Extends edges.val) x x ⦄ := by
  refine WP.spec_mono (linearize_spec count edges target) ?_
  intro r h
  match r, h with
  | .Ok order, h =>
    constructor
    · rintro ⟨_, _, h⟩; cases h
    · rintro ⟨x, hx, hxx⟩
      exfalso
      have hmem := (h.2.2.2.2.2 x).mpr hx
      obtain ⟨k, hk, hkx⟩ := List.getElem_of_mem hmem
      obtain ⟨j, hj, hjk, hjx⟩ := topo_index h.2.2.2.1 hxx k hk hkx
      have := (List.Nodup.getElem_inj_iff h.2.2.1).mp (hjx.trans hkx.symm)
      omega
  | .Err .Unknown, h => exact absurd ⟨ht, hr⟩ h
  | .Err (.Cycle path back), h =>
    refine ⟨fun _ => ?_, fun _ => ⟨path, back, rfl⟩⟩
    obtain ⟨_, _, hhead, hchain, hback, last, hlast, hext⟩ := h
    obtain ⟨l1, l2, hsplit⟩ := List.append_of_mem hback
    have walk : ∀ (l : List U32) (a z : U32), (a :: l).IsChain (Extends edges.val) →
        (a :: l).getLast? = some z → Relation.ReflTransGen (Extends edges.val) a z := by
      intro l
      induction l with
      | nil => intro a z _ hz; simp at hz; subst hz; exact .refl
      | cons b t ih =>
        intro a z hc hz
        rw [List.isChain_cons_cons] at hc
        exact .head hc.1 (ih b z hc.2 (by simpa using hz))
    rw [hsplit] at hchain hhead hlast
    have hc := List.isChain_append.mp hchain
    refine ⟨back, ?_, ?_⟩
    · cases l1 with
      | nil => simp at hhead; subst hhead; exact .refl
      | cons a t =>
        simp at hhead; subst hhead
        have hpre : ((a :: t) ++ [back]).IsChain (Extends edges.val) := by
          refine List.isChain_append.mpr ⟨hc.1, List.isChain_singleton _, ?_⟩
          intro x hx y hy
          exact hc.2.2 x hx y (by simpa using hy)
        exact walk (t ++ [back]) a back hpre
          (List.getLast?_concat (l := a :: t))
    · have hl : (back :: l2).getLast? = some last := by
        rw [List.getLast?_append] at hlast
        cases hb : (back :: l2).getLast? with
        | none => simp at hb
        | some z => rw [hb] at hlast; simpa using hlast
      exact Relation.TransGen.tail' (walk l2 back last hc.2.1 hl) hext

/-- The order depends only on the list each environment extends: files that
    give every environment the same list, in whatever order the environments
    are written, have the same layers. -/
theorem layer_dag_deterministic (count : Usize) (edges edges' : Slice (U32 × U32))
    (target : U32) (h : ∀ n, layersOf edges.val n = layersOf edges'.val n) :
    layer_dag.linearize count edges target = layer_dag.linearize count edges' target := by
  have hmem : ∀ e, e ∈ edges.val ↔ e ∈ edges'.val := by
    rintro ⟨a, b⟩
    have h1 := @mem_layersOf edges.val a b
    have h2 := @mem_layersOf edges'.val a b
    rw [h a] at h1
    exact h1.symm.trans h2
  have hrange : layer_dag.in_range count edges = layer_dag.in_range count edges' := by
    obtain ⟨r, hr, hs⟩ := Kernel.spec_exists_ok (in_range_spec count edges)
    obtain ⟨r', hr', hs'⟩ := Kernel.spec_exists_ok (in_range_spec count edges')
    have : InRange count.val edges.val ↔ InRange count.val edges'.val := by
      unfold InRange; simp only [hmem]
    rw [hr, hr', Bool.eq_iff_iff.mpr (hs.trans (this.trans hs'.symm))]
  have hnext : ∀ node placed,
      layer_dag.next_layer edges node placed = layer_dag.next_layer edges' node placed := by
    intro node placed
    obtain ⟨r, hr, hs⟩ := Kernel.spec_exists_ok (next_layer_spec edges node placed)
    obtain ⟨r', hr', hs'⟩ := Kernel.spec_exists_ok (next_layer_spec edges' node placed)
    rw [hr, hr', hs, hs']
    unfold nextOf
    rw [h node]
  have hbody : layer_dag.linearize_loop.body edges = layer_dag.linearize_loop.body edges' := by
    funext placed path
    unfold layer_dag.linearize_loop.body
    simp only [hnext]
  unfold layer_dag.linearize layer_dag.linearize_loop
  rw [hrange, hbody]

/-- With one level of `extends`, what 1.x accepted, the order is the list as
    written and then the environment. -/
theorem layer_dag_depth1_compat (count : Usize) (edges : Slice (U32 × U32)) (target : U32)
    (ht : target.val < count.val) (hr : InRange count.val edges.val)
    (hnd : (layersOf edges.val target).Nodup) (hself : target ∉ layersOf edges.val target)
    (hflat : ∀ x ∈ layersOf edges.val target, layersOf edges.val x = []) :
    layer_dag.linearize count edges target ⦃ r =>
      ∃ order, r = .Ok order ∧ order.val = layersOf edges.val target ++ [target] ⦄ := by
  generalize hL : layersOf edges.val target = L at *
  have hlt : ∀ x ∈ L ++ [target], x.val < count.val := by
    intro x hx
    rcases List.mem_append.mp hx with hx | hx
    · exact (hr _ (mem_layersOf.mp (hL ▸ hx))).2
    · simp at hx; subst hx; exact ht
  have hndt : (L ++ [target]).Nodup :=
    (List.perm_append_comm (l₁ := L) (l₂ := [target])).nodup_iff.mpr
      (List.nodup_cons.mpr ⟨hself, hnd⟩)
  have hlen := length_le_of_nodup hndt hlt
  rw [List.length_append, List.length_singleton] at hlen
  have hcm : count.val ≤ Usize.max := by scalar_tac
  have hnotin : ∀ k (hk : k < L.length), L[k] ∉ L.take k := by
    intro k hk hin
    obtain ⟨j, hj, hjk⟩ := List.getElem_of_mem hin
    rw [List.length_take] at hj
    rw [List.getElem_take] at hjk
    have := (List.Nodup.getElem_inj_iff hnd).mp hjk
    omega
  have hskip : ∀ k, (L.take k).find? (fun x => decide (x ∉ L.take k)) = none := by
    intro k
    rw [List.find?_eq_none]
    intro x hx; simpa using hx
  have hnextsome : ∀ k (hk : k < L.length), nextOf edges.val target (L.take k) = some L[k] := by
    intro k hk
    unfold nextOf
    rw [hL]
    conv_lhs => arg 2; rw [← List.take_append_drop k L]
    rw [List.find?_append, hskip k, Option.none_or, List.drop_eq_getElem_cons hk,
      List.find?_cons_of_pos (by simpa using hnotin k hk)]
  have hnextnone : nextOf edges.val target L = none := by
    unfold nextOf
    rw [hL, List.find?_eq_none]
    intro x hx; simpa using hx
  unfold layer_dag.linearize
  have hcast := cast_usize target
  step as ⟨ t1, ht1 ⟩
  split_ifs with htgt
  · scalar_tac
  step as ⟨ b, hb ⟩
  have hbt : b = true := hb.mpr hr
  simp only [hbt, ↓reduceIte]
  step as ⟨ path0, hpath0 ⟩
  unfold layer_dag.linearize_loop
  apply loop.spec_decr_nat
    (fun (p : alloc.vec.Vec U32 × alloc.vec.Vec U32) =>
      2 * L.length + 3 - (2 * p.1.val.length + p.2.val.length))
    (fun (p : alloc.vec.Vec U32 × alloc.vec.Vec U32) =>
      (∃ k, k ≤ L.length ∧ p.1.val = L.take k ∧ p.2.val = [target]) ∨
      (∃ k, ∃ hk : k < L.length, p.1.val = L.take k ∧ p.2.val = [target, L[k]]) ∨
      (p.1.val = L ++ [target] ∧ p.2.val = []))
  · rintro ⟨placed, path⟩ w
    dsimp only at w
    unfold layer_dag.linearize_loop.body
    dsimp only
    step as ⟨ e, he ⟩
    rcases w with ⟨k, hk, hpl, hpa⟩ | ⟨k, hk, hpl, hpa⟩ | ⟨hpl, hpa⟩
    · have hplen : placed.val.length = k := by rw [hpl, List.length_take]; omega
      have hemp : ¬ (e = true) := by rw [he]; simp [hpa]
      simp only [hemp, ↓reduceIte, Bool.false_eq_true]
      have hpos : path.val.length = 1 := by rw [hpa]; rfl
      step as ⟨ i1, hi1 ⟩
      have hi1' : i1.val = 0 := by scalar_tac
      step as ⟨ node, hnode ⟩
      have hnode' : node = target := by rw [hnode]; simp [hi1', hpa]
      subst hnode'
      step as ⟨ o, ho ⟩
      rw [deref_val, hpl] at ho
      by_cases hkl : k < L.length
      · rw [hnextsome k hkl] at ho
        subst ho
        dsimp only
        step as ⟨ met, hmet ⟩
        have hm : ¬ (met = true) := by
          rw [hmet, deref_val, hpa]
          intro h
          simp at h
          exact hself (h ▸ List.getElem_mem hkl)
        simp only [hm, ↓reduceIte, Bool.false_eq_true]
        step as ⟨ path1, hpath1 ⟩
        refine ⟨.inr (.inl ⟨k, hkl, hpl, by rw [hpath1, hpa]; rfl⟩), ?_⟩
        rw [hpath1, List.length_append, List.length_singleton]; omega
      · have hkL : k = L.length := by omega
        subst hkL
        rw [List.take_length, hnextnone] at ho
        subst ho
        dsimp only
        step as ⟨ placed1, hplaced1 ⟩
        step with without_last_spec (alloc.vec.Vec.deref path) (by simp [hpa]) as ⟨ path1, hpath1 ⟩
        rw [deref_val, hpa] at hpath1
        refine ⟨.inr (.inr ⟨by rw [hplaced1, hpl, List.take_length], by simpa using hpath1⟩), ?_⟩
        rw [hplaced1, hpath1, List.length_append, List.length_singleton]
        simp; omega
    · have hplen : placed.val.length = k := by rw [hpl, List.length_take]; omega
      have hemp : ¬ (e = true) := by rw [he]; simp [hpa]
      simp only [hemp, ↓reduceIte, Bool.false_eq_true]
      have hpos : path.val.length = 2 := by rw [hpa]; rfl
      step as ⟨ i1, hi1 ⟩
      have hi1' : i1.val = 1 := by scalar_tac
      step as ⟨ node, hnode ⟩
      have hnode' : node = L[k] := by rw [hnode]; simp [hi1', hpa]
      step as ⟨ o, ho ⟩
      have hnone : nextOf edges.val node (alloc.vec.Vec.deref placed).val = none := by
        unfold nextOf
        rw [hnode', hflat _ (List.getElem_mem hk)]; rfl
      rw [hnone] at ho
      subst ho
      dsimp only
      step as ⟨ placed1, hplaced1 ⟩
      step with without_last_spec (alloc.vec.Vec.deref path) (by simp [hpa]) as ⟨ path1, hpath1 ⟩
      rw [deref_val, hpa] at hpath1
      refine ⟨.inl ⟨k + 1, by omega, ?_, by simpa using hpath1⟩, ?_⟩
      · rw [hplaced1, hpl, hnode', List.take_succ_eq_append_getElem hk]
      · rw [hplaced1, hpath1, List.length_append, List.length_singleton]
        simp; omega
    · have hemp : e = true := by rw [he]; simp [hpa]
      simp only [hemp, ↓reduceIte, WP.spec_ok]
      exact ⟨placed, rfl, hpl⟩
  · left
    exact ⟨0, Nat.zero_le _, by simp, by simpa using hpath0⟩

end Gripsack.Kernel.LayerDag
