#!/usr/bin/env python3
"""The Tauten 2.0 gate is live (gripsack-dev/gripsack#498, #853).

`tests/tauten-planted/` is a standalone workspace with this repo's ring
boundaries (`tauten.v2.toml`) and one planted violation of each v2.0 rule
the `test` gate stands on (`TAU-E001` direct & transitive, `TAU-M002`,
`TAU-M004`, `TAU-M005`, `TAU-A020`, `TAU-U003`). This verifies that `cargo-tauten check --json`
reports exactly those findings, each where it was planted, and exits 1. A
checker that stopped seeing a rule, or a configuration that stopped reaching
it, fails here instead of passing quietly on the real workspace.

Invoked either directly (spawning `cargo-tauten check --json`) or via
`--from-result JSON STATUS` when the `tauten` Dockerfile stage captured the
result for the `test` stage.
"""
from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
from pathlib import Path

PLANTED = Path(__file__).resolve().parent.parent / "tests" / "tauten-planted"

# (rule, item, file): what was planted, and nothing else.
EXPECTED = {
    ("TAU-A020", "planted_engine::detached", "engine/src/lib.rs"),
    ("TAU-E001", "planted_engine::ambient", "engine/src/lib.rs"),
    ("TAU-E001", "planted_engine::first", "engine/src/lib.rs"),
    ("TAU-E001", "planted_model::ambient", "model/src/lib.rs"),
    ("TAU-M002", "planted_model", "model/src/lib.rs"),
    ("TAU-M004", "planted-engine", ""),
    ("TAU-M005", "planted-engine", ""),
    ("TAU-M005", "planted-model", ""),
    ("TAU-U003", "planted_engine::abi_panic", "engine/src/lib.rs"),
}


def findings(payload: str) -> set[tuple[str, str, str]]:
    """The error diagnostics of `cargo-tauten check --json`."""
    # `cargo check` may print progress lines before the JSON report on stdout
    # if stderr was merged; locate the JSON object cleanly.
    start = payload.find("{")
    if start < 0:
        return set()
    report = json.loads(payload[start:])
    found = set()
    for diag in report.get("diagnostics", []):
        if diag.get("severity") != "error":
            continue
        span = diag.get("span") or {}
        found.add((diag.get("rule", ""), diag.get("item", ""), span.get("file", "")))
    return found


def verdict(status: int, found: set[tuple[str, str, str]]) -> list[str]:
    """What is wrong with a run: empty when it matches the planted defects."""
    problems = []
    if status != 1:
        problems.append(f"cargo-tauten check exited {status}, not 1 (findings)")
    for missing in sorted(EXPECTED - found):
        problems.append("not reported: {} in {} ({})".format(*missing))
    for extra in sorted(found - EXPECTED):
        problems.append("not planted: {} in {} ({})".format(*extra))
    return problems


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--from-result",
        nargs=2,
        metavar=("JSON", "STATUS"),
        help="verify a captured JSON output and exit-status file from the tauten stage",
    )
    args = parser.parse_args(argv)
    if args.from_result:
        json_path, status_path = Path(args.from_result[0]), Path(args.from_result[1])
        status = int(status_path.read_text().strip())
        stdout = json_path.read_text()
        stderr = ""
    else:
        environment = dict(os.environ)
        target_dir = environment.get("CARGO_TARGET_DIR", str(PLANTED / "target" / "tauten-v2"))
        done = subprocess.run(
            ["cargo-tauten", "check", "--json", "--target-dir", target_dir],
            cwd=PLANTED,
            env=environment,
            capture_output=True,
            text=True,
            check=False,
        )
        status, stdout, stderr = done.returncode, done.stdout, done.stderr
    problems = verdict(status, findings(stdout))
    if problems:
        if stderr:
            sys.stderr.write(stderr[-4000:])
        for problem in problems:
            print(f"tauten-planted: {problem}", file=sys.stderr)
        return 1
    print(f"ok: cargo-tauten check reports each planted violation ({len(EXPECTED)})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
