import Extracted.GripsackKernel.Converge
import Extracted.GripsackKernel.Converge.Types
import Extracted.GripsackKernel.Deploy
import Extracted.GripsackKernel.Ids
import Kernel.Converge.Basic

/-!
# The converge machine: what it writes (docs/spec/deploy.md)

One call of `step` changes a destination only as `decide` says: the
single-step half of `DEP-2`, `DEP-14` and `T1`.
-/

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Kernel.Converge

open Gripsack.Kernel.Deploy

/-- `P d` holds whenever the command changes the destination `d`: by a
`Create`, an `Exchange`, a `Withdraw` or a `Splice`. -/
def WritesOnly (c : converge.Command) (P : ids.DestId → Prop) : Prop :=
  (∀ d fill, c = .Create d fill → P d) ∧ (∀ d fill, c = .Exchange d fill → P d) ∧
  (∀ d, c = .Withdraw d → P d) ∧ (∀ d cut, c = .Splice d cut → P d)

theorem WritesOnly.mono {c : converge.Command} {P Q : ids.DestId → Prop} (h : WritesOnly c P)
    (hpq : ∀ d, P d → Q d) : WritesOnly c Q :=
  ⟨fun d fill hc => hpq d (h.1 d fill hc), fun d fill hc => hpq d (h.2.1 d fill hc),
    fun d hc => hpq d (h.2.2.1 d hc), fun d cut hc => hpq d (h.2.2.2 d cut hc)⟩

/-- The command that installs an entry: the stable link, the entry's object
with the bits `written` gives, or the entry's block. Into absence it is a
`Create`, and over anything else an `Exchange`. Absence is a `Withdraw`. -/
def Installs (d : ids.DestId) (t : deploy.Entry) (live : deploy.Live) (c : converge.Command) :
    Prop :=
  match t.mode with
  | .Link => (live = .Absent → c = .Create d .Link) ∧ (live ≠ .Absent → c = .Exchange d .Link)
  | .Copy | .Seed => ∃ base p, deploy.copy_base t (Standing live) = ok base ∧ deploy.written t base = ok p ∧
      (live = .Absent → c = .Create d (.Node t.object p)) ∧
      (live ≠ .Absent → c = .Exchange d (.Node t.object p))
  | .Block | .Patch => c = .Splice d .Upsert
  | .Absent => c = .Withdraw d

/-- The command is what `decide` says for the turn and the object observed.
An Install or a Displace installs the entry of `to`. A Remove withdraws, or
cuts the block out. A Restore is one command that puts back what was
displaced with all twelve bits: a `Create` into absence, an `Exchange`
otherwise, and where a block stood in a file the block is cut out. Nothing,
Drift and Unrestored write nothing. -/
def Decided (turn : converge.Turn) (live : deploy.Live) (c : converge.Command) : Prop :=
  ∃ a, deploy.switch_action turn.from turn.to live = ok a ∧
    match a with
    | .Install => ∃ t, turn.to = some t ∧ Installs turn.dest t live c
    | .Displace => ∃ t, turn.to = some t ∧ Installs turn.dest t live c
    | .Remove => ∃ f, turn.from = some f ∧ (InFile f.mode → c = .Splice turn.dest .Remove) ∧
        (¬ InFile f.mode → c = .Withdraw turn.dest)
    | .Restore k => (Occupied turn live → c = .Splice turn.dest .Remove) ∧
        (¬ Occupied turn live →
          (live = .Absent → c = .Create turn.dest (.Node k.object k.perm)) ∧
          (live ≠ .Absent → c = .Exchange turn.dest (.Node k.object k.perm)))
    | .Nothing => False
    | .Unrestored _ => False
    | .Drift => False

set_option maxHeartbeats 4000000 in
/-- The machine changes a destination only in answer to its observation with
no temporary beside it, only the destination it is at, and only as `decide`
says. A restore is one `Create` or one `Exchange`, never a withdrawal followed
by a creation, and what it puts back has the bits that were displaced. A copy
is installed with the bits `written` gives. After Nothing, Drift and
Unrestored nothing is written (`DEP-2`, `DEP-14`). -/
theorem step_writes_as_decided (s : converge.Converge) (e : converge.Event) :
    converge.step s e ⦃ r => WritesOnly r.2 (fun d =>
      ∃ turn live, Current s = some turn ∧ d = turn.dest ∧ s.phase = .Observing ∧
        e = .Observed live none ∧ Decided turn live r.2) ⦄ := by
  have leave_ : ∀ (s : converge.Converge) (turn : converge.Turn), converge.leave s turn ⦃ r =>
      WritesOnly r.2 (fun _ => False) ⦄ := by
    intro s turn
    converge_walk [converge.leave, converge.advance, converge.enter] using [WritesOnly]
  have again_ : ∀ (s : converge.Converge) (turn : converge.Turn), converge.again s turn ⦃ r =>
      WritesOnly r.2 (fun _ => False) ⦄ := by
    intro s turn
    converge_walk [converge.again] using [WritesOnly]
  have follow_ : ∀ (s : converge.Converge) (turn : converge.Turn) (t : converge.Then),
      converge.follow s turn t ⦃ r =>
      WritesOnly r.2 (fun _ => False) ⦄ := by
    intro s turn t
    converge_walk [converge.follow] using [WritesOnly]
  have examine_ : ∀ (s : converge.Converge) (turn : converge.Turn) (out : deploy.Live) (t : converge.Then),
      converge.examine s turn out t ⦃ r =>
      WritesOnly r.2 (fun _ => False) ⦄ := by
    intro s turn out t
    converge_walk [converge.examine] using [WritesOnly]
  have install_ : ∀ (s : converge.Converge) (d : ids.DestId) (t : deploy.Entry) (live : deploy.Live),
      converge.install s d t live ⦃ r =>
      WritesOnly r.2 (fun d' => d' = d ∧ Installs d t live r.2) ⦄ := by
    intro s d t live
    converge_walk [converge.install, converge.put] using [WritesOnly, Installs]
  have act_ : ∀ (s : converge.Converge) (turn : converge.Turn) (live : deploy.Live),
      converge.act s turn live ⦃ r =>
      WritesOnly r.2 (fun d => d = turn.dest ∧ Decided turn live r.2) ⦄ := by
    intro s turn live
    converge_walk [converge.act, converge.perform, converge.install, converge.put]
      using [WritesOnly, Decided, Installs]
  have observed_ : ∀ (s : converge.Converge) (turn : converge.Turn) (ev : converge.Event),
      converge.observed s turn ev ⦃ r =>
      WritesOnly r.2 (fun d => d = turn.dest ∧ ∃ live, ev = .Observed live none ∧
        Decided turn live r.2) ⦄ := by
    intro s turn ev
    converge_walk [converge.observed] using [WritesOnly]
  have recorded_ : ∀ (s : converge.Converge) (turn : converge.Turn) (ev : converge.Event),
      converge.recorded s turn ev ⦃ r =>
      WritesOnly r.2 (fun _ => False) ⦄ := by
    intro s turn ev
    converge_walk [converge.recorded] using [WritesOnly]
  have created_ : ∀ (s : converge.Converge) (turn : converge.Turn) (ev : converge.Event),
      converge.created s turn ev ⦃ r =>
      WritesOnly r.2 (fun _ => False) ⦄ := by
    intro s turn ev
    converge_walk [converge.created] using [WritesOnly]
  have took_ : ∀ (s : converge.Converge) (turn : converge.Turn) (ev : converge.Event),
      converge.took s turn ev ⦃ r =>
      WritesOnly r.2 (fun _ => False) ⦄ := by
    intro s turn ev
    converge_walk [converge.took] using [WritesOnly]
  have spliced_ : ∀ (s : converge.Converge) (turn : converge.Turn) (ev : converge.Event),
      converge.spliced s turn ev ⦃ r =>
      WritesOnly r.2 (fun _ => False) ⦄ := by
    intro s turn ev
    converge_walk [converge.spliced] using [WritesOnly]
  have reverted_ : ∀ (s : converge.Converge) (turn : converge.Turn) (wrote : deploy.Kept) (ev : converge.Event),
      converge.reverted s turn wrote ev ⦃ r =>
      WritesOnly r.2 (fun _ => False) ⦄ := by
    intro s turn wrote ev
    converge_walk [converge.reverted] using [WritesOnly]
  have acknowledged_ : ∀ (s : converge.Converge) (turn : converge.Turn) (t : converge.Then) (ev : converge.Event),
      converge.acknowledged s turn t ev ⦃ r =>
      WritesOnly r.2 (fun _ => False) ⦄ := by
    intro s turn t ev
    converge_walk [converge.acknowledged] using [WritesOnly]
  have kept_ : ∀ (s : converge.Converge) (turn : converge.Turn) (t : converge.Then) (ev : converge.Event),
      converge.kept s turn t ev ⦃ r =>
      WritesOnly r.2 (fun _ => False) ⦄ := by
    intro s turn t ev
    converge_walk [converge.kept] using [WritesOnly]
  have finish_ : ∀ (s : converge.Converge) (ev : converge.Event), converge.ending.finish s ev ⦃ r =>
      WritesOnly r.2 (fun _ => False) ⦄ := by
    intro s ev
    converge_walk [converge.ending.finish] using [WritesOnly]
  have visit_ : ∀ (s : converge.Converge) (turn : converge.Turn) (ev : converge.Event),
      converge.visit s turn ev ⦃ r =>
      WritesOnly r.2 (fun d => d = turn.dest ∧ s.phase = .Observing ∧
        ∃ live, ev = .Observed live none ∧ Decided turn live r.2) ⦄ := by
    intro s turn ev
    converge_walk [converge.visit] using [WritesOnly]
  unfold converge.step
  step as ⟨ o, ho ⟩
  cases o with
  | some en =>
    simp only
    step as ⟨ r, hr ⟩
    simp_all [WritesOnly]
  | none =>
    simp only
    step as ⟨ b, hb ⟩
    split_ifs with hfail hlt
    · step as ⟨ r, hr ⟩
      simp_all [WritesOnly]
    · have hlt' : s.next.val < s.work.val.length := by scalar_tac
      step as ⟨ turn, hturn ⟩
      have hcur : Current s = some turn := by
        unfold Current
        rw [List.getElem?_eq_getElem hlt', hturn]
      step with visit_ as ⟨ r, hr ⟩
      exact hr.mono (fun d ⟨hd, hp, live, he, hdec⟩ => ⟨turn, live, hcur, hd, hp, he, hdec⟩)
    · have hnone : Current s = none := by
        unfold Current
        rw [List.getElem?_eq_none_iff]
        scalar_tac
      step with finish_ as ⟨ r, hr ⟩
      exact hr.mono (fun d h => h.elim)

end Gripsack.Kernel.Converge
