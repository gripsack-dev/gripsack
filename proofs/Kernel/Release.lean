import Extracted.GripsackKernel.Release
import Extracted.GripsackKernel.Deploy
import Extracted.GripsackKernel.Deploy.Types
import Kernel.Deploy

/-!
# Letting a path go (docs/spec/authoring.md, #949, DEP-73)

Theorems over the Aeneas translation of `gripsack_kernel::release`:

* `release_keeps_live`: what `deploy.decide` answers for the entry the switch
  leaves. A path that is let go as it is: nothing, whatever stands there. The
  stable link: the file it shows goes in its place, and then nothing. A block:
  it is taken out while it is the block that was found, and any other is left.
* `release_loses_nothing`: what stood there before Gripsack stands there again,
  exactly, or `release.forsaken` names it for a record.
-/

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Kernel.Release

/-- The switch that follows from `r` does at the path what is said of it:
`entry` is what `release.leaving` makes of the generation's entry. -/
def Keeps (live : deploy.Live) (entry : release.Letting → Option deploy.Entry) :
    release.Release → Prop
  | .LetGo => ∀ l, deploy.decide (entry .Untouched) none l = ok .Nothing
  | .Materialize => live = .Stable ∧ ∀ k,
      deploy.decide (entry (.Shown k)) none .Stable = ok (.Restore k) ∧
      deploy.decide (entry (.Shown k)) none (.Node k.object k.perm) = ok .Nothing
  | .Strip d => live = .Span d ∧
      deploy.decide (entry (.Stripped d)) none (.Span d) = ok .Remove ∧
      ∀ d', d' ≠ d → deploy.decide (entry (.Stripped d)) none (.Span d') = ok .Nothing

/-- What `release.leaving` answers. -/
def leavingOf (e : deploy.Entry) : release.Letting → Option deploy.Entry
  | .Untouched => none
  | .Shown k => some { e with origin := some k, takeover := none }
  | .Stripped d => some { e with object := d, origin := none, takeover := none }

theorem leaving_ok (e : deploy.Entry) (r : release.Letting) :
    release.leaving e r = ok (leavingOf e r) := by
  unfold release.leaving leavingOf
  cases r <;> rfl

private theorem ok_of {α : Type} {x : Result α} {P : α → Prop} {v : α}
    (h : x ⦃ a => P a ⦄) (hv : ∀ a, P a → a = v) : x = ok v := by
  obtain ⟨a, ha, hp⟩ := spec_exists_ok h
  rw [ha, hv a hp]

private theorem exactly_eq (k : deploy.Kept) (l : deploy.Live) (b : Bool)
    (h : b = true ↔ Deploy.Exactly k l) : deploy.exactly k l = ok b :=
  ok_of (Deploy.exactly_spec k l) fun _ ha => Bool.eq_iff_iff.mpr (ha.trans h.symm)

private theorem own_eq (f : Option deploy.Entry) (l : deploy.Live) (b : Bool)
    (h : b = true ↔ Deploy.Own f l) : deploy.own f l = ok b :=
  ok_of (Deploy.own_spec f l) fun _ ha => Bool.eq_iff_iff.mpr (ha.trans h.symm)

/-- claim: DEP-73
A released path keeps what it shows: see `Keeps`. Only a block is taken out of
its markers. -/
theorem release_keeps_live (e : deploy.Entry) (l : deploy.Live) :
    release.decide e l ⦃ r =>
      Keeps l (leavingOf e) r ∧ (∀ d, r = .Strip d → e.mode = .Block) ⦄ := by
  have hgo : Keeps l (leavingOf e) .LetGo := by
    intro l'
    unfold deploy.decide leavingOf
    rfl
  unfold release.decide
  cases l with
  | Absent | Node _ _ | Other =>
    rw [WP.spec_ok]
    exact ⟨hgo, by simp⟩
  | Stable =>
    rw [WP.spec_ok]
    refine ⟨⟨rfl, fun k => ⟨?_, ?_⟩⟩, by simp⟩
    · unfold deploy.decide leavingOf
      simp only
      rw [exactly_eq k .Stable false (by simp [Deploy.Exactly])]
      rw [own_eq _ .Stable true (by simp [Deploy.Own])]
      simp [deploy.absent]
    · unfold deploy.decide leavingOf
      simp only
      rw [exactly_eq k _ true (by simp [Deploy.Exactly])]
      simp
  | Span d =>
    cases hm : e.mode with
    | Block =>
      simp only [WP.spec_ok]
      refine ⟨⟨rfl, ?_, ?_⟩, by simp⟩
      · unfold deploy.decide leavingOf
        simp only
        rw [own_eq _ _ true (by simp [Deploy.Own])]
        simp
      · intro d' hd
        unfold deploy.decide leavingOf
        simp only
        rw [own_eq _ _ false (by simp [Deploy.Own, Deploy.Is, hd])]
        simp
    | Link | Copy | Patch | Seed | Absent =>
      simp only [WP.spec_ok]
      exact ⟨hgo, by simp⟩

/-- claim: DEP-73
What stood at the path before Gripsack is there again, exactly, or gets a
record: `forsaken` names it, and nothing else. -/
theorem release_loses_nothing (e : deploy.Entry) (l : deploy.Live) :
    release.forsaken e l ⦃ r =>
      ∀ k, r = some k ↔ (e.origin = some k ∧ ¬ Deploy.Exactly k l) ⦄ := by
  unfold release.forsaken
  cases ho : e.origin with
  | none => simp
  | some k0 =>
    simp only
    step as ⟨ b, hb ⟩
    split_ifs with h
    · rw [WP.spec_ok]
      intro k
      constructor
      · simp
      · rintro ⟨hk, hn⟩
        obtain rfl := Option.some.inj hk
        exact absurd (hb.mp h) hn
    · rw [WP.spec_ok]
      intro k
      constructor
      · intro hk
        obtain rfl := Option.some.inj hk
        exact ⟨rfl, fun he => h (hb.mpr he)⟩
      · exact fun hk => hk.1

end Gripsack.Kernel.Release
