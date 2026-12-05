#!/usr/bin/env python3
"""The Tauten gate is live (gripsack-dev/gripsack#498).

`tests/tauten-planted/` is a workspace with the layers and tiers of this one
and one planted violation of each rule the `test` gate stands on. This runs
the pinned `cargo tauten check --format json` there and fails unless it
reports exactly those findings, each where it was planted, and exits 1. A
Tauten that stopped seeing a rule, or a configuration that stopped reaching
it, fails here instead of passing quietly on the real workspace.

Run by the `test` stage of the Dockerfile, where the pinned binary is.
"""
from __future__ import annotations

import json
import os
import subprocess
import sys
from pathlib import Path

PLANTED = Path(__file__).resolve().parent.parent / "tests" / "tauten-planted"

# (rule, crate, file): what was planted, and nothing else.
EXPECTED = {
    ("TAU-A001", "planted-engine", "engine/src/lib.rs"),
    ("TAU-U001", "planted-engine", "engine/src/lib.rs"),
    ("TAU-M001", "planted-engine", "engine/src/lib.rs"),
    ("TAU-P001", "planted-model", "model/src/lib.rs"),
    ("TAU-T004", "planted-model", "model/Cargo.toml"),
}


def findings(lines: str) -> set[tuple[str, str, str]]:
    """The findings of `--format json`, one object a line; a line that is no
    finding (the summary of what did not run) is skipped."""
    found = set()
    for line in lines.splitlines():
        line = line.strip()
        if not line.startswith("{"):
            continue
        record = json.loads(line)
        if "id" in record:
            found.add((record["id"], record.get("crate", ""), record.get("file", "")))
    return found


def verdict(status: int, found: set[tuple[str, str, str]]) -> list[str]:
    """What is wrong with a run: empty when it is the planted one."""
    problems = []
    if status != 1:
        problems.append(f"cargo tauten check exited {status}, not 1 (findings)")
    for missing in sorted(EXPECTED - found):
        problems.append("not reported: {} in {} ({})".format(*missing))
    for extra in sorted(found - EXPECTED):
        problems.append("not planted: {} in {} ({})".format(*extra))
    return problems


def main() -> int:
    environment = dict(os.environ)
    environment.setdefault("CARGO_TARGET_DIR", str(PLANTED / "target"))
    done = subprocess.run(
        ["cargo", "tauten", "check", "--format", "json"],
        cwd=PLANTED, env=environment, capture_output=True, text=True, check=False,
    )
    problems = verdict(done.returncode, findings(done.stdout))
    if problems:
        sys.stderr.write(done.stderr[-4000:])
        for problem in problems:
            print(f"tauten-planted: {problem}", file=sys.stderr)
        return 1
    print(f"ok: cargo tauten check reports each planted violation ({len(EXPECTED)})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
