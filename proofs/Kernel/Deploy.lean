import Extracted.GripsackKernel.Deploy
import Extracted.GripsackKernel.Deploy.Types
import Extracted.GripsackKernel.Ids
import Kernel.Ids

/-!
# The deployment decision (docs/spec/deploy.md)

Theorems over the Aeneas translation of `gripsack_kernel::deploy`.
-/

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Kernel.Deploy

attribute [local step] Digest.same_spec

/-! ## Permission bits

A permission word is read as octal digits: `p / 64 % 8` is the user's class,
`p / 8 % 8` the group's, `p % 8` that of others, and `p / 512` the three
special bits. In a class digit, `d / 2` is its read and write bits and `d % 2`
its execute bit. `crates/gripsack-kernel/tests/decide.rs` checks these against
the masks `0o077` and `0o111` on every value of the twelve bits. -/

/-- No bit for group or others. -/
def Private (p : U16) : Prop := p.val % 64 = 0

/-- Any of the three execute bits. -/
def Executable (p : U16) : Prop := p.val % 2 = 1 ∨ p.val / 8 % 2 = 1 ∨ p.val / 64 % 2 = 1

/-- `0644`, `0755`, `0600` or `0700`. -/
def Bits (exec priv : Bool) : Nat :=
  if priv then (if exec then 0o700 else 0o600) else (if exec then 0o755 else 0o644)

@[step]
theorem private_spec (p : U16) : deploy.private p ⦃ b => b = true ↔ Private p ⦄ := by
  unfold deploy.private Private
  step*

@[step]
theorem executable_spec (p : U16) : deploy.executable p ⦃ b => b = true ↔ Executable p ⦄ := by
  unfold deploy.executable Executable
  step*

@[step]
theorem bits_spec (exec priv : Bool) : deploy.bits exec priv ⦃ r => r.val = Bits exec priv ⦄ := by
  unfold deploy.bits Bits
  cases exec <;> cases priv <;> simp

theorem bits_identity (exec priv : Bool) (r : U16) (h : r.val = Bits exec priv) :
    (Executable r ↔ exec = true) ∧ (Private r ↔ priv = true) := by
  unfold Bits at h
  unfold Executable Private
  cases exec <;> cases priv <;> simp at h <;> simp [h]

/-- How `landing` changes one class digit: read and write stay, and the
execute bit is set exactly for an executable file that had it or can be read
by that class. -/
def Lands (exec : Bool) (before after : Nat) : Prop :=
  after / 2 = before / 2 ∧ (after % 2 = 1 ↔ exec = true ∧ (before % 2 = 1 ∨ 4 ≤ before))

/-- One class digit under `landing`. -/
@[step]
theorem class_spec (rwx : U16) (exec : Bool) (h : rwx.val < 8) :
    deploy.class rwx exec ⦃ r => r.val < 8 ∧ Lands exec rwx.val r.val ⦄ := by
  unfold deploy.class Lands
  cases exec
  · simp only [Bool.false_eq_true, ↓reduceIte]
    step*
    simp only [false_and, iff_false]
    scalar_tac
  · simp only [↓reduceIte, true_and]
    step*
    all_goals scalar_tac

/-- A word put together from its special bits and three class digits. -/
theorem digits (a u g o : Nat) (hu : u < 8) (hg : g < 8) (ho : o < 8) :
    (a * 512 + u * 64 + g * 8 + o) / 512 = a ∧ (a * 512 + u * 64 + g * 8 + o) / 64 % 8 = u ∧
      (a * 512 + u * 64 + g * 8 + o) / 8 % 8 = g ∧ (a * 512 + u * 64 + g * 8 + o) % 8 = o := by
  omega

theorem lands_zero {exec : Bool} {after : Nat} (h : Lands exec 0 after) : after = 0 := by
  obtain ⟨h1, h2⟩ := h
  have : ¬ after % 2 = 1 := fun h => by simpa using h2.mp h
  omega

/-- `DEP-9`: into absence a copy lands as `0644` or `0755`. Over a file it
keeps the special bits and every read and write bit, clears every execute bit
of a plain file, and gives an executable one execution only in a class that
can read. It never adds a read or a write bit, so a private file stays
private. -/
theorem landing_never_widens (standing : Option U16) (exec : Bool) :
    deploy.landing standing exec ⦃ r =>
      (standing = none → r.val = if exec then 0o755 else 0o644) ∧
      ∀ p, standing = some p →
        r.val / 512 = p.val / 512 ∧
        Lands exec (p.val / 64 % 8) (r.val / 64 % 8) ∧
        Lands exec (p.val / 8 % 8) (r.val / 8 % 8) ∧
        Lands exec (p.val % 8) (r.val % 8) ∧
        (Private p → Private r) ⦄ := by
  unfold deploy.landing
  cases standing with
  | none =>
    simp only
    step as ⟨ r, hr ⟩
    simp only [Bits] at hr
    cases exec <;> simp_all
  | some p =>
    simp only
    step as ⟨ i, hi ⟩
    step as ⟨ i1, hi1 ⟩
    step as ⟨ user, huser, hlu ⟩
    step as ⟨ i2, hi2 ⟩
    step as ⟨ i3, hi3 ⟩
    step as ⟨ group, hgroup, hlg ⟩
    step as ⟨ i4, hi4 ⟩
    step as ⟨ others, hothers, hlo ⟩
    step as ⟨ i5, hi5 ⟩
    step as ⟨ i6, hi6 ⟩
    step as ⟨ i7, hi7 ⟩
    step as ⟨ i8, hi8 ⟩
    step as ⟨ i9, hi9 ⟩
    step as ⟨ i10, hi10 ⟩
    step as ⟨ r, hr ⟩
    have hval : r.val = p.val / 512 * 512 + user.val * 64 + group.val * 8 + others.val := by
      scalar_tac
    obtain ⟨d1, d2, d3, d4⟩ := digits (p.val / 512) user.val group.val others.val huser hgroup hothers
    rw [← hval] at d1 d2 d3 d4
    have e1 : i1.val = p.val / 64 % 8 := by scalar_tac
    have e3 : i3.val = p.val / 8 % 8 := by scalar_tac
    have e4 : i4.val = p.val % 8 := by scalar_tac
    rw [e1] at hlu
    rw [e3] at hlg
    rw [e4] at hlo
    simp only [reduceCtorEq, IsEmpty.forall_iff, Option.some.injEq, forall_eq', true_and]
    rw [d1, d2, d3, d4]
    refine ⟨rfl, hlu, hlg, hlo, ?_⟩
    intro hp
    unfold Private at hp ⊢
    have z3 : p.val / 8 % 8 = 0 := by omega
    have z4 : p.val % 8 = 0 := by omega
    rw [z3] at hlg
    rw [z4] at hlo
    have := lands_zero hlg
    have := lands_zero hlo
    omega

/-- `DEP-9`: `written` has the entry's executable and private bit on every
input. It is what `landing` gives when that has them, and `0644`, `0755`,
`0600` or `0700` otherwise. -/
theorem written_is_the_entry (e : deploy.Entry) (standing : Option U16) :
    deploy.written e standing ⦃ r =>
      (Executable r ↔ e.exec = true) ∧ (Private r ↔ e.private = true) ∧
      ∃ landed, deploy.landing standing e.exec = ok landed ∧
        ((Executable landed ↔ e.exec = true) ∧ (Private landed ↔ e.private = true) → r = landed) ∧
        (¬ ((Executable landed ↔ e.exec = true) ∧ (Private landed ↔ e.private = true)) →
          r.val = Bits e.exec e.private) ⦄ := by
  unfold deploy.written
  obtain ⟨landed, hl, -⟩ := spec_exists_ok (landing_never_widens standing e.exec)
  simp only [hl]
  step as ⟨ b, hb ⟩
  have hexec : (Executable landed ↔ e.exec = true) ↔ b = e.exec := by
    rw [← hb]; cases b <;> cases e.exec <;> simp
  split_ifs with h1
  · step as ⟨ b1, hb1 ⟩
    have hpriv : (Private landed ↔ e.private = true) ↔ b1 = e.private := by
      rw [← hb1]; cases b1 <;> cases e.private <;> simp
    split_ifs with h2
    · simp only [WP.spec_ok]
      exact ⟨hexec.mpr h1, hpriv.mpr h2, fun _ _ => trivial,
        fun h => absurd ⟨hexec.mpr h1, hpriv.mpr h2⟩ h⟩
    · step as ⟨ r, hr ⟩
      obtain ⟨hx, hp⟩ := bits_identity _ _ r hr
      exact ⟨hx, hp, fun _ h => absurd (hpriv.mp h) h2, fun _ => hr⟩
  · step as ⟨ r, hr ⟩
    obtain ⟨hx, hp⟩ := bits_identity _ _ r hr
    exact ⟨hx, hp, fun h _ => absurd (hexec.mp h) h1, fun _ => hr⟩

/-- `DEP-9`: the standing mode for first adoption clears exactly other-write.
All higher bits (including the umask's group bits) and other-exec survive. -/
@[step]
theorem adoption_base_spec (p : U16) : deploy.adoption_base p ⦃ r =>
    r.val / 4 = p.val / 4 ∧ r.val % 4 = p.val % 2 ⦄ := by
  unfold deploy.adoption_base
  step* <;> scalar_tac

/-- Admission is possible only for a matching unmanaged copy or explicit
consent. Its privacy comes from the actual landing, never from source mode. -/
theorem copy_admission_spec (first same consent : Bool) (perm : U16) (exec : Bool) :
    deploy.copy_admission first same consent perm exec ⦃ r =>
      ∃ base landed, deploy.adoption_base perm = ok base ∧
      deploy.landing (some base) exec = ok landed ∧
      (∀ b, r = some b ↔ (consent = true ∨ first = true ∧ same = true ∧
        (landed ≠ perm ∨ ¬ (Executable perm ↔ exec = true))) ∧ (b = true ↔ Private landed)) ⦄ := by
  obtain ⟨base, hb, _⟩ := spec_exists_ok (adoption_base_spec perm)
  obtain ⟨landed, hl, _⟩ := spec_exists_ok (landing_never_widens (some base) exec)
  obtain ⟨x, hx, hX⟩ := spec_exists_ok (executable_spec perm)
  obtain ⟨p, hp, hP⟩ := spec_exists_ok (private_spec landed)
  have sameExec : (Executable perm ↔ exec = true) ↔ x = exec := by
    rw [← hX]; cases x <;> cases exec <;> simp
  have samePrivate (b : Bool) : (b = true ↔ Private landed) ↔ b = p := by
    rw [← hP]; cases b <;> cases p <;> simp
  unfold deploy.copy_admission
  simp [hb, hl, hx, hp, sameExec, samePrivate, bind_tc_ok]
  split_ifs <;> simp_all [WP.spec_ok]

@[step]
theorem copy_base_spec (t : deploy.Entry) (p : Option U16) : deploy.copy_base t p ⦃ r =>
    deploy.copy_base t p = ok r ∧
    (t.takeover = none → r = p) ∧ (p = none → r = none) ∧
    (∀ m, t.takeover ≠ none → p = some m → ∃ n, r = some n ∧
      n.val / 4 = m.val / 4 ∧ n.val % 4 = m.val % 2) ⦄ := by
  have h : deploy.copy_base t p ⦃ r =>
      (t.takeover = none → r = p) ∧ (p = none → r = none) ∧
      (∀ m, t.takeover ≠ none → p = some m → ∃ n, r = some n ∧
        n.val / 4 = m.val / 4 ∧ n.val % 4 = m.val % 2) ⦄ := by
    unfold deploy.copy_base
    cases p <;> cases h : t.takeover <;> simp [h] <;> step*
  obtain ⟨r, hr, hp⟩ := spec_exists_ok h
  rw [hr]
  exact (WP.spec_ok _).mpr ⟨rfl, hp⟩

/-! ## The predicates of the decision table -/

/-- The live object is the entry's file: its bytes, and the entry's private
bit. Any other permission bit may differ. -/
def Is (e : deploy.Entry) (l : deploy.Live) : Prop :=
  ∃ p, l = .Node e.object p ∧ (Private p ↔ e.private = true)

/-- The live object is exactly this file: its bytes and all twelve
permission bits. -/
def Exactly (k : deploy.Kept) (l : deploy.Live) : Prop := l = .Node k.object k.perm

/-- The live object is exactly this file, if there is one. -/
def IsKept (o : Option deploy.Kept) (l : deploy.Live) : Prop := ∃ k, o = some k ∧ Exactly k l

/-- The live object is exactly what the entry has a name for: its origin, or
what the switch takes over. -/
def Taken (e : deploy.Entry) (l : deploy.Live) : Prop := IsKept e.origin l ∨ IsKept e.takeover l

/-- Gripsack put the live object there: the stable link, the copy of `from`,
or a file that holds the block of `from`. -/
def Own (f : Option deploy.Entry) (l : deploy.Live) : Prop :=
  l = .Stable ∨ ∃ e, f = some e ∧ (Is e l ∨ l = .Span e.object)

/-- The destination is as the entry wants it. -/
def Met (e : deploy.Entry) (l : deploy.Live) : Prop :=
  match e.mode with
  | .Link => l = .Stable
  | .Copy => Is e l
  | .Block => l = .Span e.object

@[step]
theorem identical_spec (e : deploy.Entry) (l : deploy.Live) :
    deploy.identical e l ⦃ b => b = true ↔ Is e l ⦄ := by
  unfold deploy.identical Is
  cases l <;> simp only [WP.spec_ok, reduceCtorEq, false_and, exists_false, Bool.false_eq_true]
  rename_i o p
  step as ⟨ b, hb ⟩
  split_ifs with h
  · step as ⟨ b1, hb1 ⟩
    have ho := hb.mp h
    simp only [deploy.Live.Node.injEq, ho, true_and, exists_eq_left', decide_eq_true_eq]
    rw [← hb1]
    cases b1 <;> cases e.private <;> simp
  · have ho : ¬ e.object = o := fun h' => h (hb.mpr h')
    simp only [WP.spec_ok, Bool.false_eq_true, deploy.Live.Node.injEq, false_iff, not_exists,
      not_and]
    intro q h'
    exact absurd h'.1.symm ho

@[step]
theorem exactly_spec (k : deploy.Kept) (l : deploy.Live) :
    deploy.exactly k l ⦃ b => b = true ↔ Exactly k l ⦄ := by
  unfold deploy.exactly Exactly
  cases l <;> simp only [WP.spec_ok, reduceCtorEq, Bool.false_eq_true]
  rename_i o p
  step as ⟨ b, hb ⟩
  split_ifs with h
  · have ho := hb.mp h
    simp only [WP.spec_ok, decide_eq_true_eq, deploy.Live.Node.injEq, ho, true_and]
    exact eq_comm
  · have ho : ¬ k.object = o := fun h' => h (hb.mpr h')
    simp only [WP.spec_ok, Bool.false_eq_true, deploy.Live.Node.injEq, false_iff, not_and]
    intro h'
    exact absurd h'.symm ho

@[step]
theorem is_spec (o : Option deploy.Kept) (l : deploy.Live) :
    deploy.is o l ⦃ b => b = true ↔ IsKept o l ⦄ := by
  unfold deploy.is IsKept
  cases o with
  | none => simp
  | some k =>
    simp only [Option.some.injEq, exists_eq_left']
    step as ⟨ b, hb ⟩
    exact hb

@[step]
theorem taken_spec (e : deploy.Entry) (l : deploy.Live) :
    deploy.taken e l ⦃ b => b = true ↔ Taken e l ⦄ := by
  unfold deploy.taken Taken
  step as ⟨ b, hb ⟩
  split_ifs with h
  · simp [hb.mp h]
  · step as ⟨ b1, hb1 ⟩
    rw [hb1]
    exact ⟨Or.inr, fun h' => h'.resolve_left (fun h1 => h (hb.mpr h1))⟩

@[step]
theorem absent_spec (l : deploy.Live) : deploy.absent l ⦃ b => b = true ↔ l = .Absent ⦄ := by
  unfold deploy.absent
  cases l <;> simp

@[step]
theorem own_spec (f : Option deploy.Entry) (l : deploy.Live) :
    deploy.own f l ⦃ b => b = true ↔ Own f l ⦄ := by
  unfold deploy.own Own
  cases l with
  | Absent => simp [Is]
  | Stable => simp
  | Other => simp [Is]
  | Node o p =>
    cases f with
    | none => simp
    | some e =>
      simp only [reduceCtorEq, Option.some.injEq, exists_eq_left', false_or, or_false]
      step as ⟨ b, hb ⟩
      exact hb
  | Span d =>
    cases f with
    | none => simp
    | some e =>
      simp only [reduceCtorEq, Option.some.injEq, exists_eq_left', false_or, Is, false_and,
        exists_false, deploy.Live.Span.injEq]
      step as ⟨ b, hb ⟩
      rw [hb]
      exact eq_comm

@[step]
theorem met_spec (e : deploy.Entry) (l : deploy.Live) :
    deploy.met e l ⦃ b => b = true ↔ Met e l ⦄ := by
  unfold deploy.met Met
  cases e.mode with
  | Link => cases l <;> simp
  | Copy =>
    simp only
    step as ⟨ b, hb ⟩
    exact hb
  | Block =>
    cases l <;> simp only [WP.spec_ok, reduceCtorEq, Bool.false_eq_true]
    rename_i d
    step as ⟨ b, hb ⟩
    simp only [hb, deploy.Live.Span.injEq]
    exact eq_comm

/-! ## The decision -/

/-- `DEP-1`: `decide` writes only over what Gripsack may replace. Install is
returned only when nothing stands there, or the object is Gripsack's own, or
it already is the entry's file. Remove is returned only over Gripsack's own
object, and Restore only into absence or over it, with the origin. Displace is
returned only when the object is exactly the origin or what the switch takes
over, by its bytes and all twelve bits. -/
theorem decide_writes_only (f t : Option deploy.Entry) (l : deploy.Live) :
    deploy.decide f t l ⦃ a =>
      (a = .Install → ∃ e, t = some e ∧ (l = .Absent ∨ Own f l ∨ Is e l)) ∧
      (a = .Displace → ∃ e, t = some e ∧ Taken e l) ∧
      (a = .Remove → t = none ∧ Own f l) ∧
      (∀ k, a = .Restore k → t = none ∧ (∃ e, f = some e ∧ e.origin = some k) ∧
        (l = .Absent ∨ Own f l)) ⦄ := by
  unfold deploy.decide
  cases t with
  | none =>
    cases f with
    | none => simp
    | some old =>
      simp only
      cases hk : old.origin <;> simp only <;> step* <;> simp_all
  | some e =>
    simp only
    step* <;> simp_all

/-- What stands at the destination once the write `a` has been carried out:
an install or a displacement leaves the entry `met`, a removal leaves nothing,
and a restore leaves the origin, with all twelve bits. -/
def Carried (t : Option deploy.Entry) (a : deploy.Action) (l' : deploy.Live) : Prop :=
  match a with
  | .Install => ∃ e, t = some e ∧ Met e l'
  | .Displace => ∃ e, t = some e ∧ Met e l'
  | .Remove => l' = .Absent
  | .Restore k => l' = .Node k.object k.perm
  | .Nothing => False
  | .Unrestored _ => False
  | .Drift => False

/-- `DEP-2`: once an Install, a Displace, a Remove or a Restore has been
carried out, `decide` on what stands there returns Nothing. Drift and
Unrestored write nothing (`Converge.step_writes_as_decided`). -/
theorem decide_idempotent (f t : Option deploy.Entry) (l l' : deploy.Live) :
    deploy.decide f t l ⦃ a => Carried t a l' → deploy.decide f t l' = ok .Nothing ⦄ := by
  have hmet : ∀ e, t = some e → Met e l' → deploy.decide f t l' = ok .Nothing := by
    intro e ht h
    subst ht
    have hs : deploy.decide f (some e) l' ⦃ a => a = .Nothing ⦄ := by
      unfold deploy.decide
      simp only
      step*
    obtain ⟨a, ha, rfl⟩ := spec_exists_ok hs
    exact ha
  have hgone : ∀ old, t = none → f = some old → old.origin = none → l' = .Absent →
      deploy.decide f t l' = ok .Nothing := by
    intro old ht hf hk hl
    subst ht hf hl
    have hs : deploy.decide (some old) none .Absent ⦃ a => a = .Nothing ⦄ := by
      unfold deploy.decide
      simp only [hk]
      step*
      simp_all [Own, Is]
    obtain ⟨a, ha, rfl⟩ := spec_exists_ok hs
    exact ha
  have hback : ∀ old k, t = none → f = some old → old.origin = some k →
      l' = .Node k.object k.perm → deploy.decide f t l' = ok .Nothing := by
    intro old k ht hf hk hl
    subst ht hf hl
    have hs : deploy.decide (some old) none (.Node k.object k.perm) ⦃ a => a = .Nothing ⦄ := by
      unfold deploy.decide
      simp only [hk]
      step* <;> simp_all [Exactly]
    obtain ⟨a, ha, rfl⟩ := spec_exists_ok hs
    exact ha
  generalize (deploy.decide f t l' = ok deploy.Action.Nothing) = Q at hmet hgone hback ⊢
  unfold deploy.decide
  cases t with
  | none =>
    cases f with
    | none => simp [Carried]
    | some old =>
      simp only
      cases hk : old.origin <;> simp only <;> step* <;> simp_all [Carried]
  | some e =>
    simp only
    step* <;> simp_all [Carried]

/-- `DEP-10`: a live file whose private bit is not the entry's is not `own`,
`met` or `same`, whatever its bytes. `decide` writes there only when it is
exactly what `to` has a name for. -/
theorem decide_bits_are_identity (f t : Option deploy.Entry) (o : ids.Digest) (p : U16)
    (hf : ∀ e, f = some e → ¬ (Private p ↔ e.private = true))
    (ht : ∀ e, t = some e → ¬ (Private p ↔ e.private = true)) :
    deploy.decide f t (.Node o p) ⦃ a =>
      (a = .Nothing ∧ t = none) ∨ a = .Drift ∨ (∃ k, a = .Unrestored k) ∨
        (a = .Displace ∧ ∃ e, t = some e ∧ Taken e (.Node o p)) ⦄ := by
  have hsame : ∀ e, ¬ (Private p ↔ e.private = true) → ¬ Is e (.Node o p) := by
    rintro e hne ⟨q, hq, hp⟩
    cases hq
    exact hne hp
  have hown : ¬ Own f (.Node o p) := by
    rintro (h | ⟨e, he, h | h⟩)
    · cases h
    · exact hsame e (hf e he) h
    · cases h
  have hmet : ∀ e, ¬ (Private p ↔ e.private = true) → ¬ Met e (.Node o p) := by
    intro e hne h
    unfold Met at h
    cases hm : e.mode <;> simp only [hm, reduceCtorEq] at h
    exact hsame e hne h
  unfold deploy.decide
  cases t with
  | none =>
    cases f with
    | none => simp
    | some old =>
      simp only
      cases hk : old.origin <;> simp only <;> step*
  | some e =>
    simp only
    have h1 := hsame e (ht e rfl)
    have h2 := hmet e (ht e rfl)
    step*

/-- Two computations that decide equivalent propositions return the same. -/
theorem same_decision {x y : Result Bool} {P Q : Prop} (hx : x ⦃ b => b = true ↔ P ⦄)
    (hy : y ⦃ b => b = true ↔ Q ⦄) (h : P ↔ Q) : x = y := by
  obtain ⟨a, rfl, ha⟩ := spec_exists_ok hx
  obtain ⟨b, rfl, hb⟩ := spec_exists_ok hy
  congr
  cases a <;> cases b <;> simp_all

/-- `DEP-10`: two live files with one object whose permission bits agree on
`private` get the same action, whatever their other bits, unless one of them
is exactly the origin or the file taken over: that comparison is by all
twelve bits. -/
theorem decide_ignores_other_bits (f t : Option deploy.Entry) (o : ids.Digest) (p q : U16)
    (hpq : Private p ↔ Private q)
    (hk : ∀ e k, f = some e ∨ t = some e → e.origin = some k ∨ e.takeover = some k →
      k.object = o → k.perm ≠ p ∧ k.perm ≠ q) :
    deploy.decide f t (.Node o p) = deploy.decide f t (.Node o q) := by
  have his : ∀ e, Is e (.Node o p) ↔ Is e (.Node o q) := by
    intro e
    simp [Is, hpq]
  have hown : ∀ g, deploy.own g (.Node o p) = deploy.own g (.Node o q) := fun g =>
    same_decision (own_spec _ _) (own_spec _ _) (by simp [Own, his])
  have hmet : ∀ e, deploy.met e (.Node o p) = deploy.met e (.Node o q) := fun e =>
    same_decision (met_spec _ _) (met_spec _ _) (by unfold Met; cases e.mode <;> simp [his])
  have hsame : ∀ e, deploy.identical e (.Node o p) = deploy.identical e (.Node o q) := fun e =>
    same_decision (identical_spec _ _) (identical_spec _ _) (his e)
  have habsent : deploy.absent (.Node o p) = deploy.absent (.Node o q) := rfl
  have hexact : ∀ e k, f = some e ∨ t = some e → e.origin = some k ∨ e.takeover = some k →
      deploy.exactly k (.Node o p) = deploy.exactly k (.Node o q) := by
    intro e k he hd
    refine same_decision (exactly_spec _ _) (exactly_spec _ _) ?_
    simp only [Exactly, deploy.Live.Node.injEq]
    constructor
    · rintro ⟨rfl, rfl⟩
      exact absurd rfl (hk e k he hd rfl).1
    · rintro ⟨rfl, rfl⟩
      exact absurd rfl (hk e k he hd rfl).2
  unfold deploy.decide
  cases t with
  | none =>
    cases f with
    | none => rfl
    | some old =>
      simp only
      cases hd : old.origin with
      | none => simp only [hown]
      | some k => simp only [hown, hexact old k (Or.inl rfl) (Or.inl hd), habsent]
  | some e =>
    have htaken : deploy.taken e (.Node o p) = deploy.taken e (.Node o q) := by
      have hi : ∀ x, (x = e.origin ∨ x = e.takeover) →
          deploy.is x (.Node o p) = deploy.is x (.Node o q) := by
        intro x hx
        cases x with
        | none => rfl
        | some k =>
          simp only [deploy.is]
          exact hexact e k (Or.inr rfl) (hx.imp Eq.symm Eq.symm)
      simp only [deploy.taken, hi _ (Or.inl rfl), hi _ (Or.inr rfl)]
    simp only [hown, hmet, hsame, habsent, htaken]

/-! ## What converge may discard, and what it must record -/

/-- The entry names the object: it is the entry's file, or exactly its
origin. -/
def Named (e : Option deploy.Entry) (l : deploy.Live) : Prop :=
  ∃ x, e = some x ∧ (Is x l ∨ IsKept x.origin l)

/-- The switch to the entry takes exactly this object over. -/
def Consented (e : Option deploy.Entry) (l : deploy.Live) : Prop :=
  ∃ x, e = some x ∧ IsKept x.takeover l

/-- The destination is a block in a file of the user's. -/
def IsBlock (e : Option deploy.Entry) : Prop := ∃ x, e = some x ∧ x.mode = .Block

/-- An object that came out of a destination is known: the stable link, or a
file that `from` or `to` names, or that this switch takes over. At a block
destination nothing is known: the file is the user's. -/
def Known (f t : Option deploy.Entry) (out : deploy.Live) : Prop :=
  ¬ IsBlock f ∧ ¬ IsBlock t ∧ (out = .Stable ∨ Named f out ∨ Named t out ∨ Consented t out)

@[step]
theorem named_spec (e : Option deploy.Entry) (l : deploy.Live) :
    deploy.named e l ⦃ b => b = true ↔ Named e l ⦄ := by
  unfold deploy.named Named
  cases e with
  | none => simp
  | some x =>
    simp only [Option.some.injEq, exists_eq_left']
    step*

@[step]
theorem consented_spec (e : Option deploy.Entry) (l : deploy.Live) :
    deploy.consented e l ⦃ b => b = true ↔ Consented e l ⦄ := by
  unfold deploy.consented Consented
  cases e with
  | none => simp
  | some x =>
    simp only [Option.some.injEq, exists_eq_left']
    step*

@[step]
theorem block_spec (e : Option deploy.Entry) :
    deploy.block e ⦃ b => b = true ↔ IsBlock e ⦄ := by
  unfold deploy.block IsBlock
  cases e with
  | none => simp
  | some x =>
    simp only [Option.some.injEq, exists_eq_left']
    cases x.mode <;> simp

/-- `DEP-7`: what `known` admits. -/
@[step]
theorem known_spec (f t : Option deploy.Entry) (out : deploy.Live) :
    deploy.known f t out ⦃ b => b = true ↔ Known f t out ⦄ := by
  unfold deploy.known Known
  step as ⟨ b, hb ⟩
  split_ifs with h
  · simp_all
  · step as ⟨ b1, hb1 ⟩
    split_ifs with h1
    · simp_all
    · cases out with
      | Absent => simp_all [Named, Consented, Is, IsKept, Exactly]
      | Stable => simp_all
      | Other => simp_all [Named, Consented, Is, IsKept, Exactly]
      | Span d => simp_all [Named, Consented, Is, IsKept, Exactly]
      | Node o p =>
        simp only
        step*

/-- The switch to `to` takes `k` over, and `k` is not the origin: nothing but
its record will name it. -/
def Evicted (t : Option deploy.Entry) (k : deploy.Kept) : Prop :=
  ∃ y, t = some y ∧ y.takeover = some k ∧ y.origin ≠ some k

@[step]
theorem same_kept_spec (o : Option deploy.Kept) (k : deploy.Kept) :
    deploy.same_kept o k ⦃ b => b = true ↔ o = some k ⦄ := by
  unfold deploy.same_kept
  cases o with
  | none => simp
  | some c =>
    simp only [Option.some.injEq]
    step as ⟨ b, hb ⟩
    obtain ⟨co, cp⟩ := c
    obtain ⟨ko, kp⟩ := k
    simp only [deploy.Kept.mk.injEq] at hb ⊢
    split_ifs with h <;> simp_all

/-- `DEP-62`: `evicted` is exactly what a take-over evicts that is not the
origin. Origin and eviction are never confused: the first take-over of a path
evicts nothing, and a later one always leaves a record. -/
theorem evicted_iff (t : Option deploy.Entry) :
    deploy.evicted t ⦃ r => ∀ k, r = some k ↔ Evicted t k ⦄ := by
  unfold deploy.evicted Evicted
  cases t with
  | none => simp
  | some y =>
    simp only
    cases hd : y.takeover with
    | none => simp [hd]
    | some kept =>
      simp only
      step as ⟨ b, hb ⟩
      split_ifs with h
      · simp only [WP.spec_ok, reduceCtorEq, false_iff]
        rintro k ⟨y', hy, hk, hne⟩
        cases hy
        rw [hd] at hk
        cases hk
        exact hne (hb.mp h)
      · simp only [WP.spec_ok]
        intro k
        constructor
        · intro hk
          rw [Option.some.injEq] at hk
          subst hk
          exact ⟨y, rfl, hd, fun h' => h (hb.mpr h')⟩
        · rintro ⟨y', hy, hk, hne⟩
          cases hy
          rw [hd] at hk
          exact hk

/-- `evicted` returns what the switch evicts, and nothing exactly when it
evicts nothing. -/
@[step]
theorem evicted_spec (t : Option deploy.Entry) :
    deploy.evicted t ⦃ r =>
      (∀ k, r = some k → Evicted t k) ∧ (r = none → ∀ k, ¬ Evicted t k) ⦄ := by
  refine WP.spec_mono (evicted_iff t) ?_
  intro r h
  exact ⟨fun k hk => (h k).mp hk, fun hn k hd => by simpa [hn] using (h k).mpr hd⟩

/-- `DEP-4`: `carry` changes nothing but `origin`. An origin the ledger holds,
or its absence, is the entry's whatever the switch and whatever is taken
over. -/
theorem carry_keeps_origin (h : deploy.Held) (t : deploy.Entry) :
    deploy.carry h t ⦃ r =>
      r.mode = t.mode ∧ r.object = t.object ∧ r.exec = t.exec ∧ r.private = t.private ∧
      r.takeover = t.takeover ∧
      (∀ k, h = .Node k → r.origin = some k) ∧ (h = .Absent → r.origin = none) ∧
      (h = .Never → r = t) ⦄ := by
  unfold deploy.carry
  cases h <;> simp

/-- What the ledger holds once the origin of an entry is written to it. -/
def heldOf : Option deploy.Kept → deploy.Held
  | none => .Absent
  | some k => .Node k

/-- `DEP-4`: while a path is managed its origin does not change. Whatever two
switches ask for, and in whatever order, the second reads the ledger the first
wrote and gets the same origin. -/
theorem origin_immutable_while_managed (h : deploy.Held) (t u : deploy.Entry) :
    ∃ r s, deploy.carry h t = ok r ∧ deploy.carry (heldOf r.origin) u = ok s ∧
      s.origin = r.origin := by
  unfold deploy.carry
  cases h with
  | Never => cases ho : t.origin <;> simp [heldOf, ho]
  | Absent => simp [heldOf]
  | Node k => simp [heldOf]

/-- `DEP-62`: a second take-over at a managed path leaves the origin alone, and
evicts the user's edit: a record is owed for it. -/
theorem double_displace_preserves_origin (o : Option deploy.Kept) (k : deploy.Kept)
    (t : deploy.Entry) (ht : t.takeover = some k) (hne : o ≠ some k) :
    ∃ r, deploy.carry (heldOf o) t = ok r ∧ r.origin = o ∧ Evicted (some r) k := by
  unfold deploy.carry
  cases o with
  | none => exact ⟨_, rfl, rfl, _, rfl, ht, by simp⟩
  | some x => exact ⟨_, rfl, rfl, _, rfl, ht, hne⟩

/-- `DEP-59`: stage takes as the origin, without consent, exactly a file or
link at a path Gripsack never had, when the switch goes ahead over it, and
never an object Gripsack put there itself. -/
theorem keeps_spec (h : deploy.Held) (f : Option deploy.Entry) (l : deploy.Live)
    (a : deploy.Action) :
    deploy.keeps h f l a ⦃ r => r = true ↔
      ¬ Own f l ∧ h = .Never ∧ (∃ o p, l = .Node o p) ∧ (a = .Nothing ∨ a = .Install) ⦄ := by
  unfold deploy.keeps
  step with own_spec as ⟨ b, hb ⟩
  cases b
  · have hno : ¬ Own f l := fun h => by simpa using hb.mpr h
    cases l <;> cases h <;> cases a <;> simp [hno]
  · have hyes : Own f l := hb.mp rfl
    simp [hyes]

/-- `DEP-59`: undo is exact. When a path is no longer managed and nobody has
touched it since, its origin is put back with all twelve bits, or stands there
already. In particular an origin is never removed. -/
theorem recorded_returns (e : deploy.Entry) (k : deploy.Kept) (l : deploy.Live)
    (hk : e.origin = some k) (hl : l = .Absent ∨ Own (some e) l) :
    deploy.decide (some e) none l ⦃ a =>
      a = .Restore k ∨ (a = .Nothing ∧ Exactly k l) ⦄ := by
  unfold deploy.decide
  simp only [hk]
  step* <;> simp_all

/-- `PRIV-2`: an entry's object is published under the shared root exactly
when the entry is a link. -/
theorem area_shared_iff_link (mode : deploy.Mode) :
    deploy.area mode ⦃ a => a = .Shared ↔ mode = .Link ⦄ := by
  unfold deploy.area
  cases mode <;> simp

/-! ## The manifest and the worklist -/

attribute [local instance] Classical.propDecidable

@[step]
theorem DestId.same_spec (a b : ids.DestId) : ids.DestId.same a b ⦃ r => r = true ↔ a = b ⦄ := by
  unfold ids.DestId.same
  obtain ⟨x⟩ := a
  obtain ⟨y⟩ := b
  simp

@[step]
theorem DestId.value_spec (a : ids.DestId) : ids.DestId.value a ⦃ r => r = a.index ⦄ := by
  unfold ids.DestId.value
  simp

@[simp]
theorem deref_val {α : Type} (v : alloc.vec.Vec α) : (alloc.vec.Vec.deref v).val = v.val := by
  simp [alloc.vec.Vec.deref]

/-- The destinations of a manifest, in its order. -/
def Dests (m : deploy.Manifest) : List ids.DestId := m.slots.val.map (·.dest)

/-- The destinations only `f` has, in its order. -/
noncomputable def Removed (f t : deploy.Manifest) : List ids.DestId :=
  (f.slots.val.filter (fun s => decide (s.dest ∉ Dests t))).map (·.dest)

theorem mem_removed (f t : deploy.Manifest) (d : ids.DestId) :
    d ∈ Removed f t ↔ d ∈ Dests f ∧ d ∉ Dests t := by
  unfold Removed
  simp only [List.mem_map, List.mem_filter, decide_eq_true_eq, Dests]
  constructor
  · rintro ⟨s, ⟨hs, hn⟩, rfl⟩
    exact ⟨⟨s, hs, rfl⟩, hn⟩
  · rintro ⟨⟨s, hs, rfl⟩, hn⟩
    exact ⟨s, ⟨hs, hn⟩, rfl⟩

/-- Slots are in strictly ascending order of destination. -/
def Ascending (slots : List deploy.Slot) : Prop :=
  ∀ j (h : j < slots.length), 0 < j → slots[j - 1].dest.index.val < slots[j].dest.index.val

/-- Ascending slots name every destination once. -/
theorem ascending_nodup {l : List deploy.Slot} (h : Ascending l) : (l.map (·.dest)).Nodup := by
  have mono : ∀ j (hj : j < l.length) i, i < j →
      ∃ hi : i < l.length, l[i].dest.index.val < l[j].dest.index.val := by
    intro j
    induction j with
    | zero => intro _ i hi; omega
    | succ n ih =>
      intro hj i hi
      have hstep := h (n + 1) hj (by omega)
      simp only [Nat.add_sub_cancel] at hstep
      by_cases hin : i = n
      · subst hin
        exact ⟨by omega, hstep⟩
      · obtain ⟨hi', hlt⟩ := ih (by omega) i (by omega)
        exact ⟨hi', by omega⟩
  rw [List.Nodup, List.pairwise_iff_getElem]
  intro i j hi hj hij heq
  simp only [List.length_map] at hi hj
  simp only [List.getElem_map] at heq
  obtain ⟨_, hlt⟩ := mono j hj i hij
  rw [heq] at hlt
  omega

theorem ascending_spec (slots : Slice deploy.Slot) :
    deploy.ascending slots ⦃ r => r = true ↔ Ascending slots.val ⦄ := by
  unfold deploy.ascending deploy.ascending_loop
  apply loop.spec_decr_nat (fun i : Usize => slots.val.length - i.val)
    (fun i : Usize => 1 ≤ i.val ∧ ∀ j (h : j < slots.val.length), 0 < j → j < i.val →
      slots.val[j - 1].dest.index.val < slots.val[j].dest.index.val)
  · intro i ⟨hi, hprefix⟩
    unfold deploy.ascending_loop.body
    dsimp only
    by_cases hlt : i < slots.len
    · simp only [hlt, ↓reduceIte]
      have hlt' : i.val < slots.val.length := by scalar_tac
      step as ⟨ i2, hi2 ⟩
      have hi2' : i2.val = i.val - 1 := hi2
      step as ⟨ x, hx ⟩
      step as ⟨ a, ha ⟩
      step as ⟨ y, hy ⟩
      step as ⟨ b, hb ⟩
      simp only [hi2'] at hx
      by_cases hge : a ≥ b
      · simp only [hge, ↓reduceIte, WP.spec_ok, Bool.false_eq_true, false_iff]
        intro hasc
        have := hasc i.val hlt' (by omega)
        rw [← hx, ← hy, ← ha, ← hb] at this
        scalar_tac
      · simp only [hge, ↓reduceIte]
        step as ⟨ i5, hi5 ⟩
        refine ⟨by scalar_tac, ?_, by scalar_tac⟩
        intro j hj hpos hji
        by_cases hlt'' : j < i.val
        · exact hprefix j hj hpos hlt''
        · have : j = i.val := by scalar_tac
          subst this
          rw [← hx, ← hy, ← ha, ← hb]
          scalar_tac
    · simp only [hlt, ↓reduceIte, WP.spec_ok, true_iff]
      intro j hj hpos
      exact hprefix j hj hpos (by scalar_tac)
  · refine ⟨by simp, ?_⟩
    intro j _ hpos hj
    simp at hj
    omega

/-- A manifest is admitted exactly when its slots ascend, and then it names
every destination once. -/
theorem Manifest.new_spec (slots : alloc.vec.Vec deploy.Slot) (rest : ids.Digest) :
    deploy.Manifest.new slots rest ⦃ r =>
      (r = none ↔ ¬ Ascending slots.val) ∧
      ∀ m, r = some m → m.slots = slots ∧ m.rest = rest ∧ m.vacant = false ∧ (Dests m).Nodup ⦄ := by
  unfold deploy.Manifest.new
  step with ascending_spec as ⟨ b, hb ⟩
  have hb' : b = true ↔ Ascending slots.val := by simpa using hb
  split_ifs with h
  · simp only [WP.spec_ok, reduceCtorEq, false_iff, not_not, Option.some.injEq]
    refine ⟨hb'.mp h, ?_⟩
    rintro m rfl
    exact ⟨rfl, rfl, rfl, ascending_nodup (hb'.mp h)⟩
  · simp only [WP.spec_ok, true_iff]
    exact ⟨fun h' => h (hb'.mpr h'), fun m hm => by cases hm⟩

/-- The first slot of a destination, if any. -/
theorem position_spec (slots : Slice deploy.Slot) (d : ids.DestId) :
    deploy.position slots d ⦃ r =>
      (r = none → d ∉ slots.val.map (·.dest)) ∧
      ∀ i, r = some i → ∃ h : i.val < slots.val.length, slots.val[i.val].dest = d ⦄ := by
  unfold deploy.position deploy.position_loop
  apply loop.spec_decr_nat (fun i : Usize => slots.val.length - i.val)
    (fun i : Usize => ∀ j (hj : j < slots.val.length), j < i.val → slots.val[j].dest ≠ d)
  · intro i hprefix
    unfold deploy.position_loop.body
    dsimp only
    by_cases hlt : i < slots.len
    · simp only [hlt, ↓reduceIte]
      have hlt' : i.val < slots.val.length := by scalar_tac
      step as ⟨ s, hs ⟩
      step as ⟨ b, hb ⟩
      by_cases hbt : b = true
      · simp only [hbt, ↓reduceIte, WP.spec_ok]
        refine ⟨nofun, ?_⟩
        intro i' hi'
        cases hi'
        exact ⟨hlt', by rw [← hs]; exact hb.mp hbt⟩
      · simp only [hbt, Bool.false_eq_true, ↓reduceIte]
        step as ⟨ i2, hi2 ⟩
        refine ⟨?_, by scalar_tac⟩
        intro j hj hji
        by_cases hlt'' : j < i.val
        · exact hprefix j hj hlt''
        · have : j = i.val := by scalar_tac
          subst this
          rw [← hs]
          exact fun h => hbt (hb.mpr h)
    · simp only [hlt, ↓reduceIte, WP.spec_ok]
      refine ⟨fun _ => ?_, fun i' h => by cases h⟩
      rw [List.mem_map]
      rintro ⟨s, hs, rfl⟩
      obtain ⟨k, hk, rfl⟩ := List.getElem_of_mem hs
      exact hprefix k hk (by scalar_tac) rfl
  · intro j hj hji
    simp at hji

@[step]
theorem lacks_spec (slots : Slice deploy.Slot) (d : ids.DestId) :
    deploy.lacks slots d ⦃ b => b = true ↔ d ∉ slots.val.map (·.dest) ⦄ := by
  unfold deploy.lacks
  step with position_spec as ⟨ o, h1, h2 ⟩
  cases o with
  | none => simpa using h1 rfl
  | some i =>
    obtain ⟨h, hd⟩ := h2 i rfl
    have : d ∈ slots.val.map (·.dest) := List.mem_map.mpr ⟨_, List.getElem_mem h, hd⟩
    simpa using this

/-- The entry of a destination: none exactly when the manifest does not name
it, and otherwise the entry of one of its slots. -/
theorem Manifest.entry_spec (m : deploy.Manifest) (d : ids.DestId) :
    deploy.Manifest.entry m d ⦃ r =>
      (r = none ↔ d ∉ Dests m) ∧
      ∀ e, r = some e → ({ dest := d, entry := e } : deploy.Slot) ∈ m.slots.val ⦄ := by
  unfold deploy.Manifest.entry
  step with position_spec as ⟨ o, h1, h2 ⟩
  cases o with
  | none =>
    simp only [WP.spec_ok, true_iff, reduceCtorEq, IsEmpty.forall_iff, implies_true, and_true]
    simpa [Dests] using h1 rfl
  | some i =>
    obtain ⟨h, hd⟩ := h2 i rfl
    simp only [deref_val] at h hd
    simp only
    step as ⟨ s, hs ⟩
    have hmem : s ∈ m.slots.val := by
      rw [hs]
      exact List.getElem_mem _
    have hdest : s.dest = d := by
      rw [hs]
      simpa using hd
    refine ⟨?_, ?_⟩
    · simp only [reduceCtorEq, false_iff, not_not, Dests]
      exact List.mem_map.mpr ⟨s, hmem, hdest⟩
    · intro e he
      cases he
      rw [← hdest]
      exact hmem

/-- A loop over a list that appends `g x` for each `x` with `keep x`, in
order, to what it was given. -/
theorem append_spec {α β γ : Type} (xs : List γ) (keep : γ → Bool) (g : γ → α)
    (ret : alloc.vec.Vec α → β) (acc0 : alloc.vec.Vec α)
    (body : alloc.vec.Vec α × Usize → Result (ControlFlow (alloc.vec.Vec α × Usize) β))
    (hbody : ∀ (acc : alloc.vec.Vec α) (i : Usize), acc.val.length ≤ acc0.val.length + i.val →
      body (acc, i) ⦃ r =>
        (xs.length ≤ i.val ∧ r = .done (ret acc)) ∨
        (∃ h : i.val < xs.length, ∃ (acc' : alloc.vec.Vec α) (i' : Usize), r = .cont (acc', i') ∧
          i'.val = i.val + 1 ∧
          acc'.val = if keep xs[i.val] then acc.val ++ [g xs[i.val]] else acc.val) ⦄) :
    loop body (acc0, 0#usize) ⦃ r =>
      ∃ acc, r = ret acc ∧ acc.val = acc0.val ++ (xs.filter keep).map g ⦄ := by
  apply loop.spec_decr_nat (fun s : alloc.vec.Vec α × Usize => xs.length - s.2.val)
    (fun s : alloc.vec.Vec α × Usize => s.1.val.length ≤ acc0.val.length + s.2.val ∧
      s.2.val ≤ xs.length ∧ s.1.val = acc0.val ++ ((xs.take s.2.val).filter keep).map g)
  · rintro ⟨acc, i⟩ ⟨hlen, hin, hacc⟩
    dsimp only at hlen hin hacc
    refine WP.spec_mono (hbody acc i hlen) ?_
    rintro r (⟨hn, rfl⟩ | ⟨hn, acc', i', rfl, hi', hacc'⟩)
    · have : i.val = xs.length := by omega
      dsimp only
      refine ⟨acc, rfl, ?_⟩
      rw [hacc, this, List.take_length]
    · dsimp only
      refine ⟨⟨?_, by omega, ?_⟩, by omega⟩
      · rw [hacc']
        split_ifs <;> (try simp) <;> omega
      · rw [hacc', hi', List.take_succ_eq_append_getElem hn, List.filter_append, List.map_append,
          hacc]
        by_cases hp : keep xs[i.val] <;> simp [hp]
  · simp

theorem ascending_lt {slots : List deploy.Slot} (ha : Ascending slots)
    {i j : Nat} (hi : i < slots.length) (hj : j < slots.length) (hij : i < j) :
    slots[i].dest.index.val < slots[j].dest.index.val := by
  obtain ⟨d, rfl⟩ := Nat.exists_eq_add_of_le (Nat.succ_le_of_lt hij)
  induction d with
  | zero =>
    have hstep := ha (i + 1) hj (by omega)
    simpa using hstep
  | succ d ih =>
    have hprev : i + 1 + d < slots.length := by omega
    have hstep := ha (i + 1 + d + 1) hj (by omega)
    have heq : i + 1 + d + 1 - 1 = i + 1 + d := by omega
    simp only [heq] at hstep
    exact Nat.lt_trans (ih hprev (by omega)) hstep

/-- Advancing an index in a slot slice past every destination strictly smaller
    than `target`. -/
theorem advance_slot_index_spec (slots : Slice deploy.Slot) (j : Usize) (target : U32)
    (hj : j.val ≤ slots.val.length)
    (hpre : ∀ k (hk : k < slots.val.length), k < j.val → slots.val[k].dest.index.val < target.val) :
    deploy.advance_slot_index slots j target ⦃ j' =>
      j.val ≤ j'.val ∧ j'.val ≤ slots.val.length ∧
      (∀ k (hk : k < slots.val.length), k < j'.val → slots.val[k].dest.index.val < target.val) ∧
      (∀ (h : j'.val < slots.val.length), target.val ≤ slots.val[j'.val].dest.index.val) ⦄ := by
  unfold deploy.advance_slot_index deploy.advance_slot_index_loop
  apply loop.spec_decr_nat (fun k : Usize => slots.val.length - k.val)
    (fun k : Usize => j.val ≤ k.val ∧ k.val ≤ slots.val.length ∧
      ∀ m (hm : m < slots.val.length), m < k.val → slots.val[m].dest.index.val < target.val)
  · intro k ⟨hjk, hklen, hpre⟩
    unfold deploy.advance_slot_index_loop.body
    dsimp only
    by_cases hlt : k < slots.len
    · simp only [hlt, ↓reduceIte]
      have hlt' : k.val < slots.val.length := by scalar_tac
      step as ⟨ s, hs ⟩
      step as ⟨ v, hv ⟩
      by_cases hvlt : v < target
      · simp only [hvlt, ↓reduceIte]
        step as ⟨ k1, hk1 ⟩
        refine ⟨by scalar_tac, by scalar_tac, ?_, by scalar_tac⟩
        intro m hm hmk
        by_cases hm' : m < k.val
        · exact hpre m hm hm'
        · have : m = k.val := by scalar_tac
          subst this
          rw [← hs, ← hv]
          scalar_tac
      · simp only [hvlt, ↓reduceIte, WP.spec_ok]
        refine ⟨hjk, hklen, hpre, fun _ => ?_⟩
        rw [← hs, ← hv]
        scalar_tac
    · simp only [hlt, ↓reduceIte, WP.spec_ok]
      have heq : k.val = slots.val.length := by scalar_tac
      exact ⟨hjk, hklen, hpre, fun h => by omega⟩
  · exact ⟨Nat.le_refl _, hj, hpre⟩

/-- In a strictly ascending slot list, a destination `d` lies at the first index
    `j` with `slots[j].dest ≥ d` iff `d` appears anywhere in `slots`. -/
theorem ascending_mem_iff_at {slots : List deploy.Slot} (ha : Ascending slots)
    {j : Nat} (hj : j ≤ slots.length) (d : ids.DestId)
    (hbefore : ∀ k (hk : k < slots.length), k < j → slots[k].dest.index.val < d.index.val)
    (hat : ∀ (h : j < slots.length), d.index.val ≤ slots[j].dest.index.val) :
    d ∈ slots.map (·.dest) ↔ ∃ h : j < slots.length, slots[j].dest = d := by
  constructor
  · intro hmem
    rw [List.mem_map] at hmem
    obtain ⟨s, hs, rfl⟩ := hmem
    obtain ⟨k, hk, rfl⟩ := List.getElem_of_mem hs
    rcases Nat.lt_trichotomy k j with hlt | rfl | hgt
    · exact absurd (hbefore k hk hlt) (Nat.lt_irrefl _)
    · exact ⟨hk, rfl⟩
    · have hjlt : j < slots.length := Nat.lt_trans hgt hk
      have h1 := hat hjlt
      have h2 := ascending_lt ha hjlt hk hgt
      omega
  · rintro ⟨h, rfl⟩
    exact List.mem_map.mpr ⟨slots[j], List.getElem_mem h, rfl⟩

theorem worklist_sorted_spec (f t : deploy.Manifest)
    (hroom : f.slots.val.length + t.slots.val.length ≤ Usize.max)
    (hf : Ascending f.slots.val) (ht : Ascending t.slots.val) :
    deploy.worklist_sorted (alloc.vec.Vec.deref f.slots) (alloc.vec.Vec.deref t.slots) ⦃ out =>
      out.val = Removed f t ++ Dests t ⦄ := by
  unfold deploy.worklist_sorted
  have h0 : deploy.worklist_sorted_loop0 (alloc.vec.Vec.deref f.slots) (alloc.vec.Vec.deref t.slots)
      (alloc.vec.Vec.new ids.DestId) 0#usize 0#usize ⦃ out => out.val = Removed f t ⦄ := by
    unfold deploy.worklist_sorted_loop0
    apply loop.spec_decr_nat
      (fun s : alloc.vec.Vec ids.DestId × Usize × Usize => f.slots.val.length - s.2.1.val)
      (fun s : alloc.vec.Vec ids.DestId × Usize × Usize =>
        s.2.1.val ≤ f.slots.val.length ∧ s.2.2.val ≤ t.slots.val.length ∧
        s.1.val.length ≤ s.2.1.val ∧
        s.1.val = ((f.slots.val.take s.2.1.val).filter (fun x => decide (x.dest ∉ Dests t))).map (·.dest) ∧
        (∀ k (hk : k < t.slots.val.length), k < s.2.2.val →
          ∀ (hi : s.2.1.val < f.slots.val.length), t.slots.val[k].dest.index.val < f.slots.val[s.2.1.val].dest.index.val))
    · rintro ⟨out, i, j⟩ ⟨hi, hj, hlen, hout, hjpre⟩
      dsimp only at hi hj hlen hout hjpre
      unfold deploy.worklist_sorted_loop0.body
      dsimp only
      have hfl : (alloc.vec.Vec.deref f.slots).len.val = f.slots.val.length := by simp
      have htl : (alloc.vec.Vec.deref t.slots).len.val = t.slots.val.length := by simp
      by_cases hlt : i < (alloc.vec.Vec.deref f.slots).len
      · simp only [hlt, ↓reduceIte]
        have hlt' : i.val < f.slots.val.length := by scalar_tac
        step as ⟨ s, hs ⟩
        step as ⟨ v, hv ⟩
        have hpre_i : ∀ k (hk : k < (alloc.vec.Vec.deref t.slots).val.length), k < j.val →
            (alloc.vec.Vec.deref t.slots).val[k].dest.index.val < v.val := by
          intro k hk hkj
          simp only [deref_val] at hk ⊢
          rw [hv, hs]
          simp only [deref_val]
          exact hjpre k hk hkj hlt'
        apply WP.spec_bind (advance_slot_index_spec (alloc.vec.Vec.deref t.slots) j v (by simpa using hj) hpre_i)
        intro j1 ⟨hj_le, hj1_len, hbefore1, hat1⟩
        simp only [deref_val] at hj1_len hbefore1 hat1
        have hbefore_d : ∀ k (hk : k < t.slots.val.length), k < j1.val →
            t.slots.val[k].dest.index.val < s.dest.index.val := by
          intro k hk hkj; rw [← hv]; exact hbefore1 k hk hkj
        have hat_d : ∀ (h : j1.val < t.slots.val.length),
            s.dest.index.val ≤ t.slots.val[j1.val].dest.index.val := by
          intro h; rw [← hv]; exact hat1 h
        have hmem_iff := ascending_mem_iff_at ht hj1_len s.dest hbefore_d hat_d
        have habs_step :
            (if j1 < (alloc.vec.Vec.deref t.slots).len then
              do
              let s1 ← Slice.index_usize (alloc.vec.Vec.deref t.slots) j1
              let b ← ids.DestId.same s1.dest s.dest
              ok (!b)
            else ok true) ⦃ absent => absent = true ↔ s.dest ∉ Dests t ⦄ := by
          by_cases hj1lt : j1 < (alloc.vec.Vec.deref t.slots).len
          · simp only [hj1lt, ↓reduceIte]
            have hj1lt' : j1.val < t.slots.val.length := by scalar_tac
            step as ⟨ s1, hs1 ⟩
            step as ⟨ b, hb ⟩
            simp only [WP.spec_ok, Bool.not_eq_true', Dests]
            rw [hmem_iff]
            have hs1' : s1 = t.slots.val[j1.val] := by simpa [deref_val] using hs1
            constructor
            · rintro hbf ⟨_, hdest⟩
              have hbtrue : b = true := hb.mpr (by rw [hs1', hdest])
              rw [hbtrue] at hbf; cases hbf
            · intro hnot
              cases hbval : b with
              | false => rfl
              | true =>
                exfalso
                apply hnot
                exact ⟨hj1lt', by rw [← hs1']; exact hb.mp hbval⟩
          · simp only [hj1lt, ↓reduceIte, WP.spec_ok, true_iff, Dests]
            have hge : t.slots.val.length ≤ j1.val := by scalar_tac
            rw [hmem_iff]
            rintro ⟨h, _⟩
            omega
        apply WP.spec_bind habs_step
        intro absent habs
        have hroom' : out.val.length < Usize.max := by scalar_tac
        have hpush_step :
            (if absent = true then alloc.vec.Vec.push out s.dest else ok out) ⦃ out1 =>
              out1.val.length ≤ i.val + 1 ∧
              out1.val = ((f.slots.val.take (i.val + 1)).filter (fun x => decide (x.dest ∉ Dests t))).map (·.dest) ⦄ := by
          have hs' : s = f.slots.val[i.val] := by simpa [deref_val] using hs
          by_cases ha : absent = true
          · simp only [ha, ↓reduceIte]
            step as ⟨ out1, hout1 ⟩
            refine ⟨by rw [hout1]; simp; omega, ?_⟩
            rw [hout1, hout, List.take_succ_eq_append_getElem hlt', List.filter_append, List.map_append]
            have hnot : f.slots.val[i.val].dest ∉ Dests t := by rw [← hs']; exact habs.mp ha
            simp [hnot, hs']
          · simp only [ha, ↓reduceIte]
            exact (WP.spec_ok _).mpr ⟨by omega, by
              rw [hout, List.take_succ_eq_append_getElem hlt', List.filter_append, List.map_append]
              have hin : f.slots.val[i.val].dest ∈ Dests t := by
                by_contra hn
                exact ha (habs.mpr (by rw [hs']; exact hn))
              simp [hin]⟩
        apply WP.spec_bind hpush_step
        intro out1 ⟨hlen1, hout1⟩
        step as ⟨ i4, hi4 ⟩
        have hi4v : i4.val = i.val + 1 := by scalar_tac
        refine ⟨by omega, hj1_len, by omega, by rw [hi4v]; exact hout1, ?_, by omega⟩
        intro k hk hkj hi'
        have hlt_s : f.slots.val[i.val].dest.index.val < f.slots.val[i4.val].dest.index.val :=
          ascending_lt hf hlt' hi' (by omega)
        have hs' : s = f.slots.val[i.val] := by simpa [deref_val] using hs
        rw [hs'] at hbefore_d
        exact Nat.lt_trans (hbefore_d k hk hkj) hlt_s
      · simp only [hlt, ↓reduceIte, WP.spec_ok]
        have heq : i.val = f.slots.val.length := by scalar_tac
        rw [heq, List.take_length] at hout
        simpa [Removed] using hout
    · exact ⟨Nat.zero_le _, Nat.zero_le _, by simp, by simp, fun _ _ h _ => by simp at h⟩
  apply WP.spec_bind h0
  intro out hout
  unfold deploy.worklist_sorted_loop1
  refine WP.spec_mono (append_spec t.slots.val (fun _ => true) (·.dest) id out _ ?_) ?_
  · intro acc k hlen
    dsimp only
    unfold deploy.worklist_sorted_loop1.body
    dsimp only
    have htl : (alloc.vec.Vec.deref t.slots).len.val = t.slots.val.length := by simp
    by_cases hlt : k < (alloc.vec.Vec.deref t.slots).len
    · simp only [hlt, ↓reduceIte]
      have hlt' : k.val < t.slots.val.length := by scalar_tac
      step as ⟨ s, hs ⟩
      have hs' : s = t.slots.val[k.val] := by simpa [deref_val] using hs
      have hout_len : out.val.length ≤ f.slots.val.length := by
        rw [hout]; simp only [Removed, List.length_map]; exact List.length_filter_le _ _
      have hroom' : acc.val.length < Usize.max := by scalar_tac
      step as ⟨ out1, hout1 ⟩
      step as ⟨ k1, hk1 ⟩
      exact Or.inr ⟨hlt', out1, k1, rfl, hk1, by simp [← hs', hout1]⟩
    · simp only [hlt, ↓reduceIte]
      exact (WP.spec_ok _).mpr (Or.inl ⟨by scalar_tac, rfl⟩)
  · rintro r ⟨acc, rfl, hacc⟩
    rw [hacc, hout]
    simpa [Dests]

set_option hygiene false in
/-- The exact form of `worklist`: the destinations only `f` has, then every
destination of `t`. Each theorem below proves it for itself, so a change to
the loops is rejected by the theorem that states what the change breaks. -/
local macro "worklist_exact" : tactic => `(tactic| (
  have hlin : deploy.worklist_linear f t ⦃ out => out.val = Removed f t ++ Dests t ⦄ := by
    unfold deploy.worklist_linear
    have h0 : deploy.worklist_linear_loop0 f t (alloc.vec.Vec.new ids.DestId) 0#usize ⦃ r =>
        r.1 = t ∧ r.2.val = Removed f t ⦄ := by
      unfold deploy.worklist_linear_loop0
      refine WP.spec_mono (append_spec f.slots.val (fun s => decide (s.dest ∉ Dests t)) (·.dest)
        (fun acc => (t, acc)) (alloc.vec.Vec.new ids.DestId) _ ?_) ?_
      · intro acc i hlen
        dsimp only
        unfold deploy.worklist_linear_loop0.body
        dsimp only
        by_cases hlt : i < alloc.vec.Vec.len f.slots
        · simp only [hlt, ↓reduceIte]
          have hlt' : i.val < f.slots.val.length := by scalar_tac
          step as ⟨ s, hs ⟩
          step as ⟨ b, hb ⟩
          have hb' : b = true ↔ s.dest ∉ Dests t := by simpa [Dests] using hb
          have hlen' : acc.val.length ≤ i.val := by simpa using hlen
          have hroom' : acc.val.length < Usize.max := by scalar_tac
          by_cases hbt : b = true
          · simp only [hbt, ↓reduceIte]
            step as ⟨ out1, hout1 ⟩
            step as ⟨ i2, hi2 ⟩
            refine Or.inr ⟨hlt', out1, i2, rfl, hi2, ?_⟩
            simp [← hs, hb'.mp hbt, hout1]
          · simp only [hbt, Bool.false_eq_true, ↓reduceIte, bind_tc_ok]
            step as ⟨ i2, hi2 ⟩
            refine Or.inr ⟨hlt', acc, i2, rfl, hi2, ?_⟩
            have hin : s.dest ∈ Dests t := by
              by_contra hn
              exact hbt (hb'.mpr hn)
            simp [← hs, hin]
        · simp only [hlt, ↓reduceIte]
          exact (WP.spec_ok _).mpr (Or.inl ⟨by scalar_tac, rfl⟩)
      · rintro r ⟨acc, rfl, hacc⟩
        exact ⟨rfl, by simpa [Removed] using hacc⟩
    have h1 : ∀ out : alloc.vec.Vec ids.DestId, out.val.length ≤ f.slots.val.length →
        deploy.worklist_linear_loop1 t out 0#usize ⦃ r => r.val = out.val ++ Dests t ⦄ := by
      intro out hout
      unfold deploy.worklist_linear_loop1
      refine WP.spec_mono (append_spec t.slots.val (fun _ => true) (·.dest) id out _ ?_) ?_
      · intro acc i hlen
        dsimp only
        unfold deploy.worklist_linear_loop1.body
        dsimp only
        by_cases hlt : i < alloc.vec.Vec.len t.slots
        · simp only [hlt, ↓reduceIte]
          have hlt' : i.val < t.slots.val.length := by scalar_tac
          step as ⟨ s, hs ⟩
          have hroom' : acc.val.length < Usize.max := by scalar_tac
          step as ⟨ out1, hout1 ⟩
          step as ⟨ j1, hj1 ⟩
          exact Or.inr ⟨hlt', out1, j1, rfl, hj1, by simp [← hs, hout1]⟩
        · simp only [hlt, ↓reduceIte]
          exact (WP.spec_ok _).mpr (Or.inl ⟨by scalar_tac, rfl⟩)
      · rintro r ⟨acc, rfl, hacc⟩
        simpa [Dests] using hacc
    apply WP.spec_bind h0
    rintro ⟨to1, out⟩ ⟨hto, hout⟩
    dsimp only at hto hout ⊢
    subst hto
    refine WP.spec_mono (h1 out ?_) ?_
    · rw [hout]
      simp only [Removed, List.length_map]
      exact List.length_filter_le _ _
    · intro r hr
      rw [hr, hout]
  unfold deploy.worklist
  step with ascending_spec (alloc.vec.Vec.deref f.slots) as ⟨ bf, hbf ⟩
  split_ifs with hbf_t
  · step with ascending_spec (alloc.vec.Vec.deref t.slots) as ⟨ bt, hbt ⟩
    split_ifs with hbt_t
    · exact worklist_sorted_spec f t hroom (by simpa [deref_val] using hbf.mp hbf_t)
        (by simpa [deref_val] using hbt.mp hbt_t)
    · exact hlin
  · exact hlin))

/-- `DEP-5`: `worklist` contains every destination of `from ∪ to`, and each
once: a destination in both, a link that does not change included. -/
theorem worklist_complete (f t : deploy.Manifest)
    (hroom : f.slots.val.length + t.slots.val.length ≤ Usize.max)
    (hf : (Dests f).Nodup) (ht : (Dests t).Nodup) :
    deploy.worklist f t ⦃ out =>
      (∀ d, d ∈ out.val ↔ d ∈ Dests f ∨ d ∈ Dests t) ∧ out.val.Nodup ⦄ := by
  have hexact : deploy.worklist f t ⦃ out => out.val = Removed f t ++ Dests t ⦄ := by
    worklist_exact
  refine WP.spec_mono hexact ?_
  intro out hout
  rw [hout]
  refine ⟨?_, ?_⟩
  · intro d
    rw [List.mem_append, mem_removed]
    by_cases h : d ∈ Dests t <;> simp [h]
  · have hrem : (Removed f t).Nodup :=
      List.Nodup.sublist (List.Sublist.map _ List.filter_sublist) hf
    exact List.Nodup.append hrem ht (fun d h1 h2 => ((mem_removed f t d).mp h1).2 h2)

/-- `DEP-11`: `worklist` puts every destination that only `from` has before
every destination of `to`, which follow in the order of `to`. -/
theorem worklist_removes_first (f t : deploy.Manifest)
    (hroom : f.slots.val.length + t.slots.val.length ≤ Usize.max) :
    deploy.worklist f t ⦃ out =>
      ∃ pre, out.val = pre ++ Dests t ∧ (∀ d ∈ pre, d ∈ Dests f ∧ d ∉ Dests t) ∧
        ∀ d ∈ Dests f, d ∉ Dests t → d ∈ pre ⦄ := by
  have hexact : deploy.worklist f t ⦃ out => out.val = Removed f t ++ Dests t ⦄ := by
    worklist_exact
  refine WP.spec_mono hexact ?_
  intro out hout
  exact ⟨Removed f t, hout, fun d hd => (mem_removed f t d).mp hd,
    fun d hd hn => (mem_removed f t d).mpr ⟨hd, hn⟩⟩

/-! ## Equal manifests

`same` decides that an apply makes no generation (`T7`). A change that touches
no destination, such as a hook whose watched inputs changed (#608), changes
only the generation's `rest`, so `same` must compare it. -/

@[step]
theorem same_mode_total (a b : deploy.Mode) : deploy.same_mode a b ⦃ _ => True ⦄ := by
  unfold deploy.same_mode
  cases a <;> cases b <;> simp

@[step]
theorem same_node_total (a b : Option deploy.Kept) :
    deploy.same_node a b ⦃ _ => True ⦄ := by
  unfold deploy.same_node
  cases b <;> step*

@[step]
theorem Entry.same_total (a b : deploy.Entry) : deploy.Entry.same a b ⦃ _ => True ⦄ := by
  unfold deploy.Entry.same
  step*

theorem same_slot_total (a b : deploy.Slot) : deploy.same_slot a b ⦃ _ => True ⦄ := by
  unfold deploy.same_slot
  step*

/-- `same_slot` returns, and the spec names what it returned. -/
@[step]
theorem same_slot_spec (a b : deploy.Slot) :
    deploy.same_slot a b ⦃ r => deploy.same_slot a b = ok r ⦄ := by
  obtain ⟨r, hr, _⟩ := spec_exists_ok (same_slot_total a b)
  rw [hr]
  simp

/-- The slots of two manifests agree one for one, as `same_slot` judges them. -/
def SameSlots (a b : List deploy.Slot) : Prop :=
  a.length = b.length ∧
    ∀ j (ha : j < a.length) (hb : j < b.length), deploy.same_slot a[j] b[j] = ok true

theorem same_loop_spec (a b : alloc.vec.Vec deploy.Slot) (i : Usize)
    (hlen : a.val.length = b.val.length) (hi : i.val ≤ a.val.length)
    (hprefix : ∀ j (ha : j < a.val.length) (hb : j < b.val.length), j < i.val →
      deploy.same_slot a.val[j] b.val[j] = ok true) :
    deploy.same_loop a b i ⦃ r => r = true → SameSlots a.val b.val ⦄ := by
  unfold deploy.same_loop
  apply loop.spec_decr_nat (fun i : Usize => a.val.length - i.val)
    (fun i : Usize => i.val ≤ a.val.length ∧
      ∀ j (ha : j < a.val.length) (hb : j < b.val.length), j < i.val →
        deploy.same_slot a.val[j] b.val[j] = ok true)
  · intro i ⟨hi, hprefix⟩
    unfold deploy.same_loop.body
    dsimp only
    by_cases hlt : i < alloc.vec.Vec.len a
    · simp only [hlt, ↓reduceIte]
      have hlt' : i.val < a.val.length := by scalar_tac
      have hltb : i.val < b.val.length := by omega
      step as ⟨ s, hs ⟩
      step as ⟨ s1, hs1 ⟩
      step as ⟨ c, hc ⟩
      by_cases hct : c = true
      · simp only [hct, ↓reduceIte]
        step as ⟨ i2, hi2 ⟩
        refine ⟨by scalar_tac, ?_, by scalar_tac⟩
        intro j ha hb hj
        by_cases hlt'' : j < i.val
        · exact hprefix j ha hb hlt''
        · have : j = i.val := by scalar_tac
          subst this
          simp_all
      · simp [hct]
    · simp only [hlt, ↓reduceIte, WP.spec_ok]
      intro _
      exact ⟨hlen, fun j ha hb => hprefix j ha hb (by scalar_tac)⟩
  · exact ⟨hi, hprefix⟩

/-- Two manifests are the same only when both or neither is vacant, their
`rest` is equal, and their slots agree one for one. -/
theorem same_spec (a b : deploy.Manifest) :
    deploy.same a b ⦃ r => r = true →
      a.vacant = b.vacant ∧ a.rest = b.rest ∧ SameSlots a.slots.val b.slots.val ⦄ := by
  unfold deploy.same
  split_ifs with hv
  · simp
  · step as ⟨ c, hc ⟩
    split_ifs with hrest hl
    · simp
    · have hlen : a.slots.val.length = b.slots.val.length := by scalar_tac
      refine WP.spec_mono (same_loop_spec a.slots b.slots 0#usize hlen (by simp)
        (by intro j _ _ hj; simp at hj)) ?_
      intro r hr ht
      exact ⟨by simpa using hv, by simp_all, hr ht⟩
    · simp

/-- `DEP-48`: `settle` classifies an equal manifest's observed actions. -/
def ActionWrites : deploy.Action → Prop
  | .Install | .Displace | .Remove | .Restore _ => True
  | .Nothing | .Drift | .Unrestored _ => False

def ActionDrifted : deploy.Action → Prop
  | .Drift | .Unrestored _ => True
  | .Nothing | .Install | .Displace | .Remove | .Restore _ => False

def SettleSpec (xs : List deploy.Action) (missing : Bool) (r : deploy.Settle) : Prop :=
  (r = .Repair ↔ missing = true ∨ ∃ a ∈ xs, ActionWrites a) ∧
  (r = .Drifted ↔ missing = false ∧ (∀ a ∈ xs, ¬ ActionWrites a) ∧ ∃ a ∈ xs, ActionDrifted a) ∧
  (r = .Unchanged ↔ missing = false ∧ ∀ a ∈ xs, a = .Nothing)

private theorem action_cases (a : deploy.Action) :
    ActionWrites a ∨ ActionDrifted a ∨ a = .Nothing := by
  cases a <;> simp [ActionWrites, ActionDrifted]

theorem settle_loop_spec (actions : Slice deploy.Action) (i : Usize) (drifted : Bool)
    (hi : i.val ≤ actions.val.length)
    (hnowrite : ∀ a ∈ actions.val.take i.val, ¬ ActionWrites a)
    (hdrift : drifted = true ↔ ∃ a ∈ actions.val.take i.val, ActionDrifted a) :
    deploy.settle_loop i actions drifted ⦃ r => SettleSpec actions.val false r ⦄ := by
  unfold deploy.settle_loop
  apply loop.spec_decr_nat
    (fun s : Usize × Bool => actions.val.length - s.1.val)
    (fun s => s.1.val ≤ actions.val.length ∧
      (∀ a ∈ actions.val.take s.1.val, ¬ ActionWrites a) ∧
      (s.2 = true ↔ ∃ a ∈ actions.val.take s.1.val, ActionDrifted a))
  · rintro ⟨i, drifted⟩ ⟨hi, hnw, hd⟩
    dsimp only at hi hnw hd
    unfold deploy.settle_loop.body
    simp only [core.slice.Slice.get, core.slice.index.Usize.get, Slice.getElem?_Usize_eq]
    by_cases h : i.val < actions.val.length
    · rw [List.getElem?_eq_getElem h]
      have hmem : actions.val[i.val] ∈ actions.val := List.getElem_mem h
      have htake : actions.val.take (i.val + 1) = actions.val.take i.val ++ [actions.val[i.val]] := by
        rw [List.take_add_one, List.getElem?_eq_getElem h]; rfl
      have inc : (core.num.Usize.saturating_add i 1#usize).val = i.val + 1 := by
        have bound := actions.property
        have room : i.val + 1 ≤ Usize.max := by scalar_tac
        change (BitVec.ofNat UScalarTy.Usize.numBits
          (min (UScalar.max .Usize) (i.val + (1#usize).val))).toNat = _
        rw [UScalar.max_USize_eq]
        simp only [UScalar.ofNatCore_val_eq] at *
        rw [min_eq_right room, BitVec.toNat_ofNat, Nat.mod_eq_of_lt]
        rw [← UScalar.max_USize_eq, UScalar.max] at room
        omega
      cases ha : actions.val[i.val] with
      | Install | Displace | Remove | Restore _ =>
        have hw : ∃ a ∈ actions.val, ActionWrites a := ⟨actions.val[i.val], hmem, by simp [ha, ActionWrites]⟩
        simp [SettleSpec, hw]
        exact ⟨actions.val[i.val], hmem, by simp [ha]⟩
      | Nothing =>
        simp [lift, inc]
        refine ⟨by omega, ?_, ?_, by omega⟩
        · intro a ha'
          rw [htake, List.mem_append, List.mem_singleton] at ha'
          rcases ha' with ha' | rfl
          · exact hnw a ha'
          · simp [ha, ActionWrites]
        · constructor
          · intro ht
            obtain ⟨b, hb, hdb⟩ := hd.mp ht
            exact ⟨b, by rw [htake, List.mem_append]; exact Or.inl hb, hdb⟩
          · rintro ⟨b, hb, hdb⟩
            rw [htake, List.mem_append, List.mem_singleton] at hb
            rcases hb with hb | rfl
            · exact hd.mpr ⟨b, hb, hdb⟩
            · simp [ha, ActionDrifted] at hdb
      | Drift | Unrestored _ =>
        simp [lift, inc]
        refine ⟨by omega, ?_, ?_, by omega⟩
        · intro a ha'
          rw [htake, List.mem_append, List.mem_singleton] at ha'
          rcases ha' with ha' | rfl
          · exact hnw a ha'
          · simp [ha, ActionWrites]
        · exact ⟨actions.val[i.val], by rw [htake, List.mem_append]; exact Or.inr List.mem_cons_self,
            by simp [ha, ActionDrifted]⟩
    · have he : i.val = actions.val.length := by omega
      have hnone : actions.val[i.val]? = none := List.getElem?_eq_none (by omega)
      rw [hnone]
      have hall : actions.val.take i.val = actions.val := by rw [he, List.take_length]
      rw [hall] at hnw hd
      cases drifted with
      | true =>
        have hde : ∃ a ∈ actions.val, ActionDrifted a := hd.mp rfl
        obtain ⟨a, ha, hda⟩ := hde
        simp [SettleSpec]
        refine ⟨hnw, ⟨a, ha, hda⟩, a, ha, ?_⟩
        cases a <;> simp [ActionDrifted] at hda ⊢
      | false =>
        have hnd : ∀ a ∈ actions.val, ¬ ActionDrifted a := fun a ha hda => by
          have := hd.mpr ⟨a, ha, hda⟩; cases this
        simp [SettleSpec]
        refine ⟨?_, ?_, ?_⟩
        · rintro a ha hwa; exact absurd hwa (hnw a ha)
        · rintro _ a ha hda; exact absurd hda (hnd a ha)
        · intro a ha
          rcases action_cases a with hwa | hda | h0
          · exact absurd hwa (hnw a ha)
          · exact absurd hda (hnd a ha)
          · exact h0
  · exact ⟨hi, hnowrite, hdrift⟩

/-- claim: DEP-48 -/
theorem settle_spec (actions : Slice deploy.Action) (missing_current_objects : Bool) :
    deploy.settle actions missing_current_objects ⦃ r => SettleSpec actions.val missing_current_objects r ⦄ := by
  unfold deploy.settle
  cases missing_current_objects with
  | true => simp [SettleSpec]
  | false =>
    simp only [Bool.false_eq_true, ↓reduceIte]
    exact settle_loop_spec actions 0#usize false (by simp) (by simp) (by simp)

-- ---- whole-directory link cross-generation overlap (#612, DEP-52) ----------

/-- ASCII case-fold on a byte value (`A..=Z` → `a..=z`). -/
def foldAscii (b : Std.U8) : Nat :=
  if 65 ≤ b.val ∧ b.val ≤ 90 then b.val + 32 else b.val

/-- `root` is a non-empty strict slash-bounded ancestor of `child`, ASCII case ignored. -/
def StrictAncestor (root child : List Std.U8) : Prop :=
  root ≠ [] ∧
  ∃ h : root.length < child.length,
    child[root.length].val = 47 ∧
    ∀ (i : Nat) (hi : i < root.length),
      foldAscii root[i] = foldAscii (child[i]'(Nat.lt_trans hi h))

/-- Some path in `roots` is a strict slash-bounded ancestor of some path in `dests`. -/
def HasStrictDescendant (roots dests : List (alloc.vec.Vec Std.U8)) : Prop :=
  ∃ r ∈ roots, ∃ d ∈ dests, StrictAncestor r.val d.val

/-- Cross-generation whole-link overlap specification. -/
def WholeOverlapSpec
    (a_whole a_all b_whole b_all : List (alloc.vec.Vec Std.U8)) : Prop :=
  HasStrictDescendant a_whole b_all ∨ HasStrictDescendant b_whole a_all

@[step]
theorem fold_ascii_spec (b : Std.U8) :
    deploy.fold_ascii b ⦃ r => r.val = foldAscii b ⦄ := by
  unfold deploy.fold_ascii foldAscii
  by_cases h1 : b >= 65#u8
  · simp only [h1, ↓reduceIte]
    by_cases h2 : b <= 90#u8
    · simp only [h2, ↓reduceIte]
      have hb1 : 65 ≤ b.val := by scalar_tac
      have hb2 : b.val ≤ 90 := by scalar_tac
      step as ⟨ r, hr ⟩
      simp only [hb1, hb2, and_self, ↓reduceIte]
      scalar_tac
    · simp only [h2, ↓reduceIte, WP.spec_ok]
      have hb2 : ¬ (b.val ≤ 90) := by scalar_tac
      simp [hb2]
  · simp only [h1, ↓reduceIte, WP.spec_ok]
    have hb1 : ¬ (65 ≤ b.val) := by scalar_tac
    simp [hb1]

theorem is_strict_ancestor_loop_spec (root child : Slice Std.U8)
    (hlen : root.val.length < child.val.length) :
    deploy.is_strict_ancestor_loop root child 0#usize ⦃ r =>
      r = true ↔ ∀ (i : Nat) (hi : i < root.val.length),
        foldAscii root.val[i] = foldAscii (child.val[i]'(Nat.lt_trans hi hlen)) ⦄ := by
  unfold deploy.is_strict_ancestor_loop
  apply loop.spec_decr_nat (fun i : Usize => root.val.length - i.val)
    (fun i : Usize => i.val ≤ root.val.length ∧
      ∀ (j : Nat) (hj : j < root.val.length), j < i.val →
        foldAscii root.val[j] = foldAscii (child.val[j]'(Nat.lt_trans hj hlen)))
  · intro i ⟨hi, hprefix⟩
    unfold deploy.is_strict_ancestor_loop.body
    dsimp only
    by_cases hlt : i < root.len
    · simp only [hlt, ↓reduceIte]
      have hlt' : i.val < root.val.length := by scalar_tac
      have hltc : i.val < child.val.length := Nat.lt_trans hlt' hlen
      step as ⟨ b1, hb1 ⟩
      step as ⟨ f1, hf1 ⟩
      step as ⟨ b2, hb2 ⟩
      step as ⟨ f2, hf2 ⟩
      by_cases hne : (f1 != f2) = true
      · simp only [hne, ↓reduceIte, WP.spec_ok, Bool.false_eq_true, false_iff]
        intro hall
        have heq := hall i.val hlt'
        rw [← hb1, ← hb2] at heq
        have hval : f1.val = f2.val := by rw [hf1, hf2, heq]
        have hf : f1 = f2 := by scalar_tac
        simp [hf] at hne
      · simp only [hne, Bool.false_eq_true, ↓reduceIte]
        have hf : f1 = f2 := by
          simp only [bne_iff_ne, ne_eq, not_not] at hne
          exact hne
        step as ⟨ i2, hi2 ⟩
        refine ⟨by scalar_tac, ?_, by scalar_tac⟩
        intro j hj hji
        by_cases hlt'' : j < i.val
        · exact hprefix j hj hlt''
        · have : j = i.val := by scalar_tac
          subst this
          rw [← hb1, ← hb2, ← hf1, ← hf2, hf]
    · simp only [hlt, ↓reduceIte, WP.spec_ok, true_iff]
      intro j hj
      exact hprefix j hj (by scalar_tac)
  · refine ⟨by simp, ?_⟩
    intro j _ hji
    simp at hji

@[step]
theorem is_strict_ancestor_spec (root child : Slice Std.U8) :
    deploy.is_strict_ancestor root child ⦃ r =>
      r = true ↔ StrictAncestor root.val child.val ⦄ := by
  unfold deploy.is_strict_ancestor StrictAncestor
  step as ⟨ emp, hemp ⟩
  by_cases h0 : emp = true
  · simp only [h0, ↓reduceIte, WP.spec_ok, Bool.false_eq_true, false_iff]
    have hnil : root.val = [] := List.eq_nil_of_length_eq_zero (hemp.mp h0)
    rintro ⟨hne, _⟩
    exact hne hnil
  · simp only [h0, Bool.false_eq_true, ↓reduceIte]
    have hne : root.val ≠ [] := by
      intro hnil
      exact h0 (hemp.mpr (by simp [hnil]))
    by_cases hge : root.len >= child.len
    · simp only [hge, ↓reduceIte, WP.spec_ok, Bool.false_eq_true, false_iff]
      rintro ⟨_, hlt, _⟩
      scalar_tac
    · simp only [hge, ↓reduceIte]
      have hlen : root.val.length < child.val.length := by scalar_tac
      step as ⟨ sep, hsep ⟩
      by_cases hne47 : (sep != 47#u8) = true
      · simp only [hne47, ↓reduceIte, WP.spec_ok, Bool.false_eq_true, false_iff]
        rintro ⟨_, _, h47, _⟩
        have hsepval : sep.val = 47 := by
          have : sep = child.val[root.val.length] := by simpa using hsep
          rw [this, h47]
        have : sep = 47#u8 := by scalar_tac
        simp [this] at hne47
      · simp only [hne47, Bool.false_eq_true, ↓reduceIte]
        have h47 : child.val[root.val.length].val = 47 := by
          have : sep = 47#u8 := by
            simp only [bne_iff_ne, ne_eq, not_not] at hne47
            exact hne47
          have hs : sep = child.val[root.val.length] := by simpa using hsep
          rw [← hs, this]
          rfl
        refine WP.spec_mono (is_strict_ancestor_loop_spec root child hlen) ?_
        intro r hr
        constructor
        · intro hrt
          exact ⟨hne, hlen, h47, hr.mp hrt⟩
        · rintro ⟨_, _, _, hall⟩
          exact hr.mpr hall

@[step]
theorem root_has_descendant_spec (root : Slice Std.U8)
    (dests : Slice (alloc.vec.Vec Std.U8)) :
    deploy.root_has_descendant root dests ⦃ r =>
      r = true ↔ ∃ d ∈ dests.val, StrictAncestor root.val d.val ⦄ := by
  unfold deploy.root_has_descendant deploy.root_has_descendant_loop
  apply loop.spec_decr_nat (fun j : Usize => dests.val.length - j.val)
    (fun j : Usize => j.val ≤ dests.val.length ∧
      ∀ (k : Nat) (hk : k < dests.val.length), k < j.val →
        ¬ StrictAncestor root.val dests.val[k].val)
  · intro j ⟨hj, hprev⟩
    unfold deploy.root_has_descendant_loop.body
    dsimp only
    by_cases hlt : j < dests.len
    · simp only [hlt, ↓reduceIte]
      have hlt' : j.val < dests.val.length := by scalar_tac
      step as ⟨ d, hd ⟩
      step as ⟨ b, hb ⟩
      by_cases hbt : b = true
      · simp only [hbt, ↓reduceIte, WP.spec_ok, true_iff]
        refine ⟨d, ?_, ?_⟩
        · rw [hd]; exact List.getElem_mem hlt'
        · simpa [deref_val] using hb.mp hbt
      · simp only [hbt, Bool.false_eq_true, ↓reduceIte]
        step as ⟨ j1, hj1 ⟩
        refine ⟨by scalar_tac, ?_, by scalar_tac⟩
        intro k hk hkj
        by_cases hlt'' : k < j.val
        · exact hprev k hk hlt''
        · have : k = j.val := by scalar_tac
          subst this
          intro hsa
          have : b = true := hb.mpr (by simpa [deref_val, hd] using hsa)
          exact hbt this
    · simp only [hlt, ↓reduceIte, WP.spec_ok, Bool.false_eq_true, false_iff]
      rintro ⟨d, hmem, hsa⟩
      obtain ⟨k, hk, rfl⟩ := List.getElem_of_mem hmem
      exact hprev k hk (by scalar_tac) hsa
  · refine ⟨by simp, ?_⟩
    intro k _ hkj
    simp at hkj

@[step]
theorem has_strict_descendant_spec
    (roots dests : Slice (alloc.vec.Vec Std.U8)) :
    deploy.has_strict_descendant roots dests ⦃ r =>
      r = true ↔ HasStrictDescendant roots.val dests.val ⦄ := by
  unfold deploy.has_strict_descendant deploy.has_strict_descendant_loop HasStrictDescendant
  apply loop.spec_decr_nat (fun i : Usize => roots.val.length - i.val)
    (fun i : Usize => i.val ≤ roots.val.length ∧
      ∀ (k : Nat) (hk : k < roots.val.length), k < i.val →
        ¬ ∃ d ∈ dests.val, StrictAncestor roots.val[k].val d.val)
  · intro i ⟨hi, hprev⟩
    unfold deploy.has_strict_descendant_loop.body
    dsimp only
    by_cases hlt : i < roots.len
    · simp only [hlt, ↓reduceIte]
      have hlt' : i.val < roots.val.length := by scalar_tac
      step as ⟨ r, hr ⟩
      step as ⟨ b, hb ⟩
      by_cases hbt : b = true
      · simp only [hbt, ↓reduceIte, WP.spec_ok, true_iff]
        refine ⟨r, ?_, ?_⟩
        · rw [hr]; exact List.getElem_mem hlt'
        · simpa [deref_val] using hb.mp hbt
      · simp only [hbt, Bool.false_eq_true, ↓reduceIte]
        step as ⟨ i2, hi2 ⟩
        refine ⟨by scalar_tac, ?_, by scalar_tac⟩
        intro k hk hki
        by_cases hlt'' : k < i.val
        · exact hprev k hk hlt''
        · have : k = i.val := by scalar_tac
          subst this
          intro hex
          have : b = true := hb.mpr (by simpa [deref_val, hr] using hex)
          exact hbt this
    · simp only [hlt, ↓reduceIte, WP.spec_ok, Bool.false_eq_true, false_iff]
      rintro ⟨r, hmem, hex⟩
      obtain ⟨k, hk, rfl⟩ := List.getElem_of_mem hmem
      exact hprev k hk (by scalar_tac) hex
  · refine ⟨by simp, ?_⟩
    intro k _ hki
    simp at hki

/-- claim: DEP-52 -/
theorem whole_overlap_spec
    (a_whole a_all b_whole b_all : Slice (alloc.vec.Vec Std.U8)) :
    deploy.whole_overlap a_whole a_all b_whole b_all ⦃ r =>
      r = true ↔ WholeOverlapSpec a_whole.val a_all.val b_whole.val b_all.val ⦄ := by
  unfold deploy.whole_overlap WholeOverlapSpec
  step as ⟨ b, hb ⟩
  by_cases hbt : b = true
  · simp only [hbt, ↓reduceIte, WP.spec_ok, true_iff]
    exact Or.inl (hb.mp hbt)
  · simp only [hbt, Bool.false_eq_true, ↓reduceIte]
    refine WP.spec_mono (has_strict_descendant_spec b_whole a_all) ?_
    intro r hr
    constructor
    · intro hrt
      exact Or.inr (hr.mp hrt)
    · rintro (hl | hr')
      · exact absurd (hb.mpr hl) hbt
      · exact hr.mpr hr'

/-- claim: DEP-52 -/
theorem whole_overlap_sym
    (a_whole a_all b_whole b_all : Slice (alloc.vec.Vec Std.U8)) :
    deploy.whole_overlap a_whole a_all b_whole b_all ⦃ r1 =>
      deploy.whole_overlap b_whole b_all a_whole a_all ⦃ r2 => r1 = r2 ⦄ ⦄ := by
  refine WP.spec_mono (whole_overlap_spec a_whole a_all b_whole b_all) ?_
  intro r1 hr1
  refine WP.spec_mono (whole_overlap_spec b_whole b_all a_whole a_all) ?_
  intro r2 hr2
  have hiff : r1 = true ↔ r2 = true := by
    rw [hr1, hr2]
    unfold WholeOverlapSpec
    exact Or.comm
  cases r1 <;> cases r2 <;> simp_all

/-! ## Changed slots (`DEP-58`, #793 / #794) -/

/-- `same_mode` decides `Mode` equality. -/
private theorem same_mode_iff (a b : deploy.Mode) :
    deploy.same_mode a b ⦃ r => r = true ↔ a = b ⦄ := by
  unfold deploy.same_mode
  cases a <;> cases b <;> simp

/-- `same_node` decides `Option Kept` equality. -/
private theorem same_node_iff (a b : Option deploy.Kept) :
    deploy.same_node a b ⦃ r => r = true ↔ a = b ⦄ := by
  unfold deploy.same_node
  cases b with
  | none => cases a <;> simp
  | some k => exact same_kept_spec a k

/-- `Entry.same` decides `Entry` equality. -/
private theorem entry_same_iff (a b : deploy.Entry) :
    deploy.Entry.same a b ⦃ r => r = true ↔ a = b ⦄ := by
  cases a with | mk m1 o1 e1 p1 d1 a1 =>
  cases b with | mk m2 o2 e2 p2 d2 a2 =>
  unfold deploy.Entry.same
  apply WP.spec_bind (same_mode_iff m1 m2)
  intro bm hbm
  by_cases hbmt : bm = true
  · simp only [hbmt, ↓reduceIte]
    step as ⟨ bo, hbo ⟩
    by_cases hbot : bo = true
    · simp only [hbot, ↓reduceIte]
      by_cases hex : e1 = e2
      · simp only [hex, ↓reduceIte]
        by_cases hpr : p1 = p2
        · simp only [hpr, ↓reduceIte]
          apply WP.spec_bind (same_node_iff d1 d2)
          intro bd hbd
          by_cases hbdt : bd = true
          · simp only [hbdt, ↓reduceIte]
            apply WP.spec_mono (same_node_iff a1 a2)
            intro ba hba
            have hm := hbm.mp hbmt
            have ho := hbo.mp hbot
            have hd := hbd.mp hbdt
            subst hm; subst ho; subst hex; subst hpr; subst hd
            simpa [deploy.Entry.mk.injEq] using hba
          · simp only [hbdt, Bool.false_eq_true, ↓reduceIte, WP.spec_ok, false_iff]
            intro heq
            cases heq
            exact hbdt (hbd.mpr rfl)
        · simp [hpr, deploy.Entry.mk.injEq]
      · simp [hex, deploy.Entry.mk.injEq]
    · simp only [hbot, Bool.false_eq_true, ↓reduceIte, WP.spec_ok, false_iff]
      intro heq
      cases heq
      exact hbot (hbo.mpr rfl)
  · simp only [hbmt, Bool.false_eq_true, ↓reduceIte, WP.spec_ok, false_iff]
    intro heq
    cases heq
    exact hbmt (hbm.mpr rfl)

/-- `same_slot` decides `Slot` equality. -/
private theorem same_slot_iff (a b : deploy.Slot) :
    deploy.same_slot a b ⦃ r => r = true ↔ a = b ⦄ := by
  cases a; cases b
  unfold deploy.same_slot
  step as ⟨ bd, hbd ⟩
  by_cases hbdt : bd = true
  · simp only [hbdt, ↓reduceIte]
    apply WP.spec_mono (entry_same_iff _ _)
    intro be hbe
    have hd := hbd.mp hbdt
    subst hd
    simpa [deploy.Slot.mk.injEq] using hbe
  · simp only [hbdt, Bool.false_eq_true, ↓reduceIte, WP.spec_ok, false_iff]
    intro heq
    cases heq
    exact hbdt (hbd.mpr rfl)

private theorem same_slot_ok_true_iff (a b : deploy.Slot) :
    deploy.same_slot a b = ok true ↔ a = b := by
  obtain ⟨r, hr, hiff⟩ := spec_exists_ok (same_slot_iff a b)
  rw [hr]
  cases r
  · simp only [ok.injEq, Bool.false_eq_true, false_iff]
    intro hab
    exact absurd (hiff.mpr hab) (by decide)
  · simpa using hiff

/-- Strictly ascending list of `DestId`s. -/
def AscendingDests (xs : List ids.DestId) : Prop :=
  ∀ i j (hi : i < xs.length) (hj : j < xs.length), i < j →
    xs[i].index.val < xs[j].index.val

/-- The slot for `d` in `slots`, if any. -/
noncomputable def slotAt (slots : List deploy.Slot) (d : ids.DestId) : Option deploy.Slot :=
  slots.find? (fun s => decide (s.dest = d))

private theorem slotAt_none_of_lt {slots : List deploy.Slot} {d : ids.DestId}
    (h : ∀ s ∈ slots, s.dest.index.val < d.index.val) :
    slotAt slots d = none := by
  unfold slotAt
  rw [List.find?_eq_none]
  intro s hs
  simp only [decide_eq_true_eq]
  intro heq
  have := h s hs
  rw [heq] at this
  exact Nat.lt_irrefl _ this

private theorem slotAt_none_of_gt {slots : List deploy.Slot} {d : ids.DestId}
    (h : ∀ s ∈ slots, d.index.val < s.dest.index.val) :
    slotAt slots d = none := by
  unfold slotAt
  rw [List.find?_eq_none]
  intro s hs
  simp only [decide_eq_true_eq]
  intro heq
  have := h s hs
  rw [heq] at this
  exact Nat.lt_irrefl _ this

private theorem slotAt_append_singleton_eq {slots : List deploy.Slot} {s : deploy.Slot}
    (h : ∀ x ∈ slots, x.dest.index.val < s.dest.index.val) :
    slotAt (slots ++ [s]) s.dest = some s := by
  unfold slotAt
  rw [List.find?_append]
  have hn : List.find? (fun x => decide (x.dest = s.dest)) slots = none := slotAt_none_of_lt h
  rw [hn]
  simp

private theorem slotAt_append_singleton_ne {slots : List deploy.Slot} {s : deploy.Slot}
    {d : ids.DestId} (hne : d ≠ s.dest) :
    slotAt (slots ++ [s]) d = slotAt slots d := by
  unfold slotAt
  rw [List.find?_append]
  cases h : List.find? (fun x => decide (x.dest = d)) slots with
  | some y => simp
  | none =>
    simp only [Option.none_or]
    have : (decide (s.dest = d)) = false := by
      simp only [decide_eq_false_iff_not]
      exact Ne.symm hne
    simp [this]

private theorem ascending_take_lt {slots : List deploy.Slot} (ha : Ascending slots)
    {i : Nat} (hi : i < slots.length) :
    ∀ x ∈ slots.take i, x.dest.index.val < slots[i].dest.index.val := by
  intro x hx
  obtain ⟨k, hk, rfl⟩ := List.getElem_of_mem hx
  have hki : k < i := by
    rw [List.length_take] at hk
    omega
  have hklen : k < slots.length := Nat.lt_trans hki hi
  rw [List.getElem_take]
  exact ascending_lt ha hklen hi hki

private theorem ascendingDests_push {xs : List ids.DestId} {d : ids.DestId}
    (ha : AscendingDests xs) (hlt : ∀ x ∈ xs, x.index.val < d.index.val) :
    AscendingDests (xs ++ [d]) := by
  intro a b ha' hb' hab
  rw [List.length_append, List.length_singleton] at ha' hb'
  by_cases hbl : b < xs.length
  · have hal : a < xs.length := Nat.lt_trans hab hbl
    rw [List.getElem_append_left hal, List.getElem_append_left hbl]
    exact ha a b hal hbl hab
  · have hbe : b = xs.length := by omega
    subst hbe
    have hal : a < xs.length := by omega
    rw [List.getElem_append_left hal, List.getElem_append_right (Nat.le_refl _)]
    simp only [Nat.sub_self, List.getElem_cons_zero]
    exact hlt xs[a] (List.getElem_mem hal)

private theorem same_dest_of_val_eq {a b : ids.DestId}
    (h1 : ¬ a.index.val < b.index.val) (h2 : ¬ b.index.val < a.index.val) :
    a = b := by
  cases a with | mk ia =>
  cases b with | mk ib =>
  simp only [ids.DestId.mk.injEq]
  apply Std.UScalar.eq_of_val_eq
  simp only at h1 h2
  omega

private theorem slotAt_ascending_eq_list {a b : List deploy.Slot}
    (ha : Ascending a) (hb : Ascending b)
    (heq : ∀ d, slotAt a d = slotAt b d) :
    a = b := by
  induction a generalizing b with
  | nil =>
    cases b with
    | nil => rfl
    | cons sb tb =>
      have h := heq sb.dest
      simp [slotAt] at h
  | cons sa ta ih =>
    cases b with
    | nil =>
      have h := heq sa.dest
      simp [slotAt] at h
    | cons sb tb =>
      have ha_tail : Ascending ta := by
        intro i hi h0
        cases i with
        | zero => omega
        | succ m =>
          have := ha (m + 2) (Nat.succ_lt_succ hi) (Nat.zero_lt_succ _)
          simpa using this
      have hb_tail : Ascending tb := by
        intro i hi h0
        cases i with
        | zero => omega
        | succ m =>
          have := hb (m + 2) (Nat.succ_lt_succ hi) (Nat.zero_lt_succ _)
          simpa using this
      have ha_gt : ∀ x ∈ ta, sa.dest.index.val < x.dest.index.val := by
        intro x hx
        obtain ⟨k, hk, rfl⟩ := List.getElem_of_mem hx
        have := ascending_lt ha (Nat.zero_lt_succ _) (Nat.succ_lt_succ hk) (Nat.zero_lt_succ _)
        simpa using this
      have hb_gt : ∀ x ∈ tb, sb.dest.index.val < x.dest.index.val := by
        intro x hx
        obtain ⟨k, hk, rfl⟩ := List.getElem_of_mem hx
        have := ascending_lt hb (Nat.zero_lt_succ _) (Nat.succ_lt_succ hk) (Nat.zero_lt_succ _)
        simpa using this
      have hsa_in_b : slotAt (sb :: tb) sa.dest = some sa := by
        rw [← heq sa.dest]; simp [slotAt]
      have hsb_in_a : slotAt (sa :: ta) sb.dest = some sb := by
        rw [heq sb.dest]; simp [slotAt]
      have hsa_ge : sb.dest.index.val ≤ sa.dest.index.val := by
        unfold slotAt at hsa_in_b
        have hmem := List.mem_of_find?_eq_some hsa_in_b
        rcases List.mem_cons.mp hmem with rfl | htail
        · exact Nat.le_refl _
        · exact Nat.le_of_lt (hb_gt sa htail)
      have hsb_ge : sa.dest.index.val ≤ sb.dest.index.val := by
        unfold slotAt at hsb_in_a
        have hmem := List.mem_of_find?_eq_some hsb_in_a
        rcases List.mem_cons.mp hmem with rfl | htail
        · exact Nat.le_refl _
        · exact Nat.le_of_lt (ha_gt sb htail)
      have hdest : sa.dest = sb.dest := same_dest_of_val_eq (by omega) (by omega)
      have hslot : sa = sb := by
        rw [hdest] at hsa_in_b
        simp [slotAt] at hsa_in_b
        exact hsa_in_b.symm
      subst hslot
      congr 1
      apply ih ha_tail hb_tail
      intro d
      by_cases hd : d = sa.dest
      · subst hd
        rw [slotAt_none_of_gt ha_gt, slotAt_none_of_gt hb_gt]
      · have h := heq d
        have hne : decide (sa.dest = d) = false := by
          simp only [decide_eq_false_iff_not]; exact Ne.symm hd
        simpa [slotAt, hne] using h

private theorem sameSlots_iff_eq (a b : List deploy.Slot) :
    SameSlots a b ↔ a = b := by
  constructor
  · rintro ⟨hlen, hall⟩
    apply List.ext_getElem hlen
    intro j ha hb
    exact (same_slot_ok_true_iff _ _).mp (hall j ha hb)
  · rintro rfl
    exact ⟨rfl, fun j ha _ => (same_slot_ok_true_iff _ _).mpr rfl⟩

/-- Loop invariant shared across all three loops of `deploy.changed`. -/
private def ChangedInv (fs ts : List deploy.Slot) (out : List ids.DestId) (i j : Nat) : Prop :=
  i ≤ fs.length ∧
  j ≤ ts.length ∧
  out.length ≤ i + j ∧
  AscendingDests out ∧
  (∀ d ∈ out, ∀ (hi : i < fs.length), d.index.val < fs[i].dest.index.val) ∧
  (∀ d ∈ out, ∀ (hj : j < ts.length), d.index.val < ts[j].dest.index.val) ∧
  (∀ s ∈ fs.take i, ∀ (hj : j < ts.length), s.dest.index.val < ts[j].dest.index.val) ∧
  (∀ s ∈ ts.take j, ∀ (hi : i < fs.length), s.dest.index.val < fs[i].dest.index.val) ∧
  (∀ d, d ∈ out ↔ slotAt (fs.take i) d ≠ slotAt (ts.take j) d)

private theorem changed_loop0_spec (f t : deploy.Manifest)
    (hroom : f.slots.val.length + t.slots.val.length ≤ Usize.max)
    (hf : Ascending f.slots.val) (ht : Ascending t.slots.val) :
    deploy.changed_loop0 f t (alloc.vec.Vec.new ids.DestId) 0#usize 0#usize ⦃ res =>
      res.1 = f.slots ∧ res.2.1 = t ∧
      (res.2.2.2.1.val = f.slots.val.length ∨ res.2.2.2.2.val = t.slots.val.length) ∧
      ChangedInv f.slots.val t.slots.val res.2.2.1.val res.2.2.2.1.val res.2.2.2.2.val ⦄ := by
  unfold deploy.changed_loop0
  apply loop.spec_decr_nat
    (fun s : alloc.vec.Vec ids.DestId × Usize × Usize =>
      (f.slots.val.length - s.2.1.val) + (t.slots.val.length - s.2.2.val))
    (fun s => ChangedInv f.slots.val t.slots.val s.1.val s.2.1.val s.2.2.val)
  · rintro ⟨out, i, j⟩ ⟨hi, hj, hlen, hasc, houtf, houtt, hft, htf, hiff⟩
    dsimp only at hi hj hlen hasc houtf houtt hft htf hiff
    unfold deploy.changed_loop0.body
    dsimp only
    by_cases hilt : i < alloc.vec.Vec.len f.slots
    · simp only [hilt, ↓reduceIte]
      have hilt' : i.val < f.slots.val.length := by scalar_tac
      by_cases hjlt : j < alloc.vec.Vec.len t.slots
      · simp only [hjlt, ↓reduceIte]
        have hjlt' : j.val < t.slots.val.length := by scalar_tac
        step as ⟨ sf, hsf ⟩
        step as ⟨ st, hst ⟩
        step as ⟨ vf, hvf ⟩
        step as ⟨ vt, hvt ⟩
        have hsf_eq : sf = f.slots.val[i.val] := by simpa using hsf
        have hst_eq : st = t.slots.val[j.val] := by simpa using hst
        have hvf_eq : vf.val = sf.dest.index.val := by rw [hvf]
        have hvt_eq : vt.val = st.dest.index.val := by rw [hvt]
        have htake_f : f.slots.val.take (i.val + 1) = f.slots.val.take i.val ++ [sf] := by
          rw [List.take_add_one, List.getElem?_eq_getElem hilt', hsf_eq]; rfl
        have htake_t : t.slots.val.take (j.val + 1) = t.slots.val.take j.val ++ [st] := by
          rw [List.take_add_one, List.getElem?_eq_getElem hjlt', hst_eq]; rfl
        have hf_pre : ∀ x ∈ f.slots.val.take i.val, x.dest.index.val < sf.dest.index.val := by
          rw [hsf_eq]; exact ascending_take_lt hf hilt'
        have ht_pre : ∀ x ∈ t.slots.val.take j.val, x.dest.index.val < st.dest.index.val := by
          rw [hst_eq]; exact ascending_take_lt ht hjlt'
        by_cases hlt1 : vf < vt
        · simp only [hlt1, ↓reduceIte]
          have hvlt : sf.dest.index.val < st.dest.index.val := by scalar_tac
          step as ⟨ out1, hout1 ⟩
          step as ⟨ i1, hi1 ⟩
          refine ⟨⟨by scalar_tac, hj, by scalar_tac, ?_, ?_, ?_, ?_, ?_, ?_⟩, by scalar_tac⟩
          · rw [hout1]
            exact ascendingDests_push hasc (fun x hx => by rw [hsf_eq]; exact houtf x hx hilt')
          · intro d hd hi1lt
            rw [hout1, List.mem_append, List.mem_singleton] at hd
            rcases hd with hd | rfl
            · exact Nat.lt_trans (houtf d hd hilt') (ascending_lt hf hilt' hi1lt (by scalar_tac))
            · rw [hsf_eq]; exact ascending_lt hf hilt' hi1lt (by scalar_tac)
          · intro d hd hj'
            rw [hout1, List.mem_append, List.mem_singleton] at hd
            rcases hd with hd | rfl
            · exact houtt d hd hj'
            · rw [← hst_eq]; exact hvlt
          · intro s hs hj'
            have hi1eq : i1.val = i.val + 1 := by scalar_tac
            rw [hi1eq, htake_f, List.mem_append, List.mem_singleton] at hs
            rcases hs with hs | rfl
            · exact hft s hs hj'
            · rw [← hst_eq]; exact hvlt
          · intro s hs hi1lt
            exact Nat.lt_trans (htf s hs hilt') (ascending_lt hf hilt' hi1lt (by scalar_tac))
          · intro d
            have hi1eq : i1.val = i.val + 1 := by scalar_tac
            rw [hout1, hi1eq, htake_f, List.mem_append, List.mem_singleton]
            by_cases hd : d = sf.dest
            · subst hd
              have hleft : slotAt (f.slots.val.take i.val ++ [sf]) sf.dest = some sf :=
                slotAt_append_singleton_eq hf_pre
              have hright : slotAt (t.slots.val.take j.val) sf.dest = none :=
                slotAt_none_of_lt (fun x hx => by rw [hsf_eq]; exact htf x hx hilt')
              rw [hleft, hright]
              simp
            · rw [slotAt_append_singleton_ne hd]
              simpa [hd] using hiff d
        · simp only [hlt1, ↓reduceIte]
          by_cases hlt2 : vt < vf
          · simp only [hlt2, ↓reduceIte]
            have hvlt : st.dest.index.val < sf.dest.index.val := by scalar_tac
            step as ⟨ out1, hout1 ⟩
            step as ⟨ j1, hj1 ⟩
            refine ⟨⟨hi, by scalar_tac, by scalar_tac, ?_, ?_, ?_, ?_, ?_, ?_⟩, by scalar_tac⟩
            · rw [hout1]
              exact ascendingDests_push hasc (fun x hx => by rw [hst_eq]; exact houtt x hx hjlt')
            · intro d hd hi'
              rw [hout1, List.mem_append, List.mem_singleton] at hd
              rcases hd with hd | rfl
              · exact houtf d hd hi'
              · rw [← hsf_eq]; exact hvlt
            · intro d hd hj1lt
              rw [hout1, List.mem_append, List.mem_singleton] at hd
              rcases hd with hd | rfl
              · exact Nat.lt_trans (houtt d hd hjlt') (ascending_lt ht hjlt' hj1lt (by scalar_tac))
              · rw [hst_eq]; exact ascending_lt ht hjlt' hj1lt (by scalar_tac)
            · intro s hs hj1lt
              exact Nat.lt_trans (hft s hs hjlt') (ascending_lt ht hjlt' hj1lt (by scalar_tac))
            · intro s hs hi'
              have hj1eq : j1.val = j.val + 1 := by scalar_tac
              rw [hj1eq, htake_t, List.mem_append, List.mem_singleton] at hs
              rcases hs with hs | rfl
              · exact htf s hs hi'
              · rw [← hsf_eq]; exact hvlt
            · intro d
              have hj1eq : j1.val = j.val + 1 := by scalar_tac
              rw [hout1, hj1eq, htake_t, List.mem_append, List.mem_singleton]
              by_cases hd : d = st.dest
              · subst hd
                have hright : slotAt (t.slots.val.take j.val ++ [st]) st.dest = some st :=
                  slotAt_append_singleton_eq ht_pre
                have hleft : slotAt (f.slots.val.take i.val) st.dest = none :=
                  slotAt_none_of_lt (fun x hx => by rw [hst_eq]; exact hft x hx hjlt')
                rw [hleft, hright]
                simp
              · rw [slotAt_append_singleton_ne hd]
                simpa [hd] using hiff d
          · simp only [hlt2, ↓reduceIte]
            have hdest_eq : sf.dest = st.dest :=
              same_dest_of_val_eq (by scalar_tac) (by scalar_tac)
            apply WP.spec_bind (same_slot_iff sf st)
            intro b hb
            have hpush :
                (if b = true then ok out else alloc.vec.Vec.push out sf.dest) ⦃ out1 =>
                  out1.val.length ≤ out.val.length + 1 ∧
                  AscendingDests out1.val ∧
                  (∀ d ∈ out1.val, d.index.val ≤ sf.dest.index.val) ∧
                  (∀ d, d ∈ out1.val ↔ d ∈ out.val ∨ (d = sf.dest ∧ sf ≠ st)) ⦄ := by
              by_cases hbt : b = true
              · simp only [hbt, ↓reduceIte, WP.spec_ok]
                have hss : sf = st := hb.mp hbt
                refine ⟨by omega, hasc, ?_, ?_⟩
                · intro d hd; exact Nat.le_of_lt (by rw [hsf_eq]; exact houtf d hd hilt')
                · intro d; simp [hss]
              · simp only [hbt, Bool.false_eq_true, ↓reduceIte]
                step as ⟨ out1, hout1 ⟩
                have hne : sf ≠ st := fun h => hbt (hb.mpr h)
                refine ⟨by scalar_tac, ?_, ?_, ?_⟩
                · rw [hout1]
                  exact ascendingDests_push hasc (fun x hx => by rw [hsf_eq]; exact houtf x hx hilt')
                · intro d hd
                  rw [hout1, List.mem_append, List.mem_singleton] at hd
                  rcases hd with hd | rfl
                  · exact Nat.le_of_lt (by rw [hsf_eq]; exact houtf d hd hilt')
                  · exact Nat.le_refl _
                · intro d
                  rw [hout1, List.mem_append, List.mem_singleton]
                  simp [hne]
            apply WP.spec_bind hpush
            intro out1 ⟨hlen1, hasc1, hle1, hmem1⟩
            step as ⟨ i1, hi1 ⟩
            step as ⟨ j1, hj1 ⟩
            refine ⟨⟨by scalar_tac, by scalar_tac, by scalar_tac, hasc1, ?_, ?_, ?_, ?_, ?_⟩,
              by scalar_tac⟩
            · intro d hd hi1lt
              have := hle1 d hd
              have := ascending_lt hf hilt' hi1lt (by scalar_tac)
              rw [← hsf_eq] at this
              omega
            · intro d hd hj1lt
              have := hle1 d hd
              have := ascending_lt ht hjlt' hj1lt (by scalar_tac)
              rw [← hst_eq, ← hdest_eq] at this
              omega
            · intro s hs hj1lt
              have hi1eq : i1.val = i.val + 1 := by scalar_tac
              rw [hi1eq, htake_f, List.mem_append, List.mem_singleton] at hs
              rcases hs with hs | rfl
              · exact Nat.lt_trans (hft s hs hjlt') (ascending_lt ht hjlt' hj1lt (by scalar_tac))
              · have := ascending_lt ht hjlt' hj1lt (by scalar_tac)
                rw [← hst_eq, ← hdest_eq] at this
                exact this
            · intro s hs hi1lt
              have hj1eq : j1.val = j.val + 1 := by scalar_tac
              rw [hj1eq, htake_t, List.mem_append, List.mem_singleton] at hs
              rcases hs with hs | rfl
              · exact Nat.lt_trans (htf s hs hilt') (ascending_lt hf hilt' hi1lt (by scalar_tac))
              · have := ascending_lt hf hilt' hi1lt (by scalar_tac)
                rw [← hsf_eq, hdest_eq] at this
                exact this
            · intro d
              have hi1eq : i1.val = i.val + 1 := by scalar_tac
              have hj1eq : j1.val = j.val + 1 := by scalar_tac
              rw [hmem1, hi1eq, hj1eq, htake_f, htake_t]
              by_cases hd : d = sf.dest
              · subst hd
                have hnot : sf.dest ∉ out.val := fun hm => by
                  have h := houtf sf.dest hm hilt'
                  rw [← hsf_eq] at h
                  exact Nat.lt_irrefl _ h
                have hl : slotAt (f.slots.val.take i.val ++ [sf]) sf.dest = some sf :=
                  slotAt_append_singleton_eq hf_pre
                have hr : slotAt (t.slots.val.take j.val ++ [st]) sf.dest = some st := by
                  rw [hdest_eq]; exact slotAt_append_singleton_eq ht_pre
                rw [hl, hr]
                simp [hnot]
              · have hdt : d ≠ st.dest := by rw [← hdest_eq]; exact hd
                rw [slotAt_append_singleton_ne hd, slotAt_append_singleton_ne hdt]
                simpa [hd] using hiff d
      · simp only [hjlt, ↓reduceIte, WP.spec_ok, true_and]
        exact ⟨Or.inr (by scalar_tac), hi, hj, hlen, hasc, houtf, houtt, hft, htf, hiff⟩
    · simp only [hilt, ↓reduceIte, WP.spec_ok, true_and]
      exact ⟨Or.inl (by scalar_tac), hi, hj, hlen, hasc, houtf, houtt, hft, htf, hiff⟩
  · refine ⟨by simp, by simp, by simp, ?_, ?_, ?_, ?_, ?_, ?_⟩
    · intro a b ha; simp at ha
    · intro d hd; simp at hd
    · intro d hd; simp at hd
    · intro s hs; simp at hs
    · intro s hs; simp at hs
    · intro d; simp [slotAt]

private theorem changed_loop1_spec (f t : deploy.Manifest)
    (out : alloc.vec.Vec ids.DestId) (i j : Usize)
    (hroom : f.slots.val.length + t.slots.val.length ≤ Usize.max)
    (hf : Ascending f.slots.val)
    (hdone : i.val = f.slots.val.length ∨ j.val = t.slots.val.length)
    (hinv : ChangedInv f.slots.val t.slots.val out.val i.val j.val) :
    deploy.changed_loop1 f.slots out i ⦃ out1 =>
      ChangedInv f.slots.val t.slots.val out1.val f.slots.val.length j.val ⦄ := by
  unfold deploy.changed_loop1
  apply loop.spec_decr_nat
    (fun s : alloc.vec.Vec ids.DestId × Usize => f.slots.val.length - s.2.val)
    (fun s => (s.2.val = f.slots.val.length ∨ j.val = t.slots.val.length) ∧
      ChangedInv f.slots.val t.slots.val s.1.val s.2.val j.val)
  · rintro ⟨out, i⟩ ⟨hdn, hi, hj, hlen, hasc, houtf, houtt, hft, htf, hiff⟩
    dsimp only at hdn hi hj hlen hasc houtf houtt hft htf hiff
    unfold deploy.changed_loop1.body
    dsimp only
    by_cases hilt : i < alloc.vec.Vec.len f.slots
    · simp only [hilt, ↓reduceIte]
      have hilt' : i.val < f.slots.val.length := by scalar_tac
      have hjeq : j.val = t.slots.val.length := by omega
      step as ⟨ sf, hsf ⟩
      step as ⟨ out1, hout1 ⟩
      step as ⟨ i1, hi1 ⟩
      have hsf_eq : sf = f.slots.val[i.val] := by simpa using hsf
      have htake_f : f.slots.val.take (i.val + 1) = f.slots.val.take i.val ++ [sf] := by
        rw [List.take_add_one, List.getElem?_eq_getElem hilt', hsf_eq]; rfl
      have hf_pre : ∀ x ∈ f.slots.val.take i.val, x.dest.index.val < sf.dest.index.val := by
        rw [hsf_eq]; exact ascending_take_lt hf hilt'
      refine ⟨Or.inr hjeq, ⟨by scalar_tac, hj, by scalar_tac, ?_, ?_, ?_, ?_, ?_, ?_⟩, by scalar_tac⟩
      · rw [hout1]
        exact ascendingDests_push hasc (fun x hx => by rw [hsf_eq]; exact houtf x hx hilt')
      · intro d hd hi1lt
        rw [hout1, List.mem_append, List.mem_singleton] at hd
        rcases hd with hd | rfl
        · exact Nat.lt_trans (houtf d hd hilt') (ascending_lt hf hilt' hi1lt (by scalar_tac))
        · rw [hsf_eq]; exact ascending_lt hf hilt' hi1lt (by scalar_tac)
      · intro _ _ hjlt; omega
      · intro _ _ hjlt; omega
      · intro s hs hi1lt
        exact Nat.lt_trans (htf s hs hilt') (ascending_lt hf hilt' hi1lt (by scalar_tac))
      · intro d
        have hi1eq : i1.val = i.val + 1 := by scalar_tac
        rw [hout1, hi1eq, htake_f, List.mem_append, List.mem_singleton]
        by_cases hd : d = sf.dest
        · subst hd
          have hl : slotAt (f.slots.val.take i.val ++ [sf]) sf.dest = some sf :=
            slotAt_append_singleton_eq hf_pre
          have hr : slotAt (t.slots.val.take j.val) sf.dest = none :=
            slotAt_none_of_lt (fun x hx => by rw [hsf_eq]; exact htf x hx hilt')
          rw [hl, hr]
          simp
        · rw [slotAt_append_singleton_ne hd]
          simpa [hd] using hiff d
    · simp only [hilt, ↓reduceIte, WP.spec_ok]
      have hieq : i.val = f.slots.val.length := by scalar_tac
      rw [← hieq]
      exact ⟨hi, hj, hlen, hasc, houtf, houtt, hft, htf, hiff⟩
  · exact ⟨hdone, hinv⟩

private theorem changed_loop2_spec (f t : deploy.Manifest)
    (out : alloc.vec.Vec ids.DestId) (j : Usize)
    (hroom : f.slots.val.length + t.slots.val.length ≤ Usize.max)
    (ht : Ascending t.slots.val)
    (hinv : ChangedInv f.slots.val t.slots.val out.val f.slots.val.length j.val) :
    deploy.changed_loop2 t out j ⦃ out1 =>
      ChangedInv f.slots.val t.slots.val out1.val f.slots.val.length t.slots.val.length ⦄ := by
  unfold deploy.changed_loop2
  apply loop.spec_decr_nat
    (fun s : alloc.vec.Vec ids.DestId × Usize => t.slots.val.length - s.2.val)
    (fun s => ChangedInv f.slots.val t.slots.val s.1.val f.slots.val.length s.2.val)
  · rintro ⟨out, j⟩ ⟨hi, hj, hlen, hasc, houtf, houtt, hft, htf, hiff⟩
    dsimp only at hi hj hlen hasc houtf houtt hft htf hiff
    unfold deploy.changed_loop2.body
    dsimp only
    by_cases hjlt : j < alloc.vec.Vec.len t.slots
    · simp only [hjlt, ↓reduceIte]
      have hjlt' : j.val < t.slots.val.length := by scalar_tac
      step as ⟨ st, hst ⟩
      step as ⟨ out1, hout1 ⟩
      step as ⟨ j1, hj1 ⟩
      have hst_eq : st = t.slots.val[j.val] := by simpa using hst
      have htake_t : t.slots.val.take (j.val + 1) = t.slots.val.take j.val ++ [st] := by
        rw [List.take_add_one, List.getElem?_eq_getElem hjlt', hst_eq]; rfl
      have ht_pre : ∀ x ∈ t.slots.val.take j.val, x.dest.index.val < st.dest.index.val := by
        rw [hst_eq]; exact ascending_take_lt ht hjlt'
      refine ⟨⟨hi, by scalar_tac, by scalar_tac, ?_, ?_, ?_, ?_, ?_, ?_⟩, by scalar_tac⟩
      · rw [hout1]
        exact ascendingDests_push hasc (fun x hx => by rw [hst_eq]; exact houtt x hx hjlt')
      · intro _ _ hilt; omega
      · intro d hd hj1lt
        rw [hout1, List.mem_append, List.mem_singleton] at hd
        rcases hd with hd | rfl
        · exact Nat.lt_trans (houtt d hd hjlt') (ascending_lt ht hjlt' hj1lt (by scalar_tac))
        · rw [hst_eq]; exact ascending_lt ht hjlt' hj1lt (by scalar_tac)
      · intro s hs hj1lt
        exact Nat.lt_trans (hft s hs hjlt') (ascending_lt ht hjlt' hj1lt (by scalar_tac))
      · intro _ _ hilt; omega
      · intro d
        have hj1eq : j1.val = j.val + 1 := by scalar_tac
        rw [hout1, hj1eq, htake_t, List.mem_append, List.mem_singleton]
        by_cases hd : d = st.dest
        · subst hd
          have hr : slotAt (t.slots.val.take j.val ++ [st]) st.dest = some st :=
            slotAt_append_singleton_eq ht_pre
          have hl : slotAt (f.slots.val.take f.slots.val.length) st.dest = none :=
            slotAt_none_of_lt (fun x hx => by rw [hst_eq]; exact hft x hx hjlt')
          rw [hl, hr]
          simp
        · rw [slotAt_append_singleton_ne hd]
          simpa [hd] using hiff d
    · simp only [hjlt, ↓reduceIte, WP.spec_ok]
      have hjeq : j.val = t.slots.val.length := by scalar_tac
      rw [← hjeq]
      exact ⟨hi, hj, hlen, hasc, houtf, houtt, hft, htf, hiff⟩
  · exact hinv

/-- `DEP-58`: `changed` returns every destination whose slot differs between
`from` and `to` or that exists on one side only, strictly ascending, and is
empty iff the two slot lists are equal (`same`'s slot half). -/
theorem changed_spec (f t : deploy.Manifest)
    (hroom : f.slots.val.length + t.slots.val.length ≤ Usize.max)
    (hf : Ascending f.slots.val) (ht : Ascending t.slots.val) :
    deploy.changed f t ⦃ out =>
      AscendingDests out.val ∧
      (∀ d, d ∈ out.val ↔ slotAt f.slots.val d ≠ slotAt t.slots.val d) ∧
      (out.val = [] ↔ SameSlots f.slots.val t.slots.val) ⦄ := by
  unfold deploy.changed
  apply WP.spec_bind (changed_loop0_spec f t hroom hf ht)
  rintro ⟨v, to1, out, i, j⟩ ⟨hv, ht1, hdone, hinv⟩
  dsimp only at hv ht1 hdone hinv
  rw [hv, ht1]
  apply WP.spec_bind (changed_loop1_spec f t out i j hroom hf hdone hinv)
  intro out1 hinv1
  apply WP.spec_mono (changed_loop2_spec f t out1 j hroom ht hinv1)
  intro out2 ⟨_, _, _, hasc, _, _, _, _, hiff⟩
  have hiff' : ∀ d, d ∈ out2.val ↔ slotAt f.slots.val d ≠ slotAt t.slots.val d := by
    intro d
    simpa [List.take_length] using hiff d
  refine ⟨hasc, hiff', ?_⟩
  rw [sameSlots_iff_eq]
  constructor
  · intro hempty
    apply slotAt_ascending_eq_list hf ht
    intro d
    by_contra hne
    have hmem := (hiff' d).mpr hne
    rw [hempty] at hmem
    simp at hmem
  · intro heq
    cases h : out2.val with
    | nil => rfl
    | cons x xs =>
      have hmem : x ∈ out2.val := by rw [h]; exact List.mem_cons_self
      have hne := (hiff' x).mp hmem
      rw [heq] at hne
      exact absurd rfl hne

end Gripsack.Kernel.Deploy
