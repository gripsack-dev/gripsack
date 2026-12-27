import Extracted.GripsackKernel.Prefix
import Extracted.GripsackKernel.Prefix.Types
import Extracted.GripsackKernel.Types

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Kernel.Prefix

/-- Only an unchanged alias on an admitted mount can borrow its producer's barrier. -/
theorem skip_iff (ok : Bool) (how : prefix.Arrival) :
    prefix.needs_own_sync ok how ⦃ b => b = false ↔ ok = true ∧ how = .SealedAlias ⦄ := by
  cases ok <;> cases how <;> simp [prefix.needs_own_sync]

def trace : prefix.Steps → List prefix.Command
  | .None => []
  | .One cmd => [cmd]
  | .Then l r => trace l ++ trace r

def required (ok : Bool) : prefix.Forest → List prefix.Command
  | .Empty | .Link => []
  | .File id .SealedAlias => if ok then [] else [.HardenFile id]
  | .File id _ => [.HardenFile id]
  | .Directory _ c => required ok c
  | .Join l r => required ok l ++ required ok r

def postorder : prefix.Forest → List prefix.Command
  | .Empty | .Link | .File .. => []
  | .Directory id c => postorder c ++ [.CloseDirectory id]
  | .Join l r => postorder l ++ postorder r

theorem files_spec (t : prefix.Forest) (ok : Bool) :
    prefix.files t ok ⦃ s => trace s = required ok t ⦄ := by
  induction t with
  | Empty | Link => rw [prefix.files]; simp [trace, required]
  | File id how => rw [prefix.files]; cases how <;> cases ok <;> simp [prefix.needs_own_sync, required, trace]
  | Directory id c ih => rw [prefix.files]; exact ih
  | Join l r hl hr =>
    rw [prefix.files]
    apply WP.spec_bind hl; intro a ha
    apply WP.spec_bind hr; intro b hb
    simp [prefix.then, trace, required, ha, hb]

theorem directories_spec (t : prefix.Forest) :
    prefix.directories t ⦃ s => trace s = postorder t ⦄ := by
  induction t with
  | Empty | Link | File => rw [prefix.directories]; simp [trace, postorder]
  | Directory id c ih =>
    rw [prefix.directories]
    apply WP.spec_bind ih; intro a ha
    simp [prefix.then, trace, postorder, ha]
  | Join l r hl hr =>
    rw [prefix.directories]
    apply WP.spec_bind hl; intro a ha
    apply WP.spec_bind hr; intro b hb
    simp [prefix.then, trace, postorder, ha, hb]

/-- Over the actual finite tree, not a list of precomputed directories.
    All required file commands precede *all* directories. Every directory
    follows its children (also when empty); even an empty root gets a sync.
    The only publication is last. No premise about spare vector capacity. -/
theorem plan_spec (children : prefix.Forest) (ok : Bool) :
    prefix.plan children ok ⦃ s => trace s = required ok children ++ postorder children ++ [.SyncRoot, .Publish] ⦄ := by
  unfold prefix.plan
  apply WP.spec_bind (files_spec children ok); intro a ha
  apply WP.spec_bind (directories_spec children); intro b hb
  simp [prefix.then, trace, ha, hb]

end Gripsack.Kernel.Prefix
