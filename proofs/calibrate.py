#!/usr/bin/env python3
"""Single-session in-Lean proof calibration runner (tauten 0.12.0, #804).

Reads proofs/claims.toml, shards claims by their Lean proof module so each
worker imports only the module(s) it calibrates, runs `lake env lean` in
parallel across workers, and emits standard `TAUTEN-PROOFS` mutant verdict
lines. Extracted definitions using `partial_fixpoint` (which tauten 0.12.0's
`mapReturnBody` does not yet perturb because `Lean.Order.fix` is eta-reduced)
are transparently delegated to `proofs/mutants.py` so no claim is skipped.

    python3 proofs/calibrate.py [--proofs-dir proofs] [--proof-lib Kernel]
                                [--cal-mod Tauten.Calibrate]
                                [--only-mutants A,B] [--self-test]
"""
from __future__ import annotations

import argparse
from concurrent.futures import ThreadPoolExecutor, as_completed
import json
import os
import re
import subprocess
import sys
import tempfile
import time
import tomllib
from pathlib import Path

PROOFS = Path(__file__).resolve().parent
CALIBRATE_MUTANT = re.compile(
    r"^CALIBRATE_MUTANT\s+(?P<name>\S+)\s+(?P<status>killed|survived)\s+\[(?P<broken>[^\]]*)\]",
    re.M,
)
DEF_RE = re.compile(r"^(?:@\[[^\]]*\]\s*)?(?:noncomputable\s+)?(?:divergent\s+)?def\s+(?P<name>\S+)")
THEOREM_RE = re.compile(r"^(?:@\[[^\]]*\]\s*)?theorem\s+(?P<name>[\w.']+)")
NAMESPACE_RE = re.compile(r"^namespace\s+(?P<name>[\w.]+)")
END_NS_RE = re.compile(r"^end\s+(?P<name>[\w.]+)")


def emit(**fields) -> None:
    print("TAUTEN-PROOFS " + json.dumps(fields, sort_keys=True), flush=True)


def lean_name(raw: str) -> str:
    return "`" + raw


def partial_fixpoint_defs(proofs_dir: Path, lean_crate: str = "gripsack_kernel") -> set[str]:
    """Extracted definitions declared with `partial_fixpoint`."""
    found: set[str] = set()
    extracted = proofs_dir / "Extracted"
    if not extracted.is_dir():
        return found
    for path in sorted(extracted.rglob("*.lean")):
        current: str | None = None
        for line in path.read_text().splitlines():
            m = DEF_RE.match(line)
            if m:
                current = f"{lean_crate}.{m.group('name')}"
            elif line.strip() == "partial_fixpoint" and current:
                found.add(current)
                current = None
    return found


def theorem_modules(proofs_dir: Path, proof_lib: str) -> dict[str, str]:
    """Map fully qualified theorem names under `proof_lib/` to their Lean module name."""
    mapping: dict[str, str] = {}
    lib_dir = proofs_dir / proof_lib
    if not lib_dir.is_dir():
        return mapping
    for path in sorted(lib_dir.rglob("*.lean")):
        rel = path.relative_to(proofs_dir).with_suffix("")
        mod = ".".join(rel.parts)
        ns_stack: list[str] = []
        for line in path.read_text().splitlines():
            m_ns = NAMESPACE_RE.match(line)
            if m_ns:
                ns_stack.append(m_ns.group("name"))
                continue
            m_end = END_NS_RE.match(line)
            if m_end and ns_stack:
                ns_stack.pop()
                continue
            m_thm = THEOREM_RE.match(line)
            if m_thm:
                name = m_thm.group("name")
                fq = ".".join(ns_stack + [name]) if ns_stack else name
                mapping[fq] = mod
    return mapping


def generate_driver(
    claims: list[dict],
    imports: list[str],
    proof_lib: str,
    cal_mod: str,
    extracted_lib: str,
) -> str:
    lines = [f"import {mod}" for mod in imports]
    lines += [
        f"import {cal_mod}",
        "open Tauten.Calibrate",
        "",
        "def calSpecs : List ClaimSpec := [",
    ]
    for claim in claims:
        fn = claim["lean"]
        thms = ", ".join(lean_name(t) for t in claim.get("theorems", []))
        tot = f"some {lean_name(claim['total'])}" if "total" in claim else "none"
        muts = ", ".join(json.dumps(m) for m in claim["_mutants"])
        lines.append(
            f"  {{ fn := {lean_name(fn)}, theorems := [{thms}], total := {tot}, mutants := [{muts}] }},"
        )
    lines.append("]")
    lines.append(f"run_cmd runCalibration `{extracted_lib} `{proof_lib} calSpecs")
    return "\n".join(lines) + "\n"


def run_shard(
    proofs_dir: Path,
    shard_label: str,
    claims: list[dict],
    imports: list[str],
    proof_lib: str,
    cal_mod: str,
    extracted_lib: str,
    t0: float,
) -> tuple[int, str]:
    driver_src = generate_driver(claims, imports, proof_lib, cal_mod, extracted_lib)
    with tempfile.NamedTemporaryFile("w", suffix=".lean", dir=proofs_dir, delete=False) as f:
        f.write(driver_src)
        tmp = Path(f.name)
    out_lines: list[str] = []
    try:
        proc = subprocess.Popen(
            ["lake", "env", "lean", str(tmp)],
            cwd=proofs_dir,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
        )
        assert proc.stdout is not None
        for raw_line in proc.stdout:
            out_lines.append(raw_line)
            line = raw_line.rstrip("\n")
            if line.startswith(("CALIBRATE_OK", "CALIBRATE_FAIL", "CALIBRATE_SUMMARY", "error:")):
                print(
                    f"[{time.time() - t0:.1f}s] [{shard_label}] {line}",
                    file=sys.stderr,
                    flush=True,
                )
        returncode = proc.wait()
    finally:
        tmp.unlink(missing_ok=True)
    return returncode, "".join(out_lines)


def run_self_test(proofs_dir: Path, proof_lib: str, cal_mod: str, extracted_lib: str) -> int:
    """Falsification test: verify Tauten.Calibrate rejects vacuous True and unrelated theorems."""
    sample_fn = None
    cfg = tomllib.loads((proofs_dir / "claims.toml").read_text())
    for c in cfg.get("claim", []):
        if "inherit" not in c and c.get("lean"):
            sample_fn = c["lean"]
            break
    if not sample_fn:
        print("self-test: no claim found in claims.toml", file=sys.stderr)
        return 1

    cases = [
        (
            "vacuous-true",
            "Kernel.Admission",
            f"theorem _tauten_vacuous_true : True := trivial\n"
            f"run_cmd runCalibration `{extracted_lib} `{proof_lib} "
            f"[{{ fn := `{sample_fn}, theorems := [`_tauten_vacuous_true], total := none, mutants := [\"m\"] }}]\n",
        ),
        (
            "unrelated-tautology",
            "Kernel.Admission",
            f"theorem _tauten_unrelated (n : Nat) : n = n := rfl\n"
            f"run_cmd runCalibration `{extracted_lib} `{proof_lib} "
            f"[{{ fn := `{sample_fn}, theorems := [`_tauten_unrelated], total := none, mutants := [\"m\"] }}]\n",
        ),
        (
            "single-wp-true",
            "Kernel.Deploy",
            f"open Aeneas Aeneas.Std Result in\n"
            f"theorem _tauten_wp_true (m : gripsack_kernel.deploy.Mode) : "
            f"gripsack_kernel.deploy.area m ⦃ _ => True ⦄ := by cases m <;> simp [gripsack_kernel.deploy.area]\n"
            f"run_cmd runCalibration `{extracted_lib} `{proof_lib} "
            f"[{{ fn := `gripsack_kernel.deploy.area, theorems := [`_tauten_wp_true], total := none, mutants := [\"m\"] }}]\n",
        ),
        (
            "model-only-unanchored",
            "Kernel.Layer",
            f"theorem _tauten_model_only (c : gripsack_kernel.layer.Claim) : "
            f"Gripsack.Kernel.Layer.laterOf c c = c := by simp [Gripsack.Kernel.Layer.laterOf]\n"
            f"run_cmd runCalibration `{extracted_lib} `{proof_lib} "
            f"[{{ fn := `gripsack_kernel.layer.later, theorems := [`_tauten_model_only], total := none, mutants := [\"m\"] }}]\n",
        ),
    ]
    for label, mod, body in cases:
        with tempfile.NamedTemporaryFile("w", suffix=".lean", dir=proofs_dir, delete=False) as f:
            f.write(f"import {mod}\nimport {cal_mod}\nopen Tauten.Calibrate\n{body}")
            tmp = Path(f.name)
        try:
            res = subprocess.run(
                ["lake", "env", "lean", str(tmp)],
                cwd=proofs_dir,
                capture_output=True,
                text=True,
            )
            if res.returncode == 0:
                print(
                    f"FAIL self-test `{label}`: vacuous theorem unexpectedly PASSED!",
                    file=sys.stderr,
                )
                return 1
            print(f"OK self-test `{label}`: rejected as expected", file=sys.stderr)
        finally:
            tmp.unlink(missing_ok=True)
    return 0


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--proofs-dir", type=Path, default=PROOFS)
    ap.add_argument("--proof-lib", default="Kernel")
    ap.add_argument("--cal-mod", default="Tauten.Calibrate")
    ap.add_argument("--extracted-lib", default="Extracted")
    ap.add_argument("--only-mutants", default=None)
    ap.add_argument("--jobs", type=int, default=min(8, os.cpu_count() or 1))
    ap.add_argument("--self-test", action="store_true")
    args = ap.parse_args()

    if args.self_test:
        return run_self_test(args.proofs_dir, args.proof_lib, args.cal_mod, args.extracted_lib)

    cfg = tomllib.loads((args.proofs_dir / "claims.toml").read_text())
    only = None
    if args.only_mutants is not None:
        only = {m.strip() for m in args.only_mutants.split(",") if m.strip()}
        if not only:
            return 0

    pf_defs = partial_fixpoint_defs(args.proofs_dir)
    thm_mods = theorem_modules(args.proofs_dir, args.proof_lib)

    # Shard in-Lean claims by their module set; delegate partial_fixpoint claims
    # to legacy Rust mutant replay until tauten perturbs eta-reduced Lean.Order.fix.
    shards: dict[tuple[str, ...], list[dict]] = {}
    fallback_mutants: list[str] = []
    selected_count = 0

    for claim in cfg.get("claim", []):
        if "inherit" in claim or not claim.get("lean"):
            continue
        mutants = claim.get("mutants", [])
        if only is not None:
            mutants = [m for m in mutants if m in only]
            if not mutants:
                continue
        selected_count += 1
        if claim["lean"] in pf_defs:
            fallback_mutants.extend(mutants)
            continue
        mods = sorted({thm_mods.get(t, args.proof_lib) for t in claim.get("theorems", [])})
        if not mods:
            mods = [args.proof_lib]
        entry = dict(claim)
        entry["_mutants"] = mutants
        shards.setdefault(tuple(mods), []).append(entry)

    if selected_count == 0:
        if only:
            print(f"calibrate: no claims matched --only-mutants={sorted(only)}", file=sys.stderr)
            return 1
        return 0

    t0 = time.time()
    seen_mutants: dict[str, tuple[str, list[str]]] = {}
    failed = False

    if shards:
        # Run largest shards first (Converge/Deploy) so tail latency is minimized.
        ordered = sorted(shards.items(), key=lambda kv: (-len(kv[1]), kv[0]))
        workers = max(1, min(args.jobs, len(ordered)))
        with ThreadPoolExecutor(max_workers=workers) as pool:
            futures = {
                pool.submit(
                    run_shard,
                    args.proofs_dir,
                    ",".join(mods),
                    claims,
                    list(mods),
                    args.proof_lib,
                    args.cal_mod,
                    args.extracted_lib,
                    t0,
                ): mods
                for mods, claims in ordered
            }
            for fut in as_completed(futures):
                mods = futures[fut]
                rc, combined = fut.result()
                if rc != 0:
                    failed = True
                    print(f"calibrate: shard {mods} failed:\n{combined}", file=sys.stderr)
                for m in CALIBRATE_MUTANT.finditer(combined):
                    name = m.group("name")
                    status = m.group("status")
                    broken = [b.strip() for b in m.group("broken").split(",") if b.strip()]
                    if name in seen_mutants:
                        prev_status, prev_broken = seen_mutants[name]
                        merged_status = (
                            "killed"
                            if (prev_status == "killed" and status == "killed")
                            else "survived"
                        )
                        merged_broken = sorted(set(prev_broken) | set(broken))
                        seen_mutants[name] = (merged_status, merged_broken)
                    else:
                        seen_mutants[name] = (status, broken)

    survivors = 0
    for name, (status, broken) in sorted(seen_mutants.items()):
        if status != "killed":
            survivors += 1
        emit(
            mutant=name,
            status=status,
            broken=broken,
            calibration="in-lean",
        )

    if fallback_mutants:
        unique_fb = sorted(set(fallback_mutants))
        print(
            f"[{time.time() - t0:.1f}s] delegating partial_fixpoint mutant(s) to Rust replay: {', '.join(unique_fb)}",
            file=sys.stderr,
            flush=True,
        )
        res = subprocess.run(
            [sys.executable, str(args.proofs_dir / "mutants.py"), *unique_fb],
            cwd=args.proofs_dir.parent,
        )
        if res.returncode != 0:
            failed = True

    if failed or survivors > 0 or (not seen_mutants and not fallback_mutants):
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
