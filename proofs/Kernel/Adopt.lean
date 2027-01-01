import Extracted.GripsackKernel.Adopt
import Extracted.GripsackKernel.Adopt.Types
import Extracted.GripsackKernel.Deploy
import Extracted.GripsackKernel.Deploy.Types
import Kernel.Deploy

/-!
# Per-file adoption decision (docs/spec/authoring.md, #487, #949, ADOPT-1..ADOPT-3)

Theorems over the Aeneas translation of `gripsack_kernel::adopt::decide`:

* `decide_spec`: `adopt.decide` is total and satisfies its full specification.
* `no_drift` (`ADOPT-1`): if `adopt.decide` returns `CopyIn` or `Overwrite`, then
  something Gripsack can manage as asked stands there, a file, or a block or keys
  where those are asked for, and for the resulting entry `to`,
  `deploy.decide current (some to) live` returns `Nothing` or `Install`
  (never `Drift`, never `Displace`).
* `overwrite_and_copy_in_guard` (`ADOPT-2`): `Overwrite` requires `source = Other`
  and that the workspace file is the one the path is deployed from: an unmet
  `Link` or `Copy`, a planned `Seed`, or an applied block or patch; `CopyIn`
  requires `source = Absent`.
* `refuses_non_regular` (`ADOPT-3`): `Absent`, `Other`, `Stable` with
  `planned = none`, `planned = some Absent`, a planned mode of another kind than
  is asked for, and a file without the part that is asked for are always refused.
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

/-- The mode that is a part of a file, for what is wanted: a block, or keys. -/
def PartOf : adopt.Want → Option deploy.Mode
  | .Block => some .Block
  | .Patch => some .Patch
  | .Link | .Copy | .Seed => none

@[step]
private theorem is_part_spec (m : deploy.Mode) (w : adopt.Want) :
    adopt.is_part m w ⦃ b => b = true ↔ PartOf w = some m ⦄ := by
  unfold adopt.is_part PartOf
  cases w <;> cases m <;> simp

/-- What `adopt.whole` answers, for a file that is, or is to be, a link or a copy. -/
def WholeSpec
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

private theorem whole_spec
    (planned : Option deploy.Mode) (current : Option deploy.Entry)
    (live : deploy.Live) (source : adopt.Source) (want : adopt.Want)
    (hw : want = .Link ∨ want = .Copy) :
    adopt.whole planned current live source want ⦃ r =>
      WholeSpec planned current live source want r ⦄ := by
  unfold adopt.whole WholeSpec
  rcases hw with rfl | rfl
  all_goals
    cases planned with
    | none =>
      cases live with
      | Absent | Stable | Span _ | Other => simp
      | Node obj perm => step*
    | some m =>
      cases m with
      | Block | Patch | Seed | Absent => simp
      | Link | Copy =>
        cases live with
        | Absent | Span _ | Other => simp
        | Stable =>
          cases current with
          | none => simp
          | some cur => step*
        | Node obj perm =>
          cases current with
          | none => step*
          | some cur =>
            step* <;> cases source <;> step* <;> cases hm : cur.mode <;> simp_all

deriving instance DecidableEq for deploy.Mode

/-- What `adopt.seeded` answers. -/
def SeedSpec (planned : Option deploy.Mode) (live : deploy.Live) (source : adopt.Source)
    (r : adopt.Adopt) : Prop :=
  if planned = none ∨ planned = some .Seed then
    match live with
    | .Absent => r = .Refuse .Missing
    | .Stable | .Span _ | .Other => r = .Refuse .NotAFile
    | .Node _ perm =>
      (planned = none ∧ Deploy.Private perm ∧ r = .Refuse .Private) ∨
      ((planned = some .Seed ∨ ¬ Deploy.Private perm) ∧
        match source with
        | .Same => r = .Nothing
        | .Absent => r = .CopyIn
        | .Other => (planned = none ∧ r = .Refuse .SourceDiffers) ∨
            (planned = some .Seed ∧ r = .Overwrite))
  else r = .Refuse .NotWorkspace

private theorem seeded_spec (planned : Option deploy.Mode) (live : deploy.Live)
    (source : adopt.Source) :
    adopt.seeded planned live source ⦃ r => SeedSpec planned live source r ⦄ := by
  unfold adopt.seeded SeedSpec
  cases planned with
  | none =>
    cases live with
    | Node obj perm => step* <;> simp_all
    | Absent | Stable | Span _ | Other => simp
  | some m =>
    cases m with
    | Seed =>
      cases live with
      | Node obj perm => cases source <;> simp
      | Absent | Stable | Span _ | Other => simp
    | Link | Copy | Block | Patch | Absent => simp

/-- The part `want` asks for is what the generation of now has at the path. -/
def Applied (current : Option deploy.Entry) (want : adopt.Want) : Prop :=
  ∃ cur, current = some cur ∧ PartOf want = some cur.mode

/-- What `adopt.part` answers, for a block or some keys of a file. -/
def PartSpec (planned : Option deploy.Mode) (current : Option deploy.Entry)
    (live : deploy.Live) (source : adopt.Source) (want : adopt.Want)
    (r : adopt.Adopt) : Prop :=
  (planned ≠ none ∧ planned ≠ PartOf want ∧ r = .Refuse .NotWorkspace) ∨
  ((planned = none ∨ planned = PartOf want) ∧
    match live with
    | .Absent => r = .Refuse .Missing
    | .Stable | .Other => r = .Refuse .NotAFile
    | .Node _ _ => r = .Refuse .NoPart
    | .Span _ =>
      match source with
      | .Same => r = .Nothing
      | .Absent => r = .CopyIn
      | .Other =>
        (planned ≠ none ∧ Applied current want ∧ r = .Overwrite) ∨
        (¬ (planned ≠ none ∧ Applied current want) ∧ r = .Refuse .SourceDiffers))

private theorem part_spec (planned : Option deploy.Mode) (current : Option deploy.Entry)
    (live : deploy.Live) (source : adopt.Source) (want : adopt.Want) :
    adopt.part planned current live source want ⦃ r =>
      PartSpec planned current live source want r ⦄ := by
  unfold adopt.part PartSpec
  cases planned with
  | none => cases live <;> cases source <;> simp
  | some m =>
    simp only
    step as ⟨ b, hb ⟩
    split_ifs with h
    · have hm : PartOf want = some m := hb.mp h
      cases current with
      | none => cases live <;> cases source <;> simp [hm, Applied]
      | some cur =>
        simp only
        step as ⟨ a, ha ⟩
        cases live with
        | Span d =>
          cases source with
          | Other =>
            by_cases hp : a = true
            · have := ha.mp hp
              simp_all [Applied]
            · have : ¬ PartOf want = some cur.mode := fun hx => hp (ha.mpr hx)
              simp_all [Applied]
          | Same | Absent => simp [hm]
        | Absent | Stable | Node _ _ | Other => simp [hm]
    · rw [WP.spec_ok]
      left
      exact ⟨by simp, fun hx => h (hb.mpr hx.symm), rfl⟩

/-- Full relational specification of `adopt.decide`. -/
def Spec
    (planned : Option deploy.Mode) (current : Option deploy.Entry)
    (live : deploy.Live) (source : adopt.Source) (want : adopt.Want)
    (r : adopt.Adopt) : Prop :=
  match want with
  | .Link | .Copy => WholeSpec planned current live source want r
  | .Seed => SeedSpec planned live source r
  | .Block | .Patch => PartSpec planned current live source want r

/-- Full specification and totality of `adopt.decide` (`ADOPT-1`, `ADOPT-2`, `ADOPT-3`). -/
theorem decide_spec
    (planned : Option deploy.Mode) (current : Option deploy.Entry)
    (live : deploy.Live) (source : adopt.Source) (want : adopt.Want) :
    adopt.decide planned current live source want ⦃ r =>
      Spec planned current live source want r ⦄ := by
  unfold adopt.decide Spec
  cases want with
  | Link => exact whole_spec _ _ _ _ _ (.inl rfl)
  | Copy => exact whole_spec _ _ _ _ _ (.inr rfl)
  | Seed => exact seeded_spec _ _ _
  | Block | Patch => exact part_spec _ _ _ _ _

/-- The entry an adopted file yields for `deploy.decide` (`ADOPT-1`). A block
or a patch has the digest of what stands there now. -/
def adoptedEntry (obj : ids.Digest) (exec : Bool) (perm : U16)
    (want : adopt.Want) (origin : Option deploy.Kept) : deploy.Entry :=
  { mode := match want with
      | .Link => .Link | .Copy => .Copy | .Seed => .Seed | .Block => .Block | .Patch => .Patch
    object := obj
    exec := exec
    «private» := match want with
      | .Link => false
      | _ => decide (perm.val % 64 = 0)
    origin := origin
    takeover := none }

/-- What stands at a path that can be adopted as `want`: a file, or for a
block or keys a file that has them. -/
def Adoptable (want : adopt.Want) (live : deploy.Live) (obj : ids.Digest) (perm : U16) : Prop :=
  match want with
  | .Link => live = .Node obj perm ∧ ¬ Deploy.Private perm
  | .Copy | .Seed => live = .Node obj perm
  | .Block | .Patch => live = .Span obj

private theorem whole_adoptable (planned : Option deploy.Mode) (current : Option deploy.Entry)
    (live : deploy.Live) (source : adopt.Source) (want : adopt.Want) (r : adopt.Adopt)
    (hr : WholeSpec planned current live source want r) (hact : r = .CopyIn ∨ r = .Overwrite) :
    ∃ obj perm, live = .Node obj perm ∧ (want = .Link → ¬ Deploy.Private perm) := by
  unfold WholeSpec at hr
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

private theorem adoptable (planned : Option deploy.Mode) (current : Option deploy.Entry)
    (live : deploy.Live) (source : adopt.Source) (want : adopt.Want) (r : adopt.Adopt)
    (hr : Spec planned current live source want r) (hact : r = .CopyIn ∨ r = .Overwrite) :
    ∃ obj perm, Adoptable want live obj perm := by
  unfold Spec at hr
  unfold Adoptable
  cases want with
  | Link =>
    obtain ⟨obj, perm, hl, hp⟩ := whole_adoptable _ _ _ _ _ _ hr hact
    exact ⟨obj, perm, hl, hp rfl⟩
  | Copy =>
    obtain ⟨obj, perm, hl, _⟩ := whole_adoptable _ _ _ _ _ _ hr hact
    exact ⟨obj, perm, hl⟩
  | Seed =>
    simp only at hr
    unfold SeedSpec at hr
    split_ifs at hr
    · cases live with
      | Node obj perm => exact ⟨obj, perm, rfl⟩
      | Absent | Stable | Span _ | Other => rcases hact with rfl | rfl <;> simp at hr
    · rcases hact with rfl | rfl <;> simp at hr
  | Block | Patch =>
    simp only at hr
    unfold PartSpec at hr
    rcases hr with ⟨_, _, hr⟩ | ⟨_, hr⟩
    · rcases hact with rfl | rfl <;> simp at hr
    · cases live with
      | Span d => exact ⟨d, 0#u16, rfl⟩
      | Absent | Stable | Node _ _ | Other => rcases hact with rfl | rfl <;> simp at hr

/-- claim: ADOPT-1
No drift: if `adopt.decide` returns `CopyIn` or `Overwrite`, then what stands
there can be managed as asked (`Adoptable`), and for the entry `adoptedEntry`
that the adopted file yields, `deploy.decide current (some (adoptedEntry …)) live`
returns `Nothing` or `Install` (never `Drift` and never `Displace`); `Nothing`
for a seed, a block and keys. -/
theorem no_drift
    (planned : Option deploy.Mode) (current : Option deploy.Entry)
    (live : deploy.Live) (source : adopt.Source) (want : adopt.Want)
    (exec : Bool) (origin : Option deploy.Kept) :
    adopt.decide planned current live source want ⦃ r =>
      (r = .CopyIn ∨ r = .Overwrite) →
      ∃ obj perm,
        Adoptable want live obj perm ∧
        ∃ act, deploy.decide current (some (adoptedEntry obj exec perm want origin)) live = ok act ∧
          (act = .Nothing ∨ (act = .Install ∧ (want = .Link ∨ want = .Copy))) ⦄ := by
  refine WP.spec_mono (decide_spec planned current live source want) ?_
  intro r hr hact
  obtain ⟨obj, perm, had⟩ := adoptable _ _ _ _ _ _ hr hact
  refine ⟨obj, perm, had, ?_⟩
  let adopted := adoptedEntry obj exec perm want origin
  have hdep : deploy.decide current (some adopted) live ⦃ act =>
      act = .Nothing ∨ (act = .Install ∧ (want = .Link ∨ want = .Copy)) ⦄ := by
    unfold deploy.decide
    simp only
    step as ⟨ bmet, hbmet ⟩
    split_ifs with h1
    · simp
    · have hnot : ¬ Deploy.Met adopted live := fun hx => h1 (hbmet.mpr hx)
      have hwant : (want = .Link ∨ want = .Copy) ∧ Deploy.Is adopted live := by
        cases want with
        | Link =>
          obtain ⟨rfl, hnp⟩ := had
          exact ⟨.inl rfl, perm, rfl, by simp [adopted, adoptedEntry, hnp]⟩
        | Copy =>
          obtain rfl := had
          exact ⟨.inr rfl, perm, rfl, by simp [adopted, adoptedEntry, Deploy.Private]⟩
        | Seed | Block | Patch =>
          obtain rfl := had
          exact absurd (by simp [Deploy.Met, adopted, adoptedEntry]) hnot
      step as ⟨ babs, hbabs ⟩
      split_ifs with h2
      · simp [hwant.1]
      · step as ⟨ bown, hbown ⟩
        split_ifs with h3
        · simp [hwant.1]
        · step as ⟨ bid, hbid ⟩
          have hid : bid = true := hbid.mpr hwant.2
          simp [hid, hwant.1]
  obtain ⟨act, hok, hres⟩ := spec_exists_ok hdep
  exact ⟨act, hok, hres⟩

private theorem whole_guard (planned : Option deploy.Mode) (current : Option deploy.Entry)
    (live : deploy.Live) (source : adopt.Source) (want : adopt.Want) (r : adopt.Adopt)
    (hr : WholeSpec planned current live source want r) :
    (r = .Overwrite →
      ∃ cur obj perm,
        current = some cur ∧
        (cur.mode = .Link ∨ cur.mode = .Copy) ∧
        live = .Node obj perm ∧
        ¬ Deploy.Met cur live ∧
        source = .Other) ∧
    (r = .CopyIn → source = .Absent) := by
  unfold WholeSpec at hr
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

/-- The workspace file is the one the path is deployed from, and what stands
there is not what was deployed. -/
def Deployed (planned : Option deploy.Mode) (current : Option deploy.Entry)
    (live : deploy.Live) (want : adopt.Want) : Prop :=
  match want with
  | .Link | .Copy => ∃ cur obj perm, current = some cur ∧
      (cur.mode = .Link ∨ cur.mode = .Copy) ∧ live = .Node obj perm ∧ ¬ Deploy.Met cur live
  | .Seed => planned = some .Seed
  | .Block | .Patch => planned = PartOf want ∧ Applied current want

/-- claim: ADOPT-2
`Overwrite` only when `source = Other` and the path is deployed from that
workspace file (`Deployed`). `CopyIn` only when `source = Absent`. -/
theorem overwrite_and_copy_in_guard
    (planned : Option deploy.Mode) (current : Option deploy.Entry)
    (live : deploy.Live) (source : adopt.Source) (want : adopt.Want) :
    adopt.decide planned current live source want ⦃ r =>
      (r = .Overwrite → Deployed planned current live want ∧ source = .Other) ∧
      (r = .CopyIn → source = .Absent) ⦄ := by
  refine WP.spec_mono (decide_spec planned current live source want) ?_
  intro r hr
  unfold Spec at hr
  unfold Deployed
  cases want with
  | Link | Copy =>
    obtain ⟨ho, hc⟩ := whole_guard _ _ _ _ _ _ hr
    refine ⟨fun h => ?_, hc⟩
    obtain ⟨cur, obj, perm, h1, h2, h3, h4, h5⟩ := ho h
    exact ⟨⟨cur, obj, perm, h1, h2, h3, h4⟩, h5⟩
  | Seed =>
    simp only at hr ⊢
    unfold SeedSpec at hr
    split_ifs at hr with hp
    · cases live with
      | Node obj perm =>
        rcases hr with ⟨_, _, rfl⟩ | ⟨_, hr⟩
        · simp
        · cases source with
          | Same | Absent => simp only at hr; subst hr; simp
          | Other =>
            rcases hr with ⟨_, rfl⟩ | ⟨hs, rfl⟩
            · simp
            · exact ⟨fun _ => ⟨hs, rfl⟩, by simp⟩
      | Absent | Stable | Span _ | Other => simp only at hr; subst hr; simp
    · subst hr; simp
  | Block | Patch =>
    simp only at hr ⊢
    unfold PartSpec at hr
    rcases hr with ⟨_, _, rfl⟩ | ⟨hp, hr⟩
    · simp
    · cases live with
      | Span d =>
        cases source with
        | Same | Absent => simp only at hr; subst hr; simp
        | Other =>
          rcases hr with ⟨hn, ha, rfl⟩ | ⟨_, rfl⟩
          · exact ⟨fun _ => ⟨⟨hp.resolve_left hn, ha⟩, rfl⟩, by simp⟩
          · simp
      | Absent | Stable | Node _ _ | Other => simp only at hr; subst hr; simp

/-- claim: ADOPT-3
`decide` refuses `Live::Absent`, `Live::Other`, `Live::Stable` without a
planned entry, a planned `Absent`, a planned mode of another kind than what is
asked for, a block or keys where a file is asked for, and a file without the
block or the keys that are asked for. -/
theorem refuses_non_regular
    (planned : Option deploy.Mode) (current : Option deploy.Entry)
    (live : deploy.Live) (source : adopt.Source) (want : adopt.Want) :
    adopt.decide planned current live source want ⦃ r =>
      (live = .Absent → ∃ w, r = .Refuse w) ∧
      (live = .Other → ∃ w, r = .Refuse w) ∧
      (live = .Stable ∧ planned = none → ∃ w, r = .Refuse w) ∧
      (planned = some .Absent → ∃ w, r = .Refuse w) ∧
      (∀ m, planned = some m →
        (match want with
          | .Link | .Copy => m ≠ .Link ∧ m ≠ .Copy
          | .Seed => m ≠ .Seed
          | .Block => m ≠ .Block
          | .Patch => m ≠ .Patch) → ∃ w, r = .Refuse w) ∧
      (PartOf want = none → ∀ d, live = .Span d → ∃ w, r = .Refuse w) ∧
      (PartOf want ≠ none → ∀ o p, live = .Node o p → ∃ w, r = .Refuse w) ⦄ := by
  refine WP.spec_mono (decide_spec planned current live source want) ?_
  intro r hr
  unfold Spec at hr
  cases want with
  | Link | Copy =>
    simp only at hr
    unfold WholeSpec at hr
    refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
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
    · intro hp; subst hp; exact ⟨_, hr⟩
    · rintro m hp ⟨h1, h2⟩; subst hp
      cases m <;> first | exact ⟨_, hr⟩ | exact absurd rfl h1 | exact absurd rfl h2
    · intro _ d hl; subst hl
      cases planned with
      | none => exact ⟨_, hr⟩
      | some m => cases m <;> exact ⟨_, hr⟩
    · intro h; exact absurd rfl h
  | Seed =>
    simp only at hr
    unfold SeedSpec at hr
    refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
    · intro hl; subst hl; split_ifs at hr <;> exact ⟨_, hr⟩
    · intro hl; subst hl; split_ifs at hr <;> exact ⟨_, hr⟩
    · rintro ⟨hl, _⟩; subst hl; split_ifs at hr <;> exact ⟨_, hr⟩
    · intro hp; subst hp; exact ⟨_, by simpa using hr⟩
    · intro m hp hm; subst hp
      exact ⟨.NotWorkspace, by simpa [hm] using hr⟩
    · intro _ d hl; subst hl; split_ifs at hr <;> exact ⟨_, hr⟩
    · intro h; exact absurd rfl h
  | Block | Patch =>
    simp only at hr
    unfold PartSpec at hr
    refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
    · intro hl; subst hl; rcases hr with ⟨_, _, hr⟩ | ⟨_, hr⟩ <;> exact ⟨_, hr⟩
    · intro hl; subst hl; rcases hr with ⟨_, _, hr⟩ | ⟨_, hr⟩ <;> exact ⟨_, hr⟩
    · rintro ⟨hl, _⟩; subst hl; rcases hr with ⟨_, _, hr⟩ | ⟨_, hr⟩ <;> exact ⟨_, hr⟩
    · intro hp; subst hp; exact ⟨.NotWorkspace, by simpa [PartOf] using hr⟩
    · intro m hp hm; subst hp
      exact ⟨.NotWorkspace, by simpa [PartOf, hm] using hr⟩
    · intro h; simp [PartOf] at h
    · intro _ o p hl; subst hl; rcases hr with ⟨_, _, hr⟩ | ⟨_, hr⟩ <;> exact ⟨_, hr⟩

end Gripsack.Kernel.Adopt
