#!/usr/bin/env python3
"""Soundness & single-line mutant calibration runner for GripsackModel.als.

Verifies the Two Non-Negotiable Alloy Soundness Laws live with Alloy 6.2.0:
  1. Base model passes (`HappyPath*` SAT, all 8 `check` assertions UNSAT).
  2. Non-Tautology probe (`no_transitions_and_dag_axioms`): deleting `fact Traces` and
     `fact ValidDagLinearization` makes EVERY `check` assertion flip from UNSAT to SAT.
  3. True Single-Line Perturbation Mutants: dropping or weakening each single guard/mechanism
     flips the exact target `check <Inv>` from UNSAT to SAT.
"""
from __future__ import annotations

import concurrent.futures as cf
import json
import os
import pathlib
import subprocess
import sys
import tempfile

ALLOY = pathlib.Path(os.environ.get("ALLOY_BIN", "/home/tarek/.local/bin/alloy"))
MODEL = pathlib.Path(__file__).resolve().parent / "GripsackModel.als"

ASSERTIONS = [
    "DoubleDisplacePreservesOrigin",
    "WithoutInvariantAcrossSwitches",
    "NothingLost",
    "StrictAndRollbackHonorConsent",
    "SeedNeverOverwritesAppEdit",
    "TreePathNoFileUnderFile",
    "DiamondLayerLinearizedOnce",
    "SpecLockAndCalmLeaseSafety",
]

# (mutant_name, target_assert, exact_old_snippet, replacement_snippet)
MUTANTS: list[tuple[str, str, str, str]] = [
    (
        "m01_single_carried_clobbers_origin",
        "DoubleDisplacePreservesOrigin",
        "          World.origin'[p] = World.origin[p]",
        "          World.origin'[p] = ((isDrifted[p] and takeOver = TrueBool) implies World.live[p] else World.origin[p])",
    ),
    (
        "m02_gen_displaced_overwrites_origin_on_rollback",
        "DoubleDisplacePreservesOrigin",
        "          World.origin'[p] = World.origin[p]",
        "          World.origin'[p] = ((isRollback = TrueBool and some (gOpt.(World.genDisplaced))[p]) implies (gOpt.(World.genDisplaced))[p] else World.origin[p])",
    ),
    (
        "m03_origin_not_restored_on_unmanage",
        "WithoutInvariantAcrossSwitches",
        "    (not isDrifted[p])\n      implies World.origin[p]\n      else World.live[p]",
        "    (not isDrifted[p])\n      implies WasAbsent\n      else World.live[p]",
    ),
    (
        "m04_covered_origin_not_restored",
        "WithoutInvariantAcrossSwitches",
        "        (not isDrifted[a] and some World.coveredOrigin[p])\n          implies World.coveredOrigin[p]\n          else World.live[p]",
        "        WasAbsent",
    ),
    (
        "m05_forget_equal_bytes_921",
        "NothingLost",
        "          World.origin'[p] = p1[p]",
        "          World.origin'[p] = ((p1[p] = toVal[p]) implies WasAbsent else p1[p])",
    ),
    (
        "m06_drop_unrestored_origin_archive",
        "NothingLost",
        "            + ((isDrifted[p] and no (toMode[p] & ExactUndoMode))\n                implies (World.origin[p] & Digest) else none)",
        "            + none",
    ),
    (
        "m07_rollback_allows_takeover",
        "StrictAndRollbackHonorConsent",
        "  isRollback = TrueBool => (\n    takeOver = FalseBool and",
        "  isRollback = TrueBool => (",
    ),
    (
        "m07b_rollback_takeover_in_traces",
        "StrictAndRollbackHonorConsent",
        "    or (some g: Gen |\n      ExecuteSwitch[g, g.genMode, g.genTarget, FalseBool, TrueBool, FalseBool])",
        "    or (some g: Gen, take: Bool |\n      ExecuteSwitch[g, g.genMode, g.genTarget, take, TrueBool, FalseBool] and (take = TrueBool => not (g in World.committedGens & none)))",
    ),
    (
        "m08_drop_consent_drift_clause",
        "StrictAndRollbackHonorConsent",
        "  // (b) Live drift on an already-managed ExactUndoMode destination being updated\n  (some p: Path |\n    some World.mode[p] and World.mode[p] in ExactUndoMode and\n    some toMode[p] and toMode[p] in ExactUndoMode and\n    isDrifted[p] and not liveMatchesTarget[p, toVal])\n  or",
        "",
    ),
    (
        "m09_drop_consent_descendant_clause",
        "StrictAndRollbackHonorConsent",
        "  // (c) Tree collision 1: incoming subtree target at `p` collides with an occupied descendant `q` in `p1`\n  (some p: Path, q: descendants[p] |\n    some toMode[p] and p1[q] != WasAbsent)\n  or",
        "",
    ),
    (
        "m10_drop_consent_ancestor_clause",
        "StrictAndRollbackHonorConsent",
        "  or\n  // (d) Tree collision 2 (`E0518`): incoming target at `q` sits strictly below an ancestor `a`\n  // where Phase 1 restored (or user placed) a regular file `p1[a] != WasAbsent`\n  (some q: Path, a: ancestors[q] |\n    some toMode[q] and no toMode[a] and p1[a] != WasAbsent)",
        "",
    ),
    (
        "m11_seed_overwrites_existing_file",
        "SeedNeverOverwritesAppEdit",
        "        } else {\n          World.live'[p] = p1[p]",
        "        } else {\n          World.live'[p] = toVal[p]",
    ),
    (
        "m12_seed_unconditional_remove_on_unmanage",
        "SeedNeverOverwritesAppEdit",
        "    (p in World.seedCreatedByGrip and World.live[p] = World.seedInitVal[p])\n      implies WasAbsent\n      else World.live[p]",
        "    WasAbsent",
    ),
    (
        "m13_drop_ancestor_file_drift_guard",
        "TreePathNoFileUnderFile",
        "    or\n    (some a: ancestors[p] | no World.mode[a] and World.live[a] != WasAbsent)",
        "",
    ),
    (
        "m14_drop_branch2_clear_blocking_ancestor",
        "TreePathNoFileUnderFile",
        "      // Branch 2: `p` is an unmanaged ancestor above an incoming managed descendant (`E0518` take-over)\n      else (no toMode[p] and some hasManagedDesc) => {\n        no World.origin'[p]\n        no World.coveredOrigin'[p]\n        no World.latestPreManageOrigin'[p]\n        not (p in World.seedCreatedByGrip')\n        no World.seedInitVal'[p]\n        World.live'[p] = WasAbsent\n      }",
        "      // Branch 2 mutated: leaves blocking ancestor file in place!\n      else (no toMode[p] and some hasManagedDesc) => {\n        no World.origin'[p]\n        no World.coveredOrigin'[p]\n        no World.latestPreManageOrigin'[p]\n        not (p in World.seedCreatedByGrip')\n        no World.seedInitVal'[p]\n        World.live'[p] = p1[p]\n      }",
    ),
    (
        "m15_drop_e0506_file_over_dir_guard",
        "TreePathNoFileUnderFile",
        "    all p: Path |\n      (some toMode[p] and toMode[p] in (LinkMode + CopyMode + SeedMode))\n        => (all q: descendants[p] | p1[q] = WasAbsent)",
        "",
    ),
    (
        "m16_drop_dag_topological_order",
        "DiamondLayerLinearizedOnce",
        "    all x: R, p: x.layerExtends | (p -> x) in ord",
        "",
    ),
    (
        "m17_drop_dag_left_first_tiebreak",
        "DiamondLayerLinearizedOnce",
        "    all a: (MultiEnvQuery.leftEnv).*layerExtends, b: R - (MultiEnvQuery.leftEnv).*layerExtends |\n      (a -> b) in ord",
        "",
    ),
    (
        "m18_lock_complete_moves_existing_pin",
        "SpecLockAndCalmLeaseSafety",
        "    (some World.lockPins[plat, s]) => {\n      World.lockPins'[plat, s] = World.lockPins[plat, s]\n    }",
        "    (some World.lockPins[plat, s] and some World.upstream[plat, s]) => {\n      one World.lockPins'[plat, s] and World.lockPins'[plat, s] in World.upstream[plat, s]\n    }",
    ),
    (
        "m19_gc_ignores_pin_lease",
        "SpecLockAndCalmLeaseSafety",
        "  let kept = reachableFromLeases[LeaseKind] |",
        "  let kept = reachableFromLeases[LeaseKind - PinLease] |",
    ),
    (
        "m20_gc_breaks_lock_frame",
        "SpecLockAndCalmLeaseSafety",
        "  World.storeObjects' = World.storeObjects & kept\n  unchangedHome\n  unchangedLockAndLeases",
        "  World.storeObjects' = World.storeObjects & kept\n  unchangedHome\n  World.upstream' = World.upstream\n  World.lastUpdatedSpecs' = World.lastUpdatedSpecs\n  World.extLeases' = World.extLeases",
    ),
]


def replace_once(src: str, old: str, new: str, label: str) -> str:
    cnt = src.count(old)
    if cnt != 1:
        raise RuntimeError(f"[{label}] expected snippet once, found {cnt}:\n{old}")
    return src.replace(old, new, 1)


def run_alloy(als_path: pathlib.Path, out_dir: pathlib.Path, cmd_name: str | None = None) -> dict:
    env = {k: v for k, v in os.environ.items() if k not in ("DISPLAY", "WAYLAND_DISPLAY")}
    args = [str(ALLOY), "exec", "-f", "-s", "minisat", "-o", str(out_dir)]
    if cmd_name is not None:
        args.extend(["-c", cmd_name])
    args.append(str(als_path))
    proc = subprocess.run(args, env=env, capture_output=True, text=True)
    receipt = out_dir / "receipt.json"
    if not receipt.exists():
        raise RuntimeError(
            f"Alloy failed without receipt (rc={proc.returncode}):\nSTDOUT:\n{proc.stdout}\nSTDERR:\n{proc.stderr}"
        )
    data = json.loads(receipt.read_text())
    data["_rc"] = proc.returncode
    data["_stdout"] = proc.stdout
    data["_stderr"] = proc.stderr
    return data


def is_sat(cmd_entry: dict) -> bool:
    return bool(cmd_entry.get("solution"))


def make_no_axioms_probe(src: str) -> str:
    # Delete `fact ValidDagLinearization { ... }` and `fact Traces { ... }`
    start_dag = src.index("fact ValidDagLinearization {")
    end_dag = src.index("// Winning PatchOp", start_dag)
    s = src[:start_dag] + src[end_dag:]
    start_tr = s.index("fact Traces {")
    end_tr = s.index("// ============================================================================\n// 8.", start_tr)
    return s[:start_tr] + s[end_tr:]


def main() -> int:
    src = MODEL.read_text()
    # Fix m07 to turn BOTH the trace arg and the ExecuteSwitch guard into a single clean perturbation
    mutants = [m for m in MUTANTS if m[0] not in ("m07_rollback_allows_takeover", "m07b_rollback_takeover_in_traces")]
    with tempfile.TemporaryDirectory(prefix="alloy-gripsack-cal-") as tmp:
        tmp_path = pathlib.Path(tmp)

        print("=== 1. Base model (GripsackModel.als) ===", flush=True)
        base_out = tmp_path / "base"
        base_data = run_alloy(MODEL, base_out)
        for name, entry in base_data["commands"].items():
            sat = is_sat(entry)
            exp = entry.get("expects")
            verdict = "SAT" if sat else "UNSAT"
            print(f"  {name}: {verdict} (expects={exp})", flush=True)
        if base_data["_rc"] != 0:
            print("FAIL: base model did not match all expects!", file=sys.stderr)
            return 1

        print("\n=== 2. Non-tautology probe (deleting fact Traces + fact ValidDagLinearization) ===", flush=True)
        probe_als = tmp_path / "no_axioms.als"
        probe_als.write_text(make_no_axioms_probe(src))
        for inv in ASSERTIONS:
            out_dir = tmp_path / f"probe_{inv}"
            res = run_alloy(probe_als, out_dir, inv)
            sat = is_sat(res["commands"][inv])
            print(f"  no_axioms :: {inv}: {'SAT (non-tautological)' if sat else 'UNSAT (TAUTOLOGY!)'}", flush=True)
            if not sat:
                print(f"FAIL: {inv} is tautological!", file=sys.stderr)
                return 1

        print("\n=== 3. True single-mechanism perturbation mutants ===", flush=True)
        # Add m07 (rollback allowed takeOver = TrueBool, Fable's X1 finding)
        m07_src = replace_once(
            replace_once(
                src,
                "  isRollback = TrueBool => (\n    takeOver = FalseBool and",
                "  isRollback = TrueBool => (",
                "m07_guard",
            ),
            "    or (some g: Gen |\n      ExecuteSwitch[g, g.genMode, g.genTarget, FalseBool, TrueBool, FalseBool])",
            "    or (some g: Gen, take: Bool |\n      ExecuteSwitch[g, g.genMode, g.genTarget, take, TrueBool, FalseBool])",
            "m07_trace",
        )
        all_runs: list[tuple[str, str, str]] = [
            ("m07_rollback_allows_takeover", "StrictAndRollbackHonorConsent", m07_src)
        ]
        for mname, target, old, new in mutants:
            all_runs.append((mname, target, replace_once(src, old, new, mname)))

        def exec_mutant(item: tuple[str, str, str]) -> tuple[str, str, bool]:
            mname, target, msrc = item
            mals = tmp_path / f"{mname}.als"
            mals.write_text(msrc)
            out_dir = tmp_path / f"out_{mname}"
            res = run_alloy(mals, out_dir, target)
            return mname, target, is_sat(res["commands"][target])

        failed = False
        with cf.ThreadPoolExecutor(max_workers=6) as pool:
            for mname, target, sat in pool.map(exec_mutant, all_runs):
                print(f"  {mname} -> {target}: {'SAT (killed)' if sat else 'UNSAT (SURVIVED!)'}", flush=True)
                if not sat:
                    failed = True
        if failed:
            print("FAIL: one or more mutants survived!", file=sys.stderr)
            return 1

    print("\nPASS: GripsackModel.als verified (base UNSAT, no_axioms all SAT, all 20 mutants killed).", flush=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
