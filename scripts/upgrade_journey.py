#!/usr/bin/env python3
"""Upgrade gate (#417): the previous release writes a store, the candidate reads it.

The previous grip applies e2e/fixtures/upgrade twice (two generations) in a
private home. The candidate then replaces that grip executable in place (as
`grip self-update` does; managed launchers keep naming the same path) and,
without touching the workspace, must: plan no changes, apply as a no-op, run
a launcher, verify the store, roll back to the previous binary's first
generation and collect garbage. Any failure fails the gate; a manual store
edit is never an accepted outcome.
"""
from __future__ import annotations

import argparse
import json
import re
import os
import shutil
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
FIXTURE = ROOT / "e2e/fixtures/upgrade"
TIMEOUT = 900


class GateFailure(RuntimeError):
    pass


def require(condition: bool, detail: str) -> None:
    if not condition:
        raise GateFailure(detail)


class Journey:
    def __init__(self, work: Path, previous: Path, candidate: Path,
                 previous_mirror: Path | None, candidate_mirror: Path | None):
        self.work = work
        self.previous, self.candidate = previous, candidate
        self.mirrors = {"previous": previous_mirror, "candidate": candidate_mirror}
        home = work / "home"
        home.mkdir(mode=0o700)
        (work / "tmp").mkdir(mode=0o700)
        self.home = home
        self.grip = home / ".local/bin/grip"
        self.env = {key: os.environ[key] for key in ("PATH", "LANG", "LC_ALL", "TZ") if key in os.environ}
        self.env.update(HOME=str(home), GRIPSACK_HOME=str(home / ".gs"), TMPDIR=str(work / "tmp"),
                        GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL="/dev/null")
        for key in ("GRIPSACK_DENO",):  # the offline runtime, when the caller provides one
            if key in os.environ:
                self.env[key] = os.environ[key]
        self.repo = work / "workspace"
        self.steps: list[dict] = []
        self.republished: dict = {}
        self.export: Path | None = None

    def install(self, which: str) -> None:
        source = self.previous if which == "previous" else self.candidate
        self.grip.parent.mkdir(parents=True, exist_ok=True)
        staged = self.grip.with_name(".grip.new")
        shutil.copyfile(source, staged)
        staged.chmod(0o755)
        os.replace(staged, self.grip)  # self-update's atomic replacement
        mirror = self.mirrors[which]
        if mirror is not None:
            self.env["GRIPSACK_CONDA_HELPER_MIRROR"] = str(mirror)
        else:
            self.env.pop("GRIPSACK_CONDA_HELPER_MIRROR", None)
        version = self.run(which, [self.grip, "--version"]).strip()
        self.steps.append({"installed": which, "version": version})

    def run(self, phase: str, argv, *, expected: int = 0) -> str:
        argv = list(map(str, argv))
        result = subprocess.run(argv, cwd=self.repo if self.repo.exists() else self.work,
                                env=self.env, capture_output=True, text=True, timeout=TIMEOUT, check=False)
        step = {"phase": phase, "argv": argv[1:] if argv[0] == str(self.grip) else argv,
                "returncode": result.returncode}
        self.steps.append(step)
        print(f"[{phase}] rc={result.returncode} {' '.join(step['argv'])}", flush=True)
        if result.returncode != expected:
            raise GateFailure(f"{phase}: `{' '.join(step['argv'])}` exited {result.returncode}, "
                              f"expected {expected}\n{result.stdout}{result.stderr}")
        return result.stdout

    def previous_run(self, *argv: str) -> str:
        # The legacy approval digest covers the lock and sources, so it is
        # re-approved for exactly the state each command evaluates.
        self.approve_legacy()
        return self.run("previous", [self.grip, *argv])

    def yes(self) -> list[str]:
        """`apply --yes` (0.59+, #409); earlier releases approve through `trust`."""
        help_text = subprocess.run([str(self.grip), "apply", "--help"], env=self.env,
                                   capture_output=True, text=True, timeout=TIMEOUT, check=False).stdout
        return ["--yes"] if "--yes" in help_text else []

    def approve_legacy(self) -> None:
        """Releases before 0.59 gate evaluation on a digest approval (#409);
        approve exactly the bundle and policy that release prints."""
        result = subprocess.run([str(self.grip), "check"], cwd=self.repo, env=self.env,
                                capture_output=True, text=True, timeout=TIMEOUT, check=False)
        match = re.search(r"grip trust add --bundle ([0-9a-f]{64}) --policy ([0-9a-f]{64})", result.stderr)
        if result.returncode != 0 and match:
            self.run("previous", [self.grip, "trust", "add", "--bundle", match[1], "--policy", match[2]])

    def generations(self) -> list[str]:
        text = self.run("inspect", [self.grip, "generations"])
        # `→` marks the active generation; keep it so a flip is a difference.
        return [line.strip() for line in text.splitlines()
                if line.strip().lstrip("→").strip()[:1].isdigit()]

    def deployment_changes(self, previous: int, current: int) -> dict:
        root = self.home / ".gs/generations"

        def load(number: int) -> dict:
            return json.loads((root / str(number) / "manifest.json").read_text()).get("modules", {})

        def packages(module: dict) -> set[str]:
            return {Path(path).name for path in module.get("build_closure", [])
                    if not path.endswith("-semantic-review")}

        old, new = load(previous), load(current)
        changes = {}
        for name in sorted(set(old) | set(new)):
            a, b = old.get(name, {}), new.get(name, {})
            entries_a = {entry.get("to", entry.get("destination")): entry.get("hash") for entry in a.get("entries", [])}
            entries_b = {entry.get("to", entry.get("destination")): entry.get("hash") for entry in b.get("entries", [])}
            changes[name] = {
                "store_objects_added": sorted(packages(b) - packages(a)),
                "store_objects_dropped": sorted(packages(a) - packages(b)),
                "destinations_rewritten": sorted(str(k) for k in set(entries_a) | set(entries_b)
                                                 if entries_a.get(k) != entries_b.get(k)),
            }
        return changes

    def workspace(self) -> None:
        shutil.copytree(FIXTURE, self.repo, ignore=shutil.ignore_patterns("gripsack.ts.in"))
        tool = self.work / "tool.tar.gz"
        with tarfile.open(tool, "w:gz") as archive:
            # The previous release's static binary is a real, self-contained ELF payload.
            info = archive.gettarinfo(str(self.previous), arcname="bin/tool")
            info.mode, info.uid, info.gid, info.uname, info.gname, info.mtime = 0o755, 0, 0, "", "", 0
            with open(self.previous, "rb") as stream:
                archive.addfile(info, stream)
        text = (FIXTURE / "gripsack.ts.in").read_text().replace("@@TOOL_URL@@", tool.as_uri())
        (self.repo / "gripsack.ts").write_text(text)

    def execute(self) -> dict:
        self.workspace()
        self.install("previous")
        self.previous_run("update")
        self.previous_run("apply", *self.yes(), "personal")
        (self.repo / "config/app.toml").write_text("generation = 2\n")
        self.previous_run("apply", *self.yes(), "personal")
        before = self.generations()
        require(len(before) >= 2, f"previous release did not record two generations: {before}")
        if self.export is not None:
            self.export_corpus(self.export)
        launcher = self.home / ".local/bin/rg"
        self.run("previous", [launcher, "--version"])
        lock = (self.repo / "gripsack.lock").read_bytes()

        self.install("candidate")
        # Committed upgrade expectation: the lock captures the SDK's digest
        # (`definitions`), so a new release refreshes exactly that pin with
        # `grip update --refresh`, which resolves nothing (#428).
        self.run("candidate", [self.grip, "update", "--refresh"])
        relocked = json.loads((self.repo / "gripsack.lock").read_text())
        original = json.loads(lock)
        require({k: v for k, v in relocked.items() if k != "definitions"}
                == {k: v for k, v in original.items() if k != "definitions"},
                "refreshing the frontend pin moved package pins")
        lock = (self.repo / "gripsack.lock").read_bytes()
        plan = self.run("candidate", [self.grip, "plan", "--json", "personal"])
        operations = json.loads(plan).get("operations", None)
        require(operations is not None, f"plan --json has no operations field: {plan[:400]}")
        # satisfied/preserved are unchanged; deferred awaits acquisition and is
        # settled by the no-op apply below. Any write/link/remove or authority
        # (fresh, update, take-over, drift) is a change.
        changed = [op for op in operations
                   if op.get("kind") not in ("satisfied", "deferred", "preserved")
                   or op.get("authority") != "none"]
        require(not changed, f"candidate plans changes on the previous release's store: {changed[:5]}")
        # No --yes and no terminal (#421): everything the previous release
        # applied was reviewed, so an upgrade that made any hook, fetch domain
        # or outside destination "new" again refuses here and fails the gate.
        self.run("candidate", [self.grip, "apply", "personal"])
        after = self.generations()
        if after != before:
            # The refreshed frontend pin is a new semantic review, so one
            # generation may be recorded. A release may also republish what its
            # format changed (e.g. managed launcher wrappers in 0.59); that is
            # automatic, so it is recorded here rather than refused.
            require(len(after) == len(before) + 1,
                    f"upgrade apply recorded more than one generation:\n{before}\n→ {after}")
            self.republished = self.deployment_changes(len(before), len(after))
        settled = self.generations()
        self.run("candidate", [self.grip, "apply", *self.yes(), "personal"])
        require(self.generations() == settled, "a second apply under the candidate is not a no-op")
        require((self.repo / "gripsack.lock").read_bytes() == lock, "candidate rewrote the lock")
        self.run("candidate", [launcher, "--version"])
        self.run("candidate", [self.home / ".local/bin/tool", "--version"])
        self.run("candidate", [self.grip, "store-verify"])
        self.repair_previous_producer()
        self.run("candidate", [self.grip, "rollback", "1"])
        app = (self.home / ".config/app/app.toml").read_text()
        require(app == "generation = 1\n", f"rollback to the previous release's generation 1 left {app!r}")
        self.run("candidate", [self.grip, "gc"])
        self.run("candidate", [launcher, "--version"])
        return {"status": "passed", "republished": self.republished, "steps": self.steps}


    def export_corpus(self, destination: Path) -> None:
        """#418: copy the metadata the previous release persisted (never
        payloads) with machine paths replaced by placeholders, for the
        released-bytes corpus test in the `test` gate."""
        state = self.home / ".gs"
        picked: list[tuple[Path, str]] = [(self.repo / "gripsack.lock", "gripsack.lock"),
                                          (self.home / ".local/bin/rg", "launchers/rg")]
        for path in sorted(state.rglob("*")):
            relative = path.relative_to(state)
            parts = relative.parts
            if not path.is_file() or path.is_symlink():
                continue
            if parts[0] == "generations" or parts[0] == "roots" or parts[0] == "journal" \
                    or (parts[0] == "store" and len(parts) == 3 and path.suffix == ".json") \
                    or relative.as_posix() == "reviewed.json":
                picked.append((path, relative.as_posix()))
        if destination.exists():
            shutil.rmtree(destination)
        for source, name in picked:
            target = destination / name
            target.parent.mkdir(parents=True, exist_ok=True)
            text = source.read_text()
            for real, placeholder in ((str(self.repo), "@@REPO@@"), (str(self.home), "@@HOME@@")):
                text = text.replace(real, placeholder)
            target.write_text(text)
        # The real paths let the corpus test rebuild the exact bytes the previous
        # release hashed (receipt digests cover absolute store paths).
        version = self.run("previous", [self.grip, "--version"]).split()[-1]
        (destination / "corpus.json").write_text(json.dumps(
            {"version": version, "home": str(self.home), "repo": str(self.repo)}, indent=2) + "\n")
        print(f"[export] {len(picked)} metadata files -> {destination}", flush=True)

    def repair_previous_producer(self) -> None:
        """#414/#420: corrupt a producer entry the previous release wrote; the
        candidate's `store-verify --repair` removes it and the next ordinary
        apply restores it with no manual step."""
        store = self.home / ".gs/store"
        receipts = [json.loads(path.read_text()) for path in store.glob("*-workspace-package/package.json")]
        [receipt] = [r for r in receipts if "tool" in r.get("commands", {})]
        payload = Path(receipt["producer_payload"])
        victim = payload / receipt["commands"]["tool"]["selector"]
        entry = next(parent for parent in [victim, *victim.parents] if parent.parent == store)
        victim.chmod(0o755)  # published payloads are read-only
        victim.write_bytes(b"#!/bin/sh\nexit 99\n")
        self.run("candidate", [self.grip, "store-verify"], expected=1)
        self.run("candidate", [self.grip, "store-verify", "--repair"], expected=1)
        require(not entry.exists(), f"store-verify --repair left the corrupt entry {entry}")
        self.run("candidate", [self.grip, "apply", "personal"])
        self.run("candidate", [self.grip, "store-verify"])
        self.run("candidate", [self.home / ".local/bin/tool", "--version"])


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--previous", required=True, type=Path, help="previous release's grip executable")
    parser.add_argument("--candidate", required=True, type=Path, help="candidate grip executable")
    parser.add_argument("--previous-mirror", type=Path, help="directory holding the previous release's Conda helper")
    parser.add_argument("--candidate-mirror", type=Path, help="directory holding the candidate's Conda helper")
    parser.add_argument("--work", type=Path, help="scratch directory (default: a new temporary one)")
    parser.add_argument("--report", type=Path)
    parser.add_argument("--export-corpus", type=Path,
                        help="also copy the previous release's persisted metadata here (#418)")
    args = parser.parse_args()
    os.umask(0o077)
    work = Path(tempfile.mkdtemp(prefix="upgrade-journey-", dir=args.work))
    journey = Journey(work, args.previous.resolve(), args.candidate.resolve(),
                      args.previous_mirror, args.candidate_mirror)
    journey.export = args.export_corpus.resolve() if args.export_corpus else None
    try:
        receipt = journey.execute()
    except (GateFailure, subprocess.TimeoutExpired) as error:
        receipt = {"status": "failed", "error": str(error), "steps": journey.steps}
        print(f"upgrade gate failed: {error}", file=sys.stderr)
    if args.report:
        args.report.write_text(json.dumps(receipt, indent=2) + "\n")
    return 0 if receipt["status"] == "passed" else 1


if __name__ == "__main__":
    raise SystemExit(main())
