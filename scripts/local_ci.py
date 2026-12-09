#!/usr/bin/env python3
"""Local qualification gates: thin wrappers over docker compose services.

`.ci/pilot.json` lists the gates `python3 -m ci_infra qualify` runs, each in a
fresh committed checkout; the same commands work in any developer checkout.
Nothing here publishes.

    test      fmt + clippy -D warnings + cargo test (compose `test`) + script unit tests
              + the closed-issue rule of check_spec.py, on the host (the image is offline)
    e2e       flow tests against the real debug binary (compose `e2e`)
    audit     cargo audit of the core and helper lockfiles (compose `audit`)
    package   release.py prepare: core tarball, Conda helper (pin-checked), installer
    smoke     release.py verify: static binary, embedded SBOM, versions, checksums, helper
              manifest and the installer
    proofs    the committed proof record (proofs/claims.json) is conserved, fresh for this
              commit's kernel, proofs/ and gate inputs, and proves every claim:
              `cargo tauten proofs --check-record`, read-only, seconds. The record is
              written by the real gate (`cargo tauten proofs [--level ship]`) in the
              change that touches the kernel or proofs/; a stale record fails here.
    proofs-full  compose `proofs` (plan/0056 §7): Lean proofs, drift check, axiom audit,
              every mutant, without recording (~40 min)
    model     compose `model` (D-0014): TLC over models/*.tla; every models/mutants/*.cfg is rejected
"""
from __future__ import annotations

import argparse
import hashlib
import re
from pathlib import Path
import shlex
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parent.parent


def compose(service):
    return [["docker", "compose", "run", "--build", "--rm", service]]


def closed_issues() -> int:
    """check_spec.py with the closed issues, which `gh` lists; skipped without it.

    The `test` image runs check_spec.py offline, so no entry of
    docs/spec/pending.txt is checked there against the state of its issue.
    """
    command = ["gh", "issue", "list", "--state", "closed", "--limit", "10000", "--json", "number", "--jq", ".[].number"]
    try:
        listed = subprocess.run(command, cwd=ROOT, capture_output=True, text=True, timeout=120)
    except (OSError, subprocess.TimeoutExpired) as error:
        listed = subprocess.CompletedProcess(command, 1, "", str(error))
    if listed.returncode or not listed.stdout.strip():
        print(f"skipped: the closed-issue rule of check_spec.py needs `gh` and the network ({listed.stderr.strip()[:200]})", flush=True)
        return 0
    with tempfile.NamedTemporaryFile("w", suffix=".txt") as closed:
        closed.write(listed.stdout)
        closed.flush()
        return subprocess.run([sys.executable, "scripts/check_spec.py", "--issues", closed.name], cwd=ROOT).returncode


def tauten_binary(directory: Path) -> Path:
    """The pinned cargo-tauten, copied out of the Dockerfile's `tauten` stage
    (no cargo step in it, so seconds) and hash-checked against TAUTEN_BIN_SHA256."""
    pinned = re.search(r"^ARG TAUTEN_BIN_SHA256=([0-9a-f]{64})$", (ROOT / "Dockerfile").read_text(), re.M)
    if not pinned:
        raise SystemExit("Dockerfile: no TAUTEN_BIN_SHA256")
    image = "gripsack-tauten:local"
    subprocess.run(["docker", "build", "--quiet", "--target", "tauten", "--tag", image, "."], cwd=ROOT, check=True,
                   stdout=subprocess.DEVNULL)
    container = subprocess.run(["docker", "create", image], check=True, capture_output=True, text=True).stdout.strip()
    try:
        binary = directory / "cargo-tauten"
        subprocess.run(["docker", "cp", f"{container}:/usr/local/bin/cargo-tauten", str(binary)], check=True)
    finally:
        subprocess.run(["docker", "rm", container], check=True, capture_output=True)
    if hashlib.sha256(binary.read_bytes()).hexdigest() != pinned.group(1):
        raise SystemExit("cargo-tauten from the test image does not match TAUTEN_BIN_SHA256")
    return binary


def proof_record() -> int:
    """`cargo tauten proofs --check-record`: the committed record answers this commit."""
    with tempfile.TemporaryDirectory() as directory:
        binary = tauten_binary(Path(directory))
        return subprocess.run([str(binary), "tauten", "proofs", "--check-record"], cwd=ROOT).returncode


GATES = {
    "test": compose("test") + [[sys.executable, "-m", "unittest", "discover", "-s", "scripts", "-p", "test_*.py"], closed_issues],
    "e2e": compose("e2e"),
    "audit": compose("audit"),
    "package": [[sys.executable, "scripts/release.py", "prepare"]],
    "smoke": [[sys.executable, "scripts/release.py", "verify"]],
    "proofs": [proof_record],
    "proofs-full": compose("proofs"),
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
