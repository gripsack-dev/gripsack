import Lean
import Kernel
import Model
import TautenMachine.Calibrate

/-!
# Axiom Audit & Single-Session In-Lean Calibration

Checks:
1. Every theorem under `Gripsack` uses ONLY Lean's standard three axioms
   (`propext`, `Classical.choice`, `Quot.sound` — no `sorry`, no project
   axioms, no unmodelled Aeneas axioms).
2. Every headline claim in `claims` exists as a theorem.
3. Single-session `Tauten.Calibrate.runCalibration` calibrates every claimed
   theorem directly inside Lean 4's kernel (vacuity check, anchor check,
   well-typed perturbation replay).
-/
open Lean Elab Command Tauten.Calibrate

/-- Lean's standard axioms. -/
def allowedAxioms : List Name := [``propext, ``Classical.choice, ``Quot.sound]

/-- The required headline claims, checked against `docs/spec/` by
`scripts/check_spec.py`. -/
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
  ``Gripsack.Kernel.Glob.path_iff,
  ``Gripsack.Kernel.Glob.path_literal_iff_eq,
  ``Gripsack.Kernel.Glob.path_doublestar_zero,
  ``Gripsack.Kernel.Glob.can_enter_below_sound,
  ``Gripsack.Kernel.Glob.requires_literal_dir_spec,
  ``Gripsack.Kernel.Inputs.select_paths_spec,
  ``Gripsack.Kernel.Inputs.canonicalize_spec,
  ``Gripsack.Kernel.Inputs.diff_atoms_empty_iff_eq,
  ``Gripsack.Kernel.Inputs.schedule_hooks_spec,
  ``Gripsack.Kernel.Inputs.decide_due_spec,
  ``Gripsack.Kernel.View.decide_spec,
  ``Gripsack.Kernel.View.decide_conflict_refuses,
  ``Gripsack.Kernel.View.decide_equal_noop,
  ``Gripsack.Kernel.View.decide_publish_requires_union_root,
  ``Gripsack.Kernel.View.decide_narrow_requires_pointer_synced,
  ``Gripsack.Kernel.Adopt.decide_spec,
  ``Gripsack.Kernel.Adopt.no_drift,
  ``Gripsack.Kernel.Adopt.overwrite_and_copy_in_guard,
  ``Gripsack.Kernel.Adopt.refuses_non_regular,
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
  ``Gripsack.Kernel.Mirror.choose_longest,
  ``Gripsack.Kernel.Mirror.choose_order_free,
  ``Gripsack.Kernel.Mirror.rewrite_identity,
  ``Gripsack.Kernel.Mirror.rewrite_keeps_rest,
  ``Gripsack.Kernel.Mirror.route_keeps_digest,
  ``Gripsack.Kernel.Mirror.bearer_only_under_prefix,
  ``Gripsack.Kernel.Mirror.sent_never_gains,
  ``Gripsack.Kernel.Lock.publish_pin_spec,
  ``Gripsack.Kernel.Lock.plan_keyed_by_spec_covers,
  ``Gripsack.Kernel.Lock.plan_minimal,
  ``Gripsack.Kernel.Lock.plan_complete_monotone,
  ``Gripsack.Kernel.Lock.plan_update_moves_named_specs,
  ``Gripsack.Kernel.Lock.plan_preserves_other_platforms,
  ``Gripsack.Kernel.Lock.settled_iff,
  ``Gripsack.Kernel.Lock.unknown_spec,
  ``Gripsack.Kernel.Version.choose_greatest,
  ``Gripsack.Kernel.Version.admits_iff_le,
  ``Gripsack.Kernel.Version.admits_under_least,
  ``Gripsack.Kernel.Version.admits_least_all,
  ``Gripsack.Kernel.Deploy.decide_writes_only,
  ``Gripsack.Kernel.Deploy.settle_spec,
  ``Gripsack.Kernel.Deploy.same_spec,
  ``Gripsack.Kernel.Deploy.changed_spec,
  ``Gripsack.Kernel.Deploy.whole_overlap_spec,
  ``Gripsack.Kernel.Deploy.whole_overlap_sym,
  ``Gripsack.Kernel.Deploy.decide_idempotent,
  ``Gripsack.Kernel.Deploy.decide_bits_are_identity,
  ``Gripsack.Kernel.Deploy.decide_ignores_other_bits,
  ``Gripsack.Kernel.Deploy.landing_never_widens,
  ``Gripsack.Kernel.Deploy.adoption_base_spec,
  ``Gripsack.Kernel.Deploy.copy_admission_spec,
  ``Gripsack.Kernel.Deploy.copy_base_spec,
  ``Gripsack.Kernel.Converge.switch_action_spec,
  ``Gripsack.Kernel.Deploy.written_is_the_entry,
  ``Gripsack.Kernel.Deploy.carry_keeps_origin,
  ``Gripsack.Kernel.Deploy.origin_immutable_while_managed,
  ``Gripsack.Kernel.Deploy.double_displace_preserves_origin,
  ``Gripsack.Kernel.Deploy.evicted_iff,
  ``Gripsack.Kernel.Deploy.keeps_spec,
  ``Gripsack.Kernel.Deploy.recorded_returns,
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
  ``Gripsack.Kernel.Repair.classify_spec,
  ``Gripsack.Kernel.Repair.repair_never_retires_protected,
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
  ``Gripsack.Kernel.Overlay.overlay_total,
  ``Gripsack.Kernel.Overlay.overlay_order_independent,
  ``Gripsack.Kernel.Overlay.overlay_latest_wins,
  ``Gripsack.Kernel.Overlay.overlay_prefix_free,
  ``Gripsack.Kernel.Overlay.overlay_complete_refusal,
  ``Gripsack.Kernel.Overlay.resolve_overlay_sorted_equiv,
  ``Gripsack.Kernel.Overlay.overlay_monoid_assoc,
  ``Gripsack.Kernel.Overlay.overlay_monoid_id,
  ``Gripsack.Kernel.Overlay.overlay_mask_clears_prior,
  ``Gripsack.Kernel.Overlay.overlay_reput_after_mask,
  ``Gripsack.Kernel.LayerDag.layer_dag_deterministic,
  ``Gripsack.Kernel.LayerDag.layer_dag_topological,
  ``Gripsack.Kernel.LayerDag.layer_dag_unique,
  ``Gripsack.Kernel.LayerDag.layer_dag_depth1_compat,
  ``Gripsack.Kernel.LayerDag.layer_dag_rejects_cycles,
  ``Gripsack.Kernel.EnvAdmit.admits_spec,
  ``Gripsack.Kernel.EnvExpr.env_expr_compose_meaning,
  ``Gripsack.Kernel.EnvExpr.env_expr_assoc,
  ``Gripsack.Kernel.EnvExpr.env_expr_id,
  ``Gripsack.Kernel.EnvExpr.env_expr_unset_clears,
  ``Gripsack.Kernel.EnvExpr.env_expr_prepend_order,
  ``Gripsack.Kernel.Discover.choose_spec,
  ``Gripsack.Kernel.Discover.home_never_picks_project,
  ``Gripsack.Kernel.FsPlan.check_barriers_total,
  ``Gripsack.Kernel.FsPlan.publish_beside_plan_wf,
  ``Gripsack.Kernel.FsPlan.publish_beside_batch_plan_wf,
  ``Gripsack.Kernel.FsPlan.publish_cross_dir_plan_wf,
  ``Gripsack.Kernel.FsPlan.conda_prefix_plan_wf,
  ``Gripsack.Kernel.FsPlan.repair_exchange_plan_wf,
  ``Gripsack.Kernel.FsPlan.sweep_retire_plan_wf,
  ``Gripsack.Kernel.FsPlan.sweep_retire_batch_plan_wf,
  ``Gripsack.Kernel.FsPlan.capture_turn_plan_wf,
  ``Gripsack.Model.FsSemantics.well_formed_never_exposes_partial,
  ``Gripsack.Model.FsSemantics.well_formed_preserves_durable_records,
  ``Gripsack.Model.old_or_new,
  ``Gripsack.Model.recovery_converges,
  ``Gripsack.Model.repeat_changes_nothing,
  ``Gripsack.Model.nothing_lost_with_origin,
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

def auditAxioms : CommandElabM Unit := do
  let env ← getEnv
  let sorted := auditedTheorems env
  if sorted.isEmpty then
    throwError "axiom audit: no theorems under Gripsack"
  for decl in sorted do
    let axioms := (← collectAxioms decl).qsort (fun a b => a.toString < b.toString)
    for ax in axioms do
      unless allowedAxioms.contains ax do
        throwError "axiom audit: {decl} depends on {ax}, which is not a standard Lean axiom"
  for claim in claims do
    unless sorted.contains claim do
      throwError "axiom audit: required claim {claim} is missing or is not a theorem"
  IO.println s!"AXIOM_AUDIT ok: {sorted.size} theorems, {claims.length} required claims, axioms ⊆ {allowedAxioms}"

run_cmd auditAxioms

/-- In-Lean calibration specifications covering every kernel claim in `claims`
(`Tauten.Calibrate`, tauten 2.0). `scripts/check_spec.py` verifies every
`lean` claim theorem is calibrated here. -/
def calibrationSpecs : List ClaimSpec := [
  { fn := `gripsack_kernel.generation.strictly_ascending,
    theorems := [``Gripsack.Kernel.strictly_ascending_spec],
    total := some ``Gripsack.Kernel.strictly_ascending_spec },
  { fn := `gripsack_kernel.block.splice,
    theorems := [``Gripsack.Kernel.Block.splice_ok] },
  { fn := `gripsack_kernel.block.upsert,
    theorems := [
      ``Gripsack.Kernel.Block.upsert_preserves_outside,
      ``Gripsack.Kernel.Block.upsert_idempotent,
      ``Gripsack.Kernel.Block.upsert_round_trip
    ] },
  { fn := `gripsack_kernel.block.remove,
    theorems := [``Gripsack.Kernel.Block.remove_preserves_outside] },
  { fn := `gripsack_kernel.publication.allocate,
    theorems := [``Gripsack.Kernel.Publication.allocate_exceeds_floor],
    total := some ``Gripsack.Kernel.Publication.allocate_exceeds_floor },
  { fn := `gripsack_kernel.publication.floor_action,
    theorems := [``Gripsack.Kernel.Publication.floor_never_lowers],
    total := some ``Gripsack.Kernel.Publication.floor_never_lowers },
  { fn := `gripsack_kernel.glob.matches,
    theorems := [``Gripsack.Kernel.Glob.matches_iff, ``Gripsack.Kernel.Glob.matches_total],
    total := some ``Gripsack.Kernel.Glob.matches_total },
  { fn := `gripsack_kernel.select.classify,
    theorems := [``Gripsack.Kernel.Select.classify_total],
    total := some ``Gripsack.Kernel.Select.classify_total },
  { fn := `gripsack_kernel.select.beats,
    theorems := [
      ``Gripsack.Kernel.Select.beats_spec,
      ``Gripsack.Kernel.Select.beats_asymm,
      ``Gripsack.Kernel.Select.beats_trans
    ],
    total := some ``Gripsack.Kernel.Select.beats_spec },
  { fn := `gripsack_kernel.select.select,
    theorems := [
      ``Gripsack.Kernel.Select.select_none_iff_no_candidate,
      ``Gripsack.Kernel.Select.select_many_nonempty,
      ``Gripsack.Kernel.Select.winner_unique,
      ``Gripsack.Kernel.Select.select_one_iff,
      ``Gripsack.Kernel.Select.select_sound,
      ``Gripsack.Kernel.Select.select_perm,
      ``Gripsack.Kernel.Select.select_named_iff,
      ``Gripsack.Kernel.Select.select_prefers_libc,
      ``Gripsack.Kernel.Select.select_ignores_noncandidate
    ],
    total := some ``Gripsack.Kernel.Select.select_many_nonempty },
  { fn := `gripsack_kernel.tree.strip,
    theorems := [``Gripsack.Kernel.Tree.strip_iff] },
  { fn := `gripsack_kernel.tree.commands,
    theorems := [
      ``Gripsack.Kernel.Tree.commands_executable,
      ``Gripsack.Kernel.Tree.commands_one_tier,
      ``Gripsack.Kernel.Tree.commands_perm
    ],
    total := some ``Gripsack.Kernel.Tree.commands_executable },
  { fn := `gripsack_kernel.mirror.choose,
    theorems := [
      ``Gripsack.Kernel.Mirror.choose_longest,
      ``Gripsack.Kernel.Mirror.choose_order_free
    ] },
  { fn := `gripsack_kernel.mirror.rewrite,
    theorems := [
      ``Gripsack.Kernel.Mirror.rewrite_identity,
      ``Gripsack.Kernel.Mirror.rewrite_keeps_rest
    ] },
  { fn := `gripsack_kernel.mirror.route,
    theorems := [``Gripsack.Kernel.Mirror.route_keeps_digest] },
  { fn := `gripsack_kernel.mirror.bearer,
    theorems := [``Gripsack.Kernel.Mirror.bearer_only_under_prefix] },
  { fn := `gripsack_kernel.mirror.sent,
    theorems := [``Gripsack.Kernel.Mirror.sent_never_gains],
    total := some ``Gripsack.Kernel.Mirror.sent_never_gains },
  { fn := `gripsack_kernel.lock.publish_pin,
    theorems := [``Gripsack.Kernel.Lock.publish_pin_spec],
    total := some ``Gripsack.Kernel.Lock.publish_pin_spec },
  { fn := `gripsack_kernel.lock.plan,
    theorems := [
      ``Gripsack.Kernel.Lock.plan_keyed_by_spec_covers,
      ``Gripsack.Kernel.Lock.plan_minimal,
      ``Gripsack.Kernel.Lock.plan_complete_monotone,
      ``Gripsack.Kernel.Lock.plan_update_moves_named_specs,
      ``Gripsack.Kernel.Lock.plan_preserves_other_platforms
    ] },
  { fn := `gripsack_kernel.lock.settled,
    theorems := [``Gripsack.Kernel.Lock.settled_iff] },
  { fn := `gripsack_kernel.lock.unknown,
    theorems := [``Gripsack.Kernel.Lock.unknown_spec],
    total := some ``Gripsack.Kernel.Lock.unknown_spec },
  { fn := `gripsack_kernel.version.choose,
    theorems := [``Gripsack.Kernel.Version.choose_greatest] },
  { fn := `gripsack_kernel.version.admits,
    theorems := [
      ``Gripsack.Kernel.Version.admits_iff_le,
      ``Gripsack.Kernel.Version.admits_under_least,
      ``Gripsack.Kernel.Version.admits_least_all
    ],
    total := some ``Gripsack.Kernel.Version.admits_iff_le },
  { fn := `gripsack_kernel.deploy.decide,
    theorems := [
      ``Gripsack.Kernel.Deploy.decide_writes_only,
      ``Gripsack.Kernel.Deploy.decide_idempotent,
      ``Gripsack.Kernel.Deploy.decide_bits_are_identity,
      ``Gripsack.Kernel.Deploy.decide_ignores_other_bits,
      ``Gripsack.Kernel.Deploy.recorded_returns
    ],
    total := some ``Gripsack.Kernel.Deploy.decide_writes_only },
  { fn := `gripsack_kernel.deploy.settle,
    theorems := [``Gripsack.Kernel.Deploy.settle_spec],
    total := some ``Gripsack.Kernel.Deploy.settle_spec },
  { fn := `gripsack_kernel.deploy.same,
    theorems := [``Gripsack.Kernel.Deploy.same_spec],
    total := some ``Gripsack.Kernel.Deploy.same_spec },
  { fn := `gripsack_kernel.deploy.changed,
    theorems := [``Gripsack.Kernel.Deploy.changed_spec] },
  { fn := `gripsack_kernel.deploy.whole_overlap,
    theorems := [
      ``Gripsack.Kernel.Deploy.whole_overlap_spec,
      ``Gripsack.Kernel.Deploy.whole_overlap_sym
    ],
    total := some ``Gripsack.Kernel.Deploy.whole_overlap_spec },
  { fn := `gripsack_kernel.deploy.landing,
    theorems := [``Gripsack.Kernel.Deploy.landing_never_widens],
    total := some ``Gripsack.Kernel.Deploy.landing_never_widens },
  { fn := `gripsack_kernel.deploy.adoption_base,
    theorems := [``Gripsack.Kernel.Deploy.adoption_base_spec],
    total := some ``Gripsack.Kernel.Deploy.adoption_base_spec },
  { fn := `gripsack_kernel.deploy.copy_admission,
    theorems := [``Gripsack.Kernel.Deploy.copy_admission_spec],
    total := some ``Gripsack.Kernel.Deploy.copy_admission_spec },
  { fn := `gripsack_kernel.deploy.copy_base,
    theorems := [``Gripsack.Kernel.Deploy.copy_base_spec],
    total := some ``Gripsack.Kernel.Deploy.copy_base_spec },
  { fn := `gripsack_kernel.deploy.switch_action,
    theorems := [``Gripsack.Kernel.Converge.switch_action_spec],
    total := some ``Gripsack.Kernel.Converge.switch_action_spec },
  { fn := `gripsack_kernel.deploy.written,
    theorems := [``Gripsack.Kernel.Deploy.written_is_the_entry],
    total := some ``Gripsack.Kernel.Deploy.written_is_the_entry },
  { fn := `gripsack_kernel.deploy.carry,
    theorems := [
      ``Gripsack.Kernel.Deploy.carry_keeps_origin,
      ``Gripsack.Kernel.Deploy.origin_immutable_while_managed,
      ``Gripsack.Kernel.Deploy.double_displace_preserves_origin
    ],
    total := some ``Gripsack.Kernel.Deploy.carry_keeps_origin },
  { fn := `gripsack_kernel.deploy.evicted,
    theorems := [``Gripsack.Kernel.Deploy.evicted_iff],
    total := some ``Gripsack.Kernel.Deploy.evicted_iff },
  { fn := `gripsack_kernel.deploy.keeps,
    theorems := [``Gripsack.Kernel.Deploy.keeps_spec],
    total := some ``Gripsack.Kernel.Deploy.keeps_spec },
  { fn := `gripsack_kernel.deploy.worklist,
    theorems := [
      ``Gripsack.Kernel.Deploy.worklist_complete,
      ``Gripsack.Kernel.Deploy.worklist_removes_first
    ] },
  { fn := `gripsack_kernel.deploy.area,
    theorems := [``Gripsack.Kernel.Deploy.area_shared_iff_link],
    total := some ``Gripsack.Kernel.Deploy.area_shared_iff_link },
  { fn := `gripsack_kernel.deploy.private,
    theorems := [``Gripsack.Kernel.Deploy.private_spec],
    total := some ``Gripsack.Kernel.Deploy.private_spec },
  { fn := `gripsack_kernel.deploy.identical,
    theorems := [``Gripsack.Kernel.Deploy.identical_spec],
    total := some ``Gripsack.Kernel.Deploy.identical_spec },
  { fn := `gripsack_kernel.deploy.exactly,
    theorems := [``Gripsack.Kernel.Deploy.exactly_spec],
    total := some ``Gripsack.Kernel.Deploy.exactly_spec },
  { fn := `gripsack_kernel.deploy.known,
    theorems := [``Gripsack.Kernel.Deploy.known_spec],
    total := some ``Gripsack.Kernel.Deploy.known_spec },
  { fn := `gripsack_kernel.converge.step,
    theorems := [
      ``Gripsack.Kernel.Converge.step_discards_only_known,
      ``Gripsack.Kernel.Converge.step_records_before_leaving,
      ``Gripsack.Kernel.Converge.step_clears_after_sync,
      ``Gripsack.Kernel.Converge.step_writes_as_decided,
      ``Gripsack.Kernel.Converge.run_halts,
      ``Gripsack.Kernel.Converge.step_visits_each
    ] },
  { fn := `gripsack_kernel.converge.slot,
    theorems := [``Gripsack.Kernel.Converge.slot_spec],
    total := some ``Gripsack.Kernel.Converge.slot_spec },
  { fn := `gripsack_kernel.converge.record,
    theorems := [``Gripsack.Kernel.Converge.record_spec],
    total := some ``Gripsack.Kernel.Converge.record_spec },
  { fn := `gripsack_kernel.cooldown.replace,
    theorems := [``Gripsack.Kernel.Cooldown.replace_spec],
    total := some ``Gripsack.Kernel.Cooldown.replace_spec },
  { fn := `gripsack_kernel.prefix.needs_own_sync,
    theorems := [``Gripsack.Kernel.Prefix.skip_iff, ``Gripsack.Kernel.Prefix.files_spec],
    total := some ``Gripsack.Kernel.Prefix.skip_iff },
  { fn := `gripsack_kernel.prefix.directories,
    theorems := [``Gripsack.Kernel.Prefix.directories_spec] },
  { fn := `gripsack_kernel.prefix.plan,
    theorems := [``Gripsack.Kernel.Prefix.plan_spec],
    total := some ``Gripsack.Kernel.Prefix.plan_spec },
  { fn := `gripsack_kernel.repair.classify,
    theorems := [
      ``Gripsack.Kernel.Repair.classify_spec,
      ``Gripsack.Kernel.Repair.repair_never_retires_protected
    ],
    total := some ``Gripsack.Kernel.Repair.classify_spec },
  { fn := `gripsack_kernel.admission.decide,
    theorems := [``Gripsack.Kernel.Admission.decide_spec],
    total := some ``Gripsack.Kernel.Admission.decide_spec },
  { fn := `gripsack_kernel.script_notice.decide,
    theorems := [``Gripsack.Kernel.ScriptNotice.decide_spec],
    total := some ``Gripsack.Kernel.ScriptNotice.decide_spec },
  { fn := `gripsack_kernel.capture.step,
    theorems := [``Gripsack.Kernel.Capture.step_authority, ``Gripsack.Kernel.Capture.step_spent],
    total := some ``Gripsack.Kernel.Capture.step_authority },
  { fn := `gripsack_kernel.retention.plan,
    theorems := [
      ``Gripsack.Kernel.Retention.plan_deletes_nothing_live,
      ``Gripsack.Kernel.Retention.plan_prunes_only_old,
      ``Gripsack.Kernel.Retention.plan_within_inventory
    ] },
  { fn := `gripsack_kernel.overlay.resolve_overlay,
    theorems := [
      ``Gripsack.Kernel.Overlay.overlay_total,
      ``Gripsack.Kernel.Overlay.overlay_order_independent,
      ``Gripsack.Kernel.Overlay.overlay_latest_wins,
      ``Gripsack.Kernel.Overlay.overlay_prefix_free,
      ``Gripsack.Kernel.Overlay.overlay_complete_refusal
    ],
    total := some ``Gripsack.Kernel.Overlay.overlay_total },
  { fn := `gripsack_kernel.overlay.resolve_overlay_sorted,
    theorems := [``Gripsack.Kernel.Overlay.resolve_overlay_sorted_equiv],
    total := some ``Gripsack.Kernel.Overlay.resolve_overlay_sorted_equiv },
  { fn := `gripsack_kernel.overlay.unmask,
    theorems := [
      ``Gripsack.Kernel.Overlay.overlay_monoid_assoc,
      ``Gripsack.Kernel.Overlay.overlay_monoid_id
    ] },
  { fn := `gripsack_kernel.overlay.resolve_layers,
    theorems := [
      ``Gripsack.Kernel.Overlay.overlay_mask_clears_prior,
      ``Gripsack.Kernel.Overlay.overlay_reput_after_mask
    ] },
  { fn := `gripsack_kernel.layer_dag.linearize,
    theorems := [
      ``Gripsack.Kernel.LayerDag.layer_dag_deterministic,
      ``Gripsack.Kernel.LayerDag.layer_dag_topological,
      ``Gripsack.Kernel.LayerDag.layer_dag_unique,
      ``Gripsack.Kernel.LayerDag.layer_dag_depth1_compat,
      ``Gripsack.Kernel.LayerDag.layer_dag_rejects_cycles
    ],
    total := some ``Gripsack.Kernel.LayerDag.linearize_spec },
  { fn := `gripsack_kernel.env_admit.admits,
    theorems := [``Gripsack.Kernel.EnvAdmit.admits_spec],
    total := some ``Gripsack.Kernel.EnvAdmit.admits_spec },
  { fn := `gripsack_kernel.env_expr.compose,
    theorems := [
      ``Gripsack.Kernel.EnvExpr.env_expr_compose_meaning,
      ``Gripsack.Kernel.EnvExpr.env_expr_id,
      ``Gripsack.Kernel.EnvExpr.env_expr_prepend_order
    ] },
  { fn := `gripsack_kernel.env_expr.compose_env,
    theorems := [
      ``Gripsack.Kernel.EnvExpr.env_expr_assoc,
      ``Gripsack.Kernel.EnvExpr.env_expr_unset_clears
    ] },
  { fn := `gripsack_kernel.discover.choose,
    theorems := [
      ``Gripsack.Kernel.Discover.choose_spec,
      ``Gripsack.Kernel.Discover.home_never_picks_project
    ],
    total := some ``Gripsack.Kernel.Discover.choose_spec },
  { fn := `gripsack_kernel.fs_plan.check_barriers,
    theorems := [``Gripsack.Kernel.FsPlan.check_barriers_total],
    total := some ``Gripsack.Kernel.FsPlan.check_barriers_total },
  { fn := `gripsack_kernel.fs_plan.compile.publish_beside_plan,
    theorems := [``Gripsack.Kernel.FsPlan.publish_beside_plan_wf],
    total := some ``Gripsack.Kernel.FsPlan.publish_beside_plan_wf },
  { fn := `gripsack_kernel.fs_plan.compile.publish_beside_batch_plan,
    theorems := [``Gripsack.Kernel.FsPlan.publish_beside_batch_plan_wf],
    total := some ``Gripsack.Kernel.FsPlan.publish_beside_batch_plan_wf },
  { fn := `gripsack_kernel.fs_plan.compile.publish_cross_dir_plan,
    theorems := [``Gripsack.Kernel.FsPlan.publish_cross_dir_plan_wf],
    total := some ``Gripsack.Kernel.FsPlan.publish_cross_dir_plan_wf },
  { fn := `gripsack_kernel.fs_plan.compile.conda_prefix_plan,
    theorems := [``Gripsack.Kernel.FsPlan.conda_prefix_plan_wf],
    total := some ``Gripsack.Kernel.FsPlan.conda_prefix_plan_wf },
  { fn := `gripsack_kernel.fs_plan.compile.repair_exchange_plan,
    theorems := [``Gripsack.Kernel.FsPlan.repair_exchange_plan_wf],
    total := some ``Gripsack.Kernel.FsPlan.repair_exchange_plan_wf },
  { fn := `gripsack_kernel.fs_plan.compile.sweep_retire_plan,
    theorems := [``Gripsack.Kernel.FsPlan.sweep_retire_plan_wf],
    total := some ``Gripsack.Kernel.FsPlan.sweep_retire_plan_wf },
  { fn := `gripsack_kernel.fs_plan.compile.sweep_retire_batch_plan,
    theorems := [``Gripsack.Kernel.FsPlan.sweep_retire_batch_plan_wf],
    total := some ``Gripsack.Kernel.FsPlan.sweep_retire_batch_plan_wf },
  { fn := `gripsack_kernel.fs_plan.compile.capture_turn_plan,
    theorems := [``Gripsack.Kernel.FsPlan.capture_turn_plan_wf],
    total := some ``Gripsack.Kernel.FsPlan.capture_turn_plan_wf },
  { fn := `gripsack_kernel.glob.path,
    theorems := [
      ``Gripsack.Kernel.Glob.path_iff,
      ``Gripsack.Kernel.Glob.path_literal_iff_eq,
      ``Gripsack.Kernel.Glob.path_doublestar_zero
    ],
    total := some ``Gripsack.Kernel.Glob.path_iff },
  { fn := `gripsack_kernel.glob.can_enter_below,
    theorems := [``Gripsack.Kernel.Glob.can_enter_below_sound],
    total := some ``Gripsack.Kernel.Glob.can_enter_below_sound },
  { fn := `gripsack_kernel.glob.requires_literal_dir,
    theorems := [``Gripsack.Kernel.Glob.requires_literal_dir_spec],
    total := some ``Gripsack.Kernel.Glob.requires_literal_dir_spec },
  { fn := `gripsack_kernel.inputs.select_paths,
    theorems := [``Gripsack.Kernel.Inputs.select_paths_spec],
    total := some ``Gripsack.Kernel.Inputs.select_paths_spec },
  { fn := `gripsack_kernel.inputs.canonicalize,
    theorems := [``Gripsack.Kernel.Inputs.canonicalize_spec],
    total := some ``Gripsack.Kernel.Inputs.canonicalize_spec },
  { fn := `gripsack_kernel.inputs.diff_atoms,
    theorems := [``Gripsack.Kernel.Inputs.diff_atoms_empty_iff_eq],
    total := some ``Gripsack.Kernel.Inputs.diff_atoms_empty_iff_eq },
  { fn := `gripsack_kernel.inputs.schedule_hooks,
    theorems := [``Gripsack.Kernel.Inputs.schedule_hooks_spec],
    total := some ``Gripsack.Kernel.Inputs.schedule_hooks_spec },
  { fn := `gripsack_kernel.inputs.decide_due,
    theorems := [``Gripsack.Kernel.Inputs.decide_due_spec],
    total := some ``Gripsack.Kernel.Inputs.decide_due_spec },
  { fn := `gripsack_kernel.view.decide,
    theorems := [
      ``Gripsack.Kernel.View.decide_spec,
      ``Gripsack.Kernel.View.decide_conflict_refuses,
      ``Gripsack.Kernel.View.decide_equal_noop,
      ``Gripsack.Kernel.View.decide_publish_requires_union_root,
      ``Gripsack.Kernel.View.decide_narrow_requires_pointer_synced
    ],
    total := some ``Gripsack.Kernel.View.decide_spec },
  { fn := `gripsack_kernel.adopt.decide,
    theorems := [
      ``Gripsack.Kernel.Adopt.decide_spec,
      ``Gripsack.Kernel.Adopt.no_drift,
      ``Gripsack.Kernel.Adopt.overwrite_and_copy_in_guard,
      ``Gripsack.Kernel.Adopt.refuses_non_regular
    ],
    total := some ``Gripsack.Kernel.Adopt.decide_spec },
]

/-- Closed-deployment model claims calibrated against the extracted kernel
functions (`Tauten.Machine`, #490). -/
def modelCalibrationSpecs : List ClaimSpec := [
  { fn := `gripsack_kernel.converge.step,
    theorems := [
      ``Gripsack.Model.old_or_new,
      ``Gripsack.Model.recovery_converges,
      ``Gripsack.Model.repeat_changes_nothing,
      ``Gripsack.Model.nothing_lost_with_origin,
      ``Gripsack.Model.all_kept_reported,
      ``Gripsack.Model.atomic_link_switch,
      ``Gripsack.Model.restored_exact,
      ``Gripsack.Model.retained_across_power_loss,
      ``Gripsack.Model.temporaries_recorded
    ] },
  { fn := `gripsack_kernel.deploy.same,
    theorems := [``Gripsack.Model.equal_manifest_no_gen] },
  { fn := `gripsack_kernel.fs_plan.check_barriers,
    theorems := [
      ``Gripsack.Model.FsSemantics.well_formed_never_exposes_partial,
      ``Gripsack.Model.FsSemantics.well_formed_preserves_durable_records
    ] },
]

run_cmd runCalibrationMulti `Extracted [`Kernel, `Model] (calibrationSpecs ++ modelCalibrationSpecs)
