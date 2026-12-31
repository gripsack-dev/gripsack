import Model.World
import Model.Progress

/-!
# Deployment theorems T1–T4, T7, DEP-14, DEP-19, DEP-43 (#490)

Closed-system proofs over the Aeneas-extracted `gripsack_kernel` functions
(`converge::start`, `converge::step`, `converge::slot`, `deploy::decide`,
`deploy::same`, `deploy::settle`, `publication::allocate`, `retention::plan`)
composed via `Tauten.Machine.RSysReachable` against `deployWorld` (concurrent
user edits, crashes, and partial power-loss writebacks under A1–A6).
-/

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Model

open Classical
open Gripsack.Kernel.Deploy
open Gripsack.Kernel.Converge

/-! ## Elementary lemmas -/

@[simp] theorem upd_eq {α : Type} (f : ids.DestId → α) (d : ids.DestId) (x : α) :
    upd f d x d = x := by
  simp [upd]

theorem upd_ne {α : Type} (f : ids.DestId → α) {d d' : ids.DestId} (h : d' ≠ d) (x : α) :
    upd f d x d' = f d' := by
  simp [upd, h]

theorem entryOf_empty (z : ids.Digest) (d : ids.DestId) :
    EntryOf (emptyManifest z) d = none := by
  rw [entryOf_none_iff]
  simp [emptyManifest, Dests]

theorem valid_empty (z : ids.Digest) : ValidManifest (emptyManifest z) := by
  refine ⟨?_, ?_⟩
  · simp [emptyManifest, Dests]
  · simp [emptyManifest]

/-- What fits and was not let go of still stands. Only a seed is let go of. -/
theorem fits_stands (f : Option deploy.Entry) (l : deploy.Live) (h : Fits f l)
    (hl : ¬ LetGo f l) : Stands f l := by
  refine ⟨h, ?_⟩
  cases f with
  | none => exact Or.inl h
  | some e =>
    cases hm : e.mode with
    | Link =>
      simp only [Fits, Met, hm] at h
      exact Or.inr (Or.inl h)
    | Copy =>
      simp only [Fits, Met, hm] at h
      exact Or.inr (Or.inr ⟨e, rfl, Or.inl h⟩)
    | Block | Patch =>
      simp only [Fits, Met, hm] at h
      exact Or.inr (Or.inr ⟨e, rfl, Or.inr h⟩)
    | Seed =>
      right
      by_contra hno
      exact hl ⟨e, rfl, hm, hno⟩
    | Absent =>
      simp only [Fits, Met, hm] at h
      exact Or.inl h

theorem installs_fits {d : ids.DestId} {t : deploy.Entry} {live : deploy.Live}
    {fill : converge.Fill} {c : converge.Command}
    (hi : Installs d t live c)
    (hc : c = .Create d fill ∨ c = .Exchange d fill) :
    Met t (fillLive fill) := by
  unfold Installs at hi
  cases hm : t.mode with
  | Link =>
    simp only [hm] at hi
    rcases hc with h1 | h2
    · by_cases ha : live = .Absent
      · have heq := hi.1 ha; rw [h1] at heq; cases heq; simp [Met, hm, fillLive]
      · have heq := hi.2 ha; rw [h1] at heq; cases heq
    · by_cases ha : live = .Absent
      · have heq := hi.1 ha; rw [h2] at heq; cases heq
      · have heq := hi.2 ha; rw [h2] at heq; cases heq; simp [Met, hm, fillLive]
  | Copy =>
    simp only [hm] at hi
    rcases hi with ⟨base, p, _, hwr, hcr, hex⟩
    have hpriv : Private p ↔ t.private = true := by
      obtain ⟨r, hr, _, hp, _⟩ := Kernel.spec_exists_ok (Kernel.Deploy.written_is_the_entry t base)
      rw [hwr, Result.ok.injEq] at hr
      subst hr
      exact hp
    rcases hc with h1 | h2
    · by_cases ha : live = .Absent
      · have heq := hcr ha; rw [h1] at heq; cases heq
        simp [Met, hm, Is, fillLive, hpriv]
      · have heq := hex ha; rw [h1] at heq; cases heq
    · by_cases ha : live = .Absent
      · have heq := hcr ha; rw [h2] at heq; cases heq
      · have heq := hex ha; rw [h2] at heq; cases heq
        simp [Met, hm, Is, fillLive, hpriv]
  | Block | Patch =>
    simp only [hm] at hi
    rcases hc with h | h <;> rw [h] at hi <;> cases hi
  | Seed =>
    simp only [hm] at hi
    rcases hi with ⟨base, p, _, hwr, hcr, hex⟩
    rcases hc with h1 | h2
    · by_cases ha : live = .Absent
      · have heq := hcr ha; rw [h1] at heq; cases heq
        simp [Met, hm, fillLive]
      · have heq := hex ha; rw [h1] at heq; cases heq
    · by_cases ha : live = .Absent
      · have heq := hcr ha; rw [h2] at heq; cases heq
      · have heq := hex ha; rw [h2] at heq; cases heq
        simp [Met, hm, fillLive]
  | Absent =>
    simp only [hm] at hi
    rcases hc with h | h <;> rw [h] at hi <;> cases hi

theorem decide_nothing_cases (f t : Option deploy.Entry) (live : deploy.Live)
    (h : deploy.decide f t live = ok .Nothing) :
    (∀ e, t = some e → Met e live) ∧
    (t = none → ∀ e, f = some e →
      (e.origin = none ∧ (live = .Absent ∨ ¬ Own (some e) live)) ∨
      (∃ k, e.origin = some k ∧ live = .Node k.object k.perm)) := by
  have hspec : deploy.decide f t live ⦃ a =>
      a = .Nothing →
      (∀ e, t = some e → Met e live) ∧
      (t = none → ∀ e, f = some e →
        (e.origin = none ∧ (live = .Absent ∨ ¬ Own (some e) live)) ∨
        (∃ k, e.origin = some k ∧ live = .Node k.object k.perm)) ⦄ := by
    unfold deploy.decide
    cases t with
    | none =>
      cases f with
      | none => simp
      | some old =>
        simp only
        cases hk : old.origin with
        | none =>
          simp only
          step*
          all_goals simp_all
        | some k =>
          simp only
          step*
          all_goals simp_all [Exactly]
    | some e =>
      simp only
      step*
      all_goals simp_all
  rw [h, WP.spec_ok] at hspec
  exact hspec rfl

theorem switch_action_nothing_cases (f t : Option deploy.Entry) (live : deploy.Live)
    (h : deploy.switch_action f t live = ok .Nothing) :
    (∀ e, t = some e → Met e live) ∧
    (t = none → ∀ e, f = some e →
      (e.origin = none ∧ (live = .Absent ∨ ¬ Own (some e) live)) ∨
      (∃ k, e.origin = some k ∧ live = .Node k.object k.perm)) := by
  obtain ⟨a, ha, _, _, _, hadm, hdec⟩ :=
    Kernel.spec_exists_ok (Kernel.Converge.switch_action_spec f t live)
  rw [h, Result.ok.injEq] at ha
  subst ha
  have hnot : ¬ Consented t live := by
    intro h'
    have := hadm h'
    cases this
  exact decide_nothing_cases f t live (hdec hnot)

theorem decide_drift_or_unrestored_cases (f t : Option deploy.Entry) (live : deploy.Live)
    (a : deploy.Action) (h : deploy.decide f t live = ok a)
    (ha : a = .Drift ∨ ∃ k, a = .Unrestored k) :
    ¬ Stands f live ∧ ¬ Fits t live := by
  have hspec : deploy.decide f t live ⦃ act =>
      (act = .Drift ∨ ∃ k, act = .Unrestored k) → ¬ Stands f live ∧ ¬ Fits t live ⦄ := by
    unfold deploy.decide
    cases t with
    | none =>
      cases f with
      | none => simp
      | some old =>
        simp only
        cases hk : old.origin with
        | none =>
          simp only
          step*
          all_goals simp_all
        | some k =>
          simp only
          step*
          all_goals
            (try (intro _; refine ⟨fun hf => ?_, fun ht => ?_⟩
                  · rcases hf.2 with h1 | h2 <;> simp_all
                  · simp [Fits] at ht; simp_all))
          all_goals simp_all
    | some e =>
      simp only
      step*
      all_goals
        (try (intro _; refine ⟨fun hf => ?_, fun ht => ?_⟩
              · rcases hf.2 with h1 | h2 <;> simp_all
              · simp [Fits] at ht; simp_all))
      all_goals simp_all
  rw [h, WP.spec_ok] at hspec
  exact hspec ha

theorem switch_action_drift_or_unrestored_not_fits (f t : Option deploy.Entry) (live : deploy.Live)
    (a : deploy.Action) (h : deploy.switch_action f t live = ok a)
    (ha : a = .Drift ∨ ∃ k, a = .Unrestored k) :
    ¬ Stands f live ∧ ¬ Fits t live := by
  obtain ⟨a', ha', _, _, _, hadm, hdec⟩ :=
    Kernel.spec_exists_ok (Kernel.Converge.switch_action_spec f t live)
  rw [h, Result.ok.injEq] at ha'
  subst ha'
  have hnot : ¬ Consented t live := by
    intro h'
    have := hadm h'
    rcases ha with h1 | ⟨k, h2⟩ <;> rw [this] at * <;> cases ‹_›
  exact decide_drift_or_unrestored_cases f t live a (hdec hnot) ha

theorem switch_action_drift_to_some (f t : Option deploy.Entry) (live : deploy.Live)
    (h : deploy.switch_action f t live = ok .Drift) : ∃ e, t = some e := by
  cases t with
  | some e => exact ⟨e, rfl⟩
  | none =>
    obtain ⟨a', ha', _, _, _, _, hdec⟩ :=
      Kernel.spec_exists_ok (Kernel.Converge.switch_action_spec f none live)
    rw [h, Result.ok.injEq] at ha'; subst ha'
    have h0 := hdec (by rintro ⟨e, he, _⟩; cases he)
    have hspec : deploy.decide f none live ⦃ a => a ≠ .Drift ⦄ := by
      unfold deploy.decide
      cases f with
      | none => simp
      | some old =>
        simp only
        cases old.origin <;> simp only <;> step*
    rw [h0, WP.spec_ok] at hspec
    exact absurd rfl hspec

/-! ## The closed-system inductive invariant -/

/-- A destination's ownership and owed-displacement state agrees with `to`. -/
def TurnSettled (w : WorldState) (d : ids.DestId) : Prop :=
  (w.mine d → Fits (toEntry w d) (w.home d)) ∧
  (∀ k, w.owed d k → Originated (fromEntry w d) k → Originated (toEntry w d) k ∨ HasKept w d k)

/-- A destination has completely finished its turn: settled and no active temporary. -/
def TurnDone (w : WorldState) (d : ids.DestId) : Prop :=
  TurnSettled w d ∧ w.limbo d = none

/-- Every destination satisfies `TurnDone`. -/
def AllTurnDone (w : WorldState) : Prop :=
  ∀ d, TurnDone w d

/-- Active converging phase (before `ClearPending` and before `Halt`). -/
def ActivePhase (p : converge.Phase) : Prop :=
  p ≠ .Clearing ∧ ∀ en, p ≠ .Halted en

/-- Closed-system invariant covering T1, T2, T3, T4, T7, DEP-14, DEP-19, DEP-43. -/
structure DeployInv (x : MachineState × WorldState) : Prop where
  syncCurrent : x.2.onDiskCurrent = x.2.current
  syncPending : x.2.onDiskPending = x.2.pending
  validGens : ∀ g, ValidManifest (x.2.gens g)
  zeroEmpty : ∃ z, x.2.gens 0 = emptyManifest z
  originsAgree : ∀ d a b, fromEntry x.2 d = some a → toEntry x.2 d = some b →
    a.origin = b.origin
  curBound : x.2.current ≤ x.2.highest
  pendBound : ∀ p, x.2.pending = some p → p ≤ x.2.highest
  stagedBound : ∀ t, x.2.staged = some t → t ≤ x.2.highest ∧ ¬ x.2.pruned t
  prunedBound : ∀ g, x.2.pruned g → g ≤ x.2.highest
  curRetained : ¬ x.2.pruned x.2.current
  pendRetained : ∀ p, x.2.pending = some p → ¬ x.2.pruned p
  zeroRetained : ¬ x.2.pruned 0
  oldOrNewHome : ∀ d, x.2.mine d →
    Stands (fromEntry x.2 d) (x.2.home d) ∨ Fits (toEntry x.2 d) (x.2.home d)
  oldOrNewDisk : ∀ d, x.2.diskMine d →
    Stands (fromEntry x.2 d) (x.2.disk d) ∨ Fits (toEntry x.2 d) (x.2.disk d)
  nothingLost : ∀ d k, x.2.owed d k →
    x.2.limbo d = some (.Node k.object k.perm) ∨
    x.2.aside d = some (.Node k.object k.perm) ∨
    HasKept x.2 d k ∨
    Originated (toEntry x.2 d) k ∨
    (x.2.pending ≠ none ∧ Originated (fromEntry x.2 d) k)
  limboKnownSafe : ∀ d o p, x.2.limbo d = some (.Node o p) →
    (Own (fromEntry x.2 d) (.Node o p) ∨ IsOpt (toEntry x.2 d) (.Node o p) ∨
      Consented (toEntry x.2 d) (.Node o p)) →
    x.2.owed d ⟨o, p⟩ →
    x.2.aside d = some (.Node o p) ∨ HasKept x.2 d ⟨o, p⟩ ∨
    Originated (toEntry x.2 d) ⟨o, p⟩ ∨ (x.2.pending ≠ none ∧ Originated (fromEntry x.2 d) ⟨o, p⟩)
  unmanagedLimbo : ∀ d, fromEntry x.2 d = none → toEntry x.2 d = none → x.2.limbo d = none
  reported : x.2.pending = none → ∀ r, x.2.kept r → x.2.reported r
  restoredExact : x.2.restoredExact
  tempsRecorded : ∀ d, (x.2.limbo d ≠ none ∨ x.2.aside d ≠ none) →
    x.2.receipts d ∨ (x.2.pending ≠ none ∧ x.2.slotted d)
  settledSlotted : x.2.pending = none → ∀ d, ¬ x.2.slotted d
  settledDone : x.2.pending = none → AllTurnDone x.2
  settledSync : x.2.synced → ∀ d, x.2.diskMine d → Fits (toEntry x.2 d) (x.2.disk d)
  syncedDone : x.2.synced → AllTurnDone x.2
  syncedReceipts : x.2.synced → ∀ d, (x.2.limbo d ≠ none ∨ x.2.aside d ≠ none) → x.2.receipts d
  announcedKept : x.2.announced → ∀ r, x.2.kept r → x.2.reported r
  machineCoherent : ∀ st, x.1 = some st →
    (ActivePhase st.phase → x.2.pending ≠ none) ∧
    (ActivePhase st.phase →
      ∀ turn ∈ st.work.val, turn.from = fromEntry x.2 turn.dest ∧ turn.to = toEntry x.2 turn.dest) ∧
    (st.work.val.map (·.dest)).Nodup ∧
    (ActivePhase st.phase →
      ∀ d, fromEntry x.2 d ≠ none ∨ toEntry x.2 d ≠ none → ∃ turn ∈ st.work.val, turn.dest = d) ∧
    (∀ turn, Current st = some turn → ¬ EndPhase st.phase) ∧
    (∀ turn, Current st = some turn → (∃ en, st.phase = .Halted en) ∨ x.2.focus = some turn.dest) ∧
    (Current st = none → x.2.focus = none) ∧
    (ActivePhase st.phase →
      ∀ i (hi : i < st.next.val) (hl : i < st.work.val.length), TurnDone x.2 (st.work.val[i]).dest) ∧
    (ActivePhase st.phase →
      ∀ turn, Current st = some turn →
        (st.recorded = true → ∀ k, Forsaken turn k → HasKept x.2 turn.dest k) ∧
        (st.phase = .Recording → ∀ k, Forsaken turn k → HasKept x.2 turn.dest k) ∧
        (st.phase = .Taking → TurnSettled x.2 turn.dest) ∧
        (st.phase = .Creating ∨ st.phase = .Splicing ∨ (∃ w0, st.phase = .Reverting w0) ∨
         st.phase = .Discarding .Next ∨ st.phase = .Keeping .Next ∨ st.phase = .Reporting .Next →
           TurnDone x.2 turn.dest) ∧
        (st.phase = .Discarding .Again ∨ st.phase = .Keeping .Again ∨ st.phase = .Reporting .Again →
           x.2.limbo turn.dest = none) ∧
        (st.retries.val > 0 → x.2.mine turn.dest →
          Fits (toEntry x.2 turn.dest) (x.2.home turn.dest) ∨
          (st.retries.val = 1 ∧ x.2.limbo turn.dest = none ∧
           st.phase ≠ .Discarding .Again ∧ st.phase ≠ .Keeping .Again ∧ st.phase ≠ .Reporting .Again))) ∧
    (st.phase = .Syncing ∨ st.phase = .Forgetting ∨ st.phase = .Announcing ∨ st.phase = .Clearing → x.2.synced) ∧
    (st.phase = .Announcing ∨ st.phase = .Clearing → x.2.announced) ∧
    (x.2.synced → Current st = none) ∧
    (x.2.announced → Current st = none)

/-- Helper: the origin of a destination both manifests have is in both. -/
theorem origin_carried {x : MachineState × WorldState} (hinv : DeployInv x) {d : ids.DestId}
    {k : deploy.Kept} {e : deploy.Entry} (hte : toEntry x.2 d = some e)
    (h : Originated (fromEntry x.2 d) k) : Originated (toEntry x.2 d) k := by
  obtain ⟨f, hf, hk⟩ := h
  exact ⟨e, hte, by rw [← hinv.originsAgree d f e hf hte]; exact hk⟩

/-- Helper: a manifest read again has the destinations it had. -/
theorem rejoined_dests {m m' : deploy.Manifest} (h : Rejoined m m') : Dests m' = Dests m := by
  have := congrArg (List.map Prod.fst) h.1
  simpa [Dests, fixed, List.map_map, Function.comp_def] using this

theorem rejoined_valid {m m' : deploy.Manifest} (h : Rejoined m m') (hv : ValidManifest m) :
    ValidManifest m' := by
  refine ⟨by rw [rejoined_dests h]; exact hv.1, ?_⟩
  have := congrArg List.length h.1
  simp only [List.length_map] at this
  rw [this]; exact hv.2

theorem rejoined_empty {m' : deploy.Manifest} {z : ids.Digest} (h : Rejoined (emptyManifest z) m') :
    m' = emptyManifest z := by
  obtain ⟨hs, hr, hv⟩ := h
  have hnil : m'.slots.val = [] := by simpa [emptyManifest] using hs
  cases m' with | mk slots rest vacant =>
  have hslots : slots = alloc.vec.Vec.new deploy.Slot :=
    alloc.vec.Vec.ext _ _ (by simpa using hnil)
  simp only [emptyManifest] at hr hv ⊢
  rw [hslots, hr, hv]

/-- Helper: if `st.work` covers `from ∪ to` and every turn `i < st.work.length`
    satisfies `TurnDone`, then every destination satisfies `TurnDone`. -/
theorem allTurnDone_of_work_finished {w : WorldState} {st : converge.Converge}
    (hold : ∀ d, w.mine d → Stands (fromEntry w d) (w.home d) ∨ Fits (toEntry w d) (w.home d))
    (hunm : ∀ d, fromEntry w d = none → toEntry w d = none → w.limbo d = none)
    (hcov : ∀ d, fromEntry w d ≠ none ∨ toEntry w d ≠ none → ∃ turn ∈ st.work.val, turn.dest = d)
    (hdone : ∀ i (hi : i < st.next.val) (hl : i < st.work.val.length), TurnDone w (st.work.val[i]).dest)
    (hnone : Current st = none) :
    AllTurnDone w := by
  have hge : st.work.val.length ≤ st.next.val := by
    unfold Current at hnone
    rwa [List.getElem?_eq_none_iff] at hnone
  intro d
  by_cases hmem : fromEntry w d ≠ none ∨ toEntry w d ≠ none
  · obtain ⟨turn, htin, hdest⟩ := hcov d hmem
    obtain ⟨i, hi, heq⟩ := List.getElem_of_mem htin
    have := hdone i (by omega) hi
    rwa [heq, hdest] at this
  · push_neg at hmem
    refine ⟨⟨fun hm => ?_, fun k _ hdisp => ?_⟩, hunm d hmem.1 hmem.2⟩
    · rcases hold d hm with hf | ht
      · have hf := hf.1; rw [hmem.1] at hf; rwa [hmem.2]
      · exact ht
    · rcases hdisp with ⟨x, hx, _⟩
      rw [hmem.1] at hx; cases hx

/-- Helper: `SlotRecorded` guarantees `tempsRecorded` for `d` after taking a temporary. -/
theorem slotRecorded_covers {w : WorldState} {d : ids.DestId} {receipts' : ids.DestId → Prop}
    (hp : w.pending ≠ none) (hsr : SlotRecorded w d receipts') :
    (∀ d', w.receipts d' → receipts' d') ∧
    (receipts' d ∨ (w.pending ≠ none ∧ w.slotted d)) := by
  rcases hsr with ⟨planned, vacant, sl, hpl, hvac, hslot, hrec⟩
  have hspec := Kernel.Converge.slot_spec planned vacant
  rw [hslot, WP.spec_ok] at hspec
  cases sl with
  | Planned =>
    have hpt : planned = true := (hspec.1.mp rfl).1
    subst hrec
    exact ⟨fun _ h => h, Or.inr ⟨hp, hpl.mp hpt⟩⟩
  | Fresh =>
    subst hrec
    exact ⟨fun _ h => Or.inl h, Or.inl (Or.inr rfl)⟩

/-- Helper: `TakeStep` preserves `oldOrNewHome`, `nothingLost`, `limboKnownSafe`,
    `tempsRecorded`, and establishes `TurnSettled` at `d`. -/
theorem takeStep_preserves {st : converge.Converge} {w w' : WorldState} {d : ids.DestId}
    {newLive : deploy.Live} {newMine : Bool} {restored : Option deploy.Kept}
    (hinv : DeployInv (some st, w))
    (hpend : w.pending ≠ none)
    (hlimbo_none : w.limbo d = none)
    (hmanaged : fromEntry w d ≠ none ∨ toEntry w d ≠ none)
    (htake : TakeStep w w' d newLive newMine restored)
    (hnew : newMine = true → Fits (toEntry w d) newLive)
    (hrest_exact : ∀ k, restored = some k → Originated (fromEntry w d) k)
    (hrest_owed : ∀ k, Originated (fromEntry w d) k →
      Originated (toEntry w d) k ∨ HasKept w d k ∨ restored = some k)
    (hevict : ∀ k, Evicted (toEntry w d) k → HasKept w d k) :
    (∀ d', w'.mine d' → Stands (fromEntry w' d') (w'.home d') ∨ Fits (toEntry w' d') (w'.home d')) ∧
    (∀ d' k, w'.owed d' k →
      w'.limbo d' = some (.Node k.object k.perm) ∨
      w'.aside d' = some (.Node k.object k.perm) ∨
      HasKept w' d' k ∨
      Originated (toEntry w' d') k ∨
      (w'.pending ≠ none ∧ Originated (fromEntry w' d') k)) ∧
    (∀ d' o p, w'.limbo d' = some (.Node o p) →
      (Own (fromEntry w' d') (.Node o p) ∨ IsOpt (toEntry w' d') (.Node o p) ∨
        Consented (toEntry w' d') (.Node o p)) →
      w'.owed d' ⟨o, p⟩ →
      w'.aside d' = some (.Node o p) ∨ HasKept w' d' ⟨o, p⟩ ∨
      Originated (toEntry w' d') ⟨o, p⟩ ∨ (w'.pending ≠ none ∧ Originated (fromEntry w' d') ⟨o, p⟩)) ∧
    (∀ d', fromEntry w' d' = none → toEntry w' d' = none → w'.limbo d' = none) ∧
    w'.restoredExact ∧
    (∀ d', (w'.limbo d' ≠ none ∨ w'.aside d' ≠ none) →
      w'.receipts d' ∨ (w'.pending ≠ none ∧ w'.slotted d')) ∧
    TurnSettled w' d ∧
    (∀ d', d' ≠ d → TurnDone w d' → TurnDone w' d') := by
  rcases htake with ⟨_, hgens, _, _, hcur, hpen, _, _, _, hkept, _,
    _, _, haside, hsl, _, _, _, _, hhome, hmine, hlimbo, hslot, howed, hrex⟩
  have hfe : ∀ d', fromEntry w' d' = fromEntry w d' := fun d' => by
    simp [fromEntry, fromGen, hgens, hpen, hcur]
  have hte : ∀ d', toEntry w' d' = toEntry w d' := fun d' => by
    simp [toEntry, hgens, hcur]
  have hhk : ∀ d' k, HasKept w' d' k ↔ HasKept w d' k := fun d' k => by
    simp [HasKept, hkept]
  obtain ⟨hrec_mono, hrec_d⟩ := slotRecorded_covers hpend hslot
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · intro d' hm
    simp only [hfe, hte, hhome, hmine] at hm ⊢
    by_cases hdd : d' = d
    · subst hdd; simp only [upd_eq] at hm ⊢
      exact Or.inr (hnew hm)
    · rw [upd_ne _ hdd] at hm ⊢
      exact hinv.oldOrNewHome d' hm
  · intro d' k ho
    rw [howed] at ho
    simp only [hfe, hte, hhk, hlimbo, haside, hpen]
    by_cases hdd : d' = d
    · subst d'
      simp only [↓reduceIte, upd_eq] at ho ⊢
      rcases ho with ⟨ho_old | ⟨hnode, _⟩, _⟩
      · rcases hinv.nothingLost d k ho_old with hl | ha | hk | htd | hfd
        · rw [hlimbo_none] at hl; cases hl
        · exact Or.inr (Or.inl ha)
        · exact Or.inr (Or.inr (Or.inl hk))
        · exact Or.inr (Or.inr (Or.inr (Or.inl htd)))
        · exact Or.inr (Or.inr (Or.inr (Or.inr hfd)))
      · exact Or.inl (by rw [hnode])
    · simp only [hdd, ↓reduceIte, upd_ne _ hdd] at ho ⊢
      exact hinv.nothingLost d' k ho
  · intro d' o p hl hkn ho
    rw [howed] at ho
    simp only [hfe, hte, hhk, hlimbo, haside, hpen] at hl hkn ⊢
    by_cases hdd : d' = d
    · subst d'
      simp only [↓reduceIte, upd_eq] at hl ho
      have hwh : w.home d = .Node o p := Option.some.inj hl
      rcases ho with ⟨ho_old | ⟨_, hfor⟩, _⟩
      · rcases hinv.nothingLost d ⟨o, p⟩ ho_old with hlim | ha | hk | htd | hfd
        · rw [hlimbo_none] at hlim; cases hlim
        · exact Or.inl ha
        · exact Or.inr (Or.inl hk)
        · exact Or.inr (Or.inr (Or.inl htd))
        · exact Or.inr (Or.inr (Or.inr hfd))
      · rw [hwh] at hfor
        rcases hkn with hown | his | ⟨y, hy, ⟨ko, kp⟩, hk, hex⟩
        · exact absurd hown hfor.1
        · exact absurd his hfor.2
        · cases hex
          by_cases hor : y.origin = some ⟨ko, kp⟩
          · exact Or.inr (Or.inr (Or.inl ⟨y, hy, hor⟩))
          · exact Or.inr (Or.inl (hevict _ ⟨y, hy, hk, hor⟩))
    · simp only [hdd, ↓reduceIte, upd_ne _ hdd] at hl ho ⊢
      exact hinv.limboKnownSafe d' o p hl hkn ho
  · intro d' hf ht
    rw [hfe] at hf; rw [hte] at ht; rw [hlimbo]
    have hne : d' ≠ d := by
      intro heq; subst heq
      rcases hmanaged with h1 | h2 <;> contradiction
    rw [upd_ne _ hne]
    exact hinv.unmanagedLimbo d' hf ht
  · exact hrex.mpr ⟨hinv.restoredExact, hrest_exact⟩
  · intro d' htmp
    rw [hpen, hsl]
    by_cases hdd : d' = d
    · subst d'; exact hrec_d
    · rw [hlimbo, upd_ne _ hdd, haside] at htmp
      rcases hinv.tempsRecorded d' htmp with hr | hp'
      · exact Or.inl (hrec_mono d' hr)
      · exact Or.inr hp'
  · refine ⟨fun hm => ?_, fun k ho hdisp => ?_⟩
    · simp only [hte, hhome, hmine, upd_eq] at hm ⊢
      exact hnew hm
    · simp only [howed, hfe, hte, hhk] at ho hdisp ⊢
      simp only [↓reduceIte] at ho
      rcases hrest_owed k hdisp with h1 | h2 | h3
      · exact Or.inl h1
      · exact Or.inr h2
      · exact absurd h3 ho.2
  · intro d' hne ⟨⟨hm, ho⟩, hlim⟩
    refine ⟨⟨fun hm' => ?_, fun k ho' hdisp => ?_⟩, ?_⟩
    · simp only [hte, hhome, hmine, upd_ne _ hne] at hm' ⊢
      exact hm hm'
    · simp only [howed, hfe, hte, hhk] at ho' hdisp ⊢
      simp only [hne, ↓reduceIte] at ho'
      exact ho k ho' hdisp
    · rw [hlimbo, upd_ne _ hne]; exact hlim

/-! ## Inductive preservation lemmas -/

private theorem inv_init (x : MachineState × WorldState) (h : Init x) : DeployInv x := by
  rcases x with ⟨s, w⟩
  rcases h with ⟨rfl, ⟨z, hz⟩, hhigh, hstg, hcur, hpen, hodc, hodp, hpr, hkept, hrep,
    hhome, hdisk, hlimbo, haside, hrec, hsl, hmine, hdm, howed, hrex, hq, hsy, hann, hfoc⟩
  have hfe : ∀ d, fromEntry w d = none := fun d => by
    simp [fromEntry, fromGen, hpen, hcur, hz, entryOf_empty]
  have hte : ∀ d, toEntry w d = none := fun d => by
    simp [toEntry, hcur, hz, entryOf_empty]
  exact {
    syncCurrent := by rw [hodc, hcur]
    syncPending := by rw [hodp, hpen]
    validGens := fun g => by rw [hz g]; exact valid_empty z
    zeroEmpty := ⟨z, hz 0⟩
    originsAgree := fun d a b _ hb => by simp [hte] at hb
    curBound := by dsimp only; omega
    pendBound := fun p hp => by rw [hpen] at hp; cases hp
    stagedBound := fun t ht => by rw [hstg] at ht; cases ht
    prunedBound := fun g hg => absurd hg (hpr g)
    curRetained := hpr w.current
    pendRetained := fun p hp => by rw [hpen] at hp; cases hp
    zeroRetained := hpr 0
    oldOrNewHome := fun d _ => Or.inl (by simp [hfe, hhome, Fits, Stands])
    oldOrNewDisk := fun d _ => Or.inl (by simp [hfe, hdisk, Fits, Stands])
    nothingLost := fun d k ho => absurd ho (howed d k)
    limboKnownSafe := fun d o p hl _ _ => by rw [hlimbo] at hl; cases hl
    unmanagedLimbo := fun d _ _ => hlimbo d
    reported := fun _ r hr => absurd hr (hkept r)
    restoredExact := hrex
    tempsRecorded := fun d ht => by rcases ht with h | h <;> simp [hlimbo, haside] at h
    settledSlotted := fun _ d => hsl d
    settledDone := fun _ d => ⟨⟨fun _ => by simp [hte, hhome, Fits], fun k ho => absurd ho (howed d k)⟩, hlimbo d⟩
    settledSync := fun hs => absurd hs hsy
    syncedDone := fun hs => absurd hs hsy
    syncedReceipts := fun hs => absurd hs hsy
    announcedKept := fun ha => absurd ha hann
    machineCoherent := fun st hs => by cases hs
  }

private theorem inv_adversary (s : MachineState) (w w' : WorldState)
    (hinv : DeployInv (s, w)) (ha : deployWorld.adversary w w') : DeployInv (s, w') := by
  rcases ha with ⟨d, o, durable, rfl⟩
  let w1 : WorldState := { w with
    home := upd w.home d o, mine := upd w.mine d False,
    disk := if durable then upd w.disk d o else w.disk,
    diskMine := if durable then upd w.diskMine d False else w.diskMine, quiet := False }
  have hts : ∀ d', TurnSettled w d' → TurnSettled w1 d' := by
    intro d' ⟨hm, ho⟩
    refine ⟨fun hm' => ?_, ho⟩
    by_cases hdd : d' = d
    · subst hdd; simp [w1] at hm'
    · simp only [w1, upd_ne _ hdd] at hm' ⊢; exact hm hm'
  have htd : ∀ d', TurnDone w d' → TurnDone w1 d' :=
    fun d' ⟨hs, hl⟩ => ⟨hts d' hs, hl⟩
  exact {
    syncCurrent := hinv.syncCurrent
    syncPending := hinv.syncPending
    validGens := hinv.validGens
    zeroEmpty := hinv.zeroEmpty
    originsAgree := hinv.originsAgree
    curBound := hinv.curBound
    pendBound := hinv.pendBound
    stagedBound := hinv.stagedBound
    prunedBound := hinv.prunedBound
    curRetained := hinv.curRetained
    pendRetained := hinv.pendRetained
    zeroRetained := hinv.zeroRetained
    oldOrNewHome := fun d' hm => by
      by_cases hdd : d' = d
      · subst hdd; simp at hm
      · simp only [upd_ne _ hdd] at hm ⊢; exact hinv.oldOrNewHome d' hm
    oldOrNewDisk := fun d' hm => by
      dsimp only at hm ⊢
      cases durable with
      | false => simpa [fromEntry, fromGen, toEntry] using hinv.oldOrNewDisk d' hm
      | true =>
        by_cases hdd : d' = d
        · subst hdd; simp at hm
        · simp only [↓reduceIte, upd_ne _ hdd] at hm ⊢; exact hinv.oldOrNewDisk d' hm
    nothingLost := hinv.nothingLost
    limboKnownSafe := hinv.limboKnownSafe
    unmanagedLimbo := hinv.unmanagedLimbo
    reported := hinv.reported
    restoredExact := hinv.restoredExact
    tempsRecorded := hinv.tempsRecorded
    settledSlotted := hinv.settledSlotted
    settledDone := fun hp d' => htd d' (hinv.settledDone hp d')
    settledSync := fun hs d' hm => by
      dsimp only at hs hm ⊢
      cases durable with
      | false => simpa [toEntry] using hinv.settledSync hs d' hm
      | true =>
        by_cases hdd : d' = d
        · subst hdd; simp at hm
        · simp only [↓reduceIte, upd_ne _ hdd] at hm ⊢; exact hinv.settledSync hs d' hm
    syncedDone := fun hs d' => htd d' (hinv.syncedDone hs d')
    syncedReceipts := hinv.syncedReceipts
    announcedKept := hinv.announcedKept
    machineCoherent := fun st hst => by
      obtain ⟨h1, h2, h3, h4, h5, h6, h7, h8, h9, h10, h11, h12, h13⟩ := hinv.machineCoherent st hst
      refine ⟨h1, h2, h3, h4, h5, h6, h7, fun hact i hi hl => htd _ (h8 hact i hi hl),
        fun hact turn hcur => ?_, h10, h11, h12, h13⟩
      obtain ⟨hr1, hr2, htak, hr3, hlim_ag, hr4⟩ := h9 hact turn hcur
      refine ⟨hr1, hr2, fun hp => hts _ (htak hp), fun hp => htd _ (hr3 hp), hlim_ag, fun hret hm => ?_⟩
      by_cases hdd : turn.dest = d
      · rw [hdd] at hm; simp at hm
      · simp only [upd_ne _ hdd] at hm ⊢; exact hr4 hret hm
  }

private theorem inv_stage (w w' : WorldState) (m : deploy.Manifest) (obs : publication.Allocation)
    (g : Option generation.GenerationId)
    (hinv : DeployInv (none, w))
    (hdel : deliver w (.stage m obs))
    (halloc : publication.allocate obs = ok g)
    (hint : interpret w (.staged g m) w') :
    DeployInv (none, w') := by
  have hall := Kernel.Publication.allocate_exceeds_floor obs
  rw [halloc, WP.spec_ok] at hall
  cases g with
  | none =>
    simp only [interpret] at hint; subst hint; exact hinv
  | some g' =>
    rcases hint with ⟨hpen, hgt, rfl⟩
    have hcb : w.current ≤ w.highest := hinv.curBound
    have hcur_ne : w.current ≠ g'.number.val := by omega
    have h0_ne : (0 : Nat) ≠ g'.number.val := by omega
    have hnot_pr : ¬ w.pruned g'.number.val := fun hp => by
      have hpb : g'.number.val ≤ w.highest := hinv.prunedBound _ hp
      omega
    let w1 : WorldState := { w with
      gens := fun n => if n = g'.number.val then m else w.gens n,
      highest := g'.number.val, staged := some g'.number.val }
    have hfe : ∀ d, fromEntry w1 d = fromEntry w d := fun d => by
      simp [w1, fromEntry, fromGen, hpen, hcur_ne]
    have hte : ∀ d, toEntry w1 d = toEntry w d := fun d => by
      simp [w1, toEntry, hcur_ne]
    have htd : ∀ d, TurnDone w1 d ↔ TurnDone w d := fun d => by
      simp [w1, TurnDone, TurnSettled, hfe, hte, HasKept]
    exact {
      syncCurrent := hinv.syncCurrent
      syncPending := hinv.syncPending
      validGens := fun k => by
        by_cases hkg : k = g'.number.val
        · subst hkg; simp [hdel.2.2.1]
        · simp [hkg]; exact hinv.validGens k
      zeroEmpty := by obtain ⟨z, hz⟩ := hinv.zeroEmpty; exact ⟨z, by dsimp only at hz; simp [h0_ne, hz]⟩
      originsAgree := fun d a b ha hb => by
        rw [hfe] at ha; rw [hte] at hb; exact hinv.originsAgree d a b ha hb
      curBound := by dsimp only; omega
      pendBound := fun p hp => by rw [hpen] at hp; cases hp
      stagedBound := fun t ht => by cases ht; exact ⟨Nat.le_refl _, hnot_pr⟩
      prunedBound := fun k hk => by dsimp only; have hpb : k ≤ w.highest := hinv.prunedBound k hk; omega
      curRetained := hinv.curRetained
      pendRetained := hinv.pendRetained
      zeroRetained := hinv.zeroRetained
      oldOrNewHome := fun d hm => by rw [hfe, hte]; exact hinv.oldOrNewHome d hm
      oldOrNewDisk := fun d hm => by rw [hfe, hte]; exact hinv.oldOrNewDisk d hm
      nothingLost := fun d k ho => by rw [hfe, hte]; exact hinv.nothingLost d k ho
      limboKnownSafe := fun d o p hl hkn ho => by
        rw [hfe, hte] at hkn ⊢; exact hinv.limboKnownSafe d o p hl hkn ho
      unmanagedLimbo := fun d hf ht => by
        rw [hfe] at hf; rw [hte] at ht; exact hinv.unmanagedLimbo d hf ht
      reported := hinv.reported
      restoredExact := hinv.restoredExact
      tempsRecorded := hinv.tempsRecorded
      settledSlotted := hinv.settledSlotted
      settledDone := fun hp d => (htd d).mpr (hinv.settledDone hp d)
      settledSync := fun hs d hm => by rw [hte]; exact hinv.settledSync hs d hm
      syncedDone := fun hs d => (htd d).mpr (hinv.syncedDone hs d)
      syncedReceipts := hinv.syncedReceipts
      announcedKept := hinv.announcedKept
      machineCoherent := fun st hs => by cases hs
    }

private theorem inv_equal_apply (w w' : WorldState) (cur cand : deploy.Manifest)
    (actions : Slice deploy.Action) (missing : Bool) (eq : Bool) (how : deploy.Settle)
    (hinv : DeployInv (none, w))
    (hdel : deliver w (.equalApply cur cand actions missing))
    (hsame : deploy.same cur cand = ok eq)
    (hset : deploy.settle actions missing = ok how)
    (hint : interpret w (.equalApplied eq how) w') :
    DeployInv (none, w') := by
  have _ := Kernel.Deploy.same_spec cur cand
  have _ := Kernel.Deploy.settle_spec actions missing
  rcases hint with ⟨hgens, hhigh, hstg, hpr, hkept, hrep, hhome, hdisk, hlimbo, haside,
    hrec, hmine, hdm, howed, hrex, hq, hsy, hann, hfoc, hcur, hodc, h1, h2, h3, h4⟩
  cases eq with
  | false => rw [h4 rfl]; exact hinv
  | true =>
    cases how with
    | Unchanged => rw [h1 ⟨rfl, rfl⟩]; exact hinv
    | Drifted => rw [h2 ⟨rfl, rfl⟩]; exact hinv
    | Repair =>
      obtain ⟨hpen', hodp', hsl'⟩ := h3 ⟨rfl, rfl⟩
      have hpen : w.pending = none := hdel.1
      have hte : ∀ d, toEntry w' d = toEntry w d := fun d => by simp [toEntry, hgens, hcur]
      have hfe0 : ∀ d, fromEntry w' d = none := fun d => by
        obtain ⟨z, hz⟩ := hinv.zeroEmpty
        dsimp only at hz
        simp [fromEntry, fromGen, hpen', hgens, hz, entryOf_empty]
      have hfe_w : ∀ d, fromEntry w d = toEntry w d := fun d => by
        simp [fromEntry, fromGen, hpen, toEntry]
      exact {
        syncCurrent := by rw [hodc, hcur, hinv.syncCurrent]
        syncPending := by rw [hodp', hpen']
        validGens := fun g => by rw [hgens]; exact hinv.validGens g
        zeroEmpty := by rw [hgens]; exact hinv.zeroEmpty
        originsAgree := fun d a _ ha => by rw [hfe0] at ha; cases ha
        curBound := by rw [hcur, hhigh]; exact hinv.curBound
        pendBound := fun p hp => by rw [hpen'] at hp; cases hp; exact Nat.zero_le _
        stagedBound := fun t ht => by rw [hstg] at ht; rw [hhigh, hpr]; exact hinv.stagedBound t ht
        prunedBound := fun g hg => by rw [hpr] at hg; rw [hhigh]; exact hinv.prunedBound g hg
        curRetained := by rw [hpr, hcur]; exact hinv.curRetained
        pendRetained := fun p hp => by rw [hpen'] at hp; cases hp; rw [hpr]; exact hinv.zeroRetained
        zeroRetained := by rw [hpr]; exact hinv.zeroRetained
        oldOrNewHome := fun d hm => by
          rw [hmine] at hm; rw [hte, hhome]
          exact Or.inr ((hinv.settledDone hpen d).1.1 hm)
        oldOrNewDisk := fun d hm => by
          rw [hdm] at hm; rw [hte, hdisk]
          rcases hinv.oldOrNewDisk d hm with hf | ht
          · rw [hfe_w] at hf; exact Or.inr hf.1
          · exact Or.inr ht
        nothingLost := fun d k ho => by
          rw [howed] at ho; rw [hlimbo, haside, hte]
          rcases hinv.nothingLost d k ho with h | h | h | h | ⟨hnp, _⟩
          · exact Or.inl h
          · exact Or.inr (Or.inl h)
          · exact Or.inr (Or.inr (Or.inl (by simpa [HasKept, hkept] using h)))
          · exact Or.inr (Or.inr (Or.inr (Or.inl h)))
          · exact absurd hpen hnp
        limboKnownSafe := fun d o p hl _ _ => by
          rw [hlimbo, (hinv.settledDone hpen d).2] at hl; cases hl
        unmanagedLimbo := fun d _ _ => by rw [hlimbo]; exact (hinv.settledDone hpen d).2
        reported := fun hp => by rw [hpen'] at hp; cases hp
        restoredExact := by rw [hrex]; exact hinv.restoredExact
        tempsRecorded := fun d ht => by
          rw [hlimbo, haside] at ht
          rcases hinv.tempsRecorded d ht with hr | ⟨hnp, _⟩
          · exact Or.inl (by rw [hrec]; exact hr)
          · exact absurd hpen hnp
        settledSlotted := fun hp => by rw [hpen'] at hp; cases hp
        settledDone := fun hp => by rw [hpen'] at hp; cases hp
        settledSync := fun hs d hm => by
          rw [hsy] at hs; rw [hdm] at hm; rw [hte, hdisk]; exact hinv.settledSync hs d hm
        syncedDone := fun hs d => by
          rw [hsy] at hs
          refine ⟨⟨fun hm => ?_, fun k _ hdisp => ?_⟩, ?_⟩
          · rw [hmine] at hm; rw [hte, hhome]; exact (hinv.syncedDone hs d).1.1 hm
          · rcases hdisp with ⟨x, hx, _⟩; rw [hfe0] at hx; cases hx
          · rw [hlimbo]; exact (hinv.settledDone hpen d).2
        syncedReceipts := fun hs d ht => by
          rw [hsy] at hs; rw [hlimbo, haside] at ht; rw [hrec]; exact hinv.syncedReceipts hs d ht
        announcedKept := fun ha r hr => by
          rw [hann] at ha; rw [hkept] at hr; rw [hrep]; exact hinv.announcedKept ha r hr
        machineCoherent := fun st hs => by cases hs
      }

private theorem inv_rollback (w w' : WorldState) (g : Nat)
    (hinv : DeployInv (none, w))
    (hdel : deliver w (.rollback g))
    (hint : interpret w (.rolledBack g) w') :
    DeployInv (none, w') := by
  rcases hint with ⟨_, hnotpr, rfl⟩
  exact {
    syncCurrent := hinv.syncCurrent
    syncPending := hinv.syncPending
    validGens := hinv.validGens
    zeroEmpty := hinv.zeroEmpty
    originsAgree := hinv.originsAgree
    curBound := hinv.curBound
    pendBound := hinv.pendBound
    stagedBound := fun t ht => by cases ht; exact ⟨hdel.2.2.1, hnotpr⟩
    prunedBound := hinv.prunedBound
    curRetained := hinv.curRetained
    pendRetained := hinv.pendRetained
    zeroRetained := hinv.zeroRetained
    oldOrNewHome := hinv.oldOrNewHome
    oldOrNewDisk := hinv.oldOrNewDisk
    nothingLost := hinv.nothingLost
    limboKnownSafe := hinv.limboKnownSafe
    unmanagedLimbo := hinv.unmanagedLimbo
    reported := hinv.reported
    restoredExact := hinv.restoredExact
    tempsRecorded := hinv.tempsRecorded
    settledSlotted := hinv.settledSlotted
    settledDone := hinv.settledDone
    settledSync := hinv.settledSync
    syncedDone := hinv.syncedDone
    syncedReceipts := hinv.syncedReceipts
    announcedKept := hinv.announcedKept
    machineCoherent := fun st hs => by cases hs
  }

private theorem inv_commit (st : converge.Converge) (cmd : converge.Command)
    (w w' : WorldState) (fromM toM : deploy.Manifest)
    (hinv : DeployInv (none, w))
    (hdel : deliver w (.commit fromM toM))
    (hstart : converge.start fromM toM = ok (st, cmd))
    (hint : interpret w (.committed toM cmd) w') :
    DeployInv (some st, w') := by
  rcases hdel with ⟨hpen, tgt, hstg, rfl, hrej, horig, hself⟩
  rcases hint with ⟨tgt', planned, hstg', hnotpr, rfl⟩
  rw [hstg] at hstg'; cases hstg'
  obtain ⟨htgt_le, _⟩ := hinv.stagedBound tgt hstg
  have hvalid : ValidManifest toM := rejoined_valid hrej (hinv.validGens tgt)
  have hst := start_spec (w.gens w.current) toM (hinv.validGens w.current) hvalid
  rw [hstart, WP.spec_ok] at hst
  dsimp only at hst
  obtain ⟨hnx, hrec, hret, hwork, hnodup, hcov, hsome, hnone⟩ := hst
  let w1 : WorldState := { w with
    gens := fun n => if n = tgt then toM else w.gens n,
    staged := none, pending := some w.current,
    onDiskPending := some w.current, current := tgt, onDiskCurrent := tgt,
    slotted := planned,
    mine := fun d => w.mine d ∧ ¬ LetGo (toEntry w d) (w.home d),
    disk := if cmd = .Sync then w.home else w.disk,
    diskMine := if cmd = .Sync then (fun d => w.mine d ∧ ¬ LetGo (toEntry w d) (w.home d))
      else (fun d => w.diskMine d ∧ ¬ LetGo (toEntry w d) (w.disk d)),
    receipts := if cmd = .Sync then (fun d => w.limbo d ≠ none ∨ w.aside d ≠ none) else w.receipts,
    quiet := True, synced := (cmd = .Sync), announced := False,
    focus := cmdDest cmd }
  have hgcur : (if w.current = tgt then toM else w.gens w.current) = w.gens w.current := by
    split_ifs with h
    · rw [hself h.symm, h]
    · rfl
  have hfe : ∀ d, fromEntry w1 d = toEntry w d := fun d => by
    change EntryOf (if w.current = tgt then toM else w.gens w.current) d
      = EntryOf (w.gens w.current) d
    rw [hgcur]
  have hte1 : ∀ d, toEntry w1 d = EntryOf toM d := fun d => by
    simp [w1, toEntry]
  have hfe_w : ∀ d, fromEntry w d = toEntry w d := fun d => by
    simp [fromEntry, fromGen, hpen, toEntry]
  have hsync_none : cmd = .Sync → Current st = none := by
    intro hsy
    cases hc : Current st with
    | none => rfl
    | some t' => rw [(hsome t' hc).2] at hsy; cases hsy
  have hsync_empty : cmd = .Sync → ∀ d, toEntry w d = none ∧ EntryOf toM d = none := by
    intro hsy d
    have hcn := hsync_none hsy
    have hlen0 : st.work.val.length = 0 := by
      unfold Current at hcn; rw [hnx] at hcn
      have := (List.getElem?_eq_none_iff).mp hcn
      simp at this; exact List.length_eq_zero_iff.mpr this
    by_contra hne
    have hor : EntryOf (w.gens w.current) d ≠ none ∨ EntryOf toM d ≠ none := by
      simp only [toEntry] at hne; tauto
    obtain ⟨t, ht, _⟩ := hcov d hor
    have := List.length_pos_of_mem ht; omega
  change DeployInv (some st, w1)
  exact {
    syncCurrent := rfl
    syncPending := rfl
    validGens := fun g => by
      dsimp only [w1]
      split_ifs
      · exact hvalid
      · exact hinv.validGens g
    zeroEmpty := by
      obtain ⟨z, hz⟩ := hinv.zeroEmpty
      refine ⟨z, ?_⟩
      dsimp only [w1] at hz ⊢
      split_ifs with h
      · subst h; rw [hz] at hrej; exact rejoined_empty hrej
      · exact hz
    originsAgree := fun d a b ha hb => by
      dsimp only at ha hb
      rw [hfe] at ha; rw [hte1] at hb; exact horig d a b ha hb
    curBound := htgt_le
    pendBound := fun p hp => by cases hp; exact hinv.curBound
    stagedBound := fun t ht => by cases ht
    prunedBound := hinv.prunedBound
    curRetained := hnotpr
    pendRetained := fun p hp => by cases hp; exact hinv.curRetained
    zeroRetained := hinv.zeroRetained
    oldOrNewHome := fun d hm => by dsimp only at hm ⊢; rw [hfe]; exact Or.inl (fits_stands _ _ ((hinv.settledDone hpen d).1.1 hm.1) hm.2)
    oldOrNewDisk := fun d hm => by
      dsimp only [w1] at hm ⊢
      rw [show fromEntry w1 d = toEntry w d from hfe d]
      by_cases hsy : cmd = .Sync
      · simp only [hsy, ↓reduceIte] at hm ⊢
        exact Or.inl (fits_stands _ _ ((hinv.settledDone hpen d).1.1 hm.1) hm.2)
      · simp only [hsy, ↓reduceIte] at hm ⊢
        rcases hinv.oldOrNewDisk d hm.1 with hf | ht
        · rw [hfe_w] at hf; exact Or.inl hf
        · exact Or.inl (fits_stands _ _ ht hm.2)
    nothingLost := fun d k ho => by
      dsimp only at ho ⊢; rw [hfe]
      rcases hinv.nothingLost d k ho with h | h | h | h | ⟨hnp, _⟩
      · exact Or.inl h
      · exact Or.inr (Or.inl h)
      · exact Or.inr (Or.inr (Or.inl h))
      · exact Or.inr (Or.inr (Or.inr (Or.inr ⟨by simp [w1], h⟩)))
      · exact absurd hpen hnp
    limboKnownSafe := fun d o p hl _ _ => by
      dsimp only [w1] at hl; rw [(hinv.settledDone hpen d).2] at hl; cases hl
    unmanagedLimbo := fun d _ _ => (hinv.settledDone hpen d).2
    reported := fun hp => by cases hp
    restoredExact := hinv.restoredExact
    tempsRecorded := fun d ht => by
      dsimp only [w1] at ht ⊢
      by_cases hsy : cmd = .Sync
      · left; simp only [hsy, ↓reduceIte]; exact ht
      · simp only [hsy, ↓reduceIte]
        rcases hinv.tempsRecorded d ht with hr | ⟨hnp, _⟩
        · exact Or.inl hr
        · exact absurd hpen hnp
    settledSlotted := fun hp => by cases hp
    settledDone := fun hp => by cases hp
    settledSync := fun hsy d hm => by
      dsimp only [w1] at hsy hm ⊢
      simp only [hsy, ↓reduceIte] at hm ⊢
      obtain ⟨hfe0, hte0⟩ := hsync_empty hsy d
      have hfit := (hinv.settledDone hpen d).1.1 hm.1
      dsimp only at hfit
      rw [hfe0] at hfit
      change Fits (toEntry w1 d) (w.home d)
      rw [hte1, hte0]; exact hfit
    syncedDone := fun hsy d => by
      dsimp only [w1] at hsy ⊢
      obtain ⟨hfe0, hte0⟩ := hsync_empty hsy d
      refine ⟨⟨fun hm => ?_, fun k _ hdisp => ?_⟩, (hinv.settledDone hpen d).2⟩
      · have hfit := (hinv.settledDone hpen d).1.1 hm.1
        dsimp only at hfit
        rw [hfe0] at hfit
        change Fits (toEntry w1 d) (w.home d)
        rw [hte1, hte0]; exact hfit
      · rw [hfe] at hdisp; rcases hdisp with ⟨x, hx, _⟩; rw [hfe0] at hx; cases hx
    syncedReceipts := fun hsy d ht => by dsimp only [w1] at hsy ht ⊢; simp only [hsy, ↓reduceIte]; exact ht
    announcedKept := fun ha => by cases ha
    machineCoherent := fun st' hst' => by
      cases hst'
      refine ⟨(fun _ => by simp [w1]), (fun _ turn ht => ?_), hnodup, (fun _ d hd => ?_),
        (fun turn ht => by rw [(hsome turn ht).1]; intro h; cases h),
        (fun turn ht => Or.inr (by dsimp only [w1]; rw [(hsome turn ht).2]; rfl)),
        (fun hn => by dsimp only [w1]; rw [(hnone hn).2]; rfl),
        (fun _ i hi _ => by rw [hnx] at hi; simp at hi),
        (fun _ turn ht => ⟨(fun h => by rw [hrec] at h; cases h),
          (fun h => by rw [(hsome turn ht).1] at h; cases h),
          (fun h => by rw [(hsome turn ht).1] at h; cases h),
          (fun h => by rw [(hsome turn ht).1] at h; rcases h with h|h|⟨_, h⟩|h|h|h <;> cases h),
          (fun h => by rw [(hsome turn ht).1] at h; rcases h with h|h|h <;> cases h),
          (fun h => by rw [hret] at h; simp at h)⟩),
        (fun h => ?_), (fun h => ?_), hsync_none, (fun ha => by cases ha)⟩
      · obtain ⟨hf, ht'⟩ := hwork turn ht
        exact ⟨by rw [hfe]; exact hf, by rw [hte1]; exact ht'⟩
      · rw [hfe, hte1] at hd; exact hcov d hd
      · cases hc : Current st with
        | some t' => rw [(hsome t' hc).1] at h; rcases h with h|h|h|h <;> cases h
        | none => exact (hnone hc).2
      · cases hc : Current st with
        | some t' => rw [(hsome t' hc).1] at h; rcases h with h|h <;> cases h
        | none => rw [(hnone hc).1] at h; rcases h with h|h <;> cases h
  }

private theorem inv_recover (st : converge.Converge) (cmd : converge.Command)
    (w w' : WorldState) (fromM toM : deploy.Manifest)
    (hinv : DeployInv (none, w))
    (hdel : deliver w (.recover fromM toM))
    (hstart : converge.start fromM toM = ok (st, cmd))
    (hint : interpret w (.recovered cmd) w') :
    DeployInv (some st, w') := by
  rcases hdel with ⟨p, hpen, rfl, rfl⟩
  rcases hint with ⟨_, rfl⟩
  have hst := start_spec (w.gens p) (w.gens w.current) (hinv.validGens p) (hinv.validGens w.current)
  rw [hstart, WP.spec_ok] at hst
  dsimp only at hst
  obtain ⟨hnx, hrec, hret, hwork, hnodup, hcov, hsome, hnone⟩ := hst
  let w1 : WorldState := { w with
    disk := if cmd = .Sync then w.home else w.disk,
    diskMine := if cmd = .Sync then w.mine else w.diskMine,
    receipts := if cmd = .Sync then (fun d => w.limbo d ≠ none ∨ w.aside d ≠ none) else w.receipts,
    quiet := True, synced := (cmd = .Sync), announced := False,
    focus := cmdDest cmd }
  have hfe : ∀ d, fromEntry w1 d = EntryOf (w.gens p) d := fun d => by
    simp [w1, fromEntry, fromGen, hpen]
  have hsync_none : cmd = .Sync → Current st = none := by
    intro hsy
    cases hc : Current st with
    | none => rfl
    | some t' => rw [(hsome t' hc).2] at hsy; cases hsy
  have hsync_empty : cmd = .Sync → ∀ d, fromEntry w d = none ∧ toEntry w d = none := by
    intro hsy d
    have hcn := hsync_none hsy
    have hlen0 : st.work.val.length = 0 := by
      unfold Current at hcn; rw [hnx] at hcn
      have := (List.getElem?_eq_none_iff).mp hcn
      simp at this; exact List.length_eq_zero_iff.mpr this
    by_contra hne
    have hor : EntryOf (w.gens p) d ≠ none ∨ EntryOf (w.gens w.current) d ≠ none := by
      simp only [fromEntry, fromGen, hpen, toEntry] at hne; tauto
    obtain ⟨t, ht, _⟩ := hcov d hor
    have := List.length_pos_of_mem ht; omega
  change DeployInv (some st, w1)
  exact {
    syncCurrent := hinv.syncCurrent
    syncPending := hinv.syncPending
    validGens := hinv.validGens
    zeroEmpty := hinv.zeroEmpty
    originsAgree := hinv.originsAgree
    curBound := hinv.curBound
    pendBound := hinv.pendBound
    stagedBound := hinv.stagedBound
    prunedBound := hinv.prunedBound
    curRetained := hinv.curRetained
    pendRetained := hinv.pendRetained
    zeroRetained := hinv.zeroRetained
    oldOrNewHome := hinv.oldOrNewHome
    oldOrNewDisk := fun d hm => by
      dsimp only [w1] at hm ⊢
      by_cases hsy : cmd = .Sync
      · simp only [hsy, ↓reduceIte] at hm ⊢
        exact hinv.oldOrNewHome d hm
      · simp only [hsy, ↓reduceIte] at hm ⊢
        exact hinv.oldOrNewDisk d hm
    nothingLost := hinv.nothingLost
    limboKnownSafe := hinv.limboKnownSafe
    unmanagedLimbo := hinv.unmanagedLimbo
    reported := hinv.reported
    restoredExact := hinv.restoredExact
    tempsRecorded := fun d ht => by
      dsimp only [w1] at ht ⊢
      by_cases hsy : cmd = .Sync
      · left; simp only [hsy, ↓reduceIte]; exact ht
      · simp only [hsy, ↓reduceIte]; exact hinv.tempsRecorded d ht
    settledSlotted := hinv.settledSlotted
    settledDone := hinv.settledDone
    settledSync := fun hsy d hm => by
      dsimp only [w1] at hsy hm ⊢
      simp only [hsy, ↓reduceIte] at hm ⊢
      obtain ⟨hfe0, hte0⟩ := hsync_empty hsy d
      rcases hinv.oldOrNewHome d hm with hf | ht
      · have hf := hf.1; dsimp only at hf; rw [hfe0] at hf
        change Fits (toEntry w d) (w.home d); rw [hte0]; exact hf
      · exact ht
    syncedDone := fun hsy d => by
      dsimp only [w1] at hsy ⊢
      obtain ⟨hfe0, hte0⟩ := hsync_empty hsy d
      refine ⟨⟨fun hm => ?_, fun k _ hdisp => ?_⟩, hinv.unmanagedLimbo d hfe0 hte0⟩
      · rcases hinv.oldOrNewHome d hm with hf | ht
        · have hf := hf.1; dsimp only at hf; rw [hfe0] at hf
          change Fits (toEntry w d) (w.home d); rw [hte0]; exact hf
        · exact ht
      · rw [hfe] at hdisp
        have hfe0' : EntryOf (w.gens p) d = none := by simpa [fromEntry, fromGen, hpen] using hfe0
        rcases hdisp with ⟨x, hx, _⟩; rw [hfe0'] at hx; cases hx
    syncedReceipts := fun hsy d ht => by dsimp only [w1] at hsy ht ⊢; simp only [hsy, ↓reduceIte]; exact ht
    announcedKept := fun ha => by cases ha
    machineCoherent := fun st' hst' => by
      cases hst'
      refine ⟨(fun _ => by dsimp only [w1]; rw [hpen]; simp), (fun _ turn ht => ?_), hnodup, (fun _ d hd => ?_),
        (fun turn ht => by rw [(hsome turn ht).1]; intro h; cases h),
        (fun turn ht => Or.inr (by dsimp only [w1]; rw [(hsome turn ht).2]; rfl)),
        (fun hn => by dsimp only [w1]; rw [(hnone hn).2]; rfl),
        (fun _ i hi _ => by rw [hnx] at hi; simp at hi),
        (fun _ turn ht => ⟨(fun h => by rw [hrec] at h; cases h),
          (fun h => by rw [(hsome turn ht).1] at h; cases h),
          (fun h => by rw [(hsome turn ht).1] at h; cases h),
          (fun h => by rw [(hsome turn ht).1] at h; rcases h with h|h|⟨_, h⟩|h|h|h <;> cases h),
          (fun h => by rw [(hsome turn ht).1] at h; rcases h with h|h|h <;> cases h),
          (fun h => by rw [hret] at h; simp at h)⟩),
        (fun h => ?_), (fun h => ?_), hsync_none, (fun ha => by cases ha)⟩
      · obtain ⟨hf, ht'⟩ := hwork turn ht
        exact ⟨by rw [hfe]; exact hf, ht'⟩
      · rw [hfe] at hd; exact hcov d hd
      · cases hc : Current st with
        | some t' => rw [(hsome t' hc).1] at h; rcases h with h|h|h|h <;> cases h
        | none => exact (hnone hc).2
      · cases hc : Current st with
        | some t' => rw [(hsome t' hc).1] at h; rcases h with h|h <;> cases h
        | none => rw [(hnone hc).1] at h; rcases h with h|h <;> cases h
  }

private theorem inv_prune (w w' : WorldState) (inv : retention.Inventory) (keep : Usize)
    (plan : retention.Plan)
    (hinv : DeployInv (none, w))
    (hdel : deliver w (.prune inv keep))
    (hplan : retention.plan inv keep = ok plan)
    (hint : interpret w (.pruned plan) w') :
    DeployInv (none, w') := by
  have hspec := Kernel.Retention.plan_prunes_only_old inv keep
  rw [hplan, WP.spec_ok] at hspec
  rcases hdel with ⟨hpen, hstg, _, _, _, hinv_bounds, hinv_cur⟩
  rcases hint with ⟨_, rfl⟩
  exact {
    syncCurrent := hinv.syncCurrent
    syncPending := hinv.syncPending
    validGens := hinv.validGens
    zeroEmpty := hinv.zeroEmpty
    originsAgree := hinv.originsAgree
    curBound := hinv.curBound
    pendBound := hinv.pendBound
    stagedBound := fun t ht => by rw [hstg] at ht; cases ht
    prunedBound := fun g hg => by
      rcases hg with hg | ⟨id, hid, rfl⟩
      · exact hinv.prunedBound g hg
      · exact (hinv_bounds id (hspec id hid).1).2
    curRetained := by
      rintro (h | ⟨id, hid, heq⟩)
      · exact hinv.curRetained h
      · obtain ⟨hmem, hnc, _, _⟩ := hspec id hid
        exact hnc (hinv_cur id hmem heq)
    pendRetained := fun p hp => by rw [hpen] at hp; cases hp
    zeroRetained := by
      rintro (h | ⟨id, hid, heq⟩)
      · exact hinv.zeroRetained h
      · have hpos := (hinv_bounds id (hspec id hid).1).1
        omega
    oldOrNewHome := hinv.oldOrNewHome
    oldOrNewDisk := hinv.oldOrNewDisk
    nothingLost := hinv.nothingLost
    limboKnownSafe := hinv.limboKnownSafe
    unmanagedLimbo := hinv.unmanagedLimbo
    reported := hinv.reported
    restoredExact := hinv.restoredExact
    tempsRecorded := hinv.tempsRecorded
    settledSlotted := hinv.settledSlotted
    settledDone := hinv.settledDone
    settledSync := hinv.settledSync
    syncedDone := hinv.syncedDone
    syncedReceipts := hinv.syncedReceipts
    announcedKept := hinv.announcedKept
    machineCoherent := fun st hs => by cases hs
  }

private theorem inv_crash (st : converge.Converge) (w w' : WorldState)
    (hinv : DeployInv (some st, w))
    (hint : interpret w .crashed w') :
    DeployInv (none, w') := by
  rcases hint with ⟨stay, cVis, pVis, hcVis, hpVis, hgens, hhigh, hstg, hcur, hpen, hodc, hodp,
    hpr, hkept, hrep, hdisk, hdm, hrec, hsl, hhome, hmine, hmov, hstay, howed, hrex, hq, hsy, hann, hfoc⟩
  have hc_eq : cVis = w.current := by rcases hcVis with rfl | rfl; rfl; exact hinv.syncCurrent
  have hp_eq : pVis = w.pending := by rcases hpVis with rfl | rfl; rfl; exact hinv.syncPending
  subst hc_eq; subst hp_eq
  have hfe : ∀ d, fromEntry w' d = fromEntry w d := fun d => by
    simp [fromEntry, fromGen, hgens, hpen, hcur]
  have hte : ∀ d, toEntry w' d = toEntry w d := fun d => by
    simp [toEntry, hgens, hcur]
  have hhk : ∀ d k, HasKept w' d k ↔ HasKept w d k := fun d k => by
    simp [HasKept, hkept]
  exact {
    syncCurrent := by rw [hodc, hcur]
    syncPending := by rw [hodp, hpen]
    validGens := fun g => by rw [hgens]; exact hinv.validGens g
    zeroEmpty := by rw [hgens]; exact hinv.zeroEmpty
    originsAgree := fun d a b ha hb => by
      rw [hfe] at ha; rw [hte] at hb; exact hinv.originsAgree d a b ha hb
    curBound := by rw [hcur, hhigh]; exact hinv.curBound
    pendBound := fun p hp => by rw [hpen] at hp; rw [hhigh]; exact hinv.pendBound p hp
    stagedBound := fun t ht => by rw [hstg] at ht; cases ht
    prunedBound := fun g hg => by rw [hpr] at hg; rw [hhigh]; exact hinv.prunedBound g hg
    curRetained := by rw [hpr, hcur]; exact hinv.curRetained
    pendRetained := fun p hp => by rw [hpen] at hp; rw [hpr]; exact hinv.pendRetained p hp
    zeroRetained := by rw [hpr]; exact hinv.zeroRetained
    oldOrNewHome := fun d hm => by
      dsimp only at hm ⊢
      simp only [hfe, hte, hhome, hmine] at hm ⊢
      by_cases hs : stay d
      · simp only [hs, ↓reduceIte] at hm ⊢; exact hinv.oldOrNewHome d hm
      · simp only [hs, ↓reduceIte] at hm ⊢; exact hinv.oldOrNewDisk d hm
    oldOrNewDisk := fun d hm => by
      dsimp only at hm ⊢
      simp only [hfe, hte, hdisk, hdm] at hm ⊢; exact hinv.oldOrNewDisk d hm
    nothingLost := fun d k ho => by
      dsimp only at ho ⊢
      rw [howed] at ho; simp only [hfe, hte, hhk, hpen]
      rcases hinv.nothingLost d k ho with hl | ha | hk | htd | hfd
      · by_cases hm : w.slotted d ∧ w.limbo d ≠ none ∧ w.aside d = none
        · obtain ⟨ha', _⟩ := hmov d hm
          exact Or.inr (Or.inl (by rw [ha', hl]))
        · obtain ⟨_, hl'⟩ := hstay d hm
          exact Or.inl (by rw [hl', hl])
      · by_cases hm : w.slotted d ∧ w.limbo d ≠ none ∧ w.aside d = none
        · rw [ha] at hm; cases hm.2.2
        · obtain ⟨ha', _⟩ := hstay d hm
          exact Or.inr (Or.inl (by rw [ha', ha]))
      · exact Or.inr (Or.inr (Or.inl hk))
      · exact Or.inr (Or.inr (Or.inr (Or.inl htd)))
      · exact Or.inr (Or.inr (Or.inr (Or.inr hfd)))
    limboKnownSafe := fun d o p hl hkn ho => by
      dsimp only at hl hkn ho ⊢
      rw [howed] at ho; simp only [hfe, hte, hhk, hpen] at hkn ⊢
      by_cases hm : w.slotted d ∧ w.limbo d ≠ none ∧ w.aside d = none
      · obtain ⟨_, hl'⟩ := hmov d hm; rw [hl'] at hl; cases hl
      · obtain ⟨ha', hl'⟩ := hstay d hm
        rw [hl'] at hl
        rw [ha']
        exact hinv.limboKnownSafe d o p hl hkn ho
    unmanagedLimbo := fun d hf ht => by
      dsimp only at hf ht ⊢
      rw [hfe] at hf; rw [hte] at ht
      have h0 := hinv.unmanagedLimbo d hf ht
      by_cases hm : w.slotted d ∧ w.limbo d ≠ none ∧ w.aside d = none
      · exact (hmov d hm).2
      · rw [(hstay d hm).2, h0]
    reported := fun hp r hr => by
      dsimp only at hp hr ⊢
      rw [hpen] at hp; rw [hkept] at hr; rw [hrep]; exact hinv.reported hp r hr
    restoredExact := by dsimp only; rw [hrex]; exact hinv.restoredExact
    tempsRecorded := fun d ht => by
      dsimp only at ht ⊢
      rw [hpen, hrec, hsl]
      have ht_old : w.limbo d ≠ none ∨ w.aside d ≠ none := by
        by_cases hm : w.slotted d ∧ w.limbo d ≠ none ∧ w.aside d = none
        · exact Or.inl hm.2.1
        · obtain ⟨ha', hl'⟩ := hstay d hm; rwa [ha', hl'] at ht
      rcases hinv.tempsRecorded d ht_old with hr | ⟨hnp, hsl_d⟩
      · exact Or.inl hr
      · dsimp only at hnp hsl_d
        exact Or.inr ⟨hnp, by simp [hnp, hsl_d]⟩
    settledSlotted := fun hp d => by dsimp only at hp ⊢; rw [hpen] at hp; rw [hsl]; simp [hp]
    settledDone := fun hp d => by
      dsimp only at hp ⊢
      rw [hpen] at hp
      have hfe_w : fromEntry w d = toEntry w d := by simp [fromEntry, fromGen, hp, toEntry]
      refine ⟨⟨fun hm => ?_, fun k ho hdisp => ?_⟩, ?_⟩
      · simp only [hfe, hte, hhome, hmine] at hm ⊢
        by_cases hs : stay d
        · simp only [hs, ↓reduceIte] at hm ⊢; exact (hinv.settledDone hp d).1.1 hm
        · simp only [hs, ↓reduceIte] at hm ⊢
          rcases hinv.oldOrNewDisk d hm with h1 | h2
          · have h1 := h1.1; rwa [hfe_w] at h1
          · exact h2
      · simp only [howed, hfe, hte, hhk] at ho hdisp ⊢
        exact (hinv.settledDone hp d).1.2 k ho hdisp
      · have h0 := (hinv.settledDone hp d).2
        by_cases hm : w.slotted d ∧ w.limbo d ≠ none ∧ w.aside d = none
        · exact (hmov d hm).2
        · rw [(hstay d hm).2, h0]
    settledSync := fun hs => by rw [hsy] at hs; cases hs
    syncedDone := fun hs => by rw [hsy] at hs; cases hs
    syncedReceipts := fun hs => by rw [hsy] at hs; cases hs
    announcedKept := fun ha => by rw [hann] at ha; cases ha
    machineCoherent := fun st' hs => by cases hs
  }

/-- Main preservation lemma for one `converge.step` transition: combines all six
    kernel single-step theorems (`step_discards_only_known`, `step_records_before_leaving`,
    `step_clears_after_sync`, `step_writes_as_decided`, `step_visits_each`, `step_fuel`)
    plus `step_discipline`. -/
private theorem inv_converge (st st' : converge.Converge) (cmd : converge.Command)
    (w w' : WorldState) (ev : converge.Event)
    (hinv : DeployInv (some st, w))
    (hdel : deliver w (.converge ev))
    (hstep : converge.step st ev = ok (st', cmd))
    (hint : interpret w (.converged cmd) w') :
    DeployInv (some st', w') := by
  obtain ⟨hp_act, hwork_eq, hnodup, hcov, hno_end, hfoc_some, hfoc_none,
    hprev_done, hcur_inv, hsync_ph, hann_ph, hsync_none, hann_none⟩ := hinv.machineCoherent st rfl
  have hdisc := Kernel.Converge.step_discards_only_known st ev
  rw [hstep, WP.spec_ok] at hdisc
  have hrec := Kernel.Converge.step_records_before_leaving st ev
  rw [hstep, WP.spec_ok] at hrec
  have hends := Kernel.Converge.step_clears_after_sync st ev
  rw [hstep, WP.spec_ok] at hends
  have hwr := Kernel.Converge.step_writes_as_decided st ev
  rw [hstep, WP.spec_ok] at hwr
  have hvis := Kernel.Converge.step_visits_each st ev
  rw [hstep, WP.spec_ok] at hvis
  have hsdisc := step_discipline st ev
  rw [hstep, WP.spec_ok] at hsdisc
  have hfuel := Kernel.Converge.step_fuel st ev
  rw [hstep, WP.spec_ok] at hfuel
  dsimp only [Visits, StepDiscipline, Careful] at hdisc hrec hends hwr hvis hsdisc hfuel
  obtain ⟨hvis_work, hvis_next⟩ := hvis
  obtain ⟨hd_foc_some, hd_foc_none, hd_turn⟩ := hsdisc
  obtain ⟨hrec_turn, hrec_none, hrec_flag⟩ := hrec
  obtain ⟨ho_clear, ho_ann, ho_fg, ho_halt, ho_sy, ho_fph, ho_aph, ho_cph, ho_sc⟩ := hends
  have hno_end' : ∀ turn, Current st' = some turn → ¬ EndPhase st'.phase := by
    intro turn ht he
    cases hp' : st'.phase with
    | Syncing => have hn := (ho_sy hp').2; rw [hn] at ht; cases ht
    | Forgetting =>
      have hs := (ho_fg (ho_fph hp')).1
      cases hcs : Current st with
      | none =>
        have : st'.next = st.next := (hrec_none hcs).1
        have : Current st' = none := by unfold Current at hcs ⊢; rw [hvis_work, this]; exact hcs
        rw [this] at ht; cases ht
      | some t0 => exact hno_end t0 hcs (by rw [hs]; trivial)
    | Announcing =>
      have hs := ho_ann (ho_aph hp')
      cases hcs : Current st with
      | none =>
        have : st'.next = st.next := (hrec_none hcs).1
        have : Current st' = none := by unfold Current at hcs ⊢; rw [hvis_work, this]; exact hcs
        rw [this] at ht; cases ht
      | some t0 => rcases hs with ⟨hs1, _, _⟩ | ⟨hs1, _⟩ <;> exact hno_end t0 hcs (by rw [hs1]; trivial)
    | Clearing =>
      have hs := (ho_clear (ho_cph hp')).1
      cases hcs : Current st with
      | none =>
        have : st'.next = st.next := (hrec_none hcs).1
        have : Current st' = none := by unfold Current at hcs ⊢; rw [hvis_work, this]; exact hcs
        rw [this] at ht; cases ht
      | some t0 => exact hno_end t0 hcs (by rw [hs]; trivial)
    | _ => rw [hp'] at he; cases he
  have hact_prev : ActivePhase st'.phase → ActivePhase st.phase := by
    rintro ⟨hnc', hnh'⟩
    refine ⟨?_, ?_⟩
    · intro hcl
      have hf1 : Fuel st = 1 := by unfold Fuel; rw [hcl]
      rcases hfuel with hlt | ⟨hf0, _⟩
      · have hz : Fuel st' = 0 := by omega
        obtain ⟨en, hen⟩ := (Kernel.Converge.fuel_zero st').mp hz
        exact hnh' en hen
      · omega
    · intro en hhal
      have hf0 : Fuel st = 0 := (Kernel.Converge.fuel_zero st).mpr ⟨en, hhal⟩
      rcases hfuel with hlt | ⟨_, hf0'⟩
      · omega
      · obtain ⟨en', hen'⟩ := (Kernel.Converge.fuel_zero st').mp hf0'
        exact hnh' en' hen'
  have hnodup' : (st'.work.val.map (·.dest)).Nodup := by rw [hvis_work]; exact hnodup
  have hprev_ne : ∀ turn, Current st = some turn →
      ∀ i (hi : i < st.next.val) (hl : i < st.work.val.length),
      (st.work.val[i]).dest ≠ turn.dest := by
    intro turn hcur i hi hl heq
    have hlt_n : st.next.val < st.work.val.length := by
      unfold Current at hcur
      by_contra hge; rw [List.getElem?_eq_none (Nat.le_of_not_lt hge)] at hcur; cases hcur
    have ht_eq : st.work.val[st.next.val] = turn := by
      unfold Current at hcur; rw [List.getElem?_eq_getElem hlt_n] at hcur; exact Option.some.inj hcur
    have hinj := List.nodup_iff_injective_getElem.mp hnodup
    have h1 : (st.work.val.map (·.dest))[i]'(by simp [hl]) =
              (st.work.val.map (·.dest))[st.next.val]'(by simp [hlt_n]) := by
      simp [ht_eq, heq]
    have := hinj (a₁ := ⟨i, by simp [hl]⟩) (a₂ := ⟨st.next.val, by simp [hlt_n]⟩) h1
    simp at this; omega
  have hdest_ne_cur : ∀ turn t', Current st = some turn → Current st' = some t' →
      st'.next ≠ st.next → turn.dest ≠ t'.dest := by
    intro turn t' hcur hcur' hnx heq
    rcases hvis_next with heq_n | ⟨hinc, _⟩
    · exact hnx heq_n
    · have hlt_n : st.next.val < st.work.val.length := by
        unfold Current at hcur
        by_contra hge; rw [List.getElem?_eq_none (Nat.le_of_not_lt hge)] at hcur; cases hcur
      have hlt_n' : st'.next.val < st.work.val.length := by
        unfold Current at hcur'; rw [hvis_work] at hcur'
        by_contra hge; rw [List.getElem?_eq_none (Nat.le_of_not_lt hge)] at hcur'; cases hcur'
      have ht1 : st.work.val[st.next.val] = turn := by
        unfold Current at hcur; rw [List.getElem?_eq_getElem hlt_n] at hcur; exact Option.some.inj hcur
      have ht2 : st.work.val[st'.next.val] = t' := by
        unfold Current at hcur'; rw [hvis_work, List.getElem?_eq_getElem hlt_n'] at hcur'
        exact Option.some.inj hcur'
      have hinj := List.nodup_iff_injective_getElem.mp hnodup
      have h1 : (st.work.val.map (·.dest))[st.next.val]'(by simp [hlt_n]) =
                (st.work.val.map (·.dest))[st'.next.val]'(by simp [hlt_n']) := by
        simp [ht1, ht2, heq]
      have := hinj (a₁ := ⟨st.next.val, by simp [hlt_n]⟩) (a₂ := ⟨st'.next.val, by simp [hlt_n']⟩) h1
      simp at this; omega
  have hcur_eq_of_same : ∀ turn, Current st' = some turn → st'.next = st.next → Current st = some turn := by
    intro turn hcur' heq
    unfold Current at hcur' ⊢; rw [← hvis_work, ← heq]; exact hcur'
  have hprev_of_next : ∀ (hact : ActivePhase st'.phase),
      (∀ i (hi : i < st.next.val) (hl : i < st.work.val.length), TurnDone w' (st.work.val[i]).dest) →
      (∀ turn, Current st = some turn → st'.next ≠ st.next → TurnDone w' turn.dest) →
      ∀ i (hi : i < st'.next.val) (hl : i < st'.work.val.length), TurnDone w' (st'.work.val[i]).dest := by
    intro hact hkeep hlv i hi hl
    have hl' : i < st.work.val.length := by rwa [← hvis_work]
    have h1 : st'.work.val[i]? = st.work.val[i]? := by rw [hvis_work]
    rw [List.getElem?_eq_getElem hl, List.getElem?_eq_getElem hl', Option.some.injEq] at h1
    rw [h1]
    rcases hvis_next with heq | ⟨hinc, _⟩
    · rw [heq] at hi
      exact hkeep i hi hl'
    · by_cases hlt : i < st.next.val
      · exact hkeep i hlt hl'
      · have hi_eq : i = st.next.val := by omega
        have hcur : Current st = some (st.work.val[i]) := by
          unfold Current; rw [← hi_eq, List.getElem?_eq_getElem hl']
        have hne : st'.next ≠ st.next := fun he => by rw [he] at hinc; omega
        exact hlv (st.work.val[i]) hcur hne
  have hleave_turn : ActivePhase st.phase → ∀ turn, Current st = some turn → st'.next ≠ st.next →
      TurnDone w turn.dest ∨
        (st.phase = .Observing ∧ w.limbo turn.dest = none ∧
         toEntry w turn.dest = none ∧ ∃ k, Originated (fromEntry w turn.dest) k ∧
           w.home turn.dest = .Node k.object k.perm) := by
    intro hact turn hcur hnx
    obtain ⟨hrec_kept, _, _, htd_ph, _, _⟩ := hcur_inv hact turn hcur
    rcases (hd_turn turn hcur).1 hnx with ⟨hph, live, rfl, hact0⟩ | ⟨hph, _⟩ | ⟨hph, _⟩ | ⟨hph, _⟩ | ⟨hph, _⟩
    · obtain ⟨_, d, hfoc, hlive, hlim⟩ := hdel
      have hd_eq : d = turn.dest := by
        rcases hfoc_some turn hcur with ⟨en, hen⟩ | hf
        · exact absurd hen (hact.2 en)
        · rw [hf] at hfoc; exact Option.some.inj hfoc.symm
      subst hd_eq; subst hlive
      have hmem : turn ∈ st.work.val := by unfold Current at hcur; exact List.mem_of_getElem? hcur
      obtain ⟨hft, htt⟩ := hwork_eq hact turn hmem
      rw [hft, htt] at hact0
      obtain ⟨ht_some, ht_none⟩ := switch_action_nothing_cases (fromEntry w turn.dest)
        (toEntry w turn.dest) (w.home turn.dest) hact0
      cases hte : toEntry w turn.dest with
      | some e =>
        left
        refine ⟨⟨fun _ => by rw [hte]; exact ht_some e hte, fun k _ hdisp => ?_⟩, hlim.symm⟩
        exact Or.inl (origin_carried hinv hte hdisp)
      | none =>
        cases hfe : fromEntry w turn.dest with
        | none =>
          left
          refine ⟨⟨fun hm => ?_, fun k _ hdisp => ?_⟩, hlim.symm⟩
          · rw [hte]
            rcases hinv.oldOrNewHome turn.dest hm with h1 | h2
            · have h1 := h1.1; dsimp only at h1; rw [hfe] at h1; exact h1
            · dsimp only at h2; rw [hte] at h2; exact h2
          · rcases hdisp with ⟨x, hx, _⟩; rw [hfe] at hx; cases hx
        | some f =>
          rcases ht_none (by rw [hte]) f (by rw [hfe]) with ⟨hfd, habs | hnown⟩ | ⟨k, hfd, hnode⟩
          · left
            refine ⟨⟨fun _ => by rw [hte]; exact habs, fun k _ hdisp => ?_⟩, hlim.symm⟩
            rcases hdisp with ⟨x, hx, hxd⟩; rw [hfe] at hx; cases hx; rw [hfd] at hxd; cases hxd
          · left
            refine ⟨⟨fun hm => ?_, fun k _ hdisp => ?_⟩, hlim.symm⟩
            · rw [hte]
              rcases hinv.oldOrNewHome turn.dest hm with h1 | h2
              · dsimp only at h1
                rcases (by rw [← hfe]; exact h1.2 : w.home turn.dest = .Absent ∨ Own (some f) (w.home turn.dest)) with h' | h'
                · exact h'
                · exact absurd h' hnown
              · dsimp only at h2; rw [hte] at h2; exact h2
            · rcases hdisp with ⟨x, hx, hxd⟩; rw [hfe] at hx; cases hx; rw [hfd] at hxd; cases hxd
          · right
            exact ⟨hph, hlim.symm, rfl, k, ⟨f, rfl, hfd⟩, hnode⟩
    · exact Or.inl (htd_ph (Or.inl hph))
    · exact Or.inl (htd_ph (Or.inr (Or.inl hph)))
    · exact Or.inl (htd_ph (Or.inr (Or.inr (Or.inr (Or.inl hph)))))
    · exact Or.inl (htd_ph (Or.inr (Or.inr (Or.inr (Or.inr (Or.inr hph))))))
  have hcmd_ph := step_cmd_matches_phase st ev
  rw [hstep, WP.spec_ok] at hcmd_ph
  have hrev_from := step_reverting_from_splicing st ev
  rw [hstep, WP.spec_ok] at hrev_from
  dsimp only at hcmd_ph hrev_from
  have hcur_some_of_dest : ∀ d, cmdDest cmd = some d →
      (∃ turn, Current st = some turn) ∧ ¬ w.synced ∧ ¬ w.announced := by
    intro d hcd
    have hcn' : Current st' ≠ none := fun hn => by rw [hd_foc_none hn] at hcd; cases hcd
    have hcn : Current st ≠ none := fun hn => by
      have heq := (hrec_none hn).1
      apply hcn'; unfold Current at hn ⊢; rw [hvis_work, heq]; exact hn
    refine ⟨?_, fun hs => hcn (hsync_none hs), fun ha => hcn (hann_none ha)⟩
    cases hc : Current st with
    | none => exact absurd hc hcn
    | some t => exact ⟨t, rfl⟩
  have hno_next_of_dest_non_obs : ∀ d, cmdDest cmd = some d → (∀ d', cmd ≠ .Observe d') →
      st'.next = st.next := by
    intro d hcd hno
    by_contra hnx
    cases hc' : Current st' with
    | some t' => exact hno t'.dest ((hvis_next.resolve_left hnx).2 t' hc')
    | none => rw [hd_foc_none hc'] at hcd; cases hcd
  -- Generic `machineCoherent` constructor shared across all 15 commands.
  have mk_coh :
      (ActivePhase st'.phase → w'.pending = w.pending ∧ w'.current = w.current ∧ w'.gens = w.gens) →
      (∀ d k, HasKept w d k → HasKept w' d k) →
      (w'.focus = cmdDest cmd) →
      (ActivePhase st'.phase → ∀ i (hi : i < st.next.val) (hl : i < st.work.val.length),
        TurnDone w' (st.work.val[i]).dest) →
      (ActivePhase st'.phase → ∀ turn, Current st = some turn → st'.next ≠ st.next →
        TurnDone w' turn.dest) →
      (ActivePhase st'.phase → ∀ turn, Current st = some turn → st'.next = st.next →
        st'.phase = .Recording → ∀ k, Forsaken turn k → HasKept w' turn.dest k) →
      (ActivePhase st'.phase → ∀ turn, Current st = some turn → st'.next = st.next →
        st'.phase = .Taking → TurnSettled w' turn.dest) →
      (ActivePhase st'.phase → ∀ turn, Current st = some turn → st'.next = st.next →
        st'.phase = .Creating ∨ st'.phase = .Splicing ∨ (∃ w0, st'.phase = .Reverting w0) ∨
        st'.phase = .Discarding .Next ∨ st'.phase = .Keeping .Next ∨ st'.phase = .Reporting .Next →
        TurnDone w' turn.dest) →
      (ActivePhase st'.phase → ∀ turn, Current st = some turn → st'.next = st.next →
        st'.phase = .Discarding .Again ∨ st'.phase = .Keeping .Again ∨ st'.phase = .Reporting .Again →
        w'.limbo turn.dest = none) →
      (ActivePhase st'.phase → ∀ turn, Current st = some turn → st'.next = st.next →
        st'.retries.val > 0 → w'.mine turn.dest →
        Fits (toEntry w' turn.dest) (w'.home turn.dest) ∨
        (st'.retries.val = 1 ∧ w'.limbo turn.dest = none ∧
         st'.phase ≠ .Discarding .Again ∧ st'.phase ≠ .Keeping .Again ∧ st'.phase ≠ .Reporting .Again)) →
      (st'.phase = .Syncing ∨ st'.phase = .Forgetting ∨ st'.phase = .Announcing ∨ st'.phase = .Clearing → w'.synced) →
      (st'.phase = .Announcing ∨ st'.phase = .Clearing → w'.announced) →
      (w'.synced → Current st' = none) →
      (w'.announced → Current st' = none) →
      ∀ st0, some st' = some st0 →
        (ActivePhase st0.phase → w'.pending ≠ none) ∧
        (ActivePhase st0.phase →
          ∀ turn ∈ st0.work.val, turn.from = fromEntry w' turn.dest ∧ turn.to = toEntry w' turn.dest) ∧
        (st0.work.val.map (·.dest)).Nodup ∧
        (ActivePhase st0.phase →
          ∀ d, fromEntry w' d ≠ none ∨ toEntry w' d ≠ none → ∃ turn ∈ st0.work.val, turn.dest = d) ∧
        (∀ turn, Current st0 = some turn → ¬ EndPhase st0.phase) ∧
        (∀ turn, Current st0 = some turn → (∃ en, st0.phase = .Halted en) ∨ w'.focus = some turn.dest) ∧
        (Current st0 = none → w'.focus = none) ∧
        (ActivePhase st0.phase →
          ∀ i (hi : i < st0.next.val) (hl : i < st0.work.val.length), TurnDone w' (st0.work.val[i]).dest) ∧
        (ActivePhase st0.phase →
          ∀ turn, Current st0 = some turn →
            (st0.recorded = true → ∀ k, Forsaken turn k → HasKept w' turn.dest k) ∧
            (st0.phase = .Recording → ∀ k, Forsaken turn k → HasKept w' turn.dest k) ∧
            (st0.phase = .Taking → TurnSettled w' turn.dest) ∧
            (st0.phase = .Creating ∨ st0.phase = .Splicing ∨ (∃ w0, st0.phase = .Reverting w0) ∨
             st0.phase = .Discarding .Next ∨ st0.phase = .Keeping .Next ∨ st0.phase = .Reporting .Next →
               TurnDone w' turn.dest) ∧
            (st0.phase = .Discarding .Again ∨ st0.phase = .Keeping .Again ∨ st0.phase = .Reporting .Again →
               w'.limbo turn.dest = none) ∧
            (st0.retries.val > 0 → w'.mine turn.dest →
              Fits (toEntry w' turn.dest) (w'.home turn.dest) ∨
              (st0.retries.val = 1 ∧ w'.limbo turn.dest = none ∧
               st0.phase ≠ .Discarding .Again ∧ st0.phase ≠ .Keeping .Again ∧ st0.phase ≠ .Reporting .Again))) ∧
        (st0.phase = .Syncing ∨ st0.phase = .Forgetting ∨ st0.phase = .Announcing ∨ st0.phase = .Clearing → w'.synced) ∧
        (st0.phase = .Announcing ∨ st0.phase = .Clearing → w'.announced) ∧
        (w'.synced → Current st0 = none) ∧
        (w'.announced → Current st0 = none) := by
    intro hpen_eq hkept_mono hfoc' hprev_pres hlv hrec_p htak_p hdone_p hlim_p hret_p hsy' hann' hsy_n hann_n st0 hst0
    cases hst0
    have hfe_eq : ∀ (ha : ActivePhase st'.phase) d, fromEntry w' d = fromEntry w d := fun ha d => by
      obtain ⟨hp, hc, hg⟩ := hpen_eq ha; simp [fromEntry, fromGen, hp, hc, hg]
    have hte_eq : ∀ (ha : ActivePhase st'.phase) d, toEntry w' d = toEntry w d := fun ha d => by
      obtain ⟨_, hc, hg⟩ := hpen_eq ha; simp [toEntry, hc, hg]
    refine ⟨fun ha => by rw [(hpen_eq ha).1]; exact hp_act (hact_prev ha),
      fun ha turn ht => by
        rw [hfe_eq ha, hte_eq ha]
        exact hwork_eq (hact_prev ha) turn (by rw [← hvis_work]; exact ht),
      hnodup',
      fun ha d hd => by
        rw [hfe_eq ha, hte_eq ha] at hd
        obtain ⟨t, ht, htd⟩ := hcov (hact_prev ha) d hd
        exact ⟨t, by rw [hvis_work]; exact ht, htd⟩,
      hno_end',
      fun turn ht => by
        rcases hd_foc_some turn ht with he | hh | hf
        · exact absurd he (hno_end' turn ht)
        · exact Or.inl hh
        · exact Or.inr (by rw [hfoc', hf]),
      fun hn => by rw [hfoc']; exact hd_foc_none hn,
      fun ha => hprev_of_next ha (hprev_pres ha) (hlv ha),
      fun ha turn ht => ?_, hsy', hann', hsy_n, hann_n⟩
    have hact0 := hact_prev ha
    by_cases hnx : st'.next = st.next
    · have hcur : Current st = some turn := hcur_eq_of_same turn ht hnx
      obtain ⟨hr_rec, hr_ph, _, _, _, _⟩ := hcur_inv hact0 turn hcur
      refine ⟨fun hrf k hk => hkept_mono _ _ ?_,
        hrec_p ha turn hcur hnx, htak_p ha turn hcur hnx, hdone_p ha turn hcur hnx,
        hlim_p ha turn hcur hnx, hret_p ha turn hcur hnx⟩
      rcases hrec_flag hrf with hs | ⟨hs, _⟩
      · exact hr_rec hs k hk
      · exact hr_ph hs k hk
    · have hcur0 : ∃ t0, Current st = some t0 := by
        cases hc : Current st with
        | some t0 => exact ⟨t0, rfl⟩
        | none => exact absurd (hrec_none hc).1 hnx
      obtain ⟨t0, ht0⟩ := hcur0
      have hobs_cmd : cmd = .Observe turn.dest := (hvis_next.resolve_left hnx).2 turn ht
      have hobs_ph : st'.phase = .Observing := by rw [hobs_cmd] at hcmd_ph; exact hcmd_ph
      have hret0 : st'.retries = 0#u8 := (hd_turn t0 ht0).2.2.2.2.2.2.2.2.2 hnx turn ht
      have hrec0 : st'.recorded = false := (hrec_turn t0 ht0).2.1 hnx hobs_ph
      refine ⟨(fun hrf => by rw [hrec0] at hrf; cases hrf),
        (fun h => by rw [hobs_ph] at h; cases h),
        (fun h => by rw [hobs_ph] at h; cases h),
        (fun h => by rw [hobs_ph] at h; rcases h with h|h|⟨_, h⟩|h|h|h <;> cases h),
        (fun h => by rw [hobs_ph] at h; rcases h with h|h|h <;> cases h),
        (fun h => by rw [hret0] at h; simp at h)⟩
  -- Helper for `retries` invariant when `w'` has unchanged `home`, `mine`, `limbo`, `gens`, `current`.
  have hret_same_world :
      (ActivePhase st'.phase → st'.phase ≠ .Discarding .Again ∧ st'.phase ≠ .Keeping .Again ∧ st'.phase ≠ .Reporting .Again) →
      ∀ (ha : ActivePhase st'.phase) turn (hcur : Current st = some turn),
        st'.next = st.next → st'.retries.val > 0 → w.mine turn.dest →
        Fits (toEntry w turn.dest) (w.home turn.dest) ∨
        (st'.retries.val = 1 ∧ w.limbo turn.dest = none ∧
         st'.phase ≠ .Discarding .Again ∧ st'.phase ≠ .Keeping .Again ∧ st'.phase ≠ .Reporting .Again) := by
    intro hno_ag ha turn hcur hnx hgt hm
    have hact0 := hact_prev ha
    obtain ⟨_, _, _, _, hlim_ag, hret_old⟩ := hcur_inv hact0 turn hcur
    have hge := (hd_turn turn hcur).2.2.2.2.2.2.2.1 hnx
    by_cases heq : st'.retries.val = st.retries.val
    · rcases hret_old (by omega) hm with hf | ⟨hr1, hl0, _⟩
      · exact Or.inl hf
      · exact Or.inr ⟨by omega, hl0, hno_ag ha⟩
    · obtain ⟨hobs, hlt3, hinc⟩ := (hd_turn turn hcur).2.2.2.2.2.2.2.2.1 hnx heq
      have hgt' : st'.retries.val > st.retries.val := by omega
      rcases (hd_turn turn hcur).2.2.2.2.1 ⟨hobs, hnx, hgt'⟩ with ⟨_, rfl⟩ | ⟨_, rfl⟩ | ⟨_, rfl | rfl⟩ | hda | hra
      · exfalso; obtain ⟨_, d, hfoc, _, hnm⟩ := hdel
        rcases hfoc_some turn hcur with ⟨en, hen⟩ | hf
        · exact absurd hen (hact0.2 en)
        · rw [hf] at hfoc; cases Option.some.inj hfoc.symm; exact hnm hm
      · exfalso; obtain ⟨_, d, hfoc, _, _, hnm⟩ := hdel
        rcases hfoc_some turn hcur with ⟨en, hen⟩ | hf
        · exact absurd hen (hact0.2 en)
        · rw [hf] at hfoc; cases Option.some.inj hfoc.symm; exact hnm hm
      · exfalso; obtain ⟨_, d, hfoc, _, hnm⟩ := hdel
        rcases hfoc_some turn hcur with ⟨en, hen⟩ | hf
        · exact absurd hen (hact0.2 en)
        · rw [hf] at hfoc; cases Option.some.inj hfoc.symm; exact hnm hm
      · exfalso; obtain ⟨_, d, hfoc, _, _, hnm⟩ := hdel
        rcases hfoc_some turn hcur with ⟨en, hen⟩ | hf
        · exact absurd hen (hact0.2 en)
        · rw [hf] at hfoc; cases Option.some.inj hfoc.symm; exact hnm hm
      · by_cases hs0 : st.retries.val = 0
        · exact Or.inr ⟨by omega, hlim_ag (Or.inl hda), hno_ag ha⟩
        · rcases hret_old (by omega) hm with hf | ⟨_, _, hnda, _, _⟩
          · exact Or.inl hf
          · exact absurd hda hnda
      · by_cases hs0 : st.retries.val = 0
        · exact Or.inr ⟨by omega, hlim_ag (Or.inr (Or.inr hra)), hno_ag ha⟩
        · rcases hret_old (by omega) hm with hf | ⟨_, _, _, _, hnra⟩
          · exact Or.inl hf
          · exact absurd hra hnra
  -- Now dispatch cleanly on each of the 15 commands!
  cases cmd with
  | Observe d =>
    have hph' : st'.phase = .Observing := hcmd_ph
    obtain ⟨_, hnsy, hnann⟩ := hcur_some_of_dest d rfl
    have hsy' : st'.phase = .Syncing ∨ st'.phase = .Forgetting ∨ st'.phase = .Announcing ∨ st'.phase = .Clearing → False := by
      rw [hph']; rintro (h | h | h | h) <;> cases h
    have hann' : st'.phase = .Announcing ∨ st'.phase = .Clearing → False := by
      rw [hph']; rintro (h | h) <;> cases h
    simp only [interpret] at hint
    split_ifs at hint with hrec_rest
    · rcases hint with ⟨prev, k, hfoc_p, hne_d, hte_p, hdisp_p, hhome_p, rfl⟩
      let w1 : WorldState := { w with
        mine := upd w.mine prev False,
        owed := fun d' k' => w.owed d' k' ∧ ¬ (d' = prev ∧ k' = k), focus := some d }
      have hts_upd : ∀ d', TurnDone w d' → TurnDone w1 d' := by
        intro d' ⟨⟨hm, ho⟩, hlim⟩
        refine ⟨⟨fun hm' => ?_, fun k' ho' hd' => ho k' ho'.1 hd'⟩, hlim⟩
        by_cases hdp : d' = prev
        · subst hdp; simp [w1] at hm'
        · simp only [w1, upd_ne _ hdp] at hm'; exact hm hm'
      change DeployInv (some st', w1)
      exact {
        syncCurrent := hinv.syncCurrent
        syncPending := hinv.syncPending
        validGens := hinv.validGens
        zeroEmpty := hinv.zeroEmpty
        originsAgree := hinv.originsAgree
        curBound := hinv.curBound
        pendBound := hinv.pendBound
        stagedBound := hinv.stagedBound
        prunedBound := hinv.prunedBound
        curRetained := hinv.curRetained
        pendRetained := hinv.pendRetained
        zeroRetained := hinv.zeroRetained
        oldOrNewHome := fun d' hm => by
          dsimp only [w1] at hm ⊢
          by_cases hdp : d' = prev
          · subst hdp; simp at hm
          · rw [upd_ne _ hdp] at hm; exact hinv.oldOrNewHome d' hm
        oldOrNewDisk := hinv.oldOrNewDisk
        nothingLost := fun d' k' ho => hinv.nothingLost d' k' ho.1
        limboKnownSafe := fun d' o p hl hkn ho => hinv.limboKnownSafe d' o p hl hkn ho.1
        unmanagedLimbo := hinv.unmanagedLimbo
        reported := hinv.reported
        restoredExact := hinv.restoredExact
        tempsRecorded := hinv.tempsRecorded
        settledSlotted := hinv.settledSlotted
        settledDone := fun hp d' => hts_upd d' (hinv.settledDone hp d')
        settledSync := fun hs => absurd hs hnsy
        syncedDone := fun hs => absurd hs hnsy
        syncedReceipts := fun hs => absurd hs hnsy
        announcedKept := fun ha => absurd ha hnann
        machineCoherent := mk_coh (fun _ => ⟨rfl, rfl, rfl⟩) (fun _ _ h => h) rfl
          (fun ha i hi hl => hts_upd _ (hprev_done (hact_prev ha) i hi hl))
          (fun ha turn hcur hnx => by
            rcases hleave_turn (hact_prev ha) turn hcur hnx with htd | ⟨_, hlim, _, k', hdisp', _⟩
            · exact hts_upd turn.dest htd
            · have hpeq : prev = turn.dest := by
                rcases hfoc_some turn hcur with ⟨en, hen⟩ | hf
                · exact absurd hen ((hact_prev ha).2 en)
                · rw [hf] at hfoc_p; exact Option.some.inj hfoc_p.symm
              subst hpeq
              refine ⟨⟨fun hm => by simp at hm, fun k2 ho2 hdisp2 => ?_⟩, hlim⟩
              have hk_eq : k2 = k := by
                rcases hdisp_p with ⟨f1, hf1, hd1⟩
                rcases hdisp2 with ⟨f2, hf2, hd2⟩
                dsimp only [w1, fromEntry, fromGen] at hf2
                change fromEntry w turn.dest = some f2 at hf2
                rw [hf1] at hf2; cases hf2; rw [hd1] at hd2; exact Option.some.inj hd2.symm
              exact absurd ⟨rfl, hk_eq⟩ ho2.2)
          (fun _ _ _ _ h => by rw [hph'] at h; cases h)
          (fun _ _ _ _ h => by rw [hph'] at h; cases h)
          (fun _ _ _ _ h => by rw [hph'] at h; rcases h with h|h|⟨_, h⟩|h|h|h <;> cases h)
          (fun _ _ _ _ h => by rw [hph'] at h; rcases h with h|h|h <;> cases h)
          (fun ha turn hcur hnx hgt hm => by
            dsimp only [w1] at hm ⊢
            by_cases hdp : turn.dest = prev
            · rw [hdp] at hm; simp at hm
            · rw [upd_ne _ hdp] at hm
              exact hret_same_world (fun _ => by rw [hph']; simp) ha turn hcur hnx hgt hm)
          (fun h => absurd h hsy')
          (fun h => absurd h hann')
          (fun hs => absurd hs hnsy)
          (fun ha => absurd ha hnann)
      }
    · subst hint
      exact {
        syncCurrent := hinv.syncCurrent
        syncPending := hinv.syncPending
        validGens := hinv.validGens
        zeroEmpty := hinv.zeroEmpty
        originsAgree := hinv.originsAgree
        curBound := hinv.curBound
        pendBound := hinv.pendBound
        stagedBound := hinv.stagedBound
        prunedBound := hinv.prunedBound
        curRetained := hinv.curRetained
        pendRetained := hinv.pendRetained
        zeroRetained := hinv.zeroRetained
        oldOrNewHome := hinv.oldOrNewHome
        oldOrNewDisk := hinv.oldOrNewDisk
        nothingLost := hinv.nothingLost
        limboKnownSafe := hinv.limboKnownSafe
        unmanagedLimbo := hinv.unmanagedLimbo
        reported := hinv.reported
        restoredExact := hinv.restoredExact
        tempsRecorded := hinv.tempsRecorded
        settledSlotted := hinv.settledSlotted
        settledDone := hinv.settledDone
        settledSync := fun hs => absurd hs hnsy
        syncedDone := fun hs => absurd hs hnsy
        syncedReceipts := fun hs => absurd hs hnsy
        announcedKept := fun ha => absurd ha hnann
        machineCoherent := mk_coh (fun _ => ⟨rfl, rfl, rfl⟩) (fun _ _ h => h) rfl
          (fun ha => hprev_done (hact_prev ha))
          (fun ha turn hcur hnx => by
            rcases hleave_turn (hact_prev ha) turn hcur hnx with htd | ⟨_, _, hte, k, hdisp, hnode⟩
            · exact htd
            · exfalso
              have hfoc_t : w.focus = some turn.dest := by
                rcases hfoc_some turn hcur with ⟨en, hen⟩ | hf
                · exact absurd hen ((hact_prev ha).2 en)
                · exact hf
              have hne : turn.dest ≠ d := by
                cases hc' : Current st' with
                | none =>
                  have hn := hd_foc_none hc'
                  simp [cmdDest] at hn
                | some t' =>
                  have hcmd_eq := (hvis_next.resolve_left hnx).2 t' hc'
                  cases hcmd_eq
                  exact hdest_ne_cur turn t' hcur hc' hnx
              exact hrec_rest ⟨turn.dest, k, hfoc_t, hne, hte, hdisp, hnode⟩)
          (fun _ _ _ _ h => by rw [hph'] at h; cases h)
          (fun _ _ _ _ h => by rw [hph'] at h; cases h)
          (fun _ _ _ _ h => by rw [hph'] at h; rcases h with h|h|⟨_, h⟩|h|h|h <;> cases h)
          (fun _ _ _ _ h => by rw [hph'] at h; rcases h with h|h|h <;> cases h)
          (fun ha turn hcur hnx hgt hm =>
            hret_same_world (fun _ => by rw [hph']; simp) ha turn hcur hnx hgt hm)
          (fun h => absurd h hsy')
          (fun h => absurd h hann')
          (fun hs => absurd hs hnsy)
          (fun ha => absurd ha hnann)
      }
  | Report d note =>
    rcases hcmd_ph with ⟨th, hph'⟩
    obtain ⟨_, hnsy, hnann⟩ := hcur_some_of_dest d rfl
    have hno_nx : st'.next = st.next := hno_next_of_dest_non_obs d rfl (fun _ h => by cases h)
    subst hint
    exact {
      syncCurrent := hinv.syncCurrent
      syncPending := hinv.syncPending
      validGens := hinv.validGens
      zeroEmpty := hinv.zeroEmpty
      originsAgree := hinv.originsAgree
      curBound := hinv.curBound
      pendBound := hinv.pendBound
      stagedBound := hinv.stagedBound
      prunedBound := hinv.prunedBound
      curRetained := hinv.curRetained
      pendRetained := hinv.pendRetained
      zeroRetained := hinv.zeroRetained
      oldOrNewHome := hinv.oldOrNewHome
      oldOrNewDisk := hinv.oldOrNewDisk
      nothingLost := hinv.nothingLost
      limboKnownSafe := hinv.limboKnownSafe
      unmanagedLimbo := hinv.unmanagedLimbo
      reported := hinv.reported
      restoredExact := hinv.restoredExact
      tempsRecorded := hinv.tempsRecorded
      settledSlotted := hinv.settledSlotted
      settledDone := hinv.settledDone
      settledSync := fun hs => absurd hs hnsy
      syncedDone := fun hs => absurd hs hnsy
      syncedReceipts := fun hs => absurd hs hnsy
      announcedKept := fun ha => absurd ha hnann
      machineCoherent := mk_coh (fun _ => ⟨rfl, rfl, rfl⟩) (fun _ _ h => h) rfl
        (fun ha => hprev_done (hact_prev ha))
        (fun _ _ _ hnx => absurd hno_nx hnx)
        (fun _ _ _ _ h => by rw [hph'] at h; cases h)
        (fun _ _ _ _ h => by rw [hph'] at h; cases h)
        (fun ha turn hcur _ h => by
          rw [hph'] at h
          have hth : th = .Next := by
            cases th with
            | Next => rfl
            | Again => rcases h with h|h|⟨_, h⟩|h|h|h <;> cases h
          subst hth
          have hact0 := hact_prev ha
          obtain ⟨hrec_k, _, htak_old, htd_old, hlim_ag, hret_old⟩ := hcur_inv hact0 turn hcur
          have hmem : turn ∈ st.work.val := by unfold Current at hcur; exact List.mem_of_getElem? hcur
          obtain ⟨hft, htt⟩ := hwork_eq hact0 turn hmem
          rcases (hd_turn turn hcur).2.2.2.1 hph' with
            ⟨_, live, a, rfl, hact0', had, _, hunr_rec⟩ | hkp | ⟨hge3, hrec_or, hraced⟩
          · obtain ⟨_, d0, hfoc, hlive, hlim⟩ := hdel
            have hd_eq : d0 = turn.dest := by
              rcases hfoc_some turn hcur with ⟨en, hen⟩ | hf
              · exact absurd hen (hact0.2 en)
              · rw [hf] at hfoc; exact Option.some.inj hfoc.symm
            subst hd_eq; subst hlive
            rw [hft, htt] at hact0'
            obtain ⟨hnf, hnt⟩ := switch_action_drift_or_unrestored_not_fits _ _ _ a hact0' had
            refine ⟨⟨fun hm => ?_, fun k _ hdisp => ?_⟩, hlim.symm⟩
            · rcases hinv.oldOrNewHome turn.dest hm with h1 | h2
              · exact absurd h1 hnf
              · exact absurd h2 hnt
            · by_cases htd : Originated (toEntry w turn.dest) k
              · exact Or.inl htd
              · right
                rcases had with rfl | ⟨k0, rfl⟩
                · obtain ⟨e, he⟩ := switch_action_drift_to_some _ _ _ hact0'
                  exact absurd (origin_carried hinv he hdisp) htd
                · obtain ⟨a', ha', _, hru, _, _, _⟩ :=
                    Kernel.spec_exists_ok (Kernel.Converge.switch_action_spec (fromEntry w turn.dest) (toEntry w turn.dest) (w.home turn.dest))
                  rw [hact0', Result.ok.injEq] at ha'; subst ha'
                  have hto_none : toEntry w turn.dest = none := (hru k0 (Or.inr rfl)).1
                  rcases hdisp with ⟨f, hf, hfd⟩
                  change fromEntry w turn.dest = some f at hf
                  have hfk : Forsaken turn k := Or.inr ⟨by rw [htt]; exact hto_none, f, by rw [hft]; exact hf, hfd⟩
                  exact hrec_k (hunr_rec k0 rfl) k hfk
          · exact htd_old (Or.inr (Or.inr (Or.inr (Or.inr (Or.inl hkp)))))
          · rcases hraced with ⟨hcr, rfl⟩ | ⟨htak, rfl⟩ | ⟨hsp, rfl | rfl⟩ | hda | hra
            · exact htd_old (Or.inl hcr)
            · obtain ⟨_, d0, hfoc, _, hlim, _⟩ := hdel
              have hd_eq : d0 = turn.dest := by
                rcases hfoc_some turn hcur with ⟨en, hen⟩ | hf
                · exact absurd hen (hact0.2 en)
                · rw [hf] at hfoc; exact Option.some.inj hfoc.symm
              subst hd_eq
              exact ⟨htak_old htak, hlim⟩
            · exact htd_old (Or.inr (Or.inl hsp))
            · exact htd_old (Or.inr (Or.inl hsp))
            · refine ⟨⟨fun hm => ?_, fun k _ hdisp => ?_⟩, hlim_ag (Or.inl hda)⟩
              · rcases hret_old (by omega) hm with hf | ⟨hr1, _⟩
                · exact hf
                · omega
              · by_cases htd : Originated (toEntry w turn.dest) k
                · exact Or.inl htd
                · right
                  have hfk : Forsaken turn k := by
                    rcases hdisp with ⟨f, hf, hfd⟩
                    change fromEntry w turn.dest = some f at hf
                    cases hte : toEntry w turn.dest with
                    | none => exact Or.inr ⟨by rw [htt]; exact hte, f, by rw [hft]; exact hf, hfd⟩
                    | some e => exact absurd (origin_carried hinv hte ⟨f, hf, hfd⟩) htd
                  rcases hrec_or with hsr | hnf
                  · exact hrec_k hsr k hfk
                  · exact absurd hfk (hnf k)
            · refine ⟨⟨fun hm => ?_, fun k _ hdisp => ?_⟩, hlim_ag (Or.inr (Or.inr hra))⟩
              · rcases hret_old (by omega) hm with hf | ⟨hr1, _⟩
                · exact hf
                · omega
              · by_cases htd : Originated (toEntry w turn.dest) k
                · exact Or.inl htd
                · right
                  have hfk : Forsaken turn k := by
                    rcases hdisp with ⟨f, hf, hfd⟩
                    change fromEntry w turn.dest = some f at hf
                    cases hte : toEntry w turn.dest with
                    | none => exact Or.inr ⟨by rw [htt]; exact hte, f, by rw [hft]; exact hf, hfd⟩
                    | some e => exact absurd (origin_carried hinv hte ⟨f, hf, hfd⟩) htd
                  rcases hrec_or with hsr | hnf
                  · exact hrec_k hsr k hfk
                  · exact absurd hfk (hnf k))
        (fun ha turn hcur _ h => by
          rw [hph'] at h
          have hth : th = .Again := by
            cases th with
            | Again => rfl
            | Next => rcases h with h|h|h <;> cases h
          subst hth
          have hact0 := hact_prev ha
          have hka : st.phase = .Keeping .Again := (hd_turn turn hcur).2.2.2.2.2.2.1 hph'
          exact (hcur_inv hact0 turn hcur).2.2.2.2.1 (Or.inr (Or.inl hka)))
        (fun ha turn hcur hnx hgt hm => by
          have hact0 := hact_prev ha
          have hret_eq : st'.retries.val = st.retries.val := by
            by_contra hne
            have hobs := ((hd_turn turn hcur).2.2.2.2.2.2.2.2.1 hnx hne).1
            rw [hph'] at hobs; cases hobs
          obtain ⟨_, _, _, _, _, hret_old⟩ := hcur_inv hact0 turn hcur
          cases th with
          | Next =>
            rcases hret_old (by omega) hm with hf | ⟨hr1, hl0, _⟩
            · exact Or.inl hf
            · exact Or.inr ⟨by omega, hl0, by rw [hph']; simp⟩
          | Again =>
            have hka : st.phase = .Keeping .Again := (hd_turn turn hcur).2.2.2.2.2.2.1 hph'
            rcases hret_old (by omega) hm with hf | ⟨_, _, _, hnka, _⟩
            · exact Or.inl hf
            · exact absurd hka hnka)
        (fun h => by rw [hph'] at h; rcases h with h|h|h|h <;> cases h)
        (fun h => by rw [hph'] at h; rcases h with h|h <;> cases h)
        (fun hs => absurd hs hnsy)
        (fun ha => absurd ha hnann)
    }
  | Revert d =>
    rcases hcmd_ph with ⟨w0, hph'⟩
    obtain ⟨_, hnsy, hnann⟩ := hcur_some_of_dest d rfl
    have hno_nx : st'.next = st.next := hno_next_of_dest_non_obs d rfl (fun _ h => by cases h)
    have hst_sp : st.phase = .Splicing := hrev_from w0 hph'
    subst hint
    exact {
      syncCurrent := hinv.syncCurrent
      syncPending := hinv.syncPending
      validGens := hinv.validGens
      zeroEmpty := hinv.zeroEmpty
      originsAgree := hinv.originsAgree
      curBound := hinv.curBound
      pendBound := hinv.pendBound
      stagedBound := hinv.stagedBound
      prunedBound := hinv.prunedBound
      curRetained := hinv.curRetained
      pendRetained := hinv.pendRetained
      zeroRetained := hinv.zeroRetained
      oldOrNewHome := hinv.oldOrNewHome
      oldOrNewDisk := hinv.oldOrNewDisk
      nothingLost := hinv.nothingLost
      limboKnownSafe := hinv.limboKnownSafe
      unmanagedLimbo := hinv.unmanagedLimbo
      reported := hinv.reported
      restoredExact := hinv.restoredExact
      tempsRecorded := hinv.tempsRecorded
      settledSlotted := hinv.settledSlotted
      settledDone := hinv.settledDone
      settledSync := fun hs => absurd hs hnsy
      syncedDone := fun hs => absurd hs hnsy
      syncedReceipts := fun hs => absurd hs hnsy
      announcedKept := fun ha => absurd ha hnann
      machineCoherent := mk_coh (fun _ => ⟨rfl, rfl, rfl⟩) (fun _ _ h => h) rfl
        (fun ha => hprev_done (hact_prev ha))
        (fun _ _ _ hnx => absurd hno_nx hnx)
        (fun _ _ _ _ h => by rw [hph'] at h; cases h)
        (fun _ _ _ _ h => by rw [hph'] at h; cases h)
        (fun ha turn hcur _ _ => (hcur_inv (hact_prev ha) turn hcur).2.2.2.1 (Or.inr (Or.inl hst_sp)))
        (fun _ _ _ _ h => by rw [hph'] at h; rcases h with h|h|h <;> cases h)
        (fun ha turn hcur _ _ hm =>
          Or.inl (((hcur_inv (hact_prev ha) turn hcur).2.2.2.1 (Or.inr (Or.inl hst_sp))).1.1 hm))
        (fun h => by rw [hph'] at h; rcases h with h|h|h|h <;> cases h)
        (fun h => by rw [hph'] at h; rcases h with h|h <;> cases h)
        (fun hs => absurd hs hnsy)
        (fun ha => absurd ha hnann)
    }
  | ForgetHooks =>
    have hph' : st'.phase = .Forgetting := hcmd_ph
    have hst_sy : st.phase = .Syncing := (ho_fg rfl).1
    have hw_sy : w.synced := hsync_ph (Or.inl hst_sy)
    have hcn' : Current st' = none := by
      cases hc : Current st' with
      | none => rfl
      | some t => exact absurd (by rw [hph']; trivial) (hno_end' t hc)
    have hcn : Current st = none := hsync_none hw_sy
    subst hint
    exact {
      syncCurrent := hinv.syncCurrent
      syncPending := hinv.syncPending
      validGens := hinv.validGens
      zeroEmpty := hinv.zeroEmpty
      originsAgree := hinv.originsAgree
      curBound := hinv.curBound
      pendBound := hinv.pendBound
      stagedBound := hinv.stagedBound
      prunedBound := hinv.prunedBound
      curRetained := hinv.curRetained
      pendRetained := hinv.pendRetained
      zeroRetained := hinv.zeroRetained
      oldOrNewHome := hinv.oldOrNewHome
      oldOrNewDisk := hinv.oldOrNewDisk
      nothingLost := hinv.nothingLost
      limboKnownSafe := hinv.limboKnownSafe
      unmanagedLimbo := hinv.unmanagedLimbo
      reported := hinv.reported
      restoredExact := hinv.restoredExact
      tempsRecorded := hinv.tempsRecorded
      settledSlotted := hinv.settledSlotted
      settledDone := hinv.settledDone
      settledSync := hinv.settledSync
      syncedDone := hinv.syncedDone
      syncedReceipts := hinv.syncedReceipts
      announcedKept := hinv.announcedKept
      machineCoherent := mk_coh (fun _ => ⟨rfl, rfl, rfl⟩) (fun _ _ h => h) rfl
        (fun ha => hprev_done (hact_prev ha))
        (fun _ _ hcur _ => by rw [hcn] at hcur; cases hcur)
        (fun _ _ hcur _ _ => by rw [hcn] at hcur; cases hcur)
        (fun _ _ hcur _ _ => by rw [hcn] at hcur; cases hcur)
        (fun _ _ hcur _ _ => by rw [hcn] at hcur; cases hcur)
        (fun _ _ hcur _ _ => by rw [hcn] at hcur; cases hcur)
        (fun _ _ hcur _ _ _ => by rw [hcn] at hcur; cases hcur)
        (fun _ => hw_sy)
        (fun h => by rw [hph'] at h; rcases h with h|h <;> cases h)
        (fun _ => hcn')
        (fun _ => hcn')
    }
  | Halt en =>
    have hph' : st'.phase = .Halted en := hcmd_ph
    have hnact : ¬ ActivePhase st'.phase := fun ha => ha.2 en hph'
    subst hint
    exact {
      syncCurrent := hinv.syncCurrent
      syncPending := hinv.syncPending
      validGens := hinv.validGens
      zeroEmpty := hinv.zeroEmpty
      originsAgree := hinv.originsAgree
      curBound := hinv.curBound
      pendBound := hinv.pendBound
      stagedBound := hinv.stagedBound
      prunedBound := hinv.prunedBound
      curRetained := hinv.curRetained
      pendRetained := hinv.pendRetained
      zeroRetained := hinv.zeroRetained
      oldOrNewHome := hinv.oldOrNewHome
      oldOrNewDisk := hinv.oldOrNewDisk
      nothingLost := hinv.nothingLost
      limboKnownSafe := hinv.limboKnownSafe
      unmanagedLimbo := hinv.unmanagedLimbo
      reported := hinv.reported
      restoredExact := hinv.restoredExact
      tempsRecorded := hinv.tempsRecorded
      settledSlotted := hinv.settledSlotted
      settledDone := hinv.settledDone
      settledSync := hinv.settledSync
      syncedDone := hinv.syncedDone
      syncedReceipts := hinv.syncedReceipts
      announcedKept := hinv.announcedKept
      machineCoherent := mk_coh (fun ha => absurd ha hnact) (fun _ _ h => h) rfl
        (fun ha => absurd ha hnact)
        (fun ha => absurd ha hnact)
        (fun ha => absurd ha hnact)
        (fun ha => absurd ha hnact)
        (fun ha => absurd ha hnact)
        (fun ha => absurd ha hnact)
        (fun ha => absurd ha hnact)
        (fun h => by rw [hph'] at h; rcases h with h|h|h|h <;> cases h)
        (fun h => by rw [hph'] at h; rcases h with h|h <;> cases h)
        (fun hs => by
          have hcn := hsync_none hs
          unfold Current at hcn ⊢; rw [hvis_work, (hrec_none hcn).1]; exact hcn)
        (fun ha => by
          have hcn := hann_none ha
          unfold Current at hcn ⊢; rw [hvis_work, (hrec_none hcn).1]; exact hcn)
    }
  | Record d k =>
    have hph' : st'.phase = .Recording := hcmd_ph
    obtain ⟨⟨t0, ht0⟩, hnsy, hnann⟩ := hcur_some_of_dest d rfl
    have hno_nx : st'.next = st.next := hno_next_of_dest_non_obs d rfl (fun _ h => by cases h)
    have hrec_spec := (hrec_turn t0 ht0).2.2.2.2.2.1 d k rfl
    obtain ⟨_, _, hd_eq, hfk0⟩ := hrec_spec
    subst hint
    let w1 : WorldState := { w with kept := fun r => w.kept r ∨ r = ⟨d, k, w.current⟩, focus := some d }
    have hkept_mono : ∀ d' k', HasKept w d' k' → HasKept w1 d' k' :=
      fun _ _ ⟨g, hg⟩ => ⟨g, Or.inl hg⟩
    have htd_upd : ∀ d', TurnDone w d' → TurnDone w1 d' :=
      fun d' ⟨⟨hm, ho⟩, hl⟩ => ⟨⟨hm, fun k' h1 h2 => (ho k' h1 h2).imp id (hkept_mono d' k')⟩, hl⟩
    have hnp : w.pending ≠ none := hp_act (hact_prev ⟨by rw [hph']; simp, fun _ h => by rw [hph'] at h; cases h⟩)
    change DeployInv (some st', w1)
    exact {
      syncCurrent := hinv.syncCurrent
      syncPending := hinv.syncPending
      validGens := hinv.validGens
      zeroEmpty := hinv.zeroEmpty
      originsAgree := hinv.originsAgree
      curBound := hinv.curBound
      pendBound := hinv.pendBound
      stagedBound := hinv.stagedBound
      prunedBound := hinv.prunedBound
      curRetained := hinv.curRetained
      pendRetained := hinv.pendRetained
      zeroRetained := hinv.zeroRetained
      oldOrNewHome := hinv.oldOrNewHome
      oldOrNewDisk := hinv.oldOrNewDisk
      nothingLost := fun d' k' ho => by
        rcases hinv.nothingLost d' k' ho with h | h | h | h | h
        · exact Or.inl h
        · exact Or.inr (Or.inl h)
        · exact Or.inr (Or.inr (Or.inl (hkept_mono d' k' h)))
        · exact Or.inr (Or.inr (Or.inr (Or.inl h)))
        · exact Or.inr (Or.inr (Or.inr (Or.inr h)))
      limboKnownSafe := fun d' o p hl hkn ho => by
        rcases hinv.limboKnownSafe d' o p hl hkn ho with h | h | h | h
        · exact Or.inl h
        · exact Or.inr (Or.inl (hkept_mono d' ⟨o, p⟩ h))
        · exact Or.inr (Or.inr (Or.inl h))
        · exact Or.inr (Or.inr (Or.inr h))
      unmanagedLimbo := hinv.unmanagedLimbo
      reported := fun hp => absurd hp hnp
      restoredExact := hinv.restoredExact
      tempsRecorded := hinv.tempsRecorded
      settledSlotted := hinv.settledSlotted
      settledDone := fun hp => absurd hp hnp
      settledSync := fun hs => absurd hs hnsy
      syncedDone := fun hs => absurd hs hnsy
      syncedReceipts := fun hs => absurd hs hnsy
      announcedKept := fun ha => absurd ha hnann
      machineCoherent := mk_coh (fun _ => ⟨rfl, rfl, rfl⟩) hkept_mono rfl
        (fun ha i hi hl => htd_upd _ (hprev_done (hact_prev ha) i hi hl))
        (fun _ _ _ hnx => absurd hno_nx hnx)
        (fun _ turn hcur _ _ k' hfk' => by
          rw [ht0] at hcur; cases hcur
          have hkeq : k' = k := forsaken_unique hfk' hfk0
          subst hkeq; subst hd_eq
          exact ⟨w.current, Or.inr rfl⟩)
        (fun _ _ _ _ h => by rw [hph'] at h; cases h)
        (fun _ _ _ _ h => by rw [hph'] at h; rcases h with h|h|⟨_, h⟩|h|h|h <;> cases h)
        (fun _ _ _ _ h => by rw [hph'] at h; rcases h with h|h|h <;> cases h)
        (fun ha turn hcur hnx hgt hm =>
          hret_same_world (fun _ => by rw [hph']; simp) ha turn hcur hnx hgt hm)
        (fun h => by rw [hph'] at h; rcases h with h|h|h|h <;> cases h)
        (fun h => by rw [hph'] at h; rcases h with h|h <;> cases h)
        (fun hs => absurd hs hnsy)
        (fun ha => absurd ha hnann)
    }
  | Create d fill =>
    have hph' : st'.phase = .Creating := hcmd_ph
    obtain ⟨_, hnsy, hnann⟩ := hcur_some_of_dest d rfl
    have hno_nx : st'.next = st.next := hno_next_of_dest_non_obs d rfl (fun _ h => by cases h)
    obtain ⟨turn, live, hcur, rfl, hst_obs, rfl, hdec⟩ := hwr.1 d fill rfl
    have hact0 : ActivePhase st.phase := ⟨by rw [hst_obs]; simp, fun _ h => by rw [hst_obs] at h; cases h⟩
    have hnp : w.pending ≠ none := hp_act hact0
    obtain ⟨_, d0, hfoc0, hlive_eq, hlim0⟩ := hdel
    have hd0 : d0 = turn.dest := by
      rcases hfoc_some turn hcur with ⟨en, hen⟩ | hf
      · exact absurd hen (hact0.2 en)
      · rw [hf] at hfoc0; exact Option.some.inj hfoc0.symm
    subst hd0; subst hlive_eq
    have hmem : turn ∈ st.work.val := by unfold Current at hcur; exact List.mem_of_getElem? hcur
    obtain ⟨hft, htt⟩ := hwork_eq hact0 turn hmem
    rcases hdec with ⟨a, hact_eq, hdec_a⟩
    have hlive_abs : w.home turn.dest = .Absent := by
      cases a with
      | Install | Displace =>
        rcases hdec_a with ⟨t, _, hi⟩
        unfold Installs at hi
        cases hm : t.mode <;> simp only [hm] at hi
        · by_contra hne; have := hi.2 hne; cases this
        · rcases hi with ⟨_, _, _, _, _, hex⟩; by_contra hne; have := hex hne; cases this
        · cases hi
        · cases hi
        · rcases hi with ⟨_, _, _, _, _, hex⟩; by_contra hne; have := hex hne; cases this
        · cases hi
      | Restore k =>
        by_contra hne
        by_cases hocc : Occupied turn (w.home turn.dest)
        · have := hdec_a.1 hocc; cases this
        · have := (hdec_a.2 hocc).2 hne; cases this
      | Remove =>
        rcases hdec_a with ⟨f, _, hb, hnb⟩
        by_cases hfm : InFile f.mode
        · have := hb hfm; cases this
        · have := hnb hfm; cases this
      | Nothing | Unrestored _ | Drift => cases hdec_a
    rcases hint with ⟨_, hint1⟩ | ⟨hne_abs, _, _⟩
    · cases hte : toEntry w turn.dest with
      | some e =>
        rw [hte] at hint1; subst hint1
        have hmet : Met e (fillLive fill) := by
          cases a with
          | Install | Displace =>
            rcases hdec_a with ⟨t, ht, hi⟩
            rw [htt, hte, Option.some.injEq] at ht; subst ht
            exact installs_fits hi (Or.inl rfl)
          | Remove =>
            obtain ⟨a', ha', _, _, hrm, _, _⟩ :=
              Kernel.spec_exists_ok (Kernel.Converge.switch_action_spec turn.from turn.to (w.home turn.dest))
            rw [hact_eq, Result.ok.injEq] at ha'; subst ha'
            have := (hrm rfl).1; rw [htt, hte] at this; cases this
          | Restore k =>
            obtain ⟨a', ha', _, hru, _, _, _⟩ :=
              Kernel.spec_exists_ok (Kernel.Converge.switch_action_spec turn.from turn.to (w.home turn.dest))
            rw [hact_eq, Result.ok.injEq] at ha'; subst ha'
            have := (hru k (Or.inl rfl)).1; rw [htt, hte] at this; cases this
          | Nothing | Unrestored _ | Drift => cases hdec_a
        let w1 : WorldState := { w with
          home := upd w.home turn.dest (fillLive fill),
          mine := upd w.mine turn.dest True, focus := some turn.dest }
        have htd_cur : TurnDone w1 turn.dest := by
          refine ⟨⟨fun _ => by dsimp only [w1]; rw [upd_eq]; change Fits (toEntry w turn.dest) (fillLive fill); rw [hte]; exact hmet, fun k _ hdisp => ?_⟩, hlim0.symm⟩
          exact Or.inl (origin_carried hinv hte hdisp)
        change DeployInv (some st', w1)
        exact {
          syncCurrent := hinv.syncCurrent
          syncPending := hinv.syncPending
          validGens := hinv.validGens
          zeroEmpty := hinv.zeroEmpty
          originsAgree := hinv.originsAgree
          curBound := hinv.curBound
          pendBound := hinv.pendBound
          stagedBound := hinv.stagedBound
          prunedBound := hinv.prunedBound
          curRetained := hinv.curRetained
          pendRetained := hinv.pendRetained
          zeroRetained := hinv.zeroRetained
          oldOrNewHome := fun d' hm => by
            dsimp only [w1] at hm ⊢
            by_cases hdd : d' = turn.dest
            · subst hdd; simp only [upd_eq]; exact Or.inr (by change Fits (toEntry w turn.dest) (fillLive fill); rw [hte]; exact hmet)
            · rw [upd_ne _ hdd] at hm ⊢; exact hinv.oldOrNewHome d' hm
          oldOrNewDisk := hinv.oldOrNewDisk
          nothingLost := hinv.nothingLost
          limboKnownSafe := hinv.limboKnownSafe
          unmanagedLimbo := hinv.unmanagedLimbo
          reported := fun hp => absurd hp hnp
          restoredExact := hinv.restoredExact
          tempsRecorded := hinv.tempsRecorded
          settledSlotted := hinv.settledSlotted
          settledDone := fun hp => absurd hp hnp
          settledSync := fun hs => absurd hs hnsy
          syncedDone := fun hs => absurd hs hnsy
          syncedReceipts := fun hs => absurd hs hnsy
          announcedKept := fun ha => absurd ha hnann
          machineCoherent := mk_coh (fun _ => ⟨rfl, rfl, rfl⟩) (fun _ _ h => h) rfl
            (fun ha i hi hl => by
              have hne := hprev_ne turn hcur i hi hl
              obtain ⟨⟨hm, ho⟩, hlim⟩ := hprev_done (hact_prev ha) i hi hl
              refine ⟨⟨fun hm' => ?_, ho⟩, hlim⟩
              dsimp only [w1] at hm' ⊢
              rw [upd_ne _ hne] at hm' ⊢; exact hm hm')
            (fun _ _ _ hnx => absurd hno_nx hnx)
            (fun _ _ _ _ h => by rw [hph'] at h; cases h)
            (fun _ _ _ _ h => by rw [hph'] at h; cases h)
            (fun _ t' hcur' _ _ => by rw [hcur] at hcur'; cases hcur'; exact htd_cur)
            (fun _ _ _ _ h => by rw [hph'] at h; rcases h with h|h|h <;> cases h)
            (fun _ t' hcur' _ _ hm => by rw [hcur] at hcur'; cases hcur'; exact Or.inl (htd_cur.1.1 hm))
            (fun h => by rw [hph'] at h; rcases h with h|h|h|h <;> cases h)
            (fun h => by rw [hph'] at h; rcases h with h|h <;> cases h)
            (fun hs => absurd hs hnsy)
            (fun ha => absurd ha hnann)
        }
      | none =>
        rw [hte] at hint1
        cases fill with
        | Link => cases hint1
        | Node obj perm =>
          subst hint1
          have hdisp_k : Originated (fromEntry w turn.dest) ⟨obj, perm⟩ := by
            cases a with
            | Install | Displace =>
              rcases hdec_a with ⟨t, ht, _⟩; rw [htt, hte] at ht; cases ht
            | Remove =>
              rcases hdec_a with ⟨f, _, hb, hnb⟩
              by_cases hfm : InFile f.mode
              · have := hb hfm; cases this
              · have := hnb hfm; cases this
            | Restore k =>
              have hnot_occ : ¬ Occupied turn (w.home turn.dest) := fun ho => by
                have := hdec_a.1 ho; cases this
              have hcr := (hdec_a.2 hnot_occ).1 hlive_abs
              cases hcr
              obtain ⟨a', ha', _, hru, _, _, _⟩ :=
                Kernel.spec_exists_ok (Kernel.Converge.switch_action_spec turn.from turn.to (w.home turn.dest))
              rw [hact_eq, Result.ok.injEq] at ha'; subst ha'
              obtain ⟨_, f, hf, hfd⟩ := hru k (Or.inl rfl)
              rw [hft] at hf; exact ⟨f, hf, hfd⟩
            | Nothing | Unrestored _ | Drift => cases hdec_a
          let w1 : WorldState := { w with
            home := upd w.home turn.dest (.Node obj perm),
            mine := upd w.mine turn.dest False,
            owed := fun d' k => w.owed d' k ∧ ¬ (d' = turn.dest ∧ k = ⟨obj, perm⟩),
            restoredExact := w.restoredExact ∧ Originated (fromEntry w turn.dest) ⟨obj, perm⟩,
            focus := some turn.dest }
          have htd_cur : TurnDone w1 turn.dest := by
            refine ⟨⟨fun hm => by simp [w1] at hm, fun k ho hdisp => ?_⟩, hlim0.symm⟩
            have hkeq : k = ⟨obj, perm⟩ := by
              rcases hdisp with ⟨f1, hf1, hd1⟩
              change fromEntry w turn.dest = some f1 at hf1
              rcases hdisp_k with ⟨f2, hf2, hd2⟩
              rw [hf1] at hf2; cases hf2; rw [hd1] at hd2; exact Option.some.inj hd2
            exact absurd ⟨rfl, hkeq⟩ ho.2
          change DeployInv (some st', w1)
          exact {
            syncCurrent := hinv.syncCurrent
            syncPending := hinv.syncPending
            validGens := hinv.validGens
            zeroEmpty := hinv.zeroEmpty
            originsAgree := hinv.originsAgree
            curBound := hinv.curBound
            pendBound := hinv.pendBound
            stagedBound := hinv.stagedBound
            prunedBound := hinv.prunedBound
            curRetained := hinv.curRetained
            pendRetained := hinv.pendRetained
            zeroRetained := hinv.zeroRetained
            oldOrNewHome := fun d' hm => by
              dsimp only [w1] at hm ⊢
              by_cases hdd : d' = turn.dest
              · subst hdd; simp at hm
              · rw [upd_ne _ hdd] at hm ⊢; exact hinv.oldOrNewHome d' hm
            oldOrNewDisk := hinv.oldOrNewDisk
            nothingLost := fun d' k' ho => hinv.nothingLost d' k' ho.1
            limboKnownSafe := fun d' o p hl hkn ho => hinv.limboKnownSafe d' o p hl hkn ho.1
            unmanagedLimbo := hinv.unmanagedLimbo
            reported := fun hp => absurd hp hnp
            restoredExact := ⟨hinv.restoredExact, hdisp_k⟩
            tempsRecorded := hinv.tempsRecorded
            settledSlotted := hinv.settledSlotted
            settledDone := fun hp => absurd hp hnp
            settledSync := fun hs => absurd hs hnsy
            syncedDone := fun hs => absurd hs hnsy
            syncedReceipts := fun hs => absurd hs hnsy
            announcedKept := fun ha => absurd ha hnann
            machineCoherent := mk_coh (fun _ => ⟨rfl, rfl, rfl⟩) (fun _ _ h => h) rfl
              (fun ha i hi hl => by
                have hne := hprev_ne turn hcur i hi hl
                obtain ⟨⟨hm, ho⟩, hlim⟩ := hprev_done (hact_prev ha) i hi hl
                refine ⟨⟨fun hm' => ?_, fun k' ho' hd' => ho k' ho'.1 hd'⟩, hlim⟩
                dsimp only [w1] at hm' ⊢
                rw [upd_ne _ hne] at hm' ⊢; exact hm hm')
              (fun _ _ _ hnx => absurd hno_nx hnx)
              (fun _ _ _ _ h => by rw [hph'] at h; cases h)
              (fun _ _ _ _ h => by rw [hph'] at h; cases h)
              (fun _ t' hcur' _ _ => by rw [hcur] at hcur'; cases hcur'; exact htd_cur)
              (fun _ _ _ _ h => by rw [hph'] at h; rcases h with h|h|h <;> cases h)
              (fun _ t' hcur' _ _ hm => by rw [hcur] at hcur'; cases hcur'; exact Or.inl (htd_cur.1.1 hm))
              (fun h => by rw [hph'] at h; rcases h with h|h|h|h <;> cases h)
              (fun h => by rw [hph'] at h; rcases h with h|h <;> cases h)
              (fun hs => absurd hs hnsy)
              (fun ha => absurd ha hnann)
          }
    · exact absurd hlive_abs hne_abs
  | Exchange d fill =>
    have hph' : st'.phase = .Taking := hcmd_ph
    obtain ⟨_, hnsy, hnann⟩ := hcur_some_of_dest d rfl
    have hno_nx : st'.next = st.next := hno_next_of_dest_non_obs d rfl (fun _ h => by cases h)
    obtain ⟨turn, live, hcur, rfl, hst_obs, rfl, hdec⟩ := hwr.2.1 d fill rfl
    have hact0 : ActivePhase st.phase := ⟨by rw [hst_obs]; simp, fun _ h => by rw [hst_obs] at h; cases h⟩
    have hnp : w.pending ≠ none := hp_act hact0
    obtain ⟨_, d0, hfoc0, hlive_eq, hlim0⟩ := hdel
    have hd0 : d0 = turn.dest := by
      rcases hfoc_some turn hcur with ⟨en, hen⟩ | hf
      · exact absurd hen (hact0.2 en)
      · rw [hf] at hfoc0; exact Option.some.inj hfoc0.symm
    subst hd0; subst hlive_eq
    have hmem : turn ∈ st.work.val := by unfold Current at hcur; exact List.mem_of_getElem? hcur
    obtain ⟨hft, htt⟩ := hwork_eq hact0 turn hmem
    have hevict_rec : ∀ k, Evicted turn.to k → st.recorded = true :=
      ((hd_turn turn hcur).2.1 (Or.inr (Or.inl hph'))).2
    obtain ⟨hrec_k, _, _, _, _, _⟩ := hcur_inv hact0 turn hcur
    rcases hdec with ⟨a, hact_eq, hdec_a⟩
    have hlive_ne : w.home turn.dest ≠ .Absent := by
      intro habs
      cases a with
      | Install | Displace =>
        rcases hdec_a with ⟨t, _, hi⟩
        unfold Installs at hi
        cases hm : t.mode <;> simp only [hm] at hi
        · have := hi.1 habs; cases this
        · rcases hi with ⟨_, _, _, _, hcr, _⟩; have := hcr habs; cases this
        · cases hi
        · cases hi
        · rcases hi with ⟨_, _, _, _, hcr, _⟩; have := hcr habs; cases this
        · cases hi
      | Restore k =>
        by_cases hocc : Occupied turn (w.home turn.dest)
        · have := hdec_a.1 hocc; cases this
        · have := (hdec_a.2 hocc).1 habs; cases this
      | Remove =>
        rcases hdec_a with ⟨f, _, hb, hnb⟩
        by_cases hfm : InFile f.mode
        · have := hb hfm; cases this
        · have := hnb hfm; cases this
      | Nothing | Unrestored _ | Drift => cases hdec_a
    rcases hint with hint1 | ⟨habs, _, _⟩
    · cases hte : toEntry w turn.dest with
      | some e =>
        rw [hte] at hint1; dsimp only at hint1
        have hmet : Met e (fillLive fill) := by
          cases a with
          | Install | Displace =>
            rcases hdec_a with ⟨t, ht, hi⟩
            rw [htt, hte, Option.some.injEq] at ht; subst ht
            exact installs_fits hi (Or.inr rfl)
          | Remove =>
            obtain ⟨a', ha', _, _, hrm, _, _⟩ :=
              Kernel.spec_exists_ok (Kernel.Converge.switch_action_spec turn.from turn.to (w.home turn.dest))
            rw [hact_eq, Result.ok.injEq] at ha'; subst ha'
            have := (hrm rfl).1; rw [htt, hte] at this; cases this
          | Restore k =>
            obtain ⟨a', ha', _, hru, _, _, _⟩ :=
              Kernel.spec_exists_ok (Kernel.Converge.switch_action_spec turn.from turn.to (w.home turn.dest))
            rw [hact_eq, Result.ok.injEq] at ha'; subst ha'
            have := (hru k (Or.inl rfl)).1; rw [htt, hte] at this; cases this
          | Nothing | Unrestored _ | Drift => cases hdec_a
        have hpres := takeStep_preserves hinv hnp hlim0.symm (Or.inr (by rw [hte]; simp)) hint1
          (fun _ => by rw [hte]; exact hmet) (fun _ h => by cases h)
          (fun k hdisp => Or.inl (origin_carried hinv hte hdisp))
          (fun k hev => by
            rw [← htt] at hev
            exact hrec_k (hevict_rec k hev) k (Or.inl hev))
        obtain ⟨h1, h2, h3, h4, h5, h6, hts_cur, htd_other⟩ := hpres
        obtain ⟨_, hgens, hhigh, hstg, hcur_w, hpen_w, hodc, hodp, hpr, hkept, hrep, hdisk, hdm,
          haside, hsl, hq, hsy, hann, hfoc', _, _, _, _, _, _⟩ := hint1
        exact {
          syncCurrent := by rw [hodc, hcur_w]; exact hinv.syncCurrent
          syncPending := by rw [hodp, hpen_w]; exact hinv.syncPending
          validGens := by rw [hgens]; exact hinv.validGens
          zeroEmpty := by rw [hgens]; exact hinv.zeroEmpty
          originsAgree := by simp only [fromEntry, fromGen, toEntry, hgens, hpen_w, hcur_w]; exact hinv.originsAgree
          curBound := by rw [hcur_w, hhigh]; exact hinv.curBound
          pendBound := by rw [hpen_w, hhigh]; exact hinv.pendBound
          stagedBound := by rw [hstg, hhigh, hpr]; exact hinv.stagedBound
          prunedBound := by rw [hpr, hhigh]; exact hinv.prunedBound
          curRetained := by rw [hpr, hcur_w]; exact hinv.curRetained
          pendRetained := by rw [hpr, hpen_w]; exact hinv.pendRetained
          zeroRetained := by rw [hpr]; exact hinv.zeroRetained
          oldOrNewHome := h1
          oldOrNewDisk := fun d' hm => by
            simp only [fromEntry, fromGen, toEntry, hgens, hpen_w, hcur_w, hdisk, hdm] at hm ⊢
            exact hinv.oldOrNewDisk d' hm
          nothingLost := h2
          limboKnownSafe := h3
          unmanagedLimbo := h4
          reported := fun hp => absurd (by rw [← hpen_w]; exact hp) hnp
          restoredExact := h5
          tempsRecorded := h6
          settledSlotted := fun hp => absurd (by rw [← hpen_w]; exact hp) hnp
          settledDone := fun hp => absurd (by rw [← hpen_w]; exact hp) hnp
          settledSync := fun hs => absurd (by rw [← hsy]; exact hs) hnsy
          syncedDone := fun hs => absurd (by rw [← hsy]; exact hs) hnsy
          syncedReceipts := fun hs => absurd (by rw [← hsy]; exact hs) hnsy
          announcedKept := fun ha => absurd (by rw [← hann]; exact ha) hnann
          machineCoherent := mk_coh (fun _ => ⟨hpen_w, hcur_w, hgens⟩)
            (fun _ _ ⟨g, hg⟩ => ⟨g, by rw [hkept]; exact hg⟩) hfoc'
            (fun ha i hi hl => htd_other _ (hprev_ne turn hcur i hi hl) (hprev_done (hact_prev ha) i hi hl))
            (fun _ _ _ hnx => absurd hno_nx hnx)
            (fun _ _ _ _ h => by rw [hph'] at h; cases h)
            (fun _ t' hcur' _ _ => by rw [hcur] at hcur'; cases hcur'; exact hts_cur)
            (fun _ _ _ _ h => by rw [hph'] at h; rcases h with h|h|⟨_, h⟩|h|h|h <;> cases h)
            (fun _ _ _ _ h => by rw [hph'] at h; rcases h with h|h|h <;> cases h)
            (fun _ t' hcur' _ _ hm => by rw [hcur] at hcur'; cases hcur'; exact Or.inl (hts_cur.1 hm))
            (fun h => by rw [hph'] at h; rcases h with h|h|h|h <;> cases h)
            (fun h => by rw [hph'] at h; rcases h with h|h <;> cases h)
            (fun hs => absurd (by rw [← hsy]; exact hs) hnsy)
            (fun ha => absurd (by rw [← hann]; exact ha) hnann)
        }
      | none =>
        rw [hte] at hint1; dsimp only at hint1
        cases fill with
        | Link => cases hint1
        | Node obj perm =>
          dsimp only at hint1
          have hdisp_k : Originated (fromEntry w turn.dest) ⟨obj, perm⟩ := by
            cases a with
            | Install | Displace =>
              rcases hdec_a with ⟨t, ht, _⟩; rw [htt, hte] at ht; cases ht
            | Remove =>
              rcases hdec_a with ⟨f, _, hb, hnb⟩
              by_cases hfm : InFile f.mode
              · have := hb hfm; cases this
              · have := hnb hfm; cases this
            | Restore k =>
              have hnot_occ : ¬ Occupied turn (w.home turn.dest) := fun ho => by
                have := hdec_a.1 ho; cases this
              have hex := (hdec_a.2 hnot_occ).2 hlive_ne
              cases hex
              obtain ⟨a', ha', _, hru, _, _, _⟩ :=
                Kernel.spec_exists_ok (Kernel.Converge.switch_action_spec turn.from turn.to (w.home turn.dest))
              rw [hact_eq, Result.ok.injEq] at ha'; subst ha'
              obtain ⟨_, f, hf, hfd⟩ := hru k (Or.inl rfl)
              rw [hft] at hf; exact ⟨f, hf, hfd⟩
            | Nothing | Unrestored _ | Drift => cases hdec_a
          have hfrom_ne : fromEntry w turn.dest ≠ none := by
            rcases hdisp_k with ⟨f, hf, _⟩; rw [hf]; simp
          have hpres := takeStep_preserves hinv hnp hlim0.symm (Or.inl hfrom_ne) hint1
            (fun hm => by simp at hm)
            (fun k hk => by cases hk; exact hdisp_k)
            (fun k hdisp => by
              right; right
              have hkeq : k = ⟨obj, perm⟩ := by
                rcases hdisp with ⟨f1, hf1, hd1⟩
                rcases hdisp_k with ⟨f2, hf2, hd2⟩
                rw [hf1] at hf2; cases hf2; rw [hd1] at hd2; exact Option.some.inj hd2
              rw [hkeq])
            (fun k hev => by rcases hev with ⟨y, hy, _⟩; rw [hte] at hy; cases hy)
          obtain ⟨h1, h2, h3, h4, h5, h6, hts_cur, htd_other⟩ := hpres
          obtain ⟨_, hgens, hhigh, hstg, hcur_w, hpen_w, hodc, hodp, hpr, hkept, hrep, hdisk, hdm,
            haside, hsl, hq, hsy, hann, hfoc', _, _, _, _, _, _⟩ := hint1
          exact {
            syncCurrent := by rw [hodc, hcur_w]; exact hinv.syncCurrent
            syncPending := by rw [hodp, hpen_w]; exact hinv.syncPending
            validGens := by rw [hgens]; exact hinv.validGens
            zeroEmpty := by rw [hgens]; exact hinv.zeroEmpty
            originsAgree := by simp only [fromEntry, fromGen, toEntry, hgens, hpen_w, hcur_w]; exact hinv.originsAgree
            curBound := by rw [hcur_w, hhigh]; exact hinv.curBound
            pendBound := by rw [hpen_w, hhigh]; exact hinv.pendBound
            stagedBound := by rw [hstg, hhigh, hpr]; exact hinv.stagedBound
            prunedBound := by rw [hpr, hhigh]; exact hinv.prunedBound
            curRetained := by rw [hpr, hcur_w]; exact hinv.curRetained
            pendRetained := by rw [hpr, hpen_w]; exact hinv.pendRetained
            zeroRetained := by rw [hpr]; exact hinv.zeroRetained
            oldOrNewHome := h1
            oldOrNewDisk := fun d' hm => by
              simp only [fromEntry, fromGen, toEntry, hgens, hpen_w, hcur_w, hdisk, hdm] at hm ⊢
              exact hinv.oldOrNewDisk d' hm
            nothingLost := h2
            limboKnownSafe := h3
            unmanagedLimbo := h4
            reported := fun hp => absurd (by rw [← hpen_w]; exact hp) hnp
            restoredExact := h5
            tempsRecorded := h6
            settledSlotted := fun hp => absurd (by rw [← hpen_w]; exact hp) hnp
            settledDone := fun hp => absurd (by rw [← hpen_w]; exact hp) hnp
            settledSync := fun hs => absurd (by rw [← hsy]; exact hs) hnsy
            syncedDone := fun hs => absurd (by rw [← hsy]; exact hs) hnsy
            syncedReceipts := fun hs => absurd (by rw [← hsy]; exact hs) hnsy
            announcedKept := fun ha => absurd (by rw [← hann]; exact ha) hnann
            machineCoherent := mk_coh (fun _ => ⟨hpen_w, hcur_w, hgens⟩)
              (fun _ _ ⟨g, hg⟩ => ⟨g, by rw [hkept]; exact hg⟩) hfoc'
              (fun ha i hi hl => htd_other _ (hprev_ne turn hcur i hi hl) (hprev_done (hact_prev ha) i hi hl))
              (fun _ _ _ hnx => absurd hno_nx hnx)
              (fun _ _ _ _ h => by rw [hph'] at h; cases h)
              (fun _ t' hcur' _ _ => by rw [hcur] at hcur'; cases hcur'; exact hts_cur)
              (fun _ _ _ _ h => by rw [hph'] at h; rcases h with h|h|⟨_, h⟩|h|h|h <;> cases h)
              (fun _ _ _ _ h => by rw [hph'] at h; rcases h with h|h|h <;> cases h)
              (fun _ t' hcur' _ _ hm => by rw [hcur] at hcur'; cases hcur'; exact Or.inl (hts_cur.1 hm))
              (fun h => by rw [hph'] at h; rcases h with h|h|h|h <;> cases h)
              (fun h => by rw [hph'] at h; rcases h with h|h <;> cases h)
              (fun hs => absurd (by rw [← hsy]; exact hs) hnsy)
              (fun ha => absurd (by rw [← hann]; exact ha) hnann)
          }
    · exact absurd habs hlive_ne
  | Withdraw d =>
    have hph' : st'.phase = .Taking := hcmd_ph
    obtain ⟨_, hnsy, hnann⟩ := hcur_some_of_dest d rfl
    have hno_nx : st'.next = st.next := hno_next_of_dest_non_obs d rfl (fun _ h => by cases h)
    obtain ⟨turn, live, hcur, rfl, hst_obs, rfl, hdec⟩ := hwr.2.2.1 d rfl
    have hact0 : ActivePhase st.phase := ⟨by rw [hst_obs]; simp, fun _ h => by rw [hst_obs] at h; cases h⟩
    have hnp : w.pending ≠ none := hp_act hact0
    obtain ⟨_, d0, hfoc0, hlive_eq, hlim0⟩ := hdel
    have hd0 : d0 = turn.dest := by
      rcases hfoc_some turn hcur with ⟨en, hen⟩ | hf
      · exact absurd hen (hact0.2 en)
      · rw [hf] at hfoc0; exact Option.some.inj hfoc0.symm
    subst hd0; subst hlive_eq
    have hmem : turn ∈ st.work.val := by unfold Current at hcur; exact List.mem_of_getElem? hcur
    obtain ⟨hft, htt⟩ := hwork_eq hact0 turn hmem
    rcases hdec with ⟨a, hact_eq, hdec_a⟩
    have hevict_rec : ∀ k, Evicted turn.to k → st.recorded = true :=
      ((hd_turn turn hcur).2.1 (Or.inr (Or.inl hph'))).2
    obtain ⟨hrec_k, _, _, _, _, _⟩ := hcur_inv hact0 turn hcur
    -- Nothing is wanted here, and what the turn owes is not what it takes.
    have hgo_info : Fits (toEntry w turn.dest) .Absent ∧
        (fromEntry w turn.dest ≠ none ∨ toEntry w turn.dest ≠ none) ∧
        ∀ k, Originated (fromEntry w turn.dest) k → Originated (toEntry w turn.dest) k := by
      cases a with
      | Remove =>
        rcases hdec_a with ⟨f, hf, _, _⟩
        obtain ⟨a', ha', _, _, hrm, _, _⟩ :=
          Kernel.spec_exists_ok (Kernel.Converge.switch_action_spec turn.from turn.to (w.home turn.dest))
        rw [hact_eq, Result.ok.injEq] at ha'; subst ha'
        obtain ⟨hto, hnodisp⟩ := hrm rfl
        refine ⟨by rw [← htt, hto]; rfl, Or.inl (by rw [← hft, hf]; simp), fun k hd => ?_⟩
        rcases hd with ⟨e, he, hed⟩
        exact absurd hed (hnodisp e k (by rw [hft]; exact he))
      | Install | Displace =>
        rcases hdec_a with ⟨t, ht, hi⟩
        unfold Installs at hi
        cases hm : t.mode <;> simp only [hm] at hi
        · by_cases ha : w.home turn.dest = .Absent
          · have := hi.1 ha; cases this
          · have := hi.2 ha; cases this
        · rcases hi with ⟨_, _, _, _, hcr, hex⟩
          by_cases ha : w.home turn.dest = .Absent
          · have := hcr ha; cases this
          · have := hex ha; cases this
        · cases hi
        · cases hi
        · rcases hi with ⟨_, _, _, _, hcr, hex⟩
          by_cases ha : w.home turn.dest = .Absent
          · have := hcr ha; cases this
          · have := hex ha; cases this
        · rw [htt] at ht
          exact ⟨by rw [ht]; simp [Fits, Met, hm], Or.inr (by rw [ht]; simp),
            fun k hd => origin_carried hinv ht hd⟩
      | Restore k =>
        by_cases hocc : Occupied turn (w.home turn.dest)
        · have := hdec_a.1 hocc; cases this
        · by_cases ha : w.home turn.dest = .Absent
          · have := (hdec_a.2 hocc).1 ha; cases this
          · have := (hdec_a.2 hocc).2 ha; cases this
      | Nothing | Unrestored _ | Drift => cases hdec_a
    obtain ⟨hfit, hman, hcarry⟩ := hgo_info
    rcases hint with hint1 | ⟨habs, _, rfl⟩
    · have hpres := takeStep_preserves hinv hnp hlim0.symm hman hint1
        (fun _ => hfit) (fun _ h => by cases h)
        (fun k hdisp => Or.inl (hcarry k hdisp))
        (fun k hev => by
          rw [← htt] at hev
          exact hrec_k (hevict_rec k hev) k (Or.inl hev))
      obtain ⟨h1, h2, h3, h4, h5, h6, hts_cur, htd_other⟩ := hpres
      obtain ⟨_, hgens, hhigh, hstg, hcur_w, hpen_w, hodc, hodp, hpr, hkept, hrep, hdisk, hdm,
        haside, hsl, hq, hsy, hann, hfoc', _, _, _, _, _, _⟩ := hint1
      exact {
        syncCurrent := by rw [hodc, hcur_w]; exact hinv.syncCurrent
        syncPending := by rw [hodp, hpen_w]; exact hinv.syncPending
        validGens := by rw [hgens]; exact hinv.validGens
        zeroEmpty := by rw [hgens]; exact hinv.zeroEmpty
        originsAgree := by simp only [fromEntry, fromGen, toEntry, hgens, hpen_w, hcur_w]; exact hinv.originsAgree
        curBound := by rw [hcur_w, hhigh]; exact hinv.curBound
        pendBound := by rw [hpen_w, hhigh]; exact hinv.pendBound
        stagedBound := by rw [hstg, hhigh, hpr]; exact hinv.stagedBound
        prunedBound := by rw [hpr, hhigh]; exact hinv.prunedBound
        curRetained := by rw [hpr, hcur_w]; exact hinv.curRetained
        pendRetained := by rw [hpr, hpen_w]; exact hinv.pendRetained
        zeroRetained := by rw [hpr]; exact hinv.zeroRetained
        oldOrNewHome := h1
        oldOrNewDisk := fun d' hm => by
          simp only [fromEntry, fromGen, toEntry, hgens, hpen_w, hcur_w, hdisk, hdm] at hm ⊢
          exact hinv.oldOrNewDisk d' hm
        nothingLost := h2
        limboKnownSafe := h3
        unmanagedLimbo := h4
        reported := fun hp => absurd (by rw [← hpen_w]; exact hp) hnp
        restoredExact := h5
        tempsRecorded := h6
        settledSlotted := fun hp => absurd (by rw [← hpen_w]; exact hp) hnp
        settledDone := fun hp => absurd (by rw [← hpen_w]; exact hp) hnp
        settledSync := fun hs => absurd (by rw [← hsy]; exact hs) hnsy
        syncedDone := fun hs => absurd (by rw [← hsy]; exact hs) hnsy
        syncedReceipts := fun hs => absurd (by rw [← hsy]; exact hs) hnsy
        announcedKept := fun ha => absurd (by rw [← hann]; exact ha) hnann
        machineCoherent := mk_coh (fun _ => ⟨hpen_w, hcur_w, hgens⟩)
          (fun _ _ ⟨g, hg⟩ => ⟨g, by rw [hkept]; exact hg⟩) hfoc'
          (fun ha i hi hl => htd_other _ (hprev_ne turn hcur i hi hl) (hprev_done (hact_prev ha) i hi hl))
          (fun _ _ _ hnx => absurd hno_nx hnx)
          (fun _ _ _ _ h => by rw [hph'] at h; cases h)
          (fun _ t' hcur' _ _ => by rw [hcur] at hcur'; cases hcur'; exact hts_cur)
          (fun _ _ _ _ h => by rw [hph'] at h; rcases h with h|h|⟨_, h⟩|h|h|h <;> cases h)
          (fun _ _ _ _ h => by rw [hph'] at h; rcases h with h|h|h <;> cases h)
          (fun _ t' hcur' _ _ hm => by rw [hcur] at hcur'; cases hcur'; exact Or.inl (hts_cur.1 hm))
          (fun h => by rw [hph'] at h; rcases h with h|h|h|h <;> cases h)
          (fun h => by rw [hph'] at h; rcases h with h|h <;> cases h)
          (fun hs => absurd (by rw [← hsy]; exact hs) hnsy)
          (fun ha => absurd (by rw [← hann]; exact ha) hnann)
      }
    · have hts_cur : TurnSettled { w with focus := some turn.dest } turn.dest :=
        ⟨fun _ => by change Fits (toEntry w turn.dest) (w.home turn.dest); rw [habs]; exact hfit,
         fun k _ hd => Or.inl (hcarry k hd)⟩
      exact {
        syncCurrent := hinv.syncCurrent
        syncPending := hinv.syncPending
        validGens := hinv.validGens
        zeroEmpty := hinv.zeroEmpty
        originsAgree := hinv.originsAgree
        curBound := hinv.curBound
        pendBound := hinv.pendBound
        stagedBound := hinv.stagedBound
        prunedBound := hinv.prunedBound
        curRetained := hinv.curRetained
        pendRetained := hinv.pendRetained
        zeroRetained := hinv.zeroRetained
        oldOrNewHome := hinv.oldOrNewHome
        oldOrNewDisk := hinv.oldOrNewDisk
        nothingLost := hinv.nothingLost
        limboKnownSafe := hinv.limboKnownSafe
        unmanagedLimbo := hinv.unmanagedLimbo
        reported := fun hp => absurd hp hnp
        restoredExact := hinv.restoredExact
        tempsRecorded := hinv.tempsRecorded
        settledSlotted := hinv.settledSlotted
        settledDone := fun hp => absurd hp hnp
        settledSync := fun hs => absurd hs hnsy
        syncedDone := fun hs => absurd hs hnsy
        syncedReceipts := fun hs => absurd hs hnsy
        announcedKept := fun ha => absurd ha hnann
        machineCoherent := mk_coh (fun _ => ⟨rfl, rfl, rfl⟩) (fun _ _ h => h) rfl
          (fun ha => hprev_done (hact_prev ha))
          (fun _ _ _ hnx => absurd hno_nx hnx)
          (fun _ _ _ _ h => by rw [hph'] at h; cases h)
          (fun _ t' hcur' _ _ => by rw [hcur] at hcur'; cases hcur'; exact hts_cur)
          (fun _ _ _ _ h => by rw [hph'] at h; rcases h with h|h|⟨_, h⟩|h|h|h <;> cases h)
          (fun _ _ _ _ h => by rw [hph'] at h; rcases h with h|h|h <;> cases h)
          (fun _ t' hcur' _ _ hm => by rw [hcur] at hcur'; cases hcur'; exact Or.inl (hts_cur.1 hm))
          (fun h => by rw [hph'] at h; rcases h with h|h|h|h <;> cases h)
          (fun h => by rw [hph'] at h; rcases h with h|h <;> cases h)
          (fun hs => absurd hs hnsy)
          (fun ha => absurd ha hnann)
      }
  | Splice d cut =>
    have hph' : st'.phase = .Splicing := hcmd_ph
    obtain ⟨_, hnsy, hnann⟩ := hcur_some_of_dest d rfl
    have hno_nx : st'.next = st.next := hno_next_of_dest_non_obs d rfl (fun _ h => by cases h)
    obtain ⟨turn, live, hcur, rfl, hst_obs, rfl, hdec⟩ := hwr.2.2.2 d cut rfl
    have hact0 : ActivePhase st.phase := ⟨by rw [hst_obs]; simp, fun _ h => by rw [hst_obs] at h; cases h⟩
    have hnp : w.pending ≠ none := hp_act hact0
    obtain ⟨_, d0, hfoc0, hlive_eq, hlim0⟩ := hdel
    have hd0 : d0 = turn.dest := by
      rcases hfoc_some turn hcur with ⟨en, hen⟩ | hf
      · exact absurd hen (hact0.2 en)
      · rw [hf] at hfoc0; exact Option.some.inj hfoc0.symm
    subst hd0; subst hlive_eq
    have hmem : turn ∈ st.work.val := by unfold Current at hcur; exact List.mem_of_getElem? hcur
    obtain ⟨hft, htt⟩ := hwork_eq hact0 turn hmem
    cases cut with
    | Upsert =>
      rcases hint with ⟨t, hte, htm, rfl⟩
      let w1 : WorldState := { w with
        home := upd w.home turn.dest (.Span t.object),
        mine := upd w.mine turn.dest True, focus := some turn.dest }
      have htd_cur : TurnDone w1 turn.dest := by
        refine ⟨⟨fun _ => by dsimp only [w1]; rw [upd_eq]; change Fits (toEntry w turn.dest) (.Span t.object); rw [hte]; rcases htm with htm | htm <;> simp [Fits, Met, htm], fun k _ hdisp => ?_⟩, hlim0.symm⟩
        exact Or.inl (origin_carried hinv hte hdisp)
      change DeployInv (some st', w1)
      exact {
        syncCurrent := hinv.syncCurrent
        syncPending := hinv.syncPending
        validGens := hinv.validGens
        zeroEmpty := hinv.zeroEmpty
        originsAgree := hinv.originsAgree
        curBound := hinv.curBound
        pendBound := hinv.pendBound
        stagedBound := hinv.stagedBound
        prunedBound := hinv.prunedBound
        curRetained := hinv.curRetained
        pendRetained := hinv.pendRetained
        zeroRetained := hinv.zeroRetained
        oldOrNewHome := fun d' hm => by
          dsimp only [w1] at hm ⊢
          by_cases hdd : d' = turn.dest
          · subst hdd; simp only [upd_eq]; exact Or.inr (by change Fits (toEntry w turn.dest) (.Span t.object); rw [hte]; rcases htm with htm | htm <;> simp [Fits, Met, htm])
          · rw [upd_ne _ hdd] at hm ⊢; exact hinv.oldOrNewHome d' hm
        oldOrNewDisk := hinv.oldOrNewDisk
        nothingLost := hinv.nothingLost
        limboKnownSafe := hinv.limboKnownSafe
        unmanagedLimbo := hinv.unmanagedLimbo
        reported := fun hp => absurd hp hnp
        restoredExact := hinv.restoredExact
        tempsRecorded := hinv.tempsRecorded
        settledSlotted := hinv.settledSlotted
        settledDone := fun hp => absurd hp hnp
        settledSync := fun hs => absurd hs hnsy
        syncedDone := fun hs => absurd hs hnsy
        syncedReceipts := fun hs => absurd hs hnsy
        announcedKept := fun ha => absurd ha hnann
        machineCoherent := mk_coh (fun _ => ⟨rfl, rfl, rfl⟩) (fun _ _ h => h) rfl
          (fun ha i hi hl => by
            have hne := hprev_ne turn hcur i hi hl
            obtain ⟨⟨hm, ho⟩, hlim⟩ := hprev_done (hact_prev ha) i hi hl
            refine ⟨⟨fun hm' => ?_, ho⟩, hlim⟩
            dsimp only [w1] at hm' ⊢
            rw [upd_ne _ hne] at hm' ⊢; exact hm hm')
          (fun _ _ _ hnx => absurd hno_nx hnx)
          (fun _ _ _ _ h => by rw [hph'] at h; cases h)
          (fun _ _ _ _ h => by rw [hph'] at h; cases h)
          (fun _ t' hcur' _ _ => by rw [hcur] at hcur'; cases hcur'; exact htd_cur)
          (fun _ _ _ _ h => by rw [hph'] at h; rcases h with h|h|h <;> cases h)
          (fun _ t' hcur' _ _ hm => by rw [hcur] at hcur'; cases hcur'; exact Or.inl (htd_cur.1.1 hm))
          (fun h => by rw [hph'] at h; rcases h with h|h|h|h <;> cases h)
          (fun h => by rw [hph'] at h; rcases h with h|h <;> cases h)
          (fun hs => absurd hs hnsy)
          (fun ha => absurd ha hnann)
      }
    | Remove =>
      subst hint
      have hto_none : toEntry w turn.dest = none := by
        rcases hdec with ⟨a, hact_eq, hdec_a⟩
        cases a with
        | Remove =>
          obtain ⟨a', ha', _, _, hrm, _, _⟩ :=
            Kernel.spec_exists_ok (Kernel.Converge.switch_action_spec turn.from turn.to (w.home turn.dest))
          rw [hact_eq, Result.ok.injEq] at ha'; subst ha'
          rw [← htt]; exact (hrm rfl).1
        | Restore k =>
          obtain ⟨a', ha', _, hru, _, _, _⟩ :=
            Kernel.spec_exists_ok (Kernel.Converge.switch_action_spec turn.from turn.to (w.home turn.dest))
          rw [hact_eq, Result.ok.injEq] at ha'; subst ha'
          rw [← htt]; exact (hru k (Or.inl rfl)).1
        | Install | Displace =>
          rcases hdec_a with ⟨t, _, hi⟩
          unfold Installs at hi
          cases hm : t.mode <;> simp only [hm] at hi
          · by_cases ha : w.home turn.dest = .Absent
            · have := hi.1 ha; cases this
            · have := hi.2 ha; cases this
          · rcases hi with ⟨_, _, _, _, hcr, hex⟩
            by_cases ha : w.home turn.dest = .Absent
            · have := hcr ha; cases this
            · have := hex ha; cases this
          · cases hi
          · cases hi
          · rcases hi with ⟨_, _, _, _, hcr, hex⟩
            by_cases ha : w.home turn.dest = .Absent
            · have := hcr ha; cases this
            · have := hex ha; cases this
          · cases hi
        | Nothing | Unrestored _ | Drift => cases hdec_a
      obtain ⟨hrec_k, _, _, _, _, _⟩ := hcur_inv hact0 turn hcur
      have hrec_rem : st.recorded = true ∨ ∀ k, ¬ Forsaken turn k :=
        (hrec_turn turn hcur).2.2.2.2.1 turn.dest rfl
      let w1 : WorldState := { w with
        home := upd w.home turn.dest .Absent,
        mine := upd w.mine turn.dest True, focus := some turn.dest }
      have htd_cur : TurnDone w1 turn.dest := by
        refine ⟨⟨fun _ => by dsimp only [w1]; rw [upd_eq]; change Fits (toEntry w turn.dest) .Absent; rw [hto_none]; rfl, fun k _ hdisp => ?_⟩, hlim0.symm⟩
        right
        rcases hdisp with ⟨f, hf, hfd⟩
        change fromEntry w turn.dest = some f at hf
        have hfk : Forsaken turn k := Or.inr ⟨by rw [htt]; exact hto_none, f, by rw [hft]; exact hf, hfd⟩
        rcases hrec_rem with hsr | hnf
        · exact hrec_k hsr k hfk
        · exact absurd hfk (hnf k)
      change DeployInv (some st', w1)
      exact {
        syncCurrent := hinv.syncCurrent
        syncPending := hinv.syncPending
        validGens := hinv.validGens
        zeroEmpty := hinv.zeroEmpty
        originsAgree := hinv.originsAgree
        curBound := hinv.curBound
        pendBound := hinv.pendBound
        stagedBound := hinv.stagedBound
        prunedBound := hinv.prunedBound
        curRetained := hinv.curRetained
        pendRetained := hinv.pendRetained
        zeroRetained := hinv.zeroRetained
        oldOrNewHome := fun d' hm => by
          dsimp only [w1] at hm ⊢
          by_cases hdd : d' = turn.dest
          · subst hdd; simp only [upd_eq]; exact Or.inr (by change Fits (toEntry w turn.dest) .Absent; rw [hto_none]; rfl)
          · rw [upd_ne _ hdd] at hm ⊢; exact hinv.oldOrNewHome d' hm
        oldOrNewDisk := hinv.oldOrNewDisk
        nothingLost := hinv.nothingLost
        limboKnownSafe := hinv.limboKnownSafe
        unmanagedLimbo := hinv.unmanagedLimbo
        reported := fun hp => absurd hp hnp
        restoredExact := hinv.restoredExact
        tempsRecorded := hinv.tempsRecorded
        settledSlotted := hinv.settledSlotted
        settledDone := fun hp => absurd hp hnp
        settledSync := fun hs => absurd hs hnsy
        syncedDone := fun hs => absurd hs hnsy
        syncedReceipts := fun hs => absurd hs hnsy
        announcedKept := fun ha => absurd ha hnann
        machineCoherent := mk_coh (fun _ => ⟨rfl, rfl, rfl⟩) (fun _ _ h => h) rfl
          (fun ha i hi hl => by
            have hne := hprev_ne turn hcur i hi hl
            obtain ⟨⟨hm, ho⟩, hlim⟩ := hprev_done (hact_prev ha) i hi hl
            refine ⟨⟨fun hm' => ?_, ho⟩, hlim⟩
            dsimp only [w1] at hm' ⊢
            rw [upd_ne _ hne] at hm' ⊢; exact hm hm')
          (fun _ _ _ hnx => absurd hno_nx hnx)
          (fun _ _ _ _ h => by rw [hph'] at h; cases h)
          (fun _ _ _ _ h => by rw [hph'] at h; cases h)
          (fun _ t' hcur' _ _ => by rw [hcur] at hcur'; cases hcur'; exact htd_cur)
          (fun _ _ _ _ h => by rw [hph'] at h; rcases h with h|h|h <;> cases h)
          (fun _ t' hcur' _ _ hm => by rw [hcur] at hcur'; cases hcur'; exact Or.inl (htd_cur.1.1 hm))
          (fun h => by rw [hph'] at h; rcases h with h|h|h|h <;> cases h)
          (fun h => by rw [hph'] at h; rcases h with h|h <;> cases h)
          (fun hs => absurd hs hnsy)
          (fun ha => absurd ha hnann)
      }
  | Discard d =>
    rcases hcmd_ph with ⟨th, hph'⟩
    obtain ⟨_, hnsy, hnann⟩ := hcur_some_of_dest d rfl
    have hno_nx : st'.next = st.next := hno_next_of_dest_non_obs d rfl (fun _ h => by cases h)
    obtain ⟨turn, hcur, rfl, hjust⟩ := hdisc d rfl
    have hact0 : ActivePhase st.phase := hact_prev ⟨by rw [hph']; simp, fun _ h => by rw [hph'] at h; cases h⟩
    have hnp : w.pending ≠ none := hp_act hact0
    have hmem : turn ∈ st.work.val := by unfold Current at hcur; exact List.mem_of_getElem? hcur
    obtain ⟨hft, htt⟩ := hwork_eq hact0 turn hmem
    subst hint
    have hkn_safe : ∀ k, w.owed turn.dest k → w.limbo turn.dest = some (.Node k.object k.perm) →
        Known (fromEntry w turn.dest) (toEntry w turn.dest) (.Node k.object k.perm) →
        w.aside turn.dest = some (.Node k.object k.perm) ∨ HasKept w turn.dest k ∨
        Originated (toEntry w turn.dest) k ∨ (w.pending ≠ none ∧ Originated (fromEntry w turn.dest) k) := by
      intro k ho hl ⟨_, _, hkn⟩
      rcases k with ⟨ko, kp⟩
      rcases hkn with hst | hnf | hnt | hct
      · cases hst
      · rcases hnf with ⟨f, hf, his | ⟨⟨k'o, k'p⟩, hfd, hex⟩⟩
        · exact hinv.limboKnownSafe turn.dest ko kp hl (Or.inl (Or.inr ⟨f, hf, Or.inl his⟩)) ho
        · rcases hex with ⟨rfl, rfl⟩
          exact Or.inr (Or.inr (Or.inr ⟨hnp, f, hf, hfd⟩))
      · rcases hnt with ⟨t, ht, his | ⟨⟨k'o, k'p⟩, htd, hex⟩⟩
        · exact hinv.limboKnownSafe turn.dest ko kp hl (Or.inr (Or.inl ⟨t, ht, his⟩)) ho
        · rcases hex with ⟨rfl, rfl⟩
          exact Or.inr (Or.inr (Or.inl ⟨t, ht, htd⟩))
      · exact hinv.limboKnownSafe turn.dest ko kp hl (Or.inr (Or.inr hct)) ho
    have hlim_safe : ∀ k, w.owed turn.dest k → w.limbo turn.dest = some (.Node k.object k.perm) →
        w.aside turn.dest = some (.Node k.object k.perm) ∨ HasKept w turn.dest k ∨
        Originated (toEntry w turn.dest) k ∨ (w.pending ≠ none ∧ Originated (fromEntry w turn.dest) k) := by
      intro k ho hl
      rcases hjust with ⟨_, live, stale, rfl, hkn⟩ | ⟨_, out, rfl | rfl, hkn⟩ | ⟨_, _, _, _, rfl, _⟩ | ⟨_, _, _, rfl, _⟩
      · obtain ⟨_, d0, hfoc0, _, htmp⟩ := hdel
        have hd0 : d0 = turn.dest := by
          rcases hfoc_some turn hcur with ⟨en, hen⟩ | hf
          · exact absurd hen (hact0.2 en)
          · rw [hf] at hfoc0; exact Option.some.inj hfoc0.symm
        subst hd0; rw [hl] at htmp; cases htmp
        rw [hft, htt] at hkn
        exact hkn_safe k ho hl hkn
      · obtain ⟨_, d0, hfoc0, htmp⟩ := hdel
        have hd0 : d0 = turn.dest := by
          rcases hfoc_some turn hcur with ⟨en, hen⟩ | hf
          · exact absurd hen (hact0.2 en)
          · rw [hf] at hfoc0; exact Option.some.inj hfoc0.symm
        subst hd0; rw [hl] at htmp; cases htmp
        rw [hft, htt] at hkn
        exact hkn_safe k ho hl hkn
      · obtain ⟨_, d0, hfoc0, htmp⟩ := hdel
        have hd0 : d0 = turn.dest := by
          rcases hfoc_some turn hcur with ⟨en, hen⟩ | hf
          · exact absurd hen (hact0.2 en)
          · rw [hf] at hfoc0; exact Option.some.inj hfoc0.symm
        subst hd0; rw [hl] at htmp; cases htmp
        rw [hft, htt] at hkn
        exact hkn_safe k ho hl hkn
      · obtain ⟨_, d0, hfoc0, htmp⟩ := hdel
        have hd0 : d0 = turn.dest := by
          rcases hfoc_some turn hcur with ⟨en, hen⟩ | hf
          · exact absurd hen (hact0.2 en)
          · rw [hf] at hfoc0; exact Option.some.inj hfoc0.symm
        subst hd0; rw [hl] at htmp; cases htmp
      · obtain ⟨_, d0, hfoc0, htmp⟩ := hdel
        have hd0 : d0 = turn.dest := by
          rcases hfoc_some turn hcur with ⟨en, hen⟩ | hf
          · exact absurd hen (hact0.2 en)
          · rw [hf] at hfoc0; exact Option.some.inj hfoc0.symm
        subst hd0; rw [hl] at htmp; cases htmp
    exact {
      syncCurrent := hinv.syncCurrent
      syncPending := hinv.syncPending
      validGens := hinv.validGens
      zeroEmpty := hinv.zeroEmpty
      originsAgree := hinv.originsAgree
      curBound := hinv.curBound
      pendBound := hinv.pendBound
      stagedBound := hinv.stagedBound
      prunedBound := hinv.prunedBound
      curRetained := hinv.curRetained
      pendRetained := hinv.pendRetained
      zeroRetained := hinv.zeroRetained
      oldOrNewHome := hinv.oldOrNewHome
      oldOrNewDisk := hinv.oldOrNewDisk
      nothingLost := fun d' k ho => by
        dsimp only at ho ⊢
        by_cases hdd : d' = turn.dest
        · subst hdd
          rcases hinv.nothingLost turn.dest k ho with hl | ha | hk | htd | hfd
          · right; exact hlim_safe k ho hl
          · exact Or.inr (Or.inl ha)
          · exact Or.inr (Or.inr (Or.inl hk))
          · exact Or.inr (Or.inr (Or.inr (Or.inl htd)))
          · exact Or.inr (Or.inr (Or.inr (Or.inr hfd)))
        · simpa [upd_ne _ hdd, fromEntry, fromGen, toEntry, HasKept] using hinv.nothingLost d' k ho
      limboKnownSafe := fun d' o p hl hkn ho => by
        dsimp only at hl hkn ho ⊢
        by_cases hdd : d' = turn.dest
        · subst hdd; simp at hl
        · rw [upd_ne _ hdd] at hl; exact hinv.limboKnownSafe d' o p hl hkn ho
      unmanagedLimbo := fun d' hf ht => by
        dsimp only at hf ht ⊢
        by_cases hdd : d' = turn.dest
        · subst hdd; simp
        · rw [upd_ne _ hdd]; exact hinv.unmanagedLimbo d' hf ht
      reported := fun hp => absurd hp hnp
      restoredExact := hinv.restoredExact
      tempsRecorded := fun d' ht => by
        dsimp only at ht ⊢
        by_cases hdd : d' = turn.dest
        · subst hdd; simp at ht; exact hinv.tempsRecorded turn.dest (Or.inr ht)
        · rw [upd_ne _ hdd] at ht; exact hinv.tempsRecorded d' ht
      settledSlotted := hinv.settledSlotted
      settledDone := fun hp => absurd hp hnp
      settledSync := fun hs => absurd hs hnsy
      syncedDone := fun hs => absurd hs hnsy
      syncedReceipts := fun hs => absurd hs hnsy
      announcedKept := fun ha => absurd ha hnann
      machineCoherent := mk_coh (fun _ => ⟨rfl, rfl, rfl⟩) (fun _ _ h => h) rfl
        (fun ha i hi hl => by
          have hne := hprev_ne turn hcur i hi hl
          obtain ⟨hts, hlim⟩ := hprev_done (hact_prev ha) i hi hl
          exact ⟨hts, by dsimp only; rw [upd_ne _ hne]; exact hlim⟩)
        (fun _ _ _ hnx => absurd hno_nx hnx)
        (fun _ _ _ _ h => by rw [hph'] at h; cases h)
        (fun _ _ _ _ h => by rw [hph'] at h; cases h)
        (fun ha t' hcur' _ h => by
          rw [hcur] at hcur'; cases hcur'
          rw [hph'] at h
          have hth : th = .Next := by
            cases th with
            | Next => rfl
            | Again => rcases h with h|h|⟨_, h⟩|h|h|h <;> cases h
          subst hth
          have htak : st.phase = .Taking := (hd_turn turn hcur).2.2.1 (Or.inl hph')
          exact ⟨(hcur_inv (hact_prev ha) turn hcur).2.2.1 htak, by simp⟩)
        (fun _ t' hcur' _ _ => by rw [hcur] at hcur'; cases hcur'; simp)
        (fun ha t' hcur' hnx hgt hm => by
          rw [hcur] at hcur'; cases hcur'
          have hret_eq : st'.retries.val = st.retries.val := by
            by_contra hne
            have hobs := ((hd_turn turn hcur).2.2.2.2.2.2.2.2.1 hnx hne).1
            rw [hph'] at hobs; cases hobs
          obtain ⟨_, _, htak_old, htd_old, _, hret_old⟩ := hcur_inv (hact_prev ha) turn hcur
          cases th with
          | Next =>
            have htak : st.phase = .Taking := (hd_turn turn hcur).2.2.1 (Or.inl hph')
            exact Or.inl ((htak_old htak).1 hm)
          | Again =>
            rcases (hd_turn turn hcur).2.2.2.2.2.1 hnx (Or.inl hph') with ⟨_, live, stale, rfl⟩ | hsp | ⟨w0, hrv⟩ | hka
            · obtain ⟨_, d0, hfoc0, _, htmp⟩ := hdel
              have hd0 : d0 = turn.dest := by
                rcases hfoc_some turn hcur with ⟨en, hen⟩ | hf
                · exact absurd hen (hact0.2 en)
                · rw [hf] at hfoc0; exact Option.some.inj hfoc0.symm
              subst hd0
              rcases hret_old (by omega) hm with hf | ⟨_, hlim0, _⟩
              · exact Or.inl hf
              · rw [hlim0] at htmp; cases htmp
            · exact Or.inl ((htd_old (Or.inr (Or.inl hsp))).1.1 hm)
            · exact Or.inl ((htd_old (Or.inr (Or.inr (Or.inl ⟨w0, hrv⟩)))).1.1 hm)
            · rcases hret_old (by omega) hm with hf | ⟨_, _, _, hnka, _⟩
              · exact Or.inl hf
              · exact absurd hka hnka)
        (fun h => by rw [hph'] at h; rcases h with h|h|h|h <;> cases h)
        (fun h => by rw [hph'] at h; rcases h with h|h <;> cases h)
        (fun hs => absurd hs hnsy)
        (fun ha => absurd ha hnann)
    }
  | Keep d =>
    rcases hcmd_ph with ⟨th, hph'⟩
    obtain ⟨⟨turn, hcur⟩, hnsy, hnann⟩ := hcur_some_of_dest d rfl
    have hno_nx : st'.next = st.next := hno_next_of_dest_non_obs d rfl (fun _ h => by cases h)
    have hcur' : Current st' = some turn := by
      unfold Current at hcur ⊢; rw [hvis_work, hno_nx]; exact hcur
    have hd_eq : d = turn.dest := by
      rcases hd_foc_some turn hcur' with he | ⟨en, hen⟩ | hf
      · rw [hph'] at he; cases he
      · rw [hph'] at hen; cases hen
      · exact Option.some.inj hf
    subst hd_eq
    have hact0 : ActivePhase st.phase := hact_prev ⟨by rw [hph']; simp, fun _ h => by rw [hph'] at h; cases h⟩
    have hnp : w.pending ≠ none := hp_act hact0
    subst hint
    let w1 : WorldState := { w with
      limbo := upd w.limbo turn.dest none,
      kept := fun r => w.kept r ∨ ∃ obj perm, w.limbo turn.dest = some (.Node obj perm) ∧
        r = ⟨turn.dest, ⟨obj, perm⟩, w.current⟩,
      focus := some turn.dest }
    have hkept_mono : ∀ d' k', HasKept w d' k' → HasKept w1 d' k' :=
      fun _ _ ⟨g, hg⟩ => ⟨g, Or.inl hg⟩
    change DeployInv (some st', w1)
    exact {
      syncCurrent := hinv.syncCurrent
      syncPending := hinv.syncPending
      validGens := hinv.validGens
      zeroEmpty := hinv.zeroEmpty
      originsAgree := hinv.originsAgree
      curBound := hinv.curBound
      pendBound := hinv.pendBound
      stagedBound := hinv.stagedBound
      prunedBound := hinv.prunedBound
      curRetained := hinv.curRetained
      pendRetained := hinv.pendRetained
      zeroRetained := hinv.zeroRetained
      oldOrNewHome := hinv.oldOrNewHome
      oldOrNewDisk := hinv.oldOrNewDisk
      nothingLost := fun d' k ho => by
        dsimp only [w1] at ho ⊢
        by_cases hdd : d' = turn.dest
        · subst hdd
          rcases hinv.nothingLost turn.dest k ho with hl | ha | hk | htd | hfd
          · exact Or.inr (Or.inr (Or.inl ⟨w.current, Or.inr ⟨k.object, k.perm, hl, rfl⟩⟩))
          · exact Or.inr (Or.inl ha)
          · exact Or.inr (Or.inr (Or.inl (hkept_mono _ _ hk)))
          · exact Or.inr (Or.inr (Or.inr (Or.inl htd)))
          · exact Or.inr (Or.inr (Or.inr (Or.inr hfd)))
        · rcases hinv.nothingLost d' k ho with hl | ha | hk | htd | hfd
          · exact Or.inl (by rw [upd_ne _ hdd]; exact hl)
          · exact Or.inr (Or.inl ha)
          · exact Or.inr (Or.inr (Or.inl (hkept_mono _ _ hk)))
          · exact Or.inr (Or.inr (Or.inr (Or.inl htd)))
          · exact Or.inr (Or.inr (Or.inr (Or.inr hfd)))
      limboKnownSafe := fun d' o p hl hkn ho => by
        dsimp only [w1] at hl hkn ho ⊢
        by_cases hdd : d' = turn.dest
        · subst hdd; simp at hl
        · rw [upd_ne _ hdd] at hl
          rcases hinv.limboKnownSafe d' o p hl hkn ho with h | h | h | h
          · exact Or.inl h
          · exact Or.inr (Or.inl (hkept_mono _ _ h))
          · exact Or.inr (Or.inr (Or.inl h))
          · exact Or.inr (Or.inr (Or.inr h))
      unmanagedLimbo := fun d' hf ht => by
        dsimp only [w1] at hf ht ⊢
        by_cases hdd : d' = turn.dest
        · subst hdd; simp
        · rw [upd_ne _ hdd]; exact hinv.unmanagedLimbo d' hf ht
      reported := fun hp => absurd hp hnp
      restoredExact := hinv.restoredExact
      tempsRecorded := fun d' ht => by
        dsimp only [w1] at ht ⊢
        by_cases hdd : d' = turn.dest
        · subst hdd; simp at ht; exact hinv.tempsRecorded turn.dest (Or.inr ht)
        · rw [upd_ne _ hdd] at ht; exact hinv.tempsRecorded d' ht
      settledSlotted := hinv.settledSlotted
      settledDone := fun hp => absurd hp hnp
      settledSync := fun hs => absurd hs hnsy
      syncedDone := fun hs => absurd hs hnsy
      syncedReceipts := fun hs => absurd hs hnsy
      announcedKept := fun ha => absurd ha hnann
      machineCoherent := mk_coh (fun _ => ⟨rfl, rfl, rfl⟩) hkept_mono rfl
        (fun ha i hi hl => by
          have hne := hprev_ne turn hcur i hi hl
          obtain ⟨⟨hm, ho⟩, hlim⟩ := hprev_done (hact_prev ha) i hi hl
          exact ⟨⟨hm, fun k' h1 h2 => (ho k' h1 h2).imp id (hkept_mono _ k')⟩,
            by dsimp only [w1]; rw [upd_ne _ hne]; exact hlim⟩)
        (fun _ _ _ hnx => absurd hno_nx hnx)
        (fun _ _ _ _ h => by rw [hph'] at h; cases h)
        (fun _ _ _ _ h => by rw [hph'] at h; cases h)
        (fun ha t' hcur' _ h => by
          rw [hcur] at hcur'; cases hcur'
          rw [hph'] at h
          have hth : th = .Next := by
            cases th with
            | Next => rfl
            | Again => rcases h with h|h|⟨_, h⟩|h|h|h <;> cases h
          subst hth
          have htak : st.phase = .Taking := (hd_turn turn hcur).2.2.1 (Or.inr hph')
          obtain ⟨hm, ho⟩ := (hcur_inv (hact_prev ha) turn hcur).2.2.1 htak
          exact ⟨⟨hm, fun k' h1 h2 => (ho k' h1 h2).imp id (hkept_mono _ k')⟩, by simp⟩)
        (fun _ t' hcur' _ _ => by rw [hcur] at hcur'; cases hcur'; simp)
        (fun ha t' hcur' hnx hgt hm => by
          rw [hcur] at hcur'; cases hcur'
          have hret_eq : st'.retries.val = st.retries.val := by
            by_contra hne
            have hobs := ((hd_turn turn hcur).2.2.2.2.2.2.2.2.1 hnx hne).1
            rw [hph'] at hobs; cases hobs
          obtain ⟨_, _, htak_old, htd_old, _, hret_old⟩ := hcur_inv (hact_prev ha) turn hcur
          cases th with
          | Next =>
            have htak : st.phase = .Taking := (hd_turn turn hcur).2.2.1 (Or.inr hph')
            exact Or.inl ((htak_old htak).1 hm)
          | Again =>
            rcases (hd_turn turn hcur).2.2.2.2.2.1 hnx (Or.inr (Or.inl hph')) with ⟨_, live, stale, rfl⟩ | hsp | ⟨w0, hrv⟩ | hka
            · obtain ⟨_, d0, hfoc0, _, htmp⟩ := hdel
              have hd0 : d0 = turn.dest := by
                rcases hfoc_some turn hcur with ⟨en, hen⟩ | hf
                · exact absurd hen (hact0.2 en)
                · rw [hf] at hfoc0; exact Option.some.inj hfoc0.symm
              subst hd0
              rcases hret_old (by omega) hm with hf | ⟨_, hlim0, _⟩
              · exact Or.inl hf
              · rw [hlim0] at htmp; cases htmp
            · exact Or.inl ((htd_old (Or.inr (Or.inl hsp))).1.1 hm)
            · exact Or.inl ((htd_old (Or.inr (Or.inr (Or.inl ⟨w0, hrv⟩)))).1.1 hm)
            · rcases hret_old (by omega) hm with hf | ⟨_, _, _, hnka, _⟩
              · exact Or.inl hf
              · exact absurd hka hnka)
        (fun h => by rw [hph'] at h; rcases h with h|h|h|h <;> cases h)
        (fun h => by rw [hph'] at h; rcases h with h|h <;> cases h)
        (fun hs => absurd hs hnsy)
        (fun ha => absurd ha hnann)
    }
  | Sync =>
    have hph' : st'.phase = .Syncing := hcmd_ph
    have hact' : ActivePhase st'.phase := ⟨by rw [hph']; simp, fun _ h => by rw [hph'] at h; cases h⟩
    have hact0 := hact_prev hact'
    have hcn' : Current st' = none := (ho_sy hph').2
    simp only [interpret] at hint
    split_ifs at hint with hrec_rest
    · rcases hint with ⟨prev, k, hfoc_p, hte_p, hdisp_p, hhome_p, rfl⟩
      let w1 : WorldState := { w with
        mine := upd w.mine prev False, disk := w.home, diskMine := upd w.mine prev False,
        owed := fun d' k' => w.owed d' k' ∧ ¬ (d' = prev ∧ k' = k),
        receipts := fun d => w.limbo d ≠ none ∨ w.aside d ≠ none,
        synced := True, focus := none }
      have hts_upd : ∀ d', TurnDone w d' → TurnDone w1 d' := by
        intro d' ⟨⟨hm, ho⟩, hlim⟩
        refine ⟨⟨fun hm' => ?_, fun k' ho' hd' => ho k' ho'.1 hd'⟩, hlim⟩
        by_cases hdp : d' = prev
        · subst hdp; simp [w1] at hm'
        · simp only [w1, upd_ne _ hdp] at hm'; exact hm hm'
      have hprev' : ∀ i (hi : i < st'.next.val) (hl : i < st'.work.val.length),
          TurnDone w1 (st'.work.val[i]).dest :=
        hprev_of_next hact' (fun i hi hl => hts_upd _ (hprev_done hact0 i hi hl)) (fun turn hcur hnx => by
          rcases hleave_turn hact0 turn hcur hnx with htd | ⟨_, hlim, _, k', hdisp', _⟩
          · exact hts_upd turn.dest htd
          · have hpeq : prev = turn.dest := by
              rcases hfoc_some turn hcur with ⟨en, hen⟩ | hf
              · exact absurd hen (hact0.2 en)
              · rw [hf] at hfoc_p; exact Option.some.inj hfoc_p.symm
            subst hpeq
            refine ⟨⟨fun hm => by simp [w1] at hm, fun k2 ho2 hdisp2 => ?_⟩, hlim⟩
            have hk_eq : k2 = k := by
              rcases hdisp_p with ⟨f1, hf1, hd1⟩
              rcases hdisp2 with ⟨f2, hf2, hd2⟩
              change fromEntry w turn.dest = some f2 at hf2
              rw [hf1] at hf2; cases hf2; rw [hd1] at hd2; exact Option.some.inj hd2.symm
            exact absurd ⟨rfl, hk_eq⟩ ho2.2)
      have hold' : ∀ d', w1.mine d' →
          Stands (fromEntry w1 d') (w1.home d') ∨ Fits (toEntry w1 d') (w1.home d') := by
        intro d' hm
        by_cases hdp : d' = prev
        · subst hdp; simp [w1] at hm
        · simp only [w1, upd_ne _ hdp] at hm; exact hinv.oldOrNewHome d' hm
      have hall : AllTurnDone w1 :=
        allTurnDone_of_work_finished hold' hinv.unmanagedLimbo
          (fun d hd => by obtain ⟨t, ht, htd⟩ := hcov hact0 d hd; exact ⟨t, by rw [hvis_work]; exact ht, htd⟩)
          hprev' hcn'
      change DeployInv (some st', w1)
      exact {
        syncCurrent := hinv.syncCurrent
        syncPending := hinv.syncPending
        validGens := hinv.validGens
        zeroEmpty := hinv.zeroEmpty
        originsAgree := hinv.originsAgree
        curBound := hinv.curBound
        pendBound := hinv.pendBound
        stagedBound := hinv.stagedBound
        prunedBound := hinv.prunedBound
        curRetained := hinv.curRetained
        pendRetained := hinv.pendRetained
        zeroRetained := hinv.zeroRetained
        oldOrNewHome := hold'
        oldOrNewDisk := hold'
        nothingLost := fun d' k' ho => hinv.nothingLost d' k' ho.1
        limboKnownSafe := fun d' o p hl hkn ho => hinv.limboKnownSafe d' o p hl hkn ho.1
        unmanagedLimbo := hinv.unmanagedLimbo
        reported := hinv.reported
        restoredExact := hinv.restoredExact
        tempsRecorded := fun _ ht => Or.inl ht
        settledSlotted := hinv.settledSlotted
        settledDone := fun _ => hall
        settledSync := fun _ d' hm => (hall d').1.1 hm
        syncedDone := fun _ => hall
        syncedReceipts := fun _ _ ht => ht
        announcedKept := hinv.announcedKept
        machineCoherent := mk_coh (fun _ => ⟨rfl, rfl, rfl⟩) (fun _ _ h => h) rfl
          (fun _ i hi hl => hts_upd _ (hprev_done hact0 i hi hl))
          (fun _ turn hcur hnx => by
            rcases hleave_turn hact0 turn hcur hnx with htd | ⟨_, hlim, _, k', hdisp', _⟩
            · exact hts_upd turn.dest htd
            · have hpeq : prev = turn.dest := by
                rcases hfoc_some turn hcur with ⟨en, hen⟩ | hf
                · exact absurd hen (hact0.2 en)
                · rw [hf] at hfoc_p; exact Option.some.inj hfoc_p.symm
              subst hpeq
              refine ⟨⟨fun hm => by simp at hm, fun k2 ho2 hdisp2 => ?_⟩, hlim⟩
              have hk_eq : k2 = k := by
                rcases hdisp_p with ⟨f1, hf1, hd1⟩
                rcases hdisp2 with ⟨f2, hf2, hd2⟩
                change fromEntry w turn.dest = some f2 at hf2
                rw [hf1] at hf2; cases hf2; rw [hd1] at hd2; exact Option.some.inj hd2.symm
              exact absurd ⟨rfl, hk_eq⟩ ho2.2)
          (fun _ _ _ _ h => by rw [hph'] at h; cases h)
          (fun _ _ _ _ h => by rw [hph'] at h; cases h)
          (fun _ _ _ _ h => by rw [hph'] at h; rcases h with h|h|⟨_, h⟩|h|h|h <;> cases h)
          (fun _ _ _ _ h => by rw [hph'] at h; rcases h with h|h|h <;> cases h)
          (fun _ turn _ _ _ hm => Or.inl ((hall turn.dest).1.1 hm))
          (fun _ => trivial)
          (fun h => by rw [hph'] at h; rcases h with h|h <;> cases h)
          (fun _ => hcn')
          (fun _ => hcn')
      }
    · subst hint
      let w1 : WorldState := { w with
        disk := w.home, diskMine := w.mine,
        receipts := fun d => w.limbo d ≠ none ∨ w.aside d ≠ none,
        synced := True, focus := none }
      have hprev' : ∀ i (hi : i < st'.next.val) (hl : i < st'.work.val.length),
          TurnDone w1 (st'.work.val[i]).dest :=
        hprev_of_next hact' (hprev_done hact0) (fun turn hcur hnx => by
          rcases hleave_turn hact0 turn hcur hnx with htd | ⟨_, _, hte, k, hdisp, hnode⟩
          · exact htd
          · exfalso
            have hfoc_t : w.focus = some turn.dest := by
              rcases hfoc_some turn hcur with ⟨en, hen⟩ | hf
              · exact absurd hen (hact0.2 en)
              · exact hf
            exact hrec_rest ⟨turn.dest, k, hfoc_t, hte, hdisp, hnode⟩)
      have hall : AllTurnDone w1 :=
        allTurnDone_of_work_finished hinv.oldOrNewHome hinv.unmanagedLimbo
          (fun d hd => by obtain ⟨t, ht, htd⟩ := hcov hact0 d hd; exact ⟨t, by rw [hvis_work]; exact ht, htd⟩)
          hprev' hcn'
      change DeployInv (some st', w1)
      exact {
        syncCurrent := hinv.syncCurrent
        syncPending := hinv.syncPending
        validGens := hinv.validGens
        zeroEmpty := hinv.zeroEmpty
        originsAgree := hinv.originsAgree
        curBound := hinv.curBound
        pendBound := hinv.pendBound
        stagedBound := hinv.stagedBound
        prunedBound := hinv.prunedBound
        curRetained := hinv.curRetained
        pendRetained := hinv.pendRetained
        zeroRetained := hinv.zeroRetained
        oldOrNewHome := hinv.oldOrNewHome
        oldOrNewDisk := hinv.oldOrNewHome
        nothingLost := hinv.nothingLost
        limboKnownSafe := hinv.limboKnownSafe
        unmanagedLimbo := hinv.unmanagedLimbo
        reported := hinv.reported
        restoredExact := hinv.restoredExact
        tempsRecorded := fun _ ht => Or.inl ht
        settledSlotted := hinv.settledSlotted
        settledDone := fun _ => hall
        settledSync := fun _ d' hm => (hall d').1.1 hm
        syncedDone := fun _ => hall
        syncedReceipts := fun _ _ ht => ht
        announcedKept := hinv.announcedKept
        machineCoherent := mk_coh (fun _ => ⟨rfl, rfl, rfl⟩) (fun _ _ h => h) rfl
          (fun _ => hprev_done hact0)
          (fun _ turn hcur hnx => by
            rcases hleave_turn hact0 turn hcur hnx with htd | ⟨_, _, hte, k, hdisp, hnode⟩
            · exact htd
            · exfalso
              have hfoc_t : w.focus = some turn.dest := by
                rcases hfoc_some turn hcur with ⟨en, hen⟩ | hf
                · exact absurd hen (hact0.2 en)
                · exact hf
              exact hrec_rest ⟨turn.dest, k, hfoc_t, hte, hdisp, hnode⟩)
          (fun _ _ _ _ h => by rw [hph'] at h; cases h)
          (fun _ _ _ _ h => by rw [hph'] at h; cases h)
          (fun _ _ _ _ h => by rw [hph'] at h; rcases h with h|h|⟨_, h⟩|h|h|h <;> cases h)
          (fun _ _ _ _ h => by rw [hph'] at h; rcases h with h|h|h <;> cases h)
          (fun _ turn _ _ _ hm => Or.inl ((hall turn.dest).1.1 hm))
          (fun _ => trivial)
          (fun h => by rw [hph'] at h; rcases h with h|h <;> cases h)
          (fun _ => hcn')
          (fun _ => hcn')
      }
  | Announce =>
    have hph' : st'.phase = .Announcing := hcmd_ph
    have hw_sy : w.synced := by
      rcases ho_ann rfl with ⟨hs, _, _⟩ | ⟨hs, _⟩
      · exact hsync_ph (Or.inl hs)
      · exact hsync_ph (Or.inr (Or.inl hs))
    have hcn' : Current st' = none := by
      cases hc : Current st' with
      | none => rfl
      | some t => exact absurd (by rw [hph']; trivial) (hno_end' t hc)
    have hcn : Current st = none := hsync_none hw_sy
    subst hint
    exact {
      syncCurrent := hinv.syncCurrent
      syncPending := hinv.syncPending
      validGens := hinv.validGens
      zeroEmpty := hinv.zeroEmpty
      originsAgree := hinv.originsAgree
      curBound := hinv.curBound
      pendBound := hinv.pendBound
      stagedBound := hinv.stagedBound
      prunedBound := hinv.prunedBound
      curRetained := hinv.curRetained
      pendRetained := hinv.pendRetained
      zeroRetained := hinv.zeroRetained
      oldOrNewHome := hinv.oldOrNewHome
      oldOrNewDisk := hinv.oldOrNewDisk
      nothingLost := hinv.nothingLost
      limboKnownSafe := hinv.limboKnownSafe
      unmanagedLimbo := hinv.unmanagedLimbo
      reported := fun _ _ hr => Or.inr hr
      restoredExact := hinv.restoredExact
      tempsRecorded := hinv.tempsRecorded
      settledSlotted := hinv.settledSlotted
      settledDone := hinv.settledDone
      settledSync := hinv.settledSync
      syncedDone := hinv.syncedDone
      syncedReceipts := hinv.syncedReceipts
      announcedKept := fun _ _ hr => Or.inr hr
      machineCoherent := mk_coh (fun _ => ⟨rfl, rfl, rfl⟩) (fun _ _ h => h) rfl
        (fun ha => hprev_done (hact_prev ha))
        (fun _ _ hcur _ => by rw [hcn] at hcur; cases hcur)
        (fun _ _ hcur _ _ => by rw [hcn] at hcur; cases hcur)
        (fun _ _ hcur _ _ => by rw [hcn] at hcur; cases hcur)
        (fun _ _ hcur _ _ => by rw [hcn] at hcur; cases hcur)
        (fun _ _ hcur _ _ => by rw [hcn] at hcur; cases hcur)
        (fun _ _ hcur _ _ _ => by rw [hcn] at hcur; cases hcur)
        (fun _ => hw_sy)
        (fun _ => trivial)
        (fun _ => hcn')
        (fun _ => hcn')
    }
  | ClearPending =>
    have hph' : st'.phase = .Clearing := hcmd_ph
    have hnact : ¬ ActivePhase st'.phase := fun ha => ha.1 hph'
    have hst_ann : st.phase = .Announcing := (ho_clear rfl).1
    have hw_sy : w.synced := hsync_ph (Or.inr (Or.inr (Or.inl hst_ann)))
    have hw_ann : w.announced := hann_ph (Or.inl hst_ann)
    have hcn' : Current st' = none := by
      cases hc : Current st' with
      | none => rfl
      | some t => exact absurd (by rw [hph']; trivial) (hno_end' t hc)
    rcases hint with ⟨_, _, rfl⟩
    let w1 : WorldState := { w with
      pending := none, onDiskPending := none,
      slotted := fun _ => False, focus := none }
    have hdone : AllTurnDone w := hinv.syncedDone hw_sy
    have hfe' : ∀ d, fromEntry w1 d = toEntry w d := fun d => by
      simp [w1, fromEntry, fromGen, toEntry]
    change DeployInv (some st', w1)
    exact {
      syncCurrent := hinv.syncCurrent
      syncPending := rfl
      validGens := hinv.validGens
      zeroEmpty := hinv.zeroEmpty
      originsAgree := fun d a b ha hb => by
        rw [hfe'] at ha
        change toEntry w d = some b at hb
        rw [ha] at hb
        cases hb
        rfl
      curBound := hinv.curBound
      pendBound := fun p hp => by cases hp
      stagedBound := hinv.stagedBound
      prunedBound := hinv.prunedBound
      curRetained := hinv.curRetained
      pendRetained := fun p hp => by cases hp
      zeroRetained := hinv.zeroRetained
      oldOrNewHome := fun d hm => Or.inr ((hdone d).1.1 hm)
      oldOrNewDisk := fun d hm => Or.inr (hinv.settledSync hw_sy d hm)
      nothingLost := fun d k ho => by
        rcases hinv.nothingLost d k ho with hl | ha | hk | htd | ⟨_, hfd⟩
        · rw [(hdone d).2] at hl; cases hl
        · exact Or.inr (Or.inl ha)
        · exact Or.inr (Or.inr (Or.inl hk))
        · exact Or.inr (Or.inr (Or.inr (Or.inl htd)))
        · rcases (hdone d).1.2 k ho hfd with htd | hk
          · exact Or.inr (Or.inr (Or.inr (Or.inl htd)))
          · exact Or.inr (Or.inr (Or.inl hk))
      limboKnownSafe := fun d _ _ hl _ _ => by rw [(hdone d).2] at hl; cases hl
      unmanagedLimbo := fun d _ _ => (hdone d).2
      reported := fun _ => hinv.announcedKept hw_ann
      restoredExact := hinv.restoredExact
      tempsRecorded := fun d ht => Or.inl (hinv.syncedReceipts hw_sy d ht)
      settledSlotted := fun _ _ h => h
      settledDone := fun _ d => ⟨⟨(hdone d).1.1, fun _ _ hd => Or.inl (by rw [hfe'] at hd; exact hd)⟩, (hdone d).2⟩
      settledSync := hinv.settledSync
      syncedDone := fun _ d => ⟨⟨(hdone d).1.1, fun _ _ hd => Or.inl (by rw [hfe'] at hd; exact hd)⟩, (hdone d).2⟩
      syncedReceipts := hinv.syncedReceipts
      announcedKept := hinv.announcedKept
      machineCoherent := mk_coh (fun ha => absurd ha hnact) (fun _ _ h => h) rfl
        (fun ha => absurd ha hnact)
        (fun ha => absurd ha hnact)
        (fun ha => absurd ha hnact)
        (fun ha => absurd ha hnact)
        (fun ha => absurd ha hnact)
        (fun ha => absurd ha hnact)
        (fun ha => absurd ha hnact)
        (fun _ => hw_sy)
        (fun _ => hw_ann)
        (fun _ => hcn')
        (fun _ => hcn')
    }

/-- Every reachable configuration satisfies `DeployInv`. -/
theorem deploy_inv_reachable : ∀ x, Reachable x → DeployInv x := by
  apply rsys_inv_of_step
  · exact inv_init
  · intro s s' c w w' e hinv hdel hstep hint
    cases s with
    | none =>
      cases e with
      | stage m obs =>
        simp only [deployMachine] at hstep
        obtain ⟨g, ha, _⟩ := Kernel.spec_exists_ok (Kernel.Publication.allocate_exceeds_floor obs)
        simp only [ha, bind_ok, Result.ok.injEq, Prod.mk.injEq] at hstep
        rcases hstep with ⟨rfl, rfl⟩
        exact inv_stage w w' m obs g hinv hdel ha hint
      | equalApply cur cand actions missing =>
        simp only [deployMachine] at hstep
        obtain ⟨eq, hs, _⟩ := Kernel.spec_exists_ok (Kernel.Deploy.same_spec cur cand)
        obtain ⟨how, ht, _⟩ := Kernel.spec_exists_ok (Kernel.Deploy.settle_spec actions missing)
        simp only [hs, ht, bind_ok, Result.ok.injEq, Prod.mk.injEq] at hstep
        rcases hstep with ⟨rfl, rfl⟩
        exact inv_equal_apply w w' cur cand actions missing eq how hinv hdel hs ht hint
      | rollback g =>
        simp only [deployMachine, Result.ok.injEq, Prod.mk.injEq] at hstep
        rcases hstep with ⟨rfl, rfl⟩
        exact inv_rollback w w' g hinv hdel hint
      | commit fromM toM =>
        simp only [deployMachine] at hstep
        obtain ⟨hpen, tgt, hstg, rfl, hrej, horig, hself⟩ := hdel
        obtain ⟨⟨st', cmd'⟩, hs, _⟩ := Kernel.spec_exists_ok
          (start_spec (w.gens w.current) toM (hinv.validGens w.current)
            (rejoined_valid hrej (hinv.validGens tgt)))
        simp only [hs, bind_ok] at hstep
        change ok (some st', Cmd.committed toM cmd') = ok (s', c) at hstep
        rw [Result.ok.injEq, Prod.mk.injEq] at hstep
        rcases hstep with ⟨rfl, rfl⟩
        exact inv_commit st' cmd' w w' (w.gens w.current) toM hinv
          ⟨hpen, tgt, hstg, rfl, hrej, horig, hself⟩ hs hint
      | recover fromM toM =>
        simp only [deployMachine] at hstep
        obtain ⟨p, hpen, rfl, rfl⟩ := hdel
        obtain ⟨⟨st', cmd'⟩, hs, _⟩ := Kernel.spec_exists_ok
          (start_spec (w.gens p) (w.gens w.current) (hinv.validGens p) (hinv.validGens w.current))
        simp only [hs, bind_ok] at hstep
        change ok (some st', Cmd.recovered cmd') = ok (s', c) at hstep
        rw [Result.ok.injEq, Prod.mk.injEq] at hstep
        rcases hstep with ⟨rfl, rfl⟩
        exact inv_recover st' cmd' w w' (w.gens p) (w.gens w.current) hinv ⟨p, hpen, rfl, rfl⟩ hs hint
      | prune inv keep =>
        simp only [deployMachine] at hstep
        obtain ⟨plan, hp, _⟩ := Kernel.spec_exists_ok (Kernel.Retention.plan_within_inventory inv keep)
        simp only [hp, bind_ok, Result.ok.injEq, Prod.mk.injEq] at hstep
        rcases hstep with ⟨rfl, rfl⟩
        exact inv_prune w w' inv keep plan hinv hdel hp hint
      | converge _ => simp [deployMachine] at hstep
      | crash => simp [deployMachine] at hstep
    | some st =>
      cases e with
      | converge ev =>
        simp only [deployMachine] at hstep
        obtain ⟨⟨st', cmd'⟩, hs, _⟩ := Kernel.spec_exists_ok (step_discipline st ev)
        simp only [hs, bind_ok] at hstep
        change ok (some st', Cmd.converged cmd') = ok (s', c) at hstep
        rw [Result.ok.injEq, Prod.mk.injEq] at hstep
        rcases hstep with ⟨rfl, rfl⟩
        exact inv_converge st st' cmd' w w' ev hinv hdel hs hint
      | crash =>
        simp only [deployMachine, Result.ok.injEq, Prod.mk.injEq] at hstep
        rcases hstep with ⟨rfl, rfl⟩
        exact inv_crash st w w' hinv hint
      | stage _ _ => simp [deployMachine] at hstep
      | equalApply _ _ _ _ => simp [deployMachine] at hstep
      | rollback _ => simp [deployMachine] at hstep
      | commit _ _ => simp [deployMachine] at hstep
      | recover _ _ => simp [deployMachine] at hstep
      | prune _ _ => simp [deployMachine] at hstep
  · intro s w w' hinv ha
    exact inv_adversary s w w' hinv ha

/-! ## Headline theorems (`T1`–`T4`, `T7`, `DEP-14`, `DEP-19`, `DEP-43`) -/

/-- `T1`: At every reachable point (before, during, and after crashes), every
    Gripsack-owned destination — both in memory and on disk — fits either the
    previous generation (`from`) or the current generation (`to`). -/
theorem old_or_new (x : MachineState × WorldState) (hr : Reachable x) :
    (∀ d, x.2.mine d → Fits (fromEntry x.2 d) (x.2.home d) ∨ Fits (toEntry x.2 d) (x.2.home d)) ∧
    (∀ d, x.2.diskMine d → Fits (fromEntry x.2 d) (x.2.disk d) ∨ Fits (toEntry x.2 d) (x.2.disk d)) :=
  let h := deploy_inv_reachable x hr
  ⟨fun d hm => (h.oldOrNewHome d hm).imp And.left id,
   fun d hm => (h.oldOrNewDisk d hm).imp And.left id⟩

/-- `T2` (convergence): From any reachable pending state, `converge.start`
    and bounded `converge.step` execution always halts within `39 * work.length + 4`
    events (`Kernel.Converge.run_halts`), and once settled (`pending = none`), every
    Gripsack-owned destination fits `to` with no remaining temporary. -/
theorem recovery_converges (x : MachineState × WorldState) (hr : Reachable x) :
    (∀ f t r, converge.start f t = ok r → ∀ es, 39 * r.1.work.val.length + 4 ≤ es.length →
      Kernel.Converge.Run r.1 es ⦃ s => ∃ en, s.phase = .Halted en ⦄) ∧
    (x.2.pending = none → ∀ d, (x.2.mine d → Fits (toEntry x.2 d) (x.2.home d)) ∧ x.2.limbo d = none) :=
  let hinv := deploy_inv_reachable x hr
  ⟨Kernel.Converge.run_halts,
   fun hpen d => ⟨(hinv.settledDone hpen d).1.1, (hinv.settledDone hpen d).2⟩⟩

/-- `T2` (idempotence): In any reachable settled state (`pending = none`),
    re-running `deploy.decide` at any Gripsack-owned destination against the
    same generation returns `Action.Nothing`. -/
theorem repeat_changes_nothing (x : MachineState × WorldState) (hr : Reachable x)
    (hpen : x.2.pending = none) (d : ids.DestId) (hm : x.2.mine d) :
    deploy.decide (toEntry x.2 d) (toEntry x.2 d) (x.2.home d) = ok .Nothing := by
  have hinv := deploy_inv_reachable x hr
  have hfit : Fits (toEntry x.2 d) (x.2.home d) := (hinv.settledDone hpen d).1.1 hm
  cases hte : toEntry x.2 d with
  | none =>
    rw [hte] at hfit
    simp only [Fits] at hfit
    rw [hfit]
    unfold deploy.decide
    rfl
  | some e =>
    rw [hte] at hfit
    have hmet : Met e (x.2.home d) := hfit
    have hdec : deploy.decide (some e) (some e) (x.2.home d) ⦃ a => a = .Nothing ⦄ := by
      unfold deploy.decide
      step*
      all_goals simp_all
    obtain ⟨a, ha, rfl⟩ := Kernel.spec_exists_ok hdec
    exact ha

/-- `T3` (preservation): No user file displaced or evicted during deployment is
    ever lost — while owed, it lives in `limbo`, in `aside`, under a record in
    `kept`, or it is the origin of its destination, which the ledger holds. An
    edit that a later take-over evicts gets a record and never replaces the
    origin. -/
theorem nothing_lost_with_origin (x : MachineState × WorldState) (hr : Reachable x) :
    ∀ d k, x.2.owed d k →
      x.2.limbo d = some (.Node k.object k.perm) ∨
      x.2.aside d = some (.Node k.object k.perm) ∨
      HasKept x.2 d k ∨
      Originated (toEntry x.2 d) k ∨
      (x.2.pending ≠ none ∧ Originated (fromEntry x.2 d) k) :=
  (deploy_inv_reachable x hr).nothingLost

/-- `T3` (reporting): Once a transition is settled (`pending = none`), every
    kept record has been reported to the user. -/
theorem all_kept_reported (x : MachineState × WorldState) (hr : Reachable x)
    (hpen : x.2.pending = none) :
    ∀ r, x.2.kept r → x.2.reported r :=
  (deploy_inv_reachable x hr).reported hpen

/-- `T4` (atomic link switch): Every reachable write step changes a destination
    only via a single `Create`, `Exchange`, `Withdraw`, or `Splice` matching
    `Decided` (never unlinking before replacing), and every Gripsack-owned
    destination fits either `from` or `to`. -/
theorem atomic_link_switch (x : MachineState × WorldState) (hr : Reachable x) :
    (∀ d, x.2.mine d → Fits (fromEntry x.2 d) (x.2.home d) ∨ Fits (toEntry x.2 d) (x.2.home d)) ∧
    (∀ st ev, converge.step st ev ⦃ r => Kernel.Converge.WritesOnly r.2 (fun d =>
      ∃ turn live, Current st = some turn ∧ d = turn.dest ∧ st.phase = .Observing ∧
        ev = .Observed live none ∧ Kernel.Converge.Decided turn live r.2) ⦄) :=
  ⟨fun d hm => ((deploy_inv_reachable x hr).oldOrNewHome d hm).imp And.left id, Kernel.Converge.step_writes_as_decided⟩

/-- `T7` (equal manifest): An `equalApply` transition never allocates a
    generation, never changes `highest`, `gens`, `current`, or `staged`, and
    decides equality and settlement via `deploy.same` and `deploy.settle`. -/
theorem equal_manifest_no_gen (x : MachineState × WorldState) (hr : Reachable x)
    (cur cand : deploy.Manifest) (actions : Slice deploy.Action) (missing : Bool)
    (eq : Bool) (how : deploy.Settle) (w' : WorldState)
    (hsame : deploy.same cur cand = ok eq)
    (hsettle : deploy.settle actions missing = ok how)
    (hint : interpret x.2 (.equalApplied eq how) w') :
    w'.highest = x.2.highest ∧ w'.gens = x.2.gens ∧
    w'.current = x.2.current ∧ w'.staged = x.2.staged ∧
    (how = .Unchanged ↔ missing = false ∧ ∀ a ∈ actions.val, a = .Nothing) ∧
    (missing = true → how = .Repair) := by
  have _ := deploy_inv_reachable x hr
  have hs := Kernel.Deploy.same_spec cur cand
  rw [hsame, WP.spec_ok] at hs
  have ht := Kernel.Deploy.settle_spec actions missing
  rw [hsettle, WP.spec_ok] at ht
  exact ⟨hint.2.1, hint.1, hint.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.1, hint.2.2.1,
    ht.2.2, fun hm => ht.1.mpr (Or.inl hm)⟩

/-- `DEP-14`: Every restored file written back to a destination matches the
    exact object digest and all twelve permission bits of the origin. -/
theorem restored_exact (x : MachineState × WorldState) (hr : Reachable x) :
    x.2.restoredExact :=
  (deploy_inv_reachable x hr).restoredExact

/-- `DEP-19`: Across crashes, power loss, and garbage-collection pruning, the
    current generation, any pending `from` generation, and generation `0` are
    never pruned, and on-disk `current`/`pending` agree with live pointers. -/
theorem retained_across_power_loss (x : MachineState × WorldState) (hr : Reachable x) :
    ¬ x.2.pruned x.2.current ∧
    (∀ p, x.2.pending = some p → ¬ x.2.pruned p) ∧
    ¬ x.2.pruned 0 ∧
    x.2.onDiskCurrent = x.2.current ∧
    x.2.onDiskPending = x.2.pending :=
  let h := deploy_inv_reachable x hr
  ⟨h.curRetained, h.pendRetained, h.zeroRetained, h.syncCurrent, h.syncPending⟩

/-- `DEP-43`: Every temporary (`limbo` or `aside`) is covered either by a
    durable receipt or by the current pending generation's planned working slot;
    and once `Sync` has run, every temporary has a durable receipt. -/
theorem temporaries_recorded (x : MachineState × WorldState) (hr : Reachable x) :
    (∀ d, (x.2.limbo d ≠ none ∨ x.2.aside d ≠ none) →
      x.2.receipts d ∨ (x.2.pending ≠ none ∧ x.2.slotted d)) ∧
    (x.2.synced → ∀ d, (x.2.limbo d ≠ none ∨ x.2.aside d ≠ none) → x.2.receipts d) :=
  let h := deploy_inv_reachable x hr
  ⟨h.tempsRecorded, h.syncedReceipts⟩

end Gripsack.Model
