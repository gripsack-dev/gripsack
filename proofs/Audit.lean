import Lean
import Kernel
import Model
import Tauten.Total

/-!
# Axiom audit

Every theorem under `Gripsack` is audited: its transitive axioms must be a
subset of Lean's standard three. Anything else (`sorryAx`, a project axiom,
an Aeneas `axiom` standing in for an unmodelled external) fails the build.
The headline claims are also required to exist, so a deleted or renamed
theorem cannot pass silently.

Then, for every audited theorem that is a triple about an extracted
function, `SUBJECT <theorem> <function>`, and `TOTAL <theorem> <function>`
when `Tauten.Total.totalOver` finds it states the function never fails for
every input (no hypotheses). `scripts/proof_claims.py` reads these lines:
they decide which kernel functions `proofs/claims.toml` claims as proved,
and the result lines the gate prints for `cargo tauten proofs`.
-/
open Lean Elab Command

/-- Lean's standard axioms. -/
def allowedAxioms : List Name := [``propext, ``Classical.choice, ``Quot.sound]

/-- The headline claims. Carried from 0.63:

* K6, generation numbering and flips: an allocated number exceeds the floor,
  the floor never lowers, a publication is the allocated number above the
  floor, not yet published, and vacuous applies publish nothing; a flip binds
  a transaction that differs from the one it replaces, and transaction
  identity is byte-exact.
* K5, managed blocks: bytes outside the owner's blocks are preserved exactly
  by upsert and removal, an upsert's output upserts to itself and reads back
  as the rendered block, a block is removed only if intact, a non-file host and
  conflicting mode evidence are never written, and a block is restored only
  from a payload that is its record.

And the inference rules of 1.0 (docs/spec/select.md):

* `SEL-1` to `SEL-7`, `SEL-10` and `SEL-11`, the asset choice: the preference is asymmetric, so at
  most one candidate beats all others; `One` is returned exactly for that
  candidate; a pick is linux, x64 and not junk; it does not depend on the
  order of the names; an `asset` line picks exactly the only name it matches
  and consults nothing else; the preferred libc is honoured; a name that is
  not a candidate changes nothing. Classification is total, and the glob is
  total and agrees with its specification (`*` any run, `?` one byte, all else
  literal).
* `TREE-1` to `TREE-3`, the tree: `strip` is 1 exactly under one shared
  top-level directory; a command is a program or a script; the commands are
  the executables of the first tier that has any, whatever the entry order.

New in 1.0:

* `MACH-1` to `MACH-3`, the layer fold: every claimed key once and no other,
  each with its latest layer, whatever the order of the claims.
* `MIR-1` to `MIR-3`, download mirrors: the longest matching rule, whatever
  the order of the rules; the URL itself or the chosen `to` and the rest; the
  digest that was given.
* `NET-1`, tokens: a token goes only to a URL its prefix starts, and a
  redirect never gains one.
* `LOCK-1` to `LOCK-3`, the lock plan: one action for every tool that is
  declared or locked and for no other, the declared ones never dropped; a
  tool locked with the spec it is declared with moves only when the request
  names it; the plan under `Complete` is settled exactly when the lock holds
  the declared tools with their specs and no other.
* `LOCK-4` and `LOCK-11`, versions: the chosen tag is an eligible one that no
  eligible tag exceeds, the first of equals; a glibc is admitted exactly when
  it is not greater than the target, parts compared as numbers.
* `DEP-1`, `DEP-2`, `DEP-4`, `DEP-5`, `DEP-9` to `DEP-11` and `PRIV-2`, the
  deployment decision (docs/spec/deploy.md): `decide` writes only over what is
  absent, Gripsack's own, the same, or exactly what `to` records as displaced;
  performing its action leaves nothing to do; the private bit is part of what
  a file is and no other permission bit is read; a copy lands with the entry's
  two bits and never a read or a write bit more; `carry` keeps what was
  displaced; the work list has every destination once, what only `from` has
  first; only a link's object is shared.
* `DEP-7`, the converge machine, one call of `step` at a time: it discards
  only what is known, records before it leaves, gives up or cuts a block out,
  ends in the order `Sync`, `Announce`, `ClearPending`, and writes a
  destination only as `decide` says, a restore in one command with the bits
  that were displaced. The predicates these are stated with are the kernel's
  own: `private`, `identical`, `exactly` and `known` compute `Private`, `Is`,
  `Exactly` and `Known`, and `record` sets nothing but the phase.
* `DEP-27`, visible directory capture: the only public write is one
  no-replace move after consent and a freshly synced intent; spent and
  ambiguous observations can only stop or hand back to convergence.
* `T5`, `GC-1` and `GC-2`, retention (docs/spec/gc.md): `plan` deletes
  nothing a retained manifest names, as an entry or as displaced, and nothing
  a root names; it prunes none of `current`, `pending` and the newest `keep`;
  it deletes only objects of the inventory, and prunes nothing when `keep`
  covers every generation.
* `T1` to `T4`, `T7`, `DEP-14`, `DEP-19` and `DEP-43`, the closed deployment
  model (`proofs/Model/`, #490): `Tauten.Machine.RMachine` over the extracted
  `converge::step`, `deploy::{same,settle}`, `publication::allocate` and
  `retention::plan` against `deployWorld` (concurrent user edits, crashes,
  and partial power-loss writebacks under A1–A6), retiring `models/Lifecycle.tla`. -/
def claims : List Name := [
  ``Gripsack.Kernel.strictly_ascending_spec,
  ``Gripsack.Kernel.Block.splice_ok,
  ``Gripsack.Kernel.Block.upsert_preserves_outside,
  ``Gripsack.Kernel.Block.remove_preserves_outside,
  ``Gripsack.Kernel.Block.upsert_idempotent,
  ``Gripsack.Kernel.Block.upsert_round_trip,
  ``Gripsack.Kernel.Publication.allocate_exceeds_floor,
  ``Gripsack.Kernel.Publication.floor_never_lowers,
  ``Gripsack.Kernel.Glob.matches_iff,
  ``Gripsack.Kernel.Glob.matches_total,
  ``Gripsack.Kernel.Select.classify_total,
  ``Gripsack.Kernel.Select.beats_asymm,
  ``Gripsack.Kernel.Select.beats_trans,
  ``Gripsack.Kernel.Select.select_none_iff_no_candidate,
  ``Gripsack.Kernel.Select.select_many_nonempty,
  ``Gripsack.Kernel.Select.winner_unique,
  ``Gripsack.Kernel.Select.select_one_iff,
  ``Gripsack.Kernel.Select.select_sound,
  ``Gripsack.Kernel.Select.select_perm,
  ``Gripsack.Kernel.Select.select_named_iff,
  ``Gripsack.Kernel.Select.select_prefers_libc,
  ``Gripsack.Kernel.Select.select_ignores_noncandidate,
  ``Gripsack.Kernel.Tree.strip_iff,
  ``Gripsack.Kernel.Tree.commands_executable,
  ``Gripsack.Kernel.Tree.commands_one_tier,
  ``Gripsack.Kernel.Tree.commands_perm,
  ``Gripsack.Kernel.Parts.assemble_tree,
  ``Gripsack.Kernel.Parts.placements_mem,
  ``Gripsack.Kernel.Parts.placements_nodup,
  ``Gripsack.Kernel.Parts.assemble_perm,
  ``Gripsack.Kernel.Parts.placed_disjoint,
  ``Gripsack.Kernel.Parts.placed_eq,
  ``Gripsack.Kernel.Parts.clean_iff,
  ``Gripsack.Kernel.Parts.assemble_clash_iff,
  ``Gripsack.Kernel.Layer.winners_once,
  ``Gripsack.Kernel.Layer.winners_latest,
  ``Gripsack.Kernel.Layer.winners_order_free,
  ``Gripsack.Kernel.Layer.grouped_eq_winners,
  ``Gripsack.Kernel.Mirror.choose_longest,
  ``Gripsack.Kernel.Mirror.choose_order_free,
  ``Gripsack.Kernel.Mirror.rewrite_identity,
  ``Gripsack.Kernel.Mirror.rewrite_keeps_rest,
  ``Gripsack.Kernel.Mirror.route_keeps_digest,
  ``Gripsack.Kernel.Mirror.bearer_only_under_prefix,
  ``Gripsack.Kernel.Mirror.sent_never_gains,
  ``Gripsack.Kernel.Lock.publish_pin_spec,
  ``Gripsack.Kernel.Lock.plan_covers,
  ``Gripsack.Kernel.Lock.plan_minimal,
  ``Gripsack.Kernel.Lock.plan_complete_moves_nothing,
  ``Gripsack.Kernel.Lock.plan_update_moves_named,
  ``Gripsack.Kernel.Lock.settled_iff,
  ``Gripsack.Kernel.Lock.unknown_spec,
  ``Gripsack.Kernel.Version.choose_greatest,
  ``Gripsack.Kernel.Version.admits_iff_le,
  ``Gripsack.Kernel.Version.admits_under_least,
  ``Gripsack.Kernel.Version.admits_least_all,
  ``Gripsack.Kernel.Deploy.decide_writes_only,
  ``Gripsack.Kernel.Deploy.settle_spec,
  ``Gripsack.Kernel.Deploy.same_spec,
  ``Gripsack.Kernel.Deploy.decide_idempotent,
  ``Gripsack.Kernel.Deploy.decide_bits_are_identity,
  ``Gripsack.Kernel.Deploy.decide_ignores_other_bits,
  ``Gripsack.Kernel.Deploy.landing_never_widens,
  ``Gripsack.Kernel.Deploy.adoption_base_spec,
  ``Gripsack.Kernel.Deploy.copy_admission_spec,
  ``Gripsack.Kernel.Deploy.copy_base_spec,
  ``Gripsack.Kernel.Converge.switch_action_spec,
  ``Gripsack.Kernel.Deploy.written_is_the_entry,
  ``Gripsack.Kernel.Deploy.carry_keeps_displaced,
  ``Gripsack.Kernel.Deploy.worklist_complete,
  ``Gripsack.Kernel.Deploy.worklist_removes_first,
  ``Gripsack.Kernel.Deploy.area_shared_iff_link,
  ``Gripsack.Kernel.Converge.step_discards_only_known,
  ``Gripsack.Kernel.Converge.step_records_before_leaving,
  ``Gripsack.Kernel.Converge.step_clears_after_sync,
  ``Gripsack.Kernel.Converge.step_writes_as_decided,
  ``Gripsack.Kernel.Converge.run_halts,
  ``Gripsack.Kernel.Converge.step_visits_each,
  ``Gripsack.Kernel.Converge.slot_spec,
  ``Gripsack.Kernel.Cooldown.replace_spec,
  ``Gripsack.Kernel.Prefix.skip_iff,
  ``Gripsack.Kernel.Prefix.files_spec,
  ``Gripsack.Kernel.Prefix.directories_spec,
  ``Gripsack.Kernel.Prefix.plan_spec,
  ``Gripsack.Kernel.Repair.decide_spec,
  ``Gripsack.Kernel.Admission.decide_spec,
  ``Gripsack.Kernel.ScriptNotice.decide_spec,
  ``Gripsack.Kernel.Capture.step_authority,
  ``Gripsack.Kernel.Capture.step_spent,
  ``Gripsack.Kernel.Deploy.private_spec,
  ``Gripsack.Kernel.Deploy.identical_spec,
  ``Gripsack.Kernel.Deploy.exactly_spec,
  ``Gripsack.Kernel.Deploy.known_spec,
  ``Gripsack.Kernel.Converge.record_spec,
  ``Gripsack.Kernel.Retention.plan_deletes_nothing_live,
  ``Gripsack.Kernel.Retention.plan_prunes_only_old,
  ``Gripsack.Kernel.Retention.plan_within_inventory,
  ``Gripsack.Model.old_or_new,
  ``Gripsack.Model.recovery_converges,
  ``Gripsack.Model.repeat_changes_nothing,
  ``Gripsack.Model.nothing_lost,
  ``Gripsack.Model.all_kept_reported,
  ``Gripsack.Model.atomic_link_switch,
  ``Gripsack.Model.equal_manifest_no_gen,
  ``Gripsack.Model.restored_exact,
  ``Gripsack.Model.retained_across_power_loss,
  ``Gripsack.Model.temporaries_recorded
]

/-- Every Gripsack theorem, including transitive use of the upstream library. -/
def auditedTheorems (env : Environment) : Array Name :=
  let audited : Name := `Gripsack
  (env.constants.fold (init := (#[] : Array Name)) fun acc decl info =>
    if audited.isPrefixOf decl && decl.isInternal = false && info.isThm then acc.push decl
    else acc).qsort (fun a b => a.toString < b.toString)

-- `name` is a reserved token once the Aeneas library is imported (its attribute
-- syntax), so declarations are called `decl` here.
def auditAxioms : CommandElabM Unit := do
  let env ← getEnv
  let sorted := auditedTheorems env
  if sorted.isEmpty then
    throwError "axiom audit: no theorems under Gripsack"
  for decl in sorted do
    let axioms := (← collectAxioms decl).qsort (fun a b => a.toString < b.toString)
    logInfo m!"AXIOMS {decl}: {axioms.toList}"
    for ax in axioms do
      unless allowedAxioms.contains ax do
        throwError "axiom audit: {decl} depends on {ax}, which is not a standard Lean axiom"
  for claim in claims do
    unless sorted.contains claim do
      throwError "axiom audit: required claim {claim} is missing or is not a theorem"
  logInfo m!"AXIOM_AUDIT ok: {sorted.size} theorems, {claims.length} required claims, axioms ⊆ {allowedAxioms}"

run_cmd auditAxioms

/-- The subject of every audited theorem, and whether it is total over it. -/
def claimReport : CommandElabM Unit := do
  let env ← getEnv
  for decl in auditedTheorems env do
    if let some info := env.find? decl then
      if let some fn ← liftTermElabM (Tauten.Total.subjectOf info.type) then
        logInfo m!"SUBJECT {decl} {fn}"
      if let some fn ← liftTermElabM (Tauten.Total.totalOver info.type) then
        logInfo m!"TOTAL {decl} {fn}"

run_cmd claimReport
