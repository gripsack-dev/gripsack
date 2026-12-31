#!/usr/bin/env python3
"""Local qualification gates: thin wrappers over docker compose services.

`.ci/pilot.json` lists the gates `python3 -m ci_infra qualify` runs, each in a
fresh committed checkout; the same commands work in any developer checkout.
Nothing here publishes.

    test      fmt + clippy -D warnings + cargo test + tauten 2.0 MIR check (compose `test`)
              + script unit tests + the closed-issue rule of check_spec.py on the host
    e2e       flow tests against the real debug binary (compose `e2e`)
    audit     cargo audit of the core and helper lockfiles (compose `audit`)
    package   release.py prepare: core tarball, Conda helper (pin-checked), installer
    smoke     release.py verify: static binary, embedded SBOM, versions, checksums, helper
              manifest and the installer
    proofs    compose `proofs` (`ghcr.io/tauten-dev/tauten-lean:v2.11.0`): Charon/Aeneas
              extraction drift check, Lean 4 build, axiom audit, and single-session
              in-Lean `Tauten.Calibrate` via `cargo-tauten proofs` (#853)
    model     compose `model` (D-0014): TLC over models/*.tla; every models/mutants/*.cfg is rejected
"""
from __future__ import annotations

import argparse
from pathlib import Path
import shlex
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parent.parent


def compose(service: str, *, profile: str | None = None):
    command = ["docker", "compose"]
    if profile:
        command.extend(["--profile", profile])
    command.extend(["run", "--build", "--rm", service])
    return [command]


def closed_issues() -> int:
    """check_spec.py with the closed issues, which `gh` lists; skipped without it.

    The `test` image runs check_spec.py offline, so no entry of
    docs/spec/pending.txt is checked there against the state of its issue.
    """
    command = [
        "gh", "issue", "list", "--state", "closed", "--limit", "10000",
        "--json", "number", "--jq", ".[].number",
    ]
    try:
        listed = subprocess.run(command, cwd=ROOT, capture_output=True, text=True, timeout=120)
    except (OSError, subprocess.TimeoutExpired) as error:
        listed = subprocess.CompletedProcess(command, 1, "", str(error))
    if listed.returncode or not listed.stdout.strip():
        print(
            f"skipped: the closed-issue rule of check_spec.py needs `gh` and the network "
            f"({listed.stderr.strip()[:200]})",
            flush=True,
        )
        return 0
    with tempfile.NamedTemporaryFile("w", suffix=".txt") as closed:
        closed.write(listed.stdout)
        closed.flush()
        return subprocess.run(
            [sys.executable, "scripts/check_spec.py", "--issues", closed.name], cwd=ROOT
        ).returncode


GATES = {
    "test": compose("test") + [
        [sys.executable, "-m", "unittest", "discover", "-s", "scripts", "-p", "test_*.py"],
        closed_issues,
    ],
    "e2e": compose("e2e"),
    "audit": compose("audit"),
    "package": [[sys.executable, "scripts/release.py", "prepare"]],
    "smoke": [[sys.executable, "scripts/release.py", "verify"]],
    "proofs": compose("proofs", profile="proofs"),
    "model": compose("model"),
}


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("gate", choices=GATES)
    for command in GATES[parser.parse_args().gate]:
        if callable(command):
            print(f"+ {command.__name__}", flush=True)
            if command():
                return 1
            continue
        print("+ " + shlex.join(command), flush=True)
        if subprocess.run(command, cwd=ROOT).returncode:
            return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
