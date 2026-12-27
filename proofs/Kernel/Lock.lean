import Extracted.GripsackKernel.Lock
import Extracted.GripsackKernel.Types
import Kernel.Ids
import Kernel.Scan

/-!
# The lock plan (docs/spec/lock.md)

Theorems over the Aeneas translation of `gripsack_kernel::lock`.

* `plan_covers` (`LOCK-1`): the plan names every tool that is declared or
  locked once and no other, and the tools it does not drop are the declared
  ones.
* `plan_minimal` (`LOCK-2`): a tool locked with the spec it is declared with
  is moved when the request names it and kept otherwise; a moved tool is one
  the request names. `plan_complete_moves_nothing` and
  `plan_update_moves_named` read that for `Complete` and `Update(names)`.
* `settled_iff` (`LOCK-3`): the plan under `Complete` is settled exactly when
  the lock holds the declared tools with their specs and no other;
  `settled_spec`: `settled` is true exactly when every action is `Keep`.
* `unknown_spec`: the names of an `Update` that the file does not declare.

`planned` is `plan` as a list function; `plan_spec` shows the Rust computes
it. A name occurs once in `declared` and once in `locked`: the manifest
refuses a tool name twice and the lock reader a block twice. `hfit` says the
two lists together are a length a vector can have.
-/

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Kernel.Lock

/-- The names of a list of tools. -/
def names (l : List (U32 × U64)) : List U32 := l.map (·.1)

/-- `find` as a list function: the spec of the first tool called `name`. -/
def lookup (nm : U32) : List (U32 × U64) → Option U64
  | [] => none
  | p :: t => if p.1 = nm then some p.2 else lookup nm t

/-- The request moves the pin of `name`. -/
def Moves (request : lock.Request) (nm : U32) : Bool :=
  match request with
  | .Complete => false
  | .UpdateAll => true
  | .Update ns => decide (nm ∈ ns.val)

/-- `decide` as a function. -/
def act (locked : Option U64) (spec : U64) (moved : Bool) : lock.Action :=
  match locked with
  | none => .Resolve
  | some held => if held = spec then (if moved then .Move else .Keep) else .Resolve

/-- What is done with a declared tool. -/
def stepOf (locked : List (U32 × U64)) (request : lock.Request) (p : U32 × U64) :
    U32 × lock.Action :=
  (p.1, act (lookup p.1 locked) p.2 (Moves request p.1))

/-- A locked tool the file no longer declares. -/
def gone (declared : List (U32 × U64)) (p : U32 × U64) : Bool := (lookup p.1 declared).isNone

/-- `plan` as a list function: the declared tools, then the dropped ones. -/
def planned (declared locked : List (U32 × U64)) (request : lock.Request) :
    List (U32 × lock.Action) :=
  declared.map (stepOf locked request) ++
    (locked.filter (gone declared)).map (fun p => (p.1, lock.Action.Drop))

/-! ## The list functions -/

theorem lookup_none {nm : U32} {l : List (U32 × U64)} :
    lookup nm l = none ↔ nm ∉ names l := by
  induction l with
  | nil => simp [lookup, names]
  | cons p t ih =>
    unfold lookup
    split_ifs with h
    · simp [names, h]
    · rw [ih]
      simp only [names, List.map_cons, List.mem_cons, not_or]
      exact ⟨fun hn => ⟨fun e => h e.symm, hn⟩, fun hn => hn.2⟩

theorem lookup_mem {nm : U32} {d : U64} {l : List (U32 × U64)} (h : lookup nm l = some d) :
    (nm, d) ∈ l := by
  induction l with
  | nil => simp [lookup] at h
  | cons p t ih =>
    unfold lookup at h
    split_ifs at h with hp
    · have : p = (nm, d) := by
        obtain ⟨a, b⟩ := p
        simp only at hp
        simp only [Option.some.injEq] at h
        rw [hp, h]
      rw [this]
      exact List.mem_cons_self
    · exact List.mem_cons_of_mem _ (ih h)

/-- With one tool per nm, a tool of the list is the one `lookup` finds. -/
theorem lookup_of_mem {nm : U32} {d : U64} {l : List (U32 × U64)} (hl : (names l).Nodup)
    (h : (nm, d) ∈ l) : lookup nm l = some d := by
  induction l with
  | nil => simp at h
  | cons p t ih =>
    have ⟨hp, ht⟩ := List.nodup_cons.mp hl
    unfold lookup
    rcases List.mem_cons.mp h with rfl | hin
    · simp
    · split_ifs with hpn
      · exfalso
        apply hp
        exact List.mem_map.mpr ⟨(nm, d), hin, hpn.symm⟩
      · exact ih ht hin

theorem act_ne_drop (o : Option U64) (spec : U64) (moved : Bool) :
    act o spec moved ≠ lock.Action.Drop := by
  unfold act
  cases o with
  | none => simp
  | some held =>
    simp only
    split_ifs <;> simp

theorem act_move {o : Option U64} {spec : U64} {moved : Bool}
    (h : act o spec moved = lock.Action.Move) : moved = true := by
  unfold act at h
  cases o with
  | none => simp at h
  | some held =>
    simp only at h
    split_ifs at h with h1 h2
    · exact h2

theorem act_keep {o : Option U64} {spec : U64} {moved : Bool} :
    act o spec moved = lock.Action.Keep ↔ o = some spec ∧ moved = false := by
  unfold act
  cases o with
  | none => simp
  | some held =>
    simp only [Option.some.injEq]
    split_ifs with h1 h2
    · simp [h2]
    · simp [h1, h2]
    · simp [h1]

/-- The names of the plan: the declared ones, then the dropped ones. -/
theorem names_planned (declared locked : List (U32 × U64)) (request : lock.Request) :
    (planned declared locked request).map (·.1) =
      names declared ++ names (locked.filter (gone declared)) := by
  simp [planned, names, stepOf, Function.comp_def]

theorem mem_gone {declared locked : List (U32 × U64)} {n : U32} :
    n ∈ names (locked.filter (gone declared)) ↔ n ∈ names locked ∧ n ∉ names declared := by
  simp only [names, List.mem_map, List.mem_filter, gone, Option.isNone_iff_eq_none, lookup_none]
  constructor
  · rintro ⟨p, ⟨hp, hg⟩, rfl⟩
    exact ⟨⟨p, hp, rfl⟩, hg⟩
  · rintro ⟨⟨p, hp, rfl⟩, hg⟩
    exact ⟨p, ⟨hp, hg⟩, rfl⟩

/-- What the plan holds: a declared tool with its action, or a dropped one. -/
theorem mem_planned {declared locked : List (U32 × U64)} {request : lock.Request}
    {x : U32 × lock.Action} :
    x ∈ planned declared locked request ↔
      (∃ p ∈ declared, x = stepOf locked request p) ∨
      (x.2 = lock.Action.Drop ∧ x.1 ∈ names locked ∧ x.1 ∉ names declared) := by
  simp only [planned, List.mem_append, List.mem_map, List.mem_filter]
  constructor
  · rintro (⟨p, hp, rfl⟩ | ⟨p, ⟨hp, hg⟩, rfl⟩)
    · exact Or.inl ⟨p, hp, rfl⟩
    · refine Or.inr ⟨rfl, List.mem_map.mpr ⟨p, hp, rfl⟩, ?_⟩
      simpa [gone, lookup_none] using hg
  · rintro (⟨p, hp, rfl⟩ | ⟨hx, hl, hd⟩)
    · exact Or.inl ⟨p, hp, rfl⟩
    · obtain ⟨p, hp, hpn⟩ := List.mem_map.mp hl
      refine Or.inr ⟨p, ⟨hp, ?_⟩, ?_⟩
      · simpa [gone, lookup_none, hpn] using hd
      · obtain ⟨a, b⟩ := x
        simp only at hx hpn
        rw [hx, hpn]

/-! ## The translation computes them -/

theorem lookup_drop {nm : U32} {l : List (U32 × U64)} {i : Nat} (h : i < l.length)
    (hne : l[i].1 ≠ nm) : lookup nm (l.drop i) = lookup nm (l.drop (i + 1)) := by
  rw [List.drop_eq_getElem_cons h, lookup]
  simp [hne]

theorem find_loop_spec (tools : Slice (U32 × U64)) (nm : U32) (i : Usize)
    (hi : i.val ≤ tools.val.length)
    (hinv : lookup nm (tools.val.drop i.val) = lookup nm tools.val) :
    lock.find_loop tools nm i ⦃ r => r = lookup nm tools.val ⦄ := by
  unfold lock.find_loop
  apply loop.spec_decr_nat (fun i : Usize => tools.val.length - i.val)
    (fun i : Usize => i.val ≤ tools.val.length ∧
      lookup nm (tools.val.drop i.val) = lookup nm tools.val)
  · intro i ⟨hi, hinv⟩
    unfold lock.find_loop.body
    try dsimp only
    split_ifs with hlt
    · have hlt' : i.val < tools.val.length := by scalar_tac
      step as ⟨ n, d, hp ⟩
      split_ifs with heq
      · simp only [WP.spec_ok]
        rw [← hinv, List.drop_eq_getElem_cons hlt', ← hp, lookup]
        simp [heq]
      · apply WP.spec_bind (Usize.add_spec (by scalar_tac))
        intro i' hi'
        have hi'' : i'.val = i.val + 1 := by scalar_tac
        simp only [WP.spec_ok]
        refine ⟨by scalar_tac, ?_, by scalar_tac⟩
        rw [hi'', ← hinv]
        exact (lookup_drop hlt' (by rw [← hp]; exact heq)).symm
    · have hnil : tools.val.drop i.val = [] := List.drop_eq_nil_of_le (by scalar_tac)
      simp only [WP.spec_ok]
      rw [← hinv, hnil]
      rfl
  · exact ⟨hi, hinv⟩

/-- `find` is `lookup`. -/
@[step]
theorem find_spec (tools : Slice (U32 × U64)) (nm : U32) :
    lock.find tools nm ⦃ r => r = lookup nm tools.val ⦄ := by
  unfold lock.find
  exact find_loop_spec tools nm 0#usize (by simp) (by simp)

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
theorem decide_spec (locked : Option U64) (spec : U64) (moved : Bool) :
    lock.decide locked spec moved ⦃ r => r = act locked spec moved ⦄ := by
  unfold lock.decide act
  cases locked with
  | none => simp
  | some held =>
    simp only
    by_cases h : held = spec
    · cases moved <;> simp [h]
    · have : (held != spec) = true := by rw [bne_iff_ne]; exact h
      simp [h, this]

/-- The first loop of `plan`: the declared tools read so far, each with its
action. -/
theorem plan_loop0_spec (declared locked : Slice (U32 × U64)) (request : lock.Request)
    (out : alloc.vec.Vec (U32 × lock.Action)) (i : Usize) (hi : i.val ≤ declared.val.length)
    (hout : out.val = (declared.val.take i.val).map (stepOf locked.val request)) :
    lock.plan_loop0 declared locked request out i ⦃ r =>
      r.val = declared.val.map (stepOf locked.val request) ⦄ := by
  unfold lock.plan_loop0
  apply loop.spec_decr_nat
    (fun s : alloc.vec.Vec (U32 × lock.Action) × Usize => declared.val.length - s.2.val)
    (fun s => s.2.val ≤ declared.val.length ∧
      s.1.val = (declared.val.take s.2.val).map (stepOf locked.val request))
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
      step as ⟨ o, ho ⟩
      step as ⟨ b, hb ⟩
      step as ⟨ a, ha ⟩
      step as ⟨ out1, hout1 ⟩
      step as ⟨ i1, hi1 ⟩
      refine ⟨by scalar_tac, ?_, by scalar_tac⟩
      rw [hi1, hout1, hout, List.take_add_one, List.getElem?_eq_getElem hlt', ← hp]
      simp [stepOf, ha, ho, hb]
    · simp only [WP.spec_ok]
      have : i.val = declared.val.length := by scalar_tac
      rw [hout, this, List.take_length]
  · exact ⟨hi, hout⟩

/-- The second loop of `plan`: the locked tools read so far that are not
declared, each dropped. -/
theorem plan_loop1_spec (declared locked : Slice (U32 × U64))
    (out0 out : alloc.vec.Vec (U32 × lock.Action)) (j : Usize)
    (hfit : out0.val.length + locked.val.length ≤ Usize.max)
    (hj : j.val ≤ locked.val.length)
    (hout : out.val = out0.val ++
      ((locked.val.take j.val).filter (gone declared.val)).map (fun p => (p.1, lock.Action.Drop))) :
    lock.plan_loop1 declared locked out j ⦃ r =>
      r.val = out0.val ++
        (locked.val.filter (gone declared.val)).map (fun p => (p.1, lock.Action.Drop)) ⦄ := by
  unfold lock.plan_loop1
  apply loop.spec_decr_nat
    (fun s : alloc.vec.Vec (U32 × lock.Action) × Usize => locked.val.length - s.2.val)
    (fun s => s.2.val ≤ locked.val.length ∧
      s.1.val = out0.val ++ ((locked.val.take s.2.val).filter (gone declared.val)).map
        (fun p => (p.1, lock.Action.Drop)))
  · rintro ⟨out, j⟩ ⟨hj, hout⟩
    dsimp only at hj hout
    unfold lock.plan_loop1.body
    try dsimp only
    split_ifs with hlt
    · have hlt' : j.val < locked.val.length := by scalar_tac
      have hlen : out.val.length ≤ out0.val.length + j.val := by
        have := congrArg List.length hout
        simp only [List.length_append, List.length_map] at this
        have hf := List.length_filter_le (gone declared.val) (locked.val.take j.val)
        simp only [List.length_take] at hf
        omega
      step as ⟨ n, d, hp ⟩
      step as ⟨ o, ho ⟩
      have htake : locked.val.take (j.val + 1) = locked.val.take j.val ++ [(n, d)] := by
        rw [List.take_add_one, List.getElem?_eq_getElem hlt', ← hp]
        rfl
      cases hon : o with
      | none =>
        simp only [Option.isNone_none, ↓reduceIte]
        step as ⟨ out1, hout1 ⟩
        step as ⟨ j1, hj1 ⟩
        refine ⟨by scalar_tac, ?_, by scalar_tac⟩
        have hg : gone declared.val (n, d) = true := by simp [gone, ← ho, hon]
        rw [hj1, hout1, hout, htake, List.filter_append]
        simp [hg]
      | some held =>
        simp only [Option.isNone_some, Bool.false_eq_true, ↓reduceIte, Std.bind_ok]
        step as ⟨ j1, hj1 ⟩
        refine ⟨by scalar_tac, ?_, by scalar_tac⟩
        have hg : gone declared.val (n, d) = false := by simp [gone, ← ho, hon]
        rw [hj1, hout, htake, List.filter_append]
        simp [hg]
    · simp only [WP.spec_ok]
      have : j.val = locked.val.length := by scalar_tac
      rw [hout, this, List.take_length]
  · exact ⟨hj, hout⟩

/-- `plan` is `planned`. -/
theorem plan_spec (declared locked : Slice (U32 × U64)) (request : lock.Request)
    (hfit : declared.val.length + locked.val.length ≤ Usize.max) :
    lock.plan declared locked request ⦃ r =>
      r.val = planned declared.val locked.val request ⦄ := by
  unfold lock.plan
  apply WP.spec_bind (plan_loop0_spec declared locked request _ 0#usize (by simp) (by simp))
  intro out0 hout0
  have hlen : out0.val.length = declared.val.length := by rw [hout0, List.length_map]
  apply WP.spec_mono (plan_loop1_spec declared locked out0 out0 0#usize (by omega) (by simp)
    (by simp))
  intro r hr
  rw [hr, hout0, planned]

/-- `settled` is true exactly when every action is `Keep`. -/
theorem settled_loop_spec (plan : Slice (U32 × lock.Action)) (i : Usize)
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
theorem settled_spec (plan : Slice (U32 × lock.Action)) :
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
    (hout : out.val = (ns.val.take i.val).filter (fun n => (lookup n declared.val).isNone)) :
    lock.unknown_loop declared ns out i ⦃ r =>
      r.val = ns.val.filter (fun n => (lookup n declared.val).isNone) ⦄ := by
  unfold lock.unknown_loop
  apply loop.spec_decr_nat
    (fun s : alloc.vec.Vec U32 × Usize => ns.val.length - s.2.val)
    (fun s => s.2.val ≤ ns.val.length ∧
      s.1.val = (ns.val.take s.2.val).filter (fun n => (lookup n declared.val).isNone))
  · rintro ⟨out, i⟩ ⟨hi, hout⟩
    dsimp only at hi hout
    unfold lock.unknown_loop.body
    try dsimp only
    split_ifs with hlt
    · have hlt' : i.val < ns.val.length := by scalar_tac
      have hmax := ns.property
      have hlen : out.val.length ≤ i.val := by
        have := List.length_filter_le (fun n => (lookup n declared.val).isNone) (ns.val.take i.val)
        rw [← hout, List.length_take] at this
        omega
      step as ⟨ x, hx ⟩
      step as ⟨ o, ho ⟩
      have htake : ns.val.take (i.val + 1) = ns.val.take i.val ++ [x] := by
        rw [List.take_add_one, List.getElem?_eq_getElem hlt', ← hx]
        rfl
      cases hon : o with
      | none =>
        simp only [Option.isNone_none, ↓reduceIte]
        step as ⟨ out1, hout1 ⟩
        step as ⟨ i1, hi1 ⟩
        refine ⟨by scalar_tac, ?_, by scalar_tac⟩
        rw [hi1, hout1, hout, htake, List.filter_append]
        simp [← ho, hon]
      | some held =>
        simp only [Option.isNone_some, Bool.false_eq_true, ↓reduceIte, Std.bind_ok]
        step as ⟨ i1, hi1 ⟩
        refine ⟨by scalar_tac, ?_, by scalar_tac⟩
        rw [hi1, hout, htake, List.filter_append]
        simp [← ho, hon]
    · simp only [WP.spec_ok]
      have : i.val = ns.val.length := by scalar_tac
      rw [hout, this, List.take_length]
  · exact ⟨hi, hout⟩

/-- `unknown` is the names the request asks to move that are not declared,
in the request's order (`E0221`). -/
theorem unknown_spec (declared : Slice (U32 × U64)) (request : lock.Request) :
    lock.unknown declared request ⦃ r =>
      r.val = (requested request).filter (fun n => decide (n ∉ names declared.val)) ⦄ := by
  have hfun : (fun n => (lookup n declared.val).isNone) =
      (fun n => decide (n ∉ names declared.val)) := by
    funext n
    by_cases h : n ∈ names declared.val
    · have : lookup n declared.val ≠ none := fun e => lookup_none.mp e h
      cases hl : lookup n declared.val with
      | none => exact absurd hl this
      | some d => simp [h]
    · simp [h, lookup_none.mpr h]
  unfold lock.unknown
  cases request with
  | Complete => simp [requested]
  | UpdateAll => simp [requested]
  | Update ns =>
    simp only [requested]
    rw [← hfun]
    exact unknown_loop_spec declared ns _ 0#usize (by simp) (by simp)

/-! ## The claims of lock.md -/

/-- `LOCK-1`: the plan names each tool that is declared or locked exactly
once and no other tool, and the tools it does not drop are exactly the
declared ones. -/
theorem plan_covers (declared locked : Slice (U32 × U64)) (request : lock.Request)
    (hfit : declared.val.length + locked.val.length ≤ Usize.max)
    (hd : (names declared.val).Nodup) (hl : (names locked.val).Nodup) :
    lock.plan declared locked request ⦃ r =>
      (r.val.map (·.1)).Nodup ∧
      (∀ n, n ∈ r.val.map (·.1) ↔ n ∈ names declared.val ∨ n ∈ names locked.val) ∧
      (∀ p ∈ r.val, p.2 ≠ lock.Action.Drop ↔ p.1 ∈ names declared.val) ⦄ := by
  apply WP.spec_mono (plan_spec declared locked request hfit)
  intro r hr
  rw [hr]
  refine ⟨?_, ?_, ?_⟩
  · rw [names_planned]
    refine List.nodup_append.mpr ⟨hd, ?_, ?_⟩
    · exact (hl.sublist (List.Sublist.map _ List.filter_sublist))
    · intro a ha b hb hab
      rw [hab] at ha
      exact (mem_gone.mp hb).2 ha
  · intro n
    rw [names_planned, List.mem_append, mem_gone]
    constructor
    · rintro (h | ⟨h, _⟩)
      · exact Or.inl h
      · exact Or.inr h
    · rintro (h | h)
      · exact Or.inl h
      · by_cases hn : n ∈ names declared.val
        · exact Or.inl hn
        · exact Or.inr ⟨h, hn⟩
  · intro p hp
    rcases mem_planned.mp hp with ⟨q, hq, rfl⟩ | ⟨hdrop, _, hnot⟩
    · simp only [stepOf, ne_eq, act_ne_drop, not_false_eq_true, true_iff]
      exact List.mem_map.mpr ⟨q, hq, rfl⟩
    · simp [hdrop, hnot]

/-- `LOCK-2`: a tool that is locked with the spec it is declared with is
moved when the request names it and kept otherwise, and every moved tool is
one the request names. -/
theorem plan_minimal (declared locked : Slice (U32 × U64)) (request : lock.Request)
    (hfit : declared.val.length + locked.val.length ≤ Usize.max)
    (hd : (names declared.val).Nodup) (hl : (names locked.val).Nodup) :
    lock.plan declared locked request ⦃ r =>
      (∀ n d a, (n, d) ∈ declared.val → (n, d) ∈ locked.val → (n, a) ∈ r.val →
        a = if Moves request n then lock.Action.Move else lock.Action.Keep) ∧
      (∀ n, (n, lock.Action.Move) ∈ r.val → Moves request n = true) ⦄ := by
  apply WP.spec_mono (plan_spec declared locked request hfit)
  intro r hr
  rw [hr]
  refine ⟨?_, ?_⟩
  · intro n d a hdecl hlock ha
    rcases mem_planned.mp ha with ⟨q, hq, hstep⟩ | ⟨_, _, hnot⟩
    · obtain ⟨qn, qd⟩ := q
      simp only [stepOf, Prod.mk.injEq] at hstep
      obtain ⟨rfl, rfl⟩ := hstep
      have hqd : qd = d := by
        have h1 := lookup_of_mem hd hq
        have h2 := lookup_of_mem hd hdecl
        rw [h1] at h2
        exact Option.some.inj h2
      subst hqd
      rw [lookup_of_mem hl hlock]
      simp [act]
    · exact absurd (List.mem_map.mpr ⟨(n, d), hdecl, rfl⟩) hnot
  · intro n hn
    rcases mem_planned.mp hn with ⟨q, _, hstep⟩ | ⟨hdrop, _, _⟩
    · simp only [stepOf, Prod.mk.injEq] at hstep
      obtain ⟨rfl, hact⟩ := hstep
      exact act_move hact.symm
    · simp at hdrop

/-- `LOCK-2`, for `Complete`: no pin moves. -/
theorem plan_complete_moves_nothing (declared locked : Slice (U32 × U64))
    (hfit : declared.val.length + locked.val.length ≤ Usize.max)
    (hd : (names declared.val).Nodup) (hl : (names locked.val).Nodup) :
    lock.plan declared locked lock.Request.Complete ⦃ r =>
      ∀ p ∈ r.val, p.2 ≠ lock.Action.Move ⦄ := by
  apply WP.spec_mono (plan_minimal declared locked _ hfit hd hl)
  rintro r ⟨_, hmoved⟩ ⟨n, a⟩ hp hmove
  simp only at hmove
  subst hmove
  simpa [Moves] using hmoved n hp

/-- `LOCK-2`, for `Update(names)`: only the named tools move. -/
theorem plan_update_moves_named (declared locked : Slice (U32 × U64))
    (ns : alloc.vec.Vec U32)
    (hfit : declared.val.length + locked.val.length ≤ Usize.max)
    (hd : (names declared.val).Nodup) (hl : (names locked.val).Nodup) :
    lock.plan declared locked (lock.Request.Update ns) ⦃ r =>
      ∀ n, (n, lock.Action.Move) ∈ r.val → n ∈ ns.val ⦄ := by
  apply WP.spec_mono (plan_minimal declared locked _ hfit hd hl)
  rintro r ⟨_, hmoved⟩ n hn
  simpa [Moves] using hmoved n hn

/-- `LOCK-3`: the plan under `Complete` is settled exactly when the lock
already answers the manifest: the same tools, each with the spec it is
declared with. -/
theorem settled_iff (declared locked : Slice (U32 × U64))
    (hfit : declared.val.length + locked.val.length ≤ Usize.max)
    (hl : (names locked.val).Nodup) :
    (do
      let p ← lock.plan declared locked lock.Request.Complete
      lock.settled (alloc.vec.Vec.deref p)) ⦃ r =>
      r = true ↔ ∀ x, x ∈ declared.val ↔ x ∈ locked.val ⦄ := by
  apply WP.spec_bind (plan_spec declared locked _ hfit)
  intro p hp
  apply WP.spec_mono (settled_spec (alloc.vec.Vec.deref p))
  intro r hr
  simp only [alloc.vec.Vec.deref, Slice.from_val] at hr
  rw [hr, hp]
  constructor
  · intro hall
    -- every declared tool is locked with its spec
    have hdecl : ∀ n d, (n, d) ∈ declared.val → (n, d) ∈ locked.val := by
      intro n d hin
      have := hall _ (mem_planned.mpr (Or.inl ⟨(n, d), hin, rfl⟩))
      simp only [stepOf] at this
      exact lookup_mem (act_keep.mp this).1
    rintro ⟨n, d⟩
    refine ⟨hdecl n d, ?_⟩
    intro hin
    by_cases hn : n ∈ names declared.val
    · obtain ⟨⟨n', d'⟩, hq, hqn⟩ := List.mem_map.mp hn
      simp only at hqn
      subst hqn
      have h1 := lookup_of_mem hl (hdecl n' d' hq)
      have h2 := lookup_of_mem hl hin
      rw [h1] at h2
      rw [← Option.some.inj h2]
      exact hq
    · have := hall (n, lock.Action.Drop) (mem_planned.mpr
        (Or.inr ⟨rfl, List.mem_map.mpr ⟨(n, d), hin, rfl⟩, hn⟩))
      simp at this
  · intro hsame p hp
    rcases mem_planned.mp hp with ⟨⟨n, d⟩, hq, rfl⟩ | ⟨_, hlock, hnot⟩
    · simp only [stepOf]
      exact act_keep.mpr ⟨lookup_of_mem hl ((hsame (n, d)).mp hq), rfl⟩
    · obtain ⟨⟨n, d⟩, hq, hqn⟩ := List.mem_map.mp hlock
      simp only at hqn
      exact absurd (List.mem_map.mpr ⟨(n, d), (hsame (n, d)).mpr hq, hqn⟩) hnot

/-- LOCK-18: already-validated pins cannot pass a refused predecessor. -/
theorem publish_pin_spec (prior : Usize) :
    lock.publish_pin prior ⦃ publish => publish = true ↔ prior = 0#usize ⦄ := by
  simp [lock.publish_pin]

end Gripsack.Kernel.Lock
