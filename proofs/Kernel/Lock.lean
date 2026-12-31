import Extracted.GripsackKernel.Lock
import Extracted.GripsackKernel.Types
import Kernel.Ids
import Kernel.Scan

/-!
# The lock plan (docs/spec/lock.md)

Theorems over the Aeneas translation of `gripsack_kernel::lock`. A pin is
found by its key: a platform, a tool's name and a spec digest.

* `plan_keyed_by_spec_covers` (`LOCK-1`): the plan names every key that is
  declared for this platform or locked, once, and no other; it drops exactly
  the keys whose tool the file no longer declares.
* `plan_minimal` (`LOCK-2`): a pin the file still declares is moved when the
  request names its tool and kept otherwise; a moved pin is one the request
  names. `plan_complete_monotone` and `plan_update_moves_named_specs` read
  that for `Complete` and `Update(names)`.
* `settled_iff` (`LOCK-3`): the plan under `Complete` is settled exactly when
  every declared pair has its pin for this platform and every pin's pair is
  declared; `settled_spec`: `settled` is true exactly when every action is
  `Keep`.
* `plan_preserves_other_platforms` (`LOCK-25`): a pin for another platform is
  kept while the file declares its tool, whatever is asked.
* `unknown_spec`: the names of an `Update` that the file does not declare.

`planned` is `plan` as a list function; `plan_spec` shows the Rust computes
it. A pair occurs once in `declared` and a key once in `locked`: the caller
removes repeated declarations and the lock reader refuses a pin twice. `hfit`
says the two lists together are a length a vector can have.
-/

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Kernel.Lock

deriving instance DecidableEq for lock.Key

/-- The names of a list of declared tools. -/
def names (l : List (U32 × U64)) : List U32 := l.map (·.1)

/-- What a pin's tool is declared as. -/
def pair (k : lock.Key) : U32 × U64 := (k.name, k.spec)

/-- The pin a declared tool has on `platform`. -/
def pin (platform : U32) (p : U32 × U64) : lock.Key := ⟨platform, p.1, p.2⟩

/-- The request moves the pins of `name`. -/
def Moves (request : lock.Request) (nm : U32) : Bool :=
  match request with
  | .Complete => false
  | .UpdateAll => true
  | .Update ns => decide (nm ∈ ns.val)

/-- `decide` as a function. -/
def act (held moved : Bool) : lock.Action :=
  if held then (if moved then .Move else .Keep) else .Resolve

/-- What is done with a declared tool. -/
def stepOf (platform : U32) (locked : List lock.Key) (request : lock.Request)
    (p : U32 × U64) : lock.Key × lock.Action :=
  (pin platform p, act (decide (pin platform p ∈ locked)) (Moves request p.1))

/-- What is done with a pin of the lock, unless the first loop did it. -/
def restOf (platform : U32) (declared : List (U32 × U64)) (k : lock.Key) :
    Option (lock.Key × lock.Action) :=
  if pair k ∈ declared then
    (if k.platform = platform then none else some (k, .Keep))
  else some (k, .Drop)

/-- `plan` as a list function: the declared tools, then the other pins. -/
def planned (platform : U32) (declared : List (U32 × U64)) (locked : List lock.Key)
    (request : lock.Request) : List (lock.Key × lock.Action) :=
  declared.map (stepOf platform locked request) ++ locked.filterMap (restOf platform declared)

/-! ## The list functions -/

theorem pin_injective (platform : U32) : Function.Injective (pin platform) := by
  rintro ⟨a, b⟩ ⟨c, d⟩ h
  simp only [pin, lock.Key.mk.injEq] at h
  simp [h.2.1, h.2.2]

theorem pin_pair {platform : U32} {k : lock.Key} (h : k.platform = platform) :
    pin platform (pair k) = k := by
  subst h
  rfl

theorem act_keep {held moved : Bool} :
    act held moved = lock.Action.Keep ↔ held = true ∧ moved = false := by
  cases held <;> cases moved <;> simp [act]

theorem act_ne_drop (held moved : Bool) : act held moved ≠ lock.Action.Drop := by
  cases held <;> cases moved <;> simp [act]

/-- What the plan holds: a declared tool with its action, a pin of another
platform kept, or a pin dropped. -/
theorem mem_planned {platform : U32} {declared : List (U32 × U64)} {locked : List lock.Key}
    {request : lock.Request} {x : lock.Key × lock.Action} :
    x ∈ planned platform declared locked request ↔
      (∃ p ∈ declared, x = stepOf platform locked request p) ∨
      (x.1 ∈ locked ∧ pair x.1 ∈ declared ∧ x.1.platform ≠ platform ∧
        x.2 = lock.Action.Keep) ∨
      (x.1 ∈ locked ∧ pair x.1 ∉ declared ∧ x.2 = lock.Action.Drop) := by
  obtain ⟨k, a⟩ := x
  simp only [planned, List.mem_append, List.mem_map, List.mem_filterMap]
  constructor
  · rintro (⟨p, hp, h⟩ | ⟨q, hq, h⟩)
    · exact Or.inl ⟨p, hp, h.symm⟩
    · unfold restOf at h
      split_ifs at h with h1 h2
      · simp only [Option.some.injEq, Prod.mk.injEq] at h
        obtain ⟨rfl, rfl⟩ := h
        exact Or.inr (Or.inl ⟨hq, h1, h2, rfl⟩)
      · simp only [Option.some.injEq, Prod.mk.injEq] at h
        obtain ⟨rfl, rfl⟩ := h
        exact Or.inr (Or.inr ⟨hq, h1, rfl⟩)
  · rintro (⟨p, hp, h⟩ | ⟨hq, h1, h2, h3⟩ | ⟨hq, h1, h3⟩)
    · exact Or.inl ⟨p, hp, h.symm⟩
    · exact Or.inr ⟨k, hq, by simp_all [restOf]⟩
    · exact Or.inr ⟨k, hq, by simp_all [restOf]⟩

/-- Every key has one action. -/
theorem planned_nodup {platform : U32} {declared : List (U32 × U64)} {locked : List lock.Key}
    {request : lock.Request} (hd : declared.Nodup) (hl : locked.Nodup) :
    ((planned platform declared locked request).map (·.1)).Nodup := by
  have hfst : ∀ k x, restOf platform declared k = some x → x.1 = k := by
    intro k x h
    unfold restOf at h
    split_ifs at h <;> simp only [Option.some.injEq] at h <;> rw [← h]
  have hrest : (locked.filterMap (restOf platform declared)).map (·.1) =
      locked.filter (fun k => (restOf platform declared k).isSome) := by
    clear hl
    induction locked with
    | nil => rfl
    | cons k t ih =>
      cases h : restOf platform declared k with
      | none => simp [h, ih]
      | some x => simp [h, ih, hfst k x h]
  rw [planned, List.map_append, List.map_map, hrest]
  refine List.nodup_append.mpr ⟨?_, hl.filter _, ?_⟩
  · exact hd.map (pin_injective platform)
  · intro a ha b hb hab
    subst hab
    obtain ⟨p, hp, rfl⟩ := List.mem_map.mp ha
    have := (List.mem_filter.mp hb).2
    simp [restOf, stepOf, pin, pair, hp] at this

/-! ## The translation computes them -/

/-- A search of a slice that a loop body does one step of: true when an
element from `i` on is wanted. -/
theorem search {α : Type} (l : Slice α) (want : α → Prop) [DecidablePred want]
    (body : Usize → Result (ControlFlow Usize Bool))
    (hbody : ∀ i : Usize, body i ⦃ r =>
      match r with
      | .cont j => ∃ h : i.val < l.val.length, ¬ want l.val[i.val] ∧ j.val = i.val + 1
      | .done b => (b = true ∧ ∃ h : i.val < l.val.length, want l.val[i.val]) ∨
          (b = false ∧ l.val.length ≤ i.val) ⦄) :
    loop body 0#usize ⦃ r => r = true ↔ ∃ x ∈ l.val, want x ⦄ := by
  apply loop.spec_decr_nat (fun i : Usize => l.val.length - i.val)
    (fun i : Usize => ∀ j, (h : j < l.val.length) → j < i.val → ¬ want l.val[j])
  · intro i hi
    apply WP.spec_mono (hbody i)
    intro r hr
    cases r with
    | cont j =>
      obtain ⟨hlt, hnot, hj⟩ := hr
      refine ⟨?_, by omega⟩
      intro m hm hmj
      by_cases h : m < i.val
      · exact hi m hm h
      · have : m = i.val := by omega
        subst this
        exact hnot
    | done b =>
      rcases hr with ⟨hb, hlt, hw⟩ | ⟨hb, hge⟩
      · simp only [hb, true_iff]
        exact ⟨_, List.getElem_mem hlt, hw⟩
      · rw [hb]
        simp only [Bool.false_eq_true, false_iff, not_exists, not_and]
        intro x hx
        obtain ⟨m, hm, rfl⟩ := List.getElem_of_mem hx
        exact hi m hm (by omega)
  · intro j _ hj
    simp at hj

@[step]
theorem declares_spec (declared : Slice (U32 × U64)) (nm : U32) (spec : U64) :
    lock.declares declared nm spec ⦃ r => r = decide ((nm, spec) ∈ declared.val) ⦄ := by
  unfold lock.declares lock.declares_loop
  apply WP.spec_mono (search declared (fun p => p = (nm, spec)) _ ?_)
  · intro r hr
    rw [Bool.eq_iff_iff, hr]
    simp
  · intro i
    unfold lock.declares_loop.body
    try dsimp only
    split_ifs with hlt
    · have hlt' : i.val < declared.val.length := by scalar_tac
      step as ⟨ n, d, hp ⟩
      split_ifs with h1 h2
      · simp only [WP.spec_ok]
        exact Or.inl ⟨trivial, hlt', by rw [← hp, h1, h2]⟩
      · step as ⟨ j, hj ⟩
        refine ⟨hlt', ?_, by scalar_tac⟩
        rw [← hp]
        simp [h2]
      · step as ⟨ j, hj ⟩
        refine ⟨hlt', ?_, by scalar_tac⟩
        rw [← hp]
        simp [h1]
    · simp only [WP.spec_ok]
      exact Or.inr ⟨trivial, by scalar_tac⟩

@[step]
theorem holds_spec (locked : Slice lock.Key) (key : lock.Key) :
    lock.holds locked key ⦃ r => r = decide (key ∈ locked.val) ⦄ := by
  unfold lock.holds lock.holds_loop
  apply WP.spec_mono (search locked (fun k => k = key) _ ?_)
  · intro r hr
    rw [Bool.eq_iff_iff, hr]
    simp
  · intro i
    unfold lock.holds_loop.body
    try dsimp only
    split_ifs with hlt
    · have hlt' : i.val < locked.val.length := by scalar_tac
      step as ⟨ k, hk ⟩
      split_ifs with h1 h2 h3
      · simp only [WP.spec_ok]
        refine Or.inl ⟨trivial, hlt', ?_⟩
        rw [← hk]
        cases k; cases key; simp_all
      all_goals
        step as ⟨ j, hj ⟩
        refine ⟨hlt', ?_, by scalar_tac⟩
        rw [← hk]
        intro h
        subst h
        simp_all
    · simp only [WP.spec_ok]
      exact Or.inr ⟨trivial, by scalar_tac⟩

@[step]
theorem named_in_spec (declared : Slice (U32 × U64)) (nm : U32) :
    lock.named_in declared nm ⦃ r => r = decide (nm ∈ names declared.val) ⦄ := by
  unfold lock.named_in lock.named_in_loop
  apply WP.spec_mono (search declared (fun p => p.1 = nm) _ ?_)
  · intro r hr
    rw [Bool.eq_iff_iff, hr, decide_eq_true_iff]
    simp [names]
  · intro i
    unfold lock.named_in_loop.body
    try dsimp only
    split_ifs with hlt
    · have hlt' : i.val < declared.val.length := by scalar_tac
      step as ⟨ n, d, hp ⟩
      split_ifs with h1
      · simp only [WP.spec_ok]
        exact Or.inl ⟨trivial, hlt', by rw [← hp]; exact h1⟩
      · step as ⟨ j, hj ⟩
        refine ⟨hlt', ?_, by scalar_tac⟩
        rw [← hp]
        simp [h1]
    · simp only [WP.spec_ok]
      exact Or.inr ⟨trivial, by scalar_tac⟩

theorem named_loop_spec (ns : Slice U32) (nm : U32) (i : Usize) (hi : i.val ≤ ns.val.length)
    (hinv : nm ∈ ns.val.drop i.val ↔ nm ∈ ns.val) :
    lock.named_loop ns nm i ⦃ r => r = true ↔ nm ∈ ns.val ⦄ := by
  unfold lock.named_loop
  apply loop.spec_decr_nat (fun i : Usize => ns.val.length - i.val)
    (fun i : Usize => i.val ≤ ns.val.length ∧ (nm ∈ ns.val.drop i.val ↔ nm ∈ ns.val))
  · intro i ⟨hi, hinv⟩
    unfold lock.named_loop.body
    try dsimp only
    split_ifs with hlt
    · have hlt' : i.val < ns.val.length := by scalar_tac
      step as ⟨ x, hx ⟩
      have hdrop : ns.val.drop i.val = x :: ns.val.drop (i.val + 1) := by
        rw [List.drop_eq_getElem_cons hlt', hx]
      split_ifs with heq
      · simp only [WP.spec_ok, true_iff]
        apply hinv.mp
        rw [hdrop, heq]
        exact List.mem_cons_self
      · apply WP.spec_bind (Usize.add_spec (by scalar_tac))
        intro i' hi'
        have hi'' : i'.val = i.val + 1 := by scalar_tac
        simp only [WP.spec_ok]
        refine ⟨by scalar_tac, ?_, by scalar_tac⟩
        rw [hi'', ← hinv, hdrop, List.mem_cons]
        exact ⟨Or.inr, fun h => h.resolve_left (fun e => heq e.symm)⟩
    · have hnil : ns.val.drop i.val = [] := List.drop_eq_nil_of_le (by scalar_tac)
      simp only [WP.spec_ok, Bool.false_eq_true, false_iff]
      rw [← hinv, hnil]
      exact List.not_mem_nil
  · exact ⟨hi, hinv⟩

@[step]
theorem named_spec (ns : Slice U32) (nm : U32) :
    lock.named ns nm ⦃ r => r = true ↔ nm ∈ ns.val ⦄ := by
  unfold lock.named
  exact named_loop_spec ns nm 0#usize (by simp) (by simp)

/-- `moves` says whether the request names the tool. -/
@[step]
theorem moves_spec (request : lock.Request) (nm : U32) :
    lock.moves request nm ⦃ r => r = Moves request nm ⦄ := by
  unfold lock.moves Moves
  cases request with
  | Complete => simp
  | UpdateAll => simp
  | Update ns =>
    simp only
    apply WP.spec_mono (named_spec (alloc.vec.Vec.deref ns) nm)
    intro r hr
    simp only [alloc.vec.Vec.deref, Slice.from_val] at hr
    by_cases h : nm ∈ ns.val
    · simp [h, hr.mpr h]
    · have : r = false := by
        cases r with
        | false => rfl
        | true => exact absurd (hr.mp rfl) h
      simp [h, this]

@[step]
theorem decide_spec (held moved : Bool) :
    lock.decide held moved ⦃ r => r = act held moved ⦄ := by
  unfold lock.decide act
  cases held <;> cases moved <;> simp

/-- The first loop of `plan`: the declared tools read so far, each with its
action. -/
theorem plan_loop0_spec (platform : U32) (declared : Slice (U32 × U64))
    (locked : Slice lock.Key) (request : lock.Request)
    (out : alloc.vec.Vec (lock.Key × lock.Action)) (i : Usize)
    (hi : i.val ≤ declared.val.length)
    (hout : out.val = (declared.val.take i.val).map (stepOf platform locked.val request)) :
    lock.plan_loop0 platform declared locked request out i ⦃ r =>
      r.val = declared.val.map (stepOf platform locked.val request) ⦄ := by
  unfold lock.plan_loop0
  apply loop.spec_decr_nat
    (fun s : alloc.vec.Vec (lock.Key × lock.Action) × Usize => declared.val.length - s.2.val)
    (fun s => s.2.val ≤ declared.val.length ∧
      s.1.val = (declared.val.take s.2.val).map (stepOf platform locked.val request))
  · rintro ⟨out, i⟩ ⟨hi, hout⟩
    dsimp only at hi hout
    unfold lock.plan_loop0.body
    try dsimp only
    split_ifs with hlt
    · have hlt' : i.val < declared.val.length := by scalar_tac
      have hmax := declared.property
      have hlen := congrArg List.length hout
      simp only [List.length_map, List.length_take] at hlen
      step as ⟨ p, hp ⟩
      obtain ⟨n, d⟩ := p
      step as ⟨ b, hb ⟩
      step as ⟨ b1, hb1 ⟩
      step as ⟨ a, ha ⟩
      step as ⟨ out1, hout1 ⟩
      step as ⟨ i1, hi1 ⟩
      refine ⟨by scalar_tac, ?_, by scalar_tac⟩
      rw [hi1, hout1, hout, List.take_add_one, List.getElem?_eq_getElem hlt', ← hp]
      simp only [ha, hb, hb1, List.map_append, Option.toList_some, List.map_cons, List.map_nil]
      rfl
    · simp only [WP.spec_ok]
      have : i.val = declared.val.length := by scalar_tac
      rw [hout, this, List.take_length]
  · exact ⟨hi, hout⟩

/-- The second loop of `plan`: the pins read so far that the first loop did
not answer. -/
theorem plan_loop1_spec (platform : U32) (declared : Slice (U32 × U64))
    (locked : Slice lock.Key) (out0 out : alloc.vec.Vec (lock.Key × lock.Action)) (j : Usize)
    (hfit : out0.val.length + locked.val.length ≤ Usize.max)
    (hj : j.val ≤ locked.val.length)
    (hout : out.val = out0.val ++
      (locked.val.take j.val).filterMap (restOf platform declared.val)) :
    lock.plan_loop1 platform declared locked out j ⦃ r =>
      r.val = out0.val ++ locked.val.filterMap (restOf platform declared.val) ⦄ := by
  unfold lock.plan_loop1
  apply loop.spec_decr_nat
    (fun s : alloc.vec.Vec (lock.Key × lock.Action) × Usize => locked.val.length - s.2.val)
    (fun s => s.2.val ≤ locked.val.length ∧
      s.1.val = out0.val ++
        (locked.val.take s.2.val).filterMap (restOf platform declared.val))
  · rintro ⟨out, j⟩ ⟨hj, hout⟩
    dsimp only at hj hout
    unfold lock.plan_loop1.body
    try dsimp only
    split_ifs with hlt
    · have hlt' : j.val < locked.val.length := by scalar_tac
      have hlen : out.val.length ≤ out0.val.length + j.val := by
        have := congrArg List.length hout
        simp only [List.length_append] at this
        have hf := List.length_filterMap_le (restOf platform declared.val)
          (locked.val.take j.val)
        simp only [List.length_take] at hf
        omega
      step as ⟨ k, hk ⟩
      step as ⟨ b, hb ⟩
      have htake : locked.val.take (j.val + 1) = locked.val.take j.val ++ [k] := by
        rw [List.take_add_one, List.getElem?_eq_getElem hlt', ← hk]
        rfl
      by_cases hin : pair k ∈ declared.val
      · have hbt : b = true := by rw [hb]; simpa [pair] using hin
        by_cases hpl : k.platform = platform
        · simp only [hbt, ↓reduceIte, hpl, bne_self_eq_false, Bool.false_eq_true, Std.bind_ok]
          step as ⟨ j1, hj1 ⟩
          refine ⟨by scalar_tac, ?_, by scalar_tac⟩
          rw [hj1, hout, htake, List.filterMap_append]
          simp [restOf, hin, hpl]
        · have hne : (k.platform != platform) = true := by rw [bne_iff_ne]; exact hpl
          simp only [hbt, ↓reduceIte, hne]
          step as ⟨ out1, hout1 ⟩
          step as ⟨ j1, hj1 ⟩
          refine ⟨by scalar_tac, ?_, by scalar_tac⟩
          rw [hj1, hout1, hout, htake, List.filterMap_append]
          simp [restOf, hin, hpl]
      · have hbf : b = false := by rw [hb]; simpa [pair] using hin
        simp only [hbf, Bool.false_eq_true, ↓reduceIte]
        step as ⟨ out1, hout1 ⟩
        step as ⟨ j1, hj1 ⟩
        refine ⟨by scalar_tac, ?_, by scalar_tac⟩
        rw [hj1, hout1, hout, htake, List.filterMap_append]
        simp [restOf, hin]
    · simp only [WP.spec_ok]
      have : j.val = locked.val.length := by scalar_tac
      rw [hout, this, List.take_length]
  · exact ⟨hj, hout⟩

/-- `plan` is `planned`. -/
theorem plan_spec (platform : U32) (declared : Slice (U32 × U64)) (locked : Slice lock.Key)
    (request : lock.Request)
    (hfit : declared.val.length + locked.val.length ≤ Usize.max) :
    lock.plan platform declared locked request ⦃ r =>
      r.val = planned platform declared.val locked.val request ⦄ := by
  unfold lock.plan
  apply WP.spec_bind
    (plan_loop0_spec platform declared locked request _ 0#usize (by simp) (by simp))
  intro out0 hout0
  have hlen : out0.val.length = declared.val.length := by rw [hout0, List.length_map]
  apply WP.spec_mono (plan_loop1_spec platform declared locked out0 out0 0#usize (by omega)
    (by simp) (by simp))
  intro r hr
  rw [hr, hout0, planned]

/-- `settled` is true exactly when every action is `Keep`. -/
theorem settled_loop_spec (plan : Slice (lock.Key × lock.Action)) (i : Usize)
    (hi : i.val ≤ plan.val.length)
    (hkept : ∀ j, j < i.val → ∀ p, plan.val[j]? = some p → p.2 = lock.Action.Keep) :
    lock.settled_loop plan i ⦃ r => r = true ↔ ∀ p ∈ plan.val, p.2 = lock.Action.Keep ⦄ := by
  unfold lock.settled_loop
  apply loop.spec_decr_nat (fun i : Usize => plan.val.length - i.val)
    (fun i : Usize => i.val ≤ plan.val.length ∧
      ∀ j, j < i.val → ∀ p, plan.val[j]? = some p → p.2 = lock.Action.Keep)
  · intro i ⟨hi, hkept⟩
    unfold lock.settled_loop.body
    try dsimp only
    split_ifs with hlt
    · have hlt' : i.val < plan.val.length := by scalar_tac
      step as ⟨ n, a, hp ⟩
      have hmem : (n, a) ∈ plan.val := by rw [hp]; exact List.getElem_mem hlt'
      have other : a ≠ lock.Action.Keep →
          ¬ ∀ p ∈ plan.val, p.2 = lock.Action.Keep := fun hne hall => hne (hall _ hmem)
      cases a with
      | Keep =>
        simp only
        apply WP.spec_bind (Usize.add_spec (by scalar_tac))
        intro i' hi'
        simp only [WP.spec_ok]
        refine ⟨by scalar_tac, ?_, by scalar_tac⟩
        intro j hj q hq
        by_cases hji : j < i.val
        · exact hkept j hji q hq
        · have : j = i.val := by scalar_tac
          subst this
          rw [List.getElem?_eq_getElem hlt', ← hp] at hq
          rw [← Option.some.inj hq]
      | Resolve => simpa using other (by simp)
      | Move => simpa using other (by simp)
      | Drop => simpa using other (by simp)
    · simp only [WP.spec_ok, true_iff]
      intro p hp
      obtain ⟨j, hj, hjp⟩ := List.getElem_of_mem hp
      exact hkept j (by scalar_tac) p (by rw [List.getElem?_eq_getElem hj, hjp])
  · exact ⟨hi, hkept⟩

@[step]
theorem settled_spec (plan : Slice (lock.Key × lock.Action)) :
    lock.settled plan ⦃ r => r = true ↔ ∀ p ∈ plan.val, p.2 = lock.Action.Keep ⦄ := by
  unfold lock.settled
  exact settled_loop_spec plan 0#usize (by simp) (fun j hj => by simp at hj)

/-- The names a request asks to move. -/
def requested : lock.Request → List U32
  | .Complete => []
  | .UpdateAll => []
  | .Update ns => ns.val

theorem unknown_loop_spec (declared : Slice (U32 × U64)) (ns out : alloc.vec.Vec U32)
    (i : Usize) (hi : i.val ≤ ns.val.length)
    (hout : out.val = (ns.val.take i.val).filter (fun n => decide (n ∉ names declared.val))) :
    lock.unknown_loop declared ns out i ⦃ r =>
      r.val = ns.val.filter (fun n => decide (n ∉ names declared.val)) ⦄ := by
  unfold lock.unknown_loop
  apply loop.spec_decr_nat
    (fun s : alloc.vec.Vec U32 × Usize => ns.val.length - s.2.val)
    (fun s => s.2.val ≤ ns.val.length ∧
      s.1.val = (ns.val.take s.2.val).filter (fun n => decide (n ∉ names declared.val)))
  · rintro ⟨out, i⟩ ⟨hi, hout⟩
    dsimp only at hi hout
    unfold lock.unknown_loop.body
    try dsimp only
    split_ifs with hlt
    · have hlt' : i.val < ns.val.length := by scalar_tac
      have hmax := ns.property
      have hlen : out.val.length ≤ i.val := by
        have := List.length_filter_le (fun n => decide (n ∉ names declared.val)) (ns.val.take i.val)
        rw [← hout, List.length_take] at this
        omega
      step as ⟨ x, hx ⟩
      step as ⟨ b, hb ⟩
      have htake : ns.val.take (i.val + 1) = ns.val.take i.val ++ [x] := by
        rw [List.take_add_one, List.getElem?_eq_getElem hlt', ← hx]
        rfl
      by_cases hin : x ∈ names declared.val
      · have hbt : b = true := by rw [hb]; simpa using hin
        simp only [hbt, ↓reduceIte, Std.bind_ok]
        step as ⟨ i1, hi1 ⟩
        refine ⟨by scalar_tac, ?_, by scalar_tac⟩
        rw [hi1, hout, htake, List.filter_append]
        simp [hin]
      · have hbf : b = false := by rw [hb]; simpa using hin
        simp only [hbf, Bool.false_eq_true, ↓reduceIte]
        step as ⟨ out1, hout1 ⟩
        step as ⟨ i1, hi1 ⟩
        refine ⟨by scalar_tac, ?_, by scalar_tac⟩
        rw [hi1, hout1, hout, htake, List.filter_append]
        simp [hin]
    · simp only [WP.spec_ok]
      have : i.val = ns.val.length := by scalar_tac
      rw [hout, this, List.take_length]
  · exact ⟨hi, hout⟩

/-- `unknown` is the names the request asks to move that are not declared,
in the request's order (`E0221`). -/
theorem unknown_spec (declared : Slice (U32 × U64)) (request : lock.Request) :
    lock.unknown declared request ⦃ r =>
      r.val = (requested request).filter (fun n => decide (n ∉ names declared.val)) ⦄ := by
  unfold lock.unknown
  cases request with
  | Complete => simp [requested]
  | UpdateAll => simp [requested]
  | Update ns => exact unknown_loop_spec declared ns _ 0#usize (by simp) (by simp)

/-! ## The claims of lock.md -/

/-- `LOCK-1`: the plan names each key that is declared for this platform or
locked exactly once and no other, and it drops exactly the keys whose tool
is not declared with that spec. -/
theorem plan_keyed_by_spec_covers (platform : U32) (declared : Slice (U32 × U64))
    (locked : Slice lock.Key) (request : lock.Request)
    (hfit : declared.val.length + locked.val.length ≤ Usize.max)
    (hd : declared.val.Nodup) (hl : locked.val.Nodup) :
    lock.plan platform declared locked request ⦃ r =>
      (r.val.map (·.1)).Nodup ∧
      (∀ k, k ∈ r.val.map (·.1) ↔
        (k.platform = platform ∧ pair k ∈ declared.val) ∨ k ∈ locked.val) ∧
      (∀ p ∈ r.val, p.2 = lock.Action.Drop ↔ pair p.1 ∉ declared.val) ⦄ := by
  apply WP.spec_mono (plan_spec platform declared locked request hfit)
  intro r hr
  rw [hr]
  refine ⟨planned_nodup hd hl, ?_, ?_⟩
  · intro k
    simp only [List.mem_map, mem_planned]
    constructor
    · rintro ⟨x, (⟨p, hp, rfl⟩ | ⟨h, _⟩ | ⟨h, _⟩), rfl⟩
      · exact Or.inl ⟨rfl, hp⟩
      · exact Or.inr h
      · exact Or.inr h
    · intro h
      by_cases hin : pair k ∈ declared.val
      · by_cases hpl : k.platform = platform
        · exact ⟨_, Or.inl ⟨pair k, hin, rfl⟩, pin_pair hpl⟩
        · have hk : k ∈ locked.val := h.resolve_left (fun e => hpl e.1)
          exact ⟨(k, .Keep), Or.inr (Or.inl ⟨hk, hin, hpl, rfl⟩), rfl⟩
      · have hk : k ∈ locked.val := h.resolve_left (fun e => hin e.2)
        exact ⟨(k, .Drop), Or.inr (Or.inr ⟨hk, hin, rfl⟩), rfl⟩
  · intro x hx
    rcases mem_planned.mp hx with ⟨p, hp, rfl⟩ | ⟨_, hin, _, hk⟩ | ⟨_, hin, hk⟩
    · simp only [stepOf, act_ne_drop, false_iff, not_not]
      exact hp
    · simp [hk, hin]
    · simp [hk, hin]

/-- `LOCK-2`: a pin whose tool is still declared with its spec is moved when
the request names the tool and kept otherwise, and every moved pin is one
the request names. -/
theorem plan_minimal (platform : U32) (declared : Slice (U32 × U64))
    (locked : Slice lock.Key) (request : lock.Request)
    (hfit : declared.val.length + locked.val.length ≤ Usize.max) :
    lock.plan platform declared locked request ⦃ r =>
      (∀ k a, k.platform = platform → k ∈ locked.val → pair k ∈ declared.val →
        (k, a) ∈ r.val →
        a = if Moves request k.name then lock.Action.Move else lock.Action.Keep) ∧
      (∀ k, (k, lock.Action.Move) ∈ r.val → Moves request k.name = true) ⦄ := by
  apply WP.spec_mono (plan_spec platform declared locked request hfit)
  intro r hr
  rw [hr]
  refine ⟨?_, ?_⟩
  · intro k a hpl hk hin ha
    rcases mem_planned.mp ha with ⟨p, hp, h⟩ | ⟨_, _, hne, _⟩ | ⟨_, hnot, _⟩
    · simp only [stepOf, Prod.mk.injEq] at h
      obtain ⟨rfl, rfl⟩ := h
      rw [decide_eq_true hk]
      rfl
    · exact absurd hpl hne
    · exact absurd hin hnot
  · intro k hk
    rcases mem_planned.mp hk with ⟨p, _, h⟩ | ⟨_, _, _, h⟩ | ⟨_, _, h⟩
    · simp only [stepOf, Prod.mk.injEq] at h
      obtain ⟨rfl, h⟩ := h
      cases hm : Moves request p.1 with
      | true => simpa [pin] using hm
      | false =>
        rw [hm] at h
        cases hd : decide (pin platform p ∈ locked.val) <;> simp [act, hd] at h
    · simp at h
    · simp at h

/-- `LOCK-2`, for `Complete`: a pin the file still declares stays as it is. -/
theorem plan_complete_monotone (platform : U32) (declared : Slice (U32 × U64))
    (locked : Slice lock.Key)
    (hfit : declared.val.length + locked.val.length ≤ Usize.max) :
    lock.plan platform declared locked lock.Request.Complete ⦃ r =>
      ∀ k ∈ locked.val, pair k ∈ declared.val → (k, lock.Action.Keep) ∈ r.val ⦄ := by
  apply WP.spec_mono (plan_spec platform declared locked _ hfit)
  intro r hr k hk hin
  rw [hr]
  apply mem_planned.mpr
  by_cases hpl : k.platform = platform
  · refine Or.inl ⟨pair k, hin, ?_⟩
    simp [stepOf, pin_pair hpl, hk, act, Moves]
  · exact Or.inr (Or.inl ⟨hk, hin, hpl, rfl⟩)

/-- `LOCK-2`, for `Update(names)`: only pins of the named tools move. -/
theorem plan_update_moves_named_specs (platform : U32) (declared : Slice (U32 × U64))
    (locked : Slice lock.Key) (ns : alloc.vec.Vec U32)
    (hfit : declared.val.length + locked.val.length ≤ Usize.max) :
    lock.plan platform declared locked (lock.Request.Update ns) ⦃ r =>
      ∀ k, (k, lock.Action.Move) ∈ r.val → k.name ∈ ns.val ⦄ := by
  apply WP.spec_mono (plan_minimal platform declared locked _ hfit)
  rintro r ⟨_, hmoved⟩ k hk
  simpa [Moves] using hmoved k hk

/-- `LOCK-25`: a pin for another platform is kept while its tool is declared
with its spec, whatever the request. -/
theorem plan_preserves_other_platforms (platform : U32) (declared : Slice (U32 × U64))
    (locked : Slice lock.Key) (request : lock.Request)
    (hfit : declared.val.length + locked.val.length ≤ Usize.max) :
    lock.plan platform declared locked request ⦃ r =>
      ∀ k ∈ locked.val, k.platform ≠ platform → pair k ∈ declared.val →
        ∀ a, (k, a) ∈ r.val ↔ a = lock.Action.Keep ⦄ := by
  apply WP.spec_mono (plan_spec platform declared locked request hfit)
  intro r hr k hk hpl hin a
  rw [hr, mem_planned]
  constructor
  · rintro (⟨p, _, h⟩ | ⟨_, _, _, h⟩ | ⟨_, hnot, _⟩)
    · simp only [stepOf, Prod.mk.injEq] at h
      exact absurd (by rw [h.1]; rfl) hpl
    · exact h
    · exact absurd hin hnot
  · intro h
    exact Or.inr (Or.inl ⟨hk, hin, hpl, h⟩)

/-- `LOCK-3`: the plan under `Complete` is settled exactly when the lock
already answers the manifest: a pin for this platform for every declared
pair, and no pin whose pair is not declared. -/
theorem settled_iff (platform : U32) (declared : Slice (U32 × U64)) (locked : Slice lock.Key)
    (hfit : declared.val.length + locked.val.length ≤ Usize.max) :
    (do
      let p ← lock.plan platform declared locked lock.Request.Complete
      lock.settled (alloc.vec.Vec.deref p)) ⦃ r =>
      r = true ↔ (∀ p ∈ declared.val, pin platform p ∈ locked.val) ∧
        (∀ k ∈ locked.val, pair k ∈ declared.val) ⦄ := by
  apply WP.spec_bind (plan_spec platform declared locked _ hfit)
  intro p hp
  apply WP.spec_mono (settled_spec (alloc.vec.Vec.deref p))
  intro r hr
  simp only [alloc.vec.Vec.deref, Slice.from_val] at hr
  rw [hr, hp]
  constructor
  · intro hall
    refine ⟨?_, ?_⟩
    · intro q hq
      have := hall _ (mem_planned.mpr (Or.inl ⟨q, hq, rfl⟩))
      simpa using (act_keep.mp this).1
    · intro k hk
      by_contra hin
      have := hall (k, lock.Action.Drop)
        (mem_planned.mpr (Or.inr (Or.inr ⟨hk, hin, rfl⟩)))
      simp at this
  · rintro ⟨hdecl, hlock⟩ x hx
    rcases mem_planned.mp hx with ⟨q, hq, rfl⟩ | ⟨_, _, _, h⟩ | ⟨hk, hnot, _⟩
    · exact act_keep.mpr ⟨by simpa using hdecl q hq, rfl⟩
    · exact h
    · exact absurd (hlock _ hk) hnot

/-- LOCK-18: already-validated pins cannot pass a refused predecessor. -/
theorem publish_pin_spec (prior : Usize) :
    lock.publish_pin prior ⦃ publish => publish = true ↔ prior = 0#usize ⦄ := by
  simp [lock.publish_pin]

end Gripsack.Kernel.Lock
