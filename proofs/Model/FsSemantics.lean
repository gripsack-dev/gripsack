import Extracted.GripsackKernel.FsPlan
import Extracted.GripsackKernel.FsPlan.Types
import Kernel.FsPlan

/-!
# Operational crash-semantics model for `fs_plan` (docs/spec/store.md, #843)

Models the volatile/durable filesystem world (mirroring `MemFs` S1/S2/S3 under
assumptions A1–A5: atomic renames/exchanges, durability after `fsync` of file
and parent directory, arbitrary power-loss writeback subsets of unsynced state)
and proves directly over the extracted `gripsack_kernel::fs_plan::check_barriers`:

* `well_formed_never_exposes_partial` (`FSP-2`): any program accepted by
  `check_barriers` executes without ever exposing an unsynced file or a dirty
  or unsynced child directory under any `published_roots` slot (even under
  arbitrary power-loss writebacks) and never moves a read-only directory
  across parent directories (`D-0049`).
* `well_formed_preserves_durable_records` (`FSP-3`): any program accepted by
  `check_barriers` runs `Unlink` and `RemoveTree` only outside
  `published_roots` and only after every `published_roots` directory and the
  target directory have been synced durable on disk.
-/

open Aeneas Aeneas.Std Result
open gripsack_kernel

namespace Gripsack.Model.FsSemantics

open Classical
open Gripsack.Kernel.FsPlan

/-- Volatile + durable state of a capability-relative filesystem under A1–A5. -/
structure FsWorld where
  /-- Current volatile file bytes + mode (may be lost on power loss if unsynced). -/
  vFile : U16 → U16 → Option (U32 × U16)
  /-- Durable file bytes + mode guaranteed to survive power loss. -/
  dFile : U16 → U16 → Option (U32 × U16)
  /-- Current volatile directory-to-child slot bindings. -/
  vEntry : U16 → U16 → Option U16
  /-- Durable directory-to-child slot bindings. -/
  dEntry : U16 → U16 → Option U16
  /-- Current volatile directory mode. -/
  vMode : U16 → U16
  /-- Durable directory mode. -/
  dMode : U16 → U16
  /-- Files with volatile writes not yet flushed by `SyncFile`/`SyncFiles`. -/
  unsynced : U16 → U16 → Prop
  /-- Directories with volatile entry or mode changes not yet flushed by `SyncDir`. -/
  dirty : U16 → Prop
  /-- Directories whose volatile mode lacks the owner-write bit. -/
  readonly : U16 → Prop

/-- A clean initial filesystem: volatile and durable state coincide everywhere
    and nothing is dirty, unsynced, or tracked as read-only yet. -/
def CleanWorld (w : FsWorld) : Prop :=
  (∀ d n, w.vFile d n = w.dFile d n) ∧
  (∀ p n, w.vEntry p n = w.dEntry p n) ∧
  (∀ d, w.vMode d = w.dMode d) ∧
  (∀ d n, ¬ w.unsynced d n) ∧
  (∀ d, ¬ w.dirty d) ∧
  (∀ d, ¬ w.readonly d) ∧
  (∀ p n, w.vEntry p n = none)

/-- Sync invariant: every synced file matches disk, and every synced directory's
    entries and mode match disk. -/
def SyncInv (w : FsWorld) : Prop :=
  (∀ d n, ¬ w.unsynced d n → w.vFile d n = w.dFile d n) ∧
  (∀ d, ¬ w.dirty d → (∀ n, w.vEntry d n = w.dEntry d n) ∧ w.vMode d = w.dMode d)

/-- Non-deterministic power-loss writeback: any subset of unsynced files and
    dirty directories may revert to their durable state (or persist); every
    already-synced file and directory MUST survive intact. -/
def PowerLoss (w w' : FsWorld) : Prop :=
  (∀ d n, ¬ w.unsynced d n → w'.vFile d n = w.dFile d n ∧ w'.dFile d n = w.dFile d n) ∧
  (∀ d, ¬ w.dirty d →
    (∀ n, w'.vEntry d n = w.dEntry d n ∧ w'.dEntry d n = w.dEntry d n) ∧
    w'.vMode d = w.dMode d ∧ w'.dMode d = w.dMode d)

/-- Concrete operational semantics of one `fs_plan::Op` on `FsWorld`. -/
noncomputable def execOp (w : FsWorld) (op : fs_plan.Op) : FsWorld :=
  match op with
  | .CreateDir parent nm dst_slot mode =>
    { w with
      vEntry := setEntry w.vEntry parent nm (some dst_slot)
      vMode := fun d => if d = dst_slot then mode else w.vMode d
      dirty := fun d => w.dirty d ∨ d = parent ∨ d = dst_slot
      readonly := fun d => if IsReadOnly mode then w.readonly d ∨ d = dst_slot
                           else w.readonly d ∧ d ≠ dst_slot }
  | .WriteTemp dir nm content mode =>
    { w with
      vFile := fun d n => if d = dir ∧ n = nm then some (content, mode) else w.vFile d n
      unsynced := fun d n => w.unsynced d n ∨ (d = dir ∧ n = nm)
      dirty := fun d => w.dirty d ∨ d = dir }
  | .HardLink src_dir src_name dst_dir dst_name =>
    { w with
      vFile := fun d n => if d = dst_dir ∧ n = dst_name then w.vFile src_dir src_name else w.vFile d n
      unsynced := fun d n => w.unsynced d n ∨ (d = dst_dir ∧ n = dst_name)
      dirty := fun d => w.dirty d ∨ d = dst_dir }
  | .Symlink dir _ _ =>
    { w with dirty := fun d => w.dirty d ∨ d = dir }
  | .SetFileMode dir nm mode =>
    { w with
      vFile := fun d n =>
        if d = dir ∧ n = nm then w.vFile dir nm |>.map (fun p => (p.1, mode))
        else w.vFile d n
      unsynced := fun d n => w.unsynced d n ∨ (d = dir ∧ n = nm) }
  | .SetDirMode dir mode =>
    { w with
      vMode := fun d => if d = dir then mode else w.vMode d
      dirty := fun d => w.dirty d ∨ d = dir
      readonly := fun d => if IsReadOnly mode then w.readonly d ∨ d = dir
                           else w.readonly d ∧ d ≠ dir }
  | .SyncFile dir nm =>
    { w with
      dFile := fun d n => if d = dir ∧ n = nm then w.vFile dir nm else w.dFile d n
      unsynced := fun d n => w.unsynced d n ∧ ¬ (d = dir ∧ n = nm) }
  | .SyncFiles dir start len =>
    { w with
      dFile := fun d n => if d = dir ∧ InNameRange n start len then w.vFile d n else w.dFile d n
      unsynced := fun d n => w.unsynced d n ∧ ¬ (d = dir ∧ InNameRange n start len) }
  | .SyncDir dir =>
    { w with
      dEntry := fun d n => if d = dir then w.vEntry dir n else w.dEntry d n
      dMode := fun d => if d = dir then w.vMode dir else w.dMode d
      dirty := fun d => w.dirty d ∧ d ≠ dir }
  | .RenameNoReplace sd sn dd dn | .RenameReplace sd sn dd dn =>
    let moved := w.vEntry sd sn
    let e1 := setEntry w.vEntry sd sn none
    let e2 := setEntry e1 dd dn moved
    { w with
      vEntry := e2
      dirty := fun d => w.dirty d ∨ d = sd ∨ d = dd }
  | .Exchange dir first second =>
    let a := w.vEntry dir first
    let b := w.vEntry dir second
    let e1 := setEntry w.vEntry dir first none
    let e2 := setEntry e1 dir second none
    let e3 := match a with | none => e2 | some c => setEntry e2 dir second (some c)
    let e4 := match b with | none => e3 | some c => setEntry e3 dir first (some c)
    { w with
      vEntry := e4
      dirty := fun d => w.dirty d ∨ d = dir }
  | .Unlink dir nm | .RemoveTree dir nm =>
    { w with
      vEntry := setEntry w.vEntry dir nm none
      dirty := fun d => w.dirty d ∨ d = dir }

/-- An entry `(dir, nm)` in `w` is completely durable on disk: its file bytes
    and (if a directory) its child directory entries, mode, and all child files
    match disk and survive any `PowerLoss`. -/
def EntryDurable (w : FsWorld) (dir nm : U16) : Prop :=
  ¬ w.unsynced dir nm ∧
  w.vFile dir nm = w.dFile dir nm ∧
  ∀ child, w.vEntry dir nm = some child →
    ¬ w.dirty child ∧
    (∀ n, w.vEntry child n = w.dEntry child n) ∧
    w.vMode child = w.dMode child ∧
    (∀ n', ¬ w.unsynced child n' ∧ w.vFile child n' = w.dFile child n')

/-- Per-op publish safety (`FSP-2` + `D-0049`):
    - No cross-parent rename moves a read-only directory.
    - Every rename/exchange targeting a `published_roots` directory exposes only
      already-durable entries (`EntryDurable`), so no partial/unsynced object
      can ever be exposed under `published_roots` even across power loss. -/
def OpPublishSafe (roots : List U16) (w : FsWorld) (op : fs_plan.Op) : Prop :=
  match op with
  | .RenameNoReplace sd sn dd _ | .RenameReplace sd sn dd _ =>
    (sd ≠ dd → ∀ child, w.vEntry sd sn = some child → ¬ w.readonly child) ∧
    (dd ∈ roots → EntryDurable w sd sn)
  | .Exchange dir first second =>
    dir ∈ roots → EntryDurable w dir first ∧ EntryDurable w dir second
  | _ => True

/-- Per-op delete safety (`FSP-3`):
    - Every `Unlink` / `RemoveTree` operates outside `published_roots`.
    - Before deletion, the target directory and EVERY directory in
      `published_roots` are already synced and durable on disk (`vEntry = dEntry`
      and `vMode = dMode`), surviving any subsequent `PowerLoss`. -/
def OpDeleteSafe (roots : List U16) (w : FsWorld) (op : fs_plan.Op) : Prop :=
  match op with
  | .Unlink dir _ | .RemoveTree dir _ =>
    dir ∉ roots ∧
    ¬ w.dirty dir ∧ (∀ n, w.vEntry dir n = w.dEntry dir n) ∧ w.vMode dir = w.dMode dir ∧
    ∀ r ∈ roots, ¬ w.dirty r ∧ (∀ n, w.vEntry r n = w.dEntry r n) ∧ w.vMode r = w.dMode r
  | _ => True

/-- Every step of executing `ops` from `w` satisfies `P`. -/
def AllStepsSafe (P : FsWorld → fs_plan.Op → Prop) (w : FsWorld) : List fs_plan.Op → Prop
  | [] => True
  | op :: rest => P w op ∧ AllStepsSafe P (execOp w op) rest

/-- World-to-model correspondence invariant. -/
structure WorldMatches (w : FsWorld) (m : ModelState) : Prop where
  sync : SyncInv w
  unsynced : ∀ d n, w.unsynced d n ↔ m.unsynced d n
  dirty : ∀ d, w.dirty d ↔ m.dirty d
  readonly : ∀ d, w.readonly d ↔ m.readonly d
  entry : ∀ p n, w.vEntry p n = m.entry p n

theorem worldMatches_clean {w : FsWorld} (hc : CleanWorld w) :
    WorldMatches w ModelState.empty where
  sync := ⟨fun d n _ => hc.1 d n, fun d _ => ⟨fun n => hc.2.1 d n, hc.2.2.1 d⟩⟩
  unsynced := fun d n => by simp [ModelState.empty, hc.2.2.2.1 d n]
  dirty := fun d => by simp [ModelState.empty, hc.2.2.2.2.1 d]
  readonly := fun d => by simp [ModelState.empty, hc.2.2.2.2.2.1 d]
  entry := fun p n => by simp [ModelState.empty, hc.2.2.2.2.2.2 p n]

theorem entryDurable_of_clean {w : FsWorld} {m : ModelState}
    (hm : WorldMatches w m) {dir nm : U16} (hc : EntryClean m dir nm) :
    EntryDurable w dir nm := by
  have hnu : ¬ w.unsynced dir nm := fun h => hc.1 ((hm.unsynced dir nm).mp h)
  refine ⟨hnu, hm.sync.1 dir nm hnu, fun child hch => ?_⟩
  rw [hm.entry] at hch
  have ⟨hndm, hnum⟩ := hc.2 child hch
  have hnd : ¬ w.dirty child := fun h => hndm ((hm.dirty child).mp h)
  have ⟨hde, hdm⟩ := hm.sync.2 child hnd
  refine ⟨hnd, hde, hdm, fun n' => ?_⟩
  have hnu' : ¬ w.unsynced child n' := fun h => hnum n' ((hm.unsynced child n').mp h)
  exact ⟨hnu', hm.sync.1 child n' hnu'⟩

theorem execOp_preserves_sync {w : FsWorld} (hs : SyncInv w) (op : fs_plan.Op) :
    SyncInv (execOp w op) := by
  cases op with
  | CreateDir parent nm dst_slot mode =>
    refine ⟨hs.1, fun d hnd => ?_⟩
    simp only [execOp] at hnd ⊢
    have h1 : ¬ w.dirty d ∧ d ≠ parent ∧ d ≠ dst_slot := by tauto
    have ⟨he, hmo⟩ := hs.2 d h1.1
    refine ⟨fun n => ?_, by simp [h1.2.2, hmo]⟩
    unfold setEntry
    simp [h1.2.1, he n]
  | WriteTemp dir nm content mode =>
    refine ⟨fun d n hnu => ?_, fun d hnd => ?_⟩
    · simp only [execOp] at hnu ⊢
      have h1 : ¬ w.unsynced d n ∧ ¬ (d = dir ∧ n = nm) := by tauto
      simp [h1.2, hs.1 d n h1.1]
    · simp only [execOp] at hnd ⊢
      exact hs.2 d (by tauto)
  | HardLink sd sn dd dn =>
    refine ⟨fun d n hnu => ?_, fun d hnd => ?_⟩
    · simp only [execOp] at hnu ⊢
      have h1 : ¬ w.unsynced d n ∧ ¬ (d = dd ∧ n = dn) := by tauto
      simp [h1.2, hs.1 d n h1.1]
    · simp only [execOp] at hnd ⊢
      exact hs.2 d (by tauto)
  | Symlink dir nm target =>
    refine ⟨hs.1, fun d hnd => ?_⟩
    simp only [execOp] at hnd ⊢
    exact hs.2 d (by tauto)
  | SetFileMode dir nm mode =>
    refine ⟨fun d n hnu => ?_, hs.2⟩
    simp only [execOp] at hnu ⊢
    have h1 : ¬ w.unsynced d n ∧ ¬ (d = dir ∧ n = nm) := by tauto
    simp [h1.2, hs.1 d n h1.1]
  | SetDirMode dir mode =>
    refine ⟨hs.1, fun d hnd => ?_⟩
    simp only [execOp] at hnd ⊢
    have h1 : ¬ w.dirty d ∧ d ≠ dir := by tauto
    have ⟨he, hmo⟩ := hs.2 d h1.1
    exact ⟨he, by simp [h1.2, hmo]⟩
  | SyncFile dir nm =>
    refine ⟨fun d n hnu => ?_, hs.2⟩
    simp only [execOp] at hnu ⊢
    by_cases h : d = dir ∧ n = nm
    · simp [h]
    · simp only [h, ↓reduceIte]
      exact hs.1 d n (fun hu => hnu ⟨hu, h⟩)
  | SyncFiles dir start len =>
    refine ⟨fun d n hnu => ?_, hs.2⟩
    simp only [execOp] at hnu ⊢
    by_cases h : d = dir ∧ InNameRange n start len
    · simp [h]
    · simp only [h, ↓reduceIte]
      exact hs.1 d n (fun hu => hnu ⟨hu, h⟩)
  | SyncDir dir =>
    refine ⟨hs.1, fun d hnd => ?_⟩
    simp only [execOp] at hnd ⊢
    by_cases h : d = dir
    · subst h; simp
    · simp only [h, ↓reduceIte]
      exact hs.2 d (fun hd => hnd ⟨hd, h⟩)
  | RenameNoReplace sd sn dd dn | RenameReplace sd sn dd dn =>
    refine ⟨hs.1, fun d hnd => ?_⟩
    simp only [execOp] at hnd ⊢
    have h1 : ¬ w.dirty d ∧ d ≠ sd ∧ d ≠ dd := by tauto
    have ⟨he, hmo⟩ := hs.2 d h1.1
    refine ⟨fun n => ?_, hmo⟩
    unfold setEntry
    simp [h1.2.1, h1.2.2, he n]
  | Exchange dir first second =>
    refine ⟨hs.1, fun d hnd => ?_⟩
    simp only [execOp] at hnd ⊢
    have h1 : ¬ w.dirty d ∧ d ≠ dir := by tauto
    have ⟨he, hmo⟩ := hs.2 d h1.1
    refine ⟨fun n => ?_, hmo⟩
    cases w.vEntry dir first <;> cases w.vEntry dir second <;>
      simp [setEntry, h1.2, he n]
  | Unlink dir nm | RemoveTree dir nm =>
    refine ⟨hs.1, fun d hnd => ?_⟩
    simp only [execOp] at hnd ⊢
    have h1 : ¬ w.dirty d ∧ d ≠ dir := by tauto
    have ⟨he, hmo⟩ := hs.2 d h1.1
    refine ⟨fun n => ?_, hmo⟩
    unfold setEntry
    simp [h1.2, he n]

theorem step_simulates {roots : List U16} {w : FsWorld} {m m' : ModelState} {op : fs_plan.Op}
    (hm : WorldMatches w m) (hstep : modelStep roots m op = some m') :
    OpPublishSafe roots w op ∧ OpDeleteSafe roots w op ∧ WorldMatches (execOp w op) m' := by
  have hsync' := execOp_preserves_sync hm.sync op
  cases op with
  | CreateDir parent nm dst_slot mode =>
    simp only [modelStep, Option.some.injEq] at hstep
    subst hstep
    refine ⟨trivial, trivial, {
      sync := hsync'
      unsynced := hm.unsynced
      dirty := fun d => by simp [execOp, hm.dirty]
      readonly := fun d => by simp only [execOp]; split_ifs <;> simp [hm.readonly]
      entry := fun p n => by simp [execOp, setEntry, hm.entry]
    }⟩
  | WriteTemp dir nm content mode =>
    simp only [modelStep, Option.some.injEq] at hstep
    subst hstep
    refine ⟨trivial, trivial, {
      sync := hsync'
      unsynced := fun d n => by simp [execOp, hm.unsynced]
      dirty := fun d => by simp [execOp, hm.dirty]
      readonly := hm.readonly
      entry := hm.entry
    }⟩
  | HardLink sd sn dd dn =>
    simp only [modelStep, Option.some.injEq] at hstep
    subst hstep
    refine ⟨trivial, trivial, {
      sync := hsync'
      unsynced := fun d n => by simp [execOp, hm.unsynced]
      dirty := fun d => by simp [execOp, hm.dirty]
      readonly := hm.readonly
      entry := hm.entry
    }⟩
  | Symlink dir nm target =>
    simp only [modelStep, Option.some.injEq] at hstep
    subst hstep
    refine ⟨trivial, trivial, {
      sync := hsync'
      unsynced := hm.unsynced
      dirty := fun d => by simp [execOp, hm.dirty]
      readonly := hm.readonly
      entry := hm.entry
    }⟩
  | SetFileMode dir nm mode =>
    simp only [modelStep, Option.some.injEq] at hstep
    subst hstep
    refine ⟨trivial, trivial, {
      sync := hsync'
      unsynced := fun d n => by simp [execOp, hm.unsynced]
      dirty := hm.dirty
      readonly := hm.readonly
      entry := hm.entry
    }⟩
  | SetDirMode dir mode =>
    simp only [modelStep, Option.some.injEq] at hstep
    subst hstep
    refine ⟨trivial, trivial, {
      sync := hsync'
      unsynced := hm.unsynced
      dirty := fun d => by simp [execOp, hm.dirty]
      readonly := fun d => by simp only [execOp]; split_ifs <;> simp [hm.readonly]
      entry := hm.entry
    }⟩
  | SyncFile dir nm =>
    simp only [modelStep, Option.some.injEq] at hstep
    subst hstep
    refine ⟨trivial, trivial, {
      sync := hsync'
      unsynced := fun d n => by simp [execOp, hm.unsynced]
      dirty := hm.dirty
      readonly := hm.readonly
      entry := hm.entry
    }⟩
  | SyncFiles dir start len =>
    simp only [modelStep, Option.some.injEq] at hstep
    subst hstep
    refine ⟨trivial, trivial, {
      sync := hsync'
      unsynced := fun d n => by simp [execOp, hm.unsynced]
      dirty := hm.dirty
      readonly := hm.readonly
      entry := hm.entry
    }⟩
  | SyncDir dir =>
    simp only [modelStep, Option.some.injEq] at hstep
    subst hstep
    refine ⟨trivial, trivial, {
      sync := hsync'
      unsynced := hm.unsynced
      dirty := fun d => by simp [execOp, hm.dirty]
      readonly := hm.readonly
      entry := hm.entry
    }⟩
  | RenameNoReplace sd sn dd dn | RenameReplace sd sn dd dn =>
    simp only [modelStep, modelStepRename] at hstep
    split_ifs at hstep with h1 h2
    simp only [Option.some.injEq] at hstep
    subst hstep
    refine ⟨⟨fun hne child hch hro => h1 ⟨hne, child, by rw [← hm.entry]; exact hch, (hm.readonly child).mp hro⟩,
             fun hdd => entryDurable_of_clean hm (by by_contra hnc; exact h2 ⟨hdd, hnc⟩)⟩,
            trivial, {
      sync := hsync'
      unsynced := hm.unsynced
      dirty := fun d => by simp [execOp, hm.dirty]
      readonly := hm.readonly
      entry := fun p n => by simp [execOp, setEntry, hm.entry]
    }⟩
  | Exchange dir first second =>
    simp only [modelStep] at hstep
    split_ifs at hstep with h1
    simp only [Option.some.injEq] at hstep
    subst hstep
    refine ⟨fun hdin => ?_, trivial, {
      sync := hsync'
      unsynced := hm.unsynced
      dirty := fun d => by simp [execOp, hm.dirty]
      readonly := hm.readonly
      entry := fun p n => by
        simp only [execOp, hm.entry]
        cases m.entry dir first <;> cases m.entry dir second <;> simp [setEntry, hm.entry]
    }⟩
    have hclean : EntryClean m dir first ∧ EntryClean m dir second := by
      by_contra hnc
      exact h1 ⟨hdin, by tauto⟩
    exact ⟨entryDurable_of_clean hm hclean.1, entryDurable_of_clean hm hclean.2⟩
  | Unlink dir nm | RemoveTree dir nm =>
    simp only [modelStep, modelStepDelete] at hstep
    split_ifs at hstep with h1
    simp only [Option.some.injEq] at hstep
    subst hstep
    have hnot_in : dir ∉ roots := fun hi => h1 (Or.inl hi)
    have hnd_dir : ¬ w.dirty dir := fun hd => h1 (Or.inr (Or.inl ((hm.dirty dir).mp hd)))
    have ⟨hde_dir, hdm_dir⟩ := hm.sync.2 dir hnd_dir
    refine ⟨trivial, ⟨hnot_in, hnd_dir, hde_dir, hdm_dir, fun r hr => ?_⟩, {
      sync := hsync'
      unsynced := hm.unsynced
      dirty := fun d => by simp [execOp, hm.dirty]
      readonly := hm.readonly
      entry := fun p n => by simp [execOp, setEntry, hm.entry]
    }⟩
    have hnd_r : ¬ w.dirty r := fun hd => h1 (Or.inr (Or.inr ⟨r, hr, (hm.dirty r).mp hd⟩))
    have ⟨hde_r, hdm_r⟩ := hm.sync.2 r hnd_r
    exact ⟨hnd_r, hde_r, hdm_r⟩

theorem run_simulates {roots : List U16} {w : FsWorld} {m : ModelState} {ops : List fs_plan.Op}
    (hm : WorldMatches w m) (hrun : (modelRun roots m ops).isSome) :
    AllStepsSafe (OpPublishSafe roots) w ops ∧ AllStepsSafe (OpDeleteSafe roots) w ops := by
  induction ops generalizing w m with
  | nil => exact ⟨trivial, trivial⟩
  | cons op rest ih =>
    simp only [modelRun] at hrun
    cases hst : modelStep roots m op with
    | none => rw [hst] at hrun; cases hrun
    | some m' =>
      rw [hst] at hrun
      obtain ⟨hpub, hdel, hm'⟩ := step_simulates hm hst
      obtain ⟨hpub_rest, hdel_rest⟩ := ih hm' hrun
      exact ⟨⟨hpub, hpub_rest⟩, ⟨hdel, hdel_rest⟩⟩

/-! ## Headline theorems (`FSP-2`, `FSP-3`) -/

/-- `FSP-2`: Any plan accepted by `gripsack_kernel::fs_plan::check_barriers`
    executes from any clean filesystem world without ever exposing a partial or
    unsynced file/directory under `published_roots` (every exposed entry is
    already durable on disk and survives arbitrary `PowerLoss`), and never moves
    a read-only directory across parent directories (`D-0049`). The empty plan
    witnesses non-vacuity. -/
theorem well_formed_never_exposes_partial :
    (∀ (ops : Slice fs_plan.Op) (roots : Slice U16),
      2 * ops.val.length + 2 ≤ Usize.max →
      fs_plan.check_barriers ops roots = ok (.Ok ()) →
      ∀ w, CleanWorld w → AllStepsSafe (OpPublishSafe roots.val) w ops.val) ∧
    (∀ (roots : Slice U16),
      fs_plan.check_barriers (alloc.vec.Vec.deref (alloc.vec.Vec.new fs_plan.Op)) roots = ok (.Ok ())) := by
  refine ⟨fun ops roots hroom hok w hclean => ?_, fun roots => ?_⟩
  · have hspec := check_barriers_total ops roots hroom
    rw [hok, WP.spec_ok] at hspec
    exact (run_simulates (worldMatches_clean hclean) (hspec.mp rfl)).1
  · have hspec := check_barriers_total (alloc.vec.Vec.deref (alloc.vec.Vec.new fs_plan.Op)) roots
      (by simp; scalar_tac)
    obtain ⟨r, hr, hiff⟩ := Kernel.spec_exists_ok hspec
    rw [hr]
    congr 1
    exact hiff.mpr (by simp [modelRun])

/-- `FSP-3`: Any plan accepted by `gripsack_kernel::fs_plan::check_barriers`
    executes `Unlink` and `RemoveTree` only outside `published_roots` and only
    when the target directory and every directory in `published_roots` are
    already synced durable on disk (surviving any subsequent `PowerLoss`). The
    empty plan witnesses non-vacuity. -/
theorem well_formed_preserves_durable_records :
    (∀ (ops : Slice fs_plan.Op) (roots : Slice U16),
      2 * ops.val.length + 2 ≤ Usize.max →
      fs_plan.check_barriers ops roots = ok (.Ok ()) →
      ∀ w, CleanWorld w → AllStepsSafe (OpDeleteSafe roots.val) w ops.val) ∧
    (∀ (roots : Slice U16),
      fs_plan.check_barriers (alloc.vec.Vec.deref (alloc.vec.Vec.new fs_plan.Op)) roots = ok (.Ok ())) := by
  refine ⟨fun ops roots hroom hok w hclean => ?_, fun roots => ?_⟩
  · have hspec := check_barriers_total ops roots hroom
    rw [hok, WP.spec_ok] at hspec
    exact (run_simulates (worldMatches_clean hclean) (hspec.mp rfl)).2
  · have hspec := check_barriers_total (alloc.vec.Vec.deref (alloc.vec.Vec.new fs_plan.Op)) roots
      (by simp; scalar_tac)
    obtain ⟨r, hr, hiff⟩ := Kernel.spec_exists_ok hspec
    rw [hr]
    congr 1
    exact hiff.mpr (by simp [modelRun])

end Gripsack.Model.FsSemantics
