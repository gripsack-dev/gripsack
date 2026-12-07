"""Benchmark release lookups and store fill against the e2e loopback HTTPS proxy.

Run with GRIPSACK_BIN and GRIPSACK_E2E_CONDA_HELPER pointing at release binaries.
The working directory argument holds timings, stderr and lockfiles for comparison.
"""
import argparse
from collections import Counter
import gzip
import hashlib
import io
import json
import os
from pathlib import Path
import random
import re
import sys
import tarfile
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "e2e"))
from conda import Channel, HELPER, Package
from github import CONDA, Github, Release, Site


def release(index):
    name = f"cli{index:02}"
    item = Release(f"fixture/{name}", name, "1.0.0")
    size = (1, 2, 4, 8)[index % 4] * 1024 * 1024
    data = random.Random(index).randbytes(size)
    buffer = io.BytesIO()
    with gzip.GzipFile(fileobj=buffer, mode="wb", compresslevel=1, mtime=0) as packed:
        with tarfile.open(fileobj=packed, mode="w") as tar:
            for path, content, mode in [(name, item.program, 0o755), ("data", data, 0o644)]:
                info = tarfile.TarInfo(f"{name}-1.0.0/{path}")
                info.size, info.mode = len(content), mode
                tar.addfile(info, io.BytesIO(content))
    item.archive = buffer.getvalue()
    item.sha256 = hashlib.sha256(item.archive).hexdigest()
    return item


def run(github, root, output, label, manifest, lock):
    repo = root / "repo"
    repo.mkdir(parents=True)
    (repo / "gripsack.toml").write_text(manifest)
    if lock is not None:
        (repo / "gripsack.lock").write_bytes(lock)
    args = ["--locked", "apply"] if lock is not None else ["lock"]
    env = {"HOME": str(root), "GRIPSACK_HOME": str(root / "state"),
           "XDG_CACHE_HOME": str(root / "cache"), "XDG_CONFIG_HOME": str(root / "config"),
           "GRIPSACK_CONDA_HELPER": HELPER, "GH_TOKEN": "fixture-local",
           "RATTLER_CACHE_DIR": str(root / "rattler")}
    if lock is not None:
        initialized = github.run("init", "--home", cwd=repo, env=env)
        if initialized.returncode:
            raise RuntimeError(initialized.stderr)
    start_requests = len(github.requests)
    start = time.monotonic()
    result = github.run("--verbose", *args, cwd=repo, env=env, timeout=600)
    wall = time.monotonic() - start
    (output / f"{label}.stderr").write_text(result.stderr)
    if result.returncode:
        raise RuntimeError(result.stderr[-1500:])
    times = Counter()
    for subject, phase, ms in re.findall(r"Timing ([^:\n]+): ([^\s]+) ([\d.]+) ms", result.stderr):
        if subject == "condaprobe" and phase == "lookup":
            phase = "conda-solve"
        times[phase] += float(ms) / 1000
    hosts = Counter(r[0] for r in github.requests[start_requests:])
    locked = (repo / "gripsack.lock").read_bytes()
    (output / f"{label}.lock").write_bytes(locked)
    print(json.dumps(dict(label=label, wall=wall, phases=times, requests=hosts,
                          lock_sha256=hashlib.sha256(locked).hexdigest())), flush=True)
    return locked


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--count", type=int, default=52)
    parser.add_argument("--runs", type=int, default=3)
    parser.add_argument("--delay-ms", type=int, default=50)
    args = parser.parse_args()
    if min(args.count, args.runs) < 1 or args.delay_ms < 0:
        parser.error("count and runs must be positive and delay must be nonnegative")
    args.output.mkdir(parents=True, exist_ok=False)
    # Per-request response latency applied to every routed request, including Conda.
    with tempfile.TemporaryDirectory() as temporary:
        root = Path(temporary)
        github = Github(root / "forge")
        original = github.upstream

        def delayed(host, path):
            time.sleep(args.delay_ms / 1000)
            return original(host, path)

        github.upstream = delayed
        try:
            lines = ["[tools]"]
            total = 0
            for i in range(args.count):
                item = github.publish(release(i))
                total += len(item.archive)
                lines.append(f'{item.name} = "github:{item.repo}"')
            channel = Channel(Site(github, CONDA), [Package("condaprobe", "1.0",
                {"bin/condaprobe": (b"#!/bin/sh\nexit 0\n", 0o755)})])
            lines.append(f'condaprobe = {{ conda = "condaprobe", channels = ["{channel.url}"] }}')
            manifest = "\n".join(lines) + "\n"
            print(json.dumps(dict(github_tools=args.count, compressed_bytes=total, delay_ms=args.delay_ms)), flush=True)
            reference = None
            for i in range(args.runs):
                for phase in ["lock", "apply"]:
                    label = f"{phase}-{i+1}"
                    with tempfile.TemporaryDirectory(dir=root) as home:
                        try:
                            measured = run(github, Path(home), args.output, label, manifest,
                                           reference if phase == "apply" else None)
                            if reference is None:
                                reference = measured
                            if measured != reference:
                                raise ValueError(f"lock diverged: {label}")
                        finally:
                            for parent, _, _ in os.walk(home):
                                os.chmod(parent, 0o700)
        finally:
            github.stop()


if __name__ == "__main__":
    main()
