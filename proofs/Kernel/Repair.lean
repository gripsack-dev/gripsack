import Extracted.GripsackKernel.Ids
import Extracted.GripsackKernel.Repair
import Extracted.GripsackKernel.Repair.Types
import Kernel.Ids

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Kernel.Repair

attribute [local step] Digest.same_spec

/-- STORE-15: no candidate, or even a sealed candidate with one wrong
    digest byte, cannot authorize replacing a deployed name. -/
@[step]
theorem decide_spec (expected : ids.Digest) (candidate : Option ids.Digest) :
    repair.decide expected candidate ⦃ cmd =>
      (cmd = .Exchange ↔ candidate = some expected) ∧
      (cmd = .Unavailable ↔ candidate = none) ∧
      (cmd = .WrongTree ↔ ∃ tree, candidate = some tree ∧ expected ≠ tree) ⦄ := by
  cases candidate with
  | none => simp [repair.decide]
  | some tree =>
    unfold repair.decide
    step as ⟨ b, hb ⟩
    cases b <;> simp_all [eq_comm]

/-- STORE-15 / STORE-22: complete specification of `repair::classify` for one
    corrupt store object during `doctor --repair`. -/
theorem classify_spec (facts : repair.RepairFacts) :
    repair.classify facts ⦃ d =>
      (d = .KeepTheirs ↔ facts.is_private = true ∧ facts.is_theirs = true) ∧
      (d = .DeferHeldRoot ↔ ¬ (facts.is_private = true ∧ facts.is_theirs = true) ∧
        facts.is_leased = true) ∧
      (d = .ExchangeVerified ↔ ¬ (facts.is_private = true ∧ facts.is_theirs = true) ∧
        facts.is_leased = false ∧ facts.is_deployed = true ∧
        facts.candidate = some facts.expected) ∧
      (d = .CannotExchange .Unavailable ↔ ¬ (facts.is_private = true ∧ facts.is_theirs = true) ∧
        facts.is_leased = false ∧ facts.is_deployed = true ∧
        facts.candidate = none) ∧
      (d = .CannotExchange .WrongTree ↔ ¬ (facts.is_private = true ∧ facts.is_theirs = true) ∧
        facts.is_leased = false ∧ facts.is_deployed = true ∧
        ∃ tree, facts.candidate = some tree ∧ facts.expected ≠ tree) ∧
      (d = .Retire ↔ ¬ (facts.is_private = true ∧ facts.is_theirs = true) ∧
        facts.is_leased = false ∧ facts.is_deployed = false) ⦄ := by
  unfold repair.classify
  cases hp : facts.is_private <;> cases ht : facts.is_theirs <;>
    cases hl : facts.is_leased <;> cases hd : facts.is_deployed
  all_goals simp only [hp, ht, hl, hd, ↓reduceIte, Bool.false_eq_true]
  all_goals try simp
  all_goals
    (cases hc : facts.candidate with
     | none =>
       simp only [hc]
       step as ⟨ cmd, h1, h2, h3 ⟩
       cases cmd <;> simp_all
     | some tree =>
       simp only [hc]
       step as ⟨ cmd, h1, h2, h3 ⟩
       cases cmd <;> simp_all)

/-- STORE-22: `repair::classify` never retires an object that is a displaced
    original in `private/`, leased by a live process root, or deployed by an
    active generation. -/
theorem repair_never_retires_protected (facts : repair.RepairFacts) :
    repair.classify facts ⦃ d =>
      ((facts.is_private = true ∧ facts.is_theirs = true) ∨
        facts.is_leased = true ∨
        facts.is_deployed = true) → d ≠ .Retire ⦄ := by
  refine WP.spec_mono (classify_spec facts) ?_
  intro d hd hprot hret
  have hr := hd.2.2.2.2.2.mp hret
  rcases hprot with ⟨hp, ht⟩ | hl | hdep
  · exact hr.1 ⟨hp, ht⟩
  · rw [hl] at hr; exact Bool.false_ne_true hr.2.1.symm
  · rw [hdep] at hr; exact Bool.false_ne_true hr.2.2.symm

end Gripsack.Kernel.Repair
