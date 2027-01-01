#!/usr/bin/env python3
"""Check GripsackModel.als, and that its checks depend on the model.

1. Every command of the model gives what its `expect` says: each law has no counterexample and
   each attack has a run in which it is attempted.
2. The alloy-referee of Tauten deletes each clause of the model in turn and looks for the smallest
   set of clauses each law follows from. It fails on a clause no law needs, unless
   referee-allow.json says why it stays, and on a law that holds without the model or only
   repeats a clause of it. It makes its own mutants: none are written here.

Needs the referee ($ALLOY_REFEREE, else tools/alloy-referee/referee.py of a tauten checkout
beside this one) and the Alloy 6.2 command line: $ALLOY, else `alloy-capped` beside the referee,
which starts the `alloy` on PATH under a memory limit, else that `alloy` itself.
The first step takes minutes and the second hours; its results are cached under --out.
"""
from __future__ import annotations

import argparse
import json
import os
import pathlib
import shutil
import subprocess
import sys

HERE = pathlib.Path(__file__).resolve().parent
ROOT = HERE.parents[1]
MODEL = HERE / "GripsackModel.als"
ALLOW = HERE / "referee-allow.json"
REFEREE = ROOT.parent / "tauten" / "tools" / "alloy-referee" / "referee.py"


def check_commands(alloy: str, solver: list[str], out: pathlib.Path) -> list[str]:
    """Run every command of the model; what does not give what it expects."""
    env = {k: v for k, v in os.environ.items() if k not in ("DISPLAY", "WAYLAND_DISPLAY")}
    receipt = out / "receipt.json"
    receipt.unlink(missing_ok=True)
    run = subprocess.run(
        [alloy, "exec", "-f", *(["-s", *solver[1:]] if solver else []), "-o", str(out), str(MODEL)],
        env=env, capture_output=True, text=True,
    )
    if not receipt.exists():
        return [f"alloy gave no result (exit {run.returncode}):\n{run.stdout}{run.stderr}"]
    commands = json.loads(receipt.read_text())["commands"]
    wrong = []
    for name, command in commands.items():
        found = 1 if command.get("solution") else 0
        # Alloy leaves `expect 0` out of the receipt. A command without `expect` counts as one.
        expected = command.get("expects", 0)
        print(f"  {command['type']} {name}: {'SAT' if found else 'UNSAT'}", flush=True)
        if found != expected:
            wrong.append(f"{name}: expected {expected}, found {found}")
    if not commands:
        wrong.append("the model has no command")
    if run.returncode and not wrong:
        wrong.append(f"alloy exited with {run.returncode}:\n{run.stderr}")
    return wrong


def main() -> int:
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument("--out", type=pathlib.Path, default=ROOT / "target" / "alloy",
                        help="where results go (default: target/alloy)")
    parser.add_argument("--jobs", type=int, default=2, help="Alloy processes of the referee")
    parser.add_argument("--timeout", type=int, default=900, help="seconds for one command")
    parser.add_argument("--solver", help="SAT solver, as `alloy solvers` lists them. lingeling.parallel takes a "
                        "fraction of the default's time, and leaves its files in the system's "
                        "temporary directory")
    parser.add_argument("--commands-only", action="store_true", help="only the first step")
    args = parser.parse_args()

    referee = pathlib.Path(os.environ.get("ALLOY_REFEREE") or REFEREE)
    capped = shutil.which(referee.with_name("alloy-capped"))
    alloy = os.environ.get("ALLOY") or capped or shutil.which("alloy")
    if not alloy:
        parser.error("no Alloy: set $ALLOY or put `alloy` on PATH")
    solver = ["--solver", args.solver] if args.solver else []
    if not args.commands_only and not referee.is_file():
        parser.error(f"no referee at {referee}: set $ALLOY_REFEREE")

    out = args.out.resolve()
    (out / "base").mkdir(parents=True, exist_ok=True)
    print("The commands of the model", flush=True)
    wrong = check_commands(alloy, solver, out / "base")
    if wrong:
        print("FAIL\n" + "\n".join(wrong), file=sys.stderr)
        return 1
    if args.commands_only:
        return 0

    print("The referee", flush=True)
    status = subprocess.run([
        sys.executable, str(referee), str(MODEL), "--out", str(out / "referee"),
        "--alloy", alloy, "--jobs", str(args.jobs), "--timeout", str(args.timeout),
        "--allow", str(ALLOW), *solver,
    ]).returncode
    if status:
        print(f"FAIL: the referee exited with {status} (1: findings, 2: error, 3: inconclusive)",
              file=sys.stderr)
        return 1
    print("PASS")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
