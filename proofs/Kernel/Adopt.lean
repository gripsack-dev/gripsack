import Extracted.GripsackKernel.Adopt
import Extracted.GripsackKernel.Adopt.Types
import Extracted.GripsackKernel.Deploy
import Extracted.GripsackKernel.Deploy.Types
import Kernel.Deploy

/-!
# Per-file adoption decision (docs/spec/authoring.md, #487, ADOPT-1..ADOPT-3)

Theorems over the Aeneas translation of `gripsack_kernel::adopt::decide`:

* `decide_spec`: `adopt.decide` is total and satisfies its full specification.
* `no_drift` (`ADOPT-1`): if `adopt.decide` returns `CopyIn` or `Overwrite`,
  then `live` is a regular-file `Node` and for the resulting adopted entry `to`,
  `deploy.decide current (some to) live` returns `Nothing` or `Install`
  (never `Drift`, never `Displace`).
* `overwrite_and_copy_in_guard` (`ADOPT-2`): `Overwrite` requires `current` to
  be a `Link` or `Copy` entry, `live` to be an unmet `Node`, and `source = Other`;
  `CopyIn` requires `source = Absent`.
* `refuses_non_regular` (`ADOPT-3`): `Absent`, `Other`, `Stable` with
  `planned = none`, `planned = some Block`, and `Span` are always refused.
-/

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Kernel.Adopt

@[step]
private theorem is_link_or_copy_spec (m : deploy.Mode) :
    adopt.is_link_or_copy m ⦃ b => b = true ↔ (m = .Link ∨ m = .Copy) ⦄ := by
  unfold adopt.is_link_or_copy
  cases m <;> simp

@[step]
private theorem want_link_spec (w : adopt.Want) :
    adopt.want_link w ⦃ b => b = true ↔ w = .Link ⦄ := by
  unfold adopt.want_link
  cases w <;> simp

/-- Full relational specification of `adopt.decide`. -/
def Spec
    (planned : Option deploy.Mode) (current : Option deploy.Entry)
    (live : deploy.Live) (source : adopt.Source) (want : adopt.Want)
    (r : adopt.Adopt) : Prop :=
  match planned with
  | some .Block | some .Patch | some .Seed | some .Absent => r = .Refuse .NotWorkspace
  | none =>
    match live with
    | .Absent => r = .Refuse .Missing
    | .Other => r = .Refuse .NotAFile
    | .Span _ => r = .Refuse .NotWorkspace
    | .Stable => r = .Refuse .NotAFile
    | .Node _ perm =>
      (want = .Link ∧ Deploy.Private perm ∧ r = .Refuse .Private) ∨
      ((want = .Copy ∨ ¬ Deploy.Private perm) ∧
        match source with
        | .Same => r = .Nothing
        | .Absent => r = .CopyIn
        | .Other => r = .Refuse .SourceDiffers)
  | some .Link | some .Copy =>
    match live with
    | .Absent => r = .Refuse .Missing
    | .Other => r = .Refuse .NotAFile
    | .Span _ => r = .Refuse .NotWorkspace
    | .Stable =>
      match current with
      | some cur =>
        (Deploy.Met cur .Stable ∧ r = .Nothing) ∨
        (¬ Deploy.Met cur .Stable ∧ r = .Refuse .NotAFile)
      | none => r = .Refuse .NotAFile
    | .Node _ perm =>
      match current with
      | some cur =>
        (Deploy.Met cur live ∧ r = .Nothing) ∨
        (¬ Deploy.Met cur live ∧
          ((want = .Link ∧ Deploy.Private perm ∧ r = .Refuse .Private) ∨
           ((want = .Copy ∨ ¬ Deploy.Private perm) ∧
             match source with
             | .Same => r = .Nothing
             | .Absent => r = .CopyIn
             | .Other =>
               ((cur.mode = .Link ∨ cur.mode = .Copy) ∧ r = .Overwrite) ∨
               (cur.mode ≠ .Link ∧ cur.mode ≠ .Copy ∧ r = .Refuse .SourceDiffers))))
      | none =>
        (want = .Link ∧ Deploy.Private perm ∧ r = .Refuse .Private) ∨
        ((want = .Copy ∨ ¬ Deploy.Private perm) ∧
          match source with
          | .Same => r = .Nothing
          | .Absent => r = .CopyIn
          | .Other => r = .Refuse .SourceDiffers)

/-- Full specification and totality of `adopt.decide` (`ADOPT-1`, `ADOPT-2`, `ADOPT-3`). -/
theorem decide_spec
    (planned : Option deploy.Mode) (current : Option deploy.Entry)
    (live : deploy.Live) (source : adopt.Source) (want : adopt.Want) :
    adopt.decide planned current live source want ⦃ r =>
      Spec planned current live source want r ⦄ := by
  unfold adopt.decide Spec
  cases planned with
  | none =>
    cases live with
    | Absent => simp
    | Stable => simp
    | Span _ => simp
    | Other => simp
    | Node obj perm =>
      cases want with
      | Link =>
        step*
      | Copy =>
        step*
  | some m =>
    cases m with
    | Block | Patch | Seed | Absent => simp
    | Link =>
      cases live with
      | Absent => simp
      | Span _ => simp
      | Other => simp
      | Stable =>
        cases current with
        | none => simp
        | some cur => step*
      | Node obj perm =>
        cases current with
        | none =>
          cases want <;> step*
        | some cur =>
          cases want <;> step* <;> cases source <;> step* <;> cases hm : cur.mode <;> simp_all
    | Copy =>
      cases live with
      | Absent => simp
      | Span _ => simp
      | Other => simp
      | Stable =>
        cases current with
        | none => simp
        | some cur => step*
      | Node obj perm =>
        cases current with
        | none =>
          cases want <;> step*
        | some cur =>
          cases want <;> step* <;> cases source <;> step* <;> cases hm : cur.mode <;> simp_all

/-- The entry an adopted file yields for `deploy.decide` (`ADOPT-1`). -/
def adoptedEntry (obj : ids.Digest) (exec : Bool) (perm : U16)
    (want : adopt.Want) (origin : Option deploy.Kept) : deploy.Entry :=
  { mode := match want with | .Link => .Link | .Copy => .Copy
    object := obj
    exec := exec
    «private» := match want with
      | .Link => false
      | .Copy => decide (perm.val % 64 = 0)
    origin := origin
    takeover := none }

/-- claim: ADOPT-1
No drift: if `adopt.decide` returns `CopyIn` or `Overwrite`, then `live` is a
regular-file `Node` and for the entry `adoptedEntry` that the adopted file yields,
`deploy.decide current (some (adoptedEntry …)) live` returns `Nothing` or `Install`
(never `Drift` and never `Displace`). -/
theorem no_drift
    (planned : Option deploy.Mode) (current : Option deploy.Entry)
    (live : deploy.Live) (source : adopt.Source) (want : adopt.Want)
    (exec : Bool) (origin : Option deploy.Kept) :
    adopt.decide planned current live source want ⦃ r =>
      (r = .CopyIn ∨ r = .Overwrite) →
      ∃ obj perm,
        live = .Node obj perm ∧
        ∃ act, deploy.decide current (some (adoptedEntry obj exec perm want origin)) live = ok act ∧
          (act = .Nothing ∨ act = .Install) ⦄ := by
  refine WP.spec_mono (decide_spec planned current live source want) ?_
  intro r hr hact
  unfold Spec at hr
  have hnode : ∃ obj perm, live = .Node obj perm ∧ (want = .Link → ¬ Deploy.Private perm) := by
    cases planned with
    | none =>
      cases live with
      | Node obj perm =>
        refine ⟨obj, perm, rfl, ?_⟩
        intro hw hpriv
        rcases hr with ⟨_, _, hr⟩ | ⟨hcond, _⟩
        · rcases hact with rfl | rfl <;> contradiction
        · rcases hcond with hcopy | hnp
          · rw [hw] at hcopy; contradiction
          · exact hnp hpriv
      | Absent | Stable | Span _ | Other =>
        rcases hact with rfl | rfl <;> simp at hr
    | some m =>
      cases m with
      | Block | Patch | Seed | Absent =>
        rcases hact with rfl | rfl <;> simp at hr
      | Link | Copy =>
        cases live with
        | Node obj perm =>
          refine ⟨obj, perm, rfl, ?_⟩
          intro hw hpriv
          cases current with
          | none =>
            rcases hr with ⟨_, _, hr⟩ | ⟨hcond, _⟩
            · rcases hact with rfl | rfl <;> contradiction
            · rcases hcond with hcopy | hnp
              · rw [hw] at hcopy; contradiction
              · exact hnp hpriv
          | some cur =>
            rcases hr with ⟨_, hr⟩ | ⟨_, hr⟩
            · rcases hact with rfl | rfl <;> contradiction
            · rcases hr with ⟨_, _, hr⟩ | ⟨hcond, _⟩
              · rcases hact with rfl | rfl <;> contradiction
              · rcases hcond with hcopy | hnp
                · rw [hw] at hcopy; contradiction
                · exact hnp hpriv
        | Absent | Span _ | Other =>
          rcases hact with rfl | rfl <;> simp at hr
        | Stable =>
          cases current with
          | none => rcases hact with rfl | rfl <;> simp at hr
          | some cur =>
            rcases hr with ⟨_, hr⟩ | ⟨_, hr⟩ <;> (rcases hact with rfl | rfl <;> contradiction)
  obtain ⟨obj, perm, rfl, hpriv_ok⟩ := hnode
  refine ⟨obj, perm, rfl, ?_⟩
  let adopted := adoptedEntry obj exec perm want origin
  have his : Deploy.Is adopted (.Node obj perm) := by
    refine ⟨perm, rfl, ?_⟩
    cases want with
    | Link =>
      have hnp := hpriv_ok rfl
      simp [adopted, adoptedEntry, hnp]
    | Copy =>
      simp [adopted, adoptedEntry, Deploy.Private]
  have hdep : deploy.decide current (some adopted) (.Node obj perm) ⦃ act =>
      act = .Nothing ∨ act = .Install ⦄ := by
    unfold deploy.decide
    simp only
    step as ⟨ bmet, hbmet ⟩
    split_ifs with h1
    · simp
    · step as ⟨ babs, hbabs ⟩
      split_ifs with h2
      · simp
      · step as ⟨ bown, hbown ⟩
        split_ifs with h3
        · simp
        · step as ⟨ bid, hbid ⟩
          have hid : bid = true := hbid.mpr his
          simp [hid]
  obtain ⟨act, hok, hres⟩ := spec_exists_ok hdep
  exact ⟨act, hok, hres⟩

/-- claim: ADOPT-2
`Overwrite` only when `current` is a `Link` or `Copy` entry, `live` is an
unmet `Node`, and `source = Other`. `CopyIn` only when `source = Absent`. -/
theorem overwrite_and_copy_in_guard
    (planned : Option deploy.Mode) (current : Option deploy.Entry)
    (live : deploy.Live) (source : adopt.Source) (want : adopt.Want) :
    adopt.decide planned current live source want ⦃ r =>
      (r = .Overwrite →
        ∃ cur obj perm,
          current = some cur ∧
          (cur.mode = .Link ∨ cur.mode = .Copy) ∧
          live = .Node obj perm ∧
          ¬ Deploy.Met cur live ∧
          source = .Other) ∧
      (r = .CopyIn → source = .Absent) ⦄ := by
  refine WP.spec_mono (decide_spec planned current live source want) ?_
  intro r hr
  unfold Spec at hr
  constructor
  · intro hov
    subst hov
    cases planned with
    | none =>
      cases live with
      | Node obj perm =>
        rcases hr with ⟨_, _, hr⟩ | ⟨_, hr⟩
        · contradiction
        · cases source <;> simp at hr
      | Absent | Stable | Span _ | Other => simp at hr
    | some m =>
      cases m with
      | Block | Patch | Seed | Absent => simp at hr
      | Link | Copy =>
        cases live with
        | Absent | Span _ | Other => simp at hr
        | Stable =>
          cases current with
          | none => simp at hr
          | some cur => rcases hr with ⟨_, hr⟩ | ⟨_, hr⟩ <;> contradiction
        | Node obj perm =>
          cases current with
          | none =>
            rcases hr with ⟨_, _, hr⟩ | ⟨_, hr⟩
            · contradiction
            · cases source <;> simp at hr
          | some cur =>
            rcases hr with ⟨_, hr⟩ | ⟨hnotmet, hr⟩
            · contradiction
            · rcases hr with ⟨_, _, hr⟩ | ⟨_, hr⟩
              · contradiction
              · cases source with
                | Same | Absent => simp at hr
                | Other =>
                  rcases hr with ⟨hmode, _⟩ | ⟨_, _, hr⟩
                  · exact ⟨cur, obj, perm, rfl, hmode, rfl, hnotmet, rfl⟩
                  · contradiction
  · intro hcopy
    subst hcopy
    cases planned with
    | none =>
      cases live with
      | Node obj perm =>
        rcases hr with ⟨_, _, hr⟩ | ⟨_, hr⟩
        · contradiction
        · cases source <;> simp_all
      | Absent | Stable | Span _ | Other => simp at hr
    | some m =>
      cases m with
      | Block | Patch | Seed | Absent => simp at hr
      | Link | Copy =>
        cases live with
        | Absent | Span _ | Other => simp at hr
        | Stable =>
          cases current with
          | none => simp at hr
          | some cur => rcases hr with ⟨_, hr⟩ | ⟨_, hr⟩ <;> contradiction
        | Node obj perm =>
          cases current with
          | none =>
            rcases hr with ⟨_, _, hr⟩ | ⟨_, hr⟩
            · contradiction
            · cases source <;> simp_all
          | some cur =>
            rcases hr with ⟨_, hr⟩ | ⟨_, hr⟩
            · contradiction
            · rcases hr with ⟨_, _, hr⟩ | ⟨_, hr⟩
              · contradiction
              · cases source with
                | Absent => rfl
                | Same => simp at hr
                | Other => rcases hr with ⟨_, hr⟩ | ⟨_, _, hr⟩ <;> contradiction

/-- claim: ADOPT-3
`decide` returns `Refuse` for `Live::Absent`, `Live::Other`, `Live::Stable`
without a planned entry, `Mode::Block`, `Mode::Patch`, `Mode::Seed`, `Mode::Absent`, and
`Live::Span`. -/
theorem refuses_non_regular
    (planned : Option deploy.Mode) (current : Option deploy.Entry)
    (live : deploy.Live) (source : adopt.Source) (want : adopt.Want) :
    adopt.decide planned current live source want ⦃ r =>
      (live = .Absent → ∃ w, r = .Refuse w) ∧
      (live = .Other → ∃ w, r = .Refuse w) ∧
      (live = .Stable ∧ planned = none → ∃ w, r = .Refuse w) ∧
      (planned = some .Block ∨ planned = some .Patch ∨ planned = some .Seed ∨ planned = some .Absent →
        ∃ w, r = .Refuse w) ∧
      (∀ d, live = .Span d → ∃ w, r = .Refuse w) ⦄ := by
  refine WP.spec_mono (decide_spec planned current live source want) ?_
  intro r hr
  unfold Spec at hr
  refine ⟨?_, ?_, ?_, ?_, ?_⟩
  · intro hl; subst hl
    cases planned with
    | none => exact ⟨_, hr⟩
    | some m => cases m <;> exact ⟨_, hr⟩
  · intro hl; subst hl
    cases planned with
    | none => exact ⟨_, hr⟩
    | some m => cases m <;> exact ⟨_, hr⟩
  · rintro ⟨hl, hp⟩; subst hl; subst hp
    exact ⟨_, hr⟩
  · rintro (hp | hp | hp | hp) <;> subst hp <;> exact ⟨_, hr⟩
  · intro d hl; subst hl
    cases planned with
    | none => exact ⟨_, hr⟩
    | some m => cases m <;> exact ⟨_, hr⟩

end Gripsack.Kernel.Adopt
