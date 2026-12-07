"""Pipe visibility and phase attribution with a real, blocked second tool."""
import os
import re
import select
import subprocess
import threading
import time

import pytest
from conftest import GRIP
from github import API, WEB, Github, Release
from homes import Dots


# claim: CLI-9
@pytest.mark.parametrize("command", ["lock", "apply"])
@pytest.mark.parametrize("verbose", [False, True], ids=["plain", "verbose"])
def test_progress_precedes_completion(sandbox, command, verbose):
    github = Github(sandbox / "github")
    release = threading.Event()
    waiting = threading.Event()
    try:
        dots = Dots(sandbox, '[tools]\nalpha = "github:acme/alpha"\nbeta = "github:acme/beta"\n')
        for name in ("alpha", "beta"):
            github.publish(Release(f"acme/{name}", name, "1.0.0"))
        # For apply, use a settled lock but a clean store. The per-tool
        # lines cannot then be an incidental effect of completing the lock.
        if command == "apply":
            locked = github.run("lock", cwd=dots.root)
            assert locked.returncode == 0, locked.stderr
        environment = github.environment({"GRIPSACK_HOME": str(sandbox / "clean-state")})
        args = [str(GRIP)] + (["--verbose"] if verbose else []) + [command]
        host_to_hold = API if command == "lock" else WEB
        answer = github.answer

        def gated(host, path, accept):
            if host == host_to_hold and "/acme/beta/" in path:
                waiting.set()
                assert release.wait(15), "test did not release the second tool"
            return answer(host, path, accept)

        github.answer = gated
        with subprocess.Popen(args, cwd=dots.root, env=environment,
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE) as proc:
            try:
                assert waiting.wait(10), "grip did not reach the second request"
                assert proc.poll() is None
                # The second request is parked, not merely slow. Its first
                # peer's completion must already be readable from a pipe.
                word = "Locked" if command == "lock" else "Ready"
                early = ""
                deadline = time.monotonic() + 2
                while f"{word} alpha" not in early:
                    readable, _, _ = select.select([proc.stderr], [], [], max(0, deadline - time.monotonic()))
                    assert readable, f"no live per-tool progress: {early!r}"
                    chunk = os.read(proc.stderr.fileno(), 65536)
                    assert chunk, early
                    early += chunk.decode()
                assert f"{word} beta" not in early, early
                if verbose:
                    time.sleep(.050)  # lower bound on exactly one measured phase
            finally:
                release.set()
            stdout, rest = proc.communicate(timeout=10)
            output = early + rest.decode()
        assert (proc.returncode, stdout) == (0, b""), output
        assert "\x1b" not in output and "\r" not in output
        for name in ("alpha", "beta"):
            assert output.count(f"{word} {name}") == 1, output
        if verbose:
            timings = {(name, phase): float(ms) for name, phase, ms in
                       re.findall(r"Timing (\S+): (\w+) (\d+\.\d+) ms", output)}
            blocked = "lookup" if command == "lock" else "download"
            assert timings["beta", blocked] >= 50, timings
            for name in ("alpha", "beta"):
                assert (name, "download") in timings and (name, "unpack") in timings
            if command == "apply":
                assert ("default", "link") in timings and ("home", "deploy") in timings
                again = github.run("--verbose", "--locked", "apply", cwd=dots.root, env=environment)
                assert again.returncode == 0, again.stderr
                assert not re.search(r": (download|unpack|link) ", again.stderr), again.stderr
            else:
                lock = dots.root / "gripsack.lock"
                original = lock.read_bytes()
                lock.unlink()
                plain = github.run("lock", cwd=dots.root, env=environment)
                assert plain.returncode == 0, plain.stderr
                assert lock.read_bytes() == original
        else:
            assert "Timing " not in output
    finally:
        release.set()
        github.stop()


def test_failed_lock_does_not_publish_progress(sandbox):
    dots = Dots(sandbox, '[tools]\nalpha = { path = "tree", bin = ["hello"] }\nbeta = "path:missing"\n')
    dots.write("tree/hello", "#!/bin/sh\nexit 0\n", 0o755)
    result = subprocess.run([str(GRIP), "lock", "--verbose"], cwd=dots.root,
                            capture_output=True, text=True, check=False)
    assert result.returncode == 2, result.stderr
    assert "Locked alpha" in result.stderr and "Timing alpha: inspect" in result.stderr
    assert "Locked beta" not in result.stderr and "error[" in result.stderr
    assert not (dots.root / "gripsack.lock").exists()



# claim: CLI-9
def test_verbose_apply_times_prune_and_each_hook(sandbox):
    # The porter's first apply spent most of its time after `deploy`: hooks.
    dots = Dots(sandbox, '[tools]\n\n[hooks]\nfast = "hooks/fast.sh"\nslow = "hooks/slow.sh"\n')
    dots.write("hooks/fast.sh", "#!/bin/sh\nexit 0\n", 0o755)
    dots.write("hooks/slow.sh", "#!/bin/sh\nsleep 0.1\n", 0o755)
    result = subprocess.run([str(GRIP), "--verbose", "apply"], cwd=dots.root,
                            capture_output=True, text=True, check=False)
    assert result.returncode == 0, result.stderr
    timings = {(name, phase): float(ms) for name, phase, ms in
               re.findall(r"Timing (\S+): (\w+) (\d+\.\d+) ms", result.stderr)}
    assert ("home", "deploy") in timings and ("home", "prune") in timings, timings
    assert ("fast", "hook") in timings and timings["slow", "hook"] >= 100, timings
    # Nothing is due the second time: no hook is timed.
    again = subprocess.run([str(GRIP), "--verbose", "apply"], cwd=dots.root,
                           capture_output=True, text=True, check=False)
    assert again.returncode == 0, again.stderr
    assert ": hook " not in again.stderr, again.stderr
    plain = subprocess.run([str(GRIP), "apply"], cwd=dots.root, capture_output=True, text=True, check=False)
    assert "Timing " not in plain.stderr


# claim: CLI-9
def test_verbose_apply_breaks_deploy_down_by_kind(sandbox):
    # #659: a porter's first apply spent 259 s of 325 s in `deploy` with no
    # way to tell links from copies, blocks or the final syncs.
    dots = Dots(sandbox, '[tools]\n\n[files]\n"~/.config/c" = { copy = "copies" }\n"~/.profile" = "block"\n')
    for i in range(3):
        dots.write(f"home/.config/a/f{i}", f"a{i}\n")
    for i in range(2):
        dots.write(f"copies/f{i}", f"c{i}\n")
    dots.write("home/.profile", "export X=1\n")
    (sandbox / ".profile").write_text("# mine\n")
    result = subprocess.run([str(GRIP), "--verbose", "apply"], cwd=dots.root,
                            capture_output=True, text=True, check=False)
    assert result.returncode == 0, result.stderr
    found = re.findall(r"Timing home: deploy (\w+) (\d+\.\d+) ms(?: for (\d+))?\n", result.stderr)
    counts = {phase: int(count) if count else None for phase, _, count in found}
    assert counts["link"] == 3 and counts["copy"] == 2 and counts["block"] == 1, counts
    assert counts["observe"] == 6 and counts["admit"] == 6, counts
    assert {"generation", "commit", "sync"} <= counts.keys(), counts
    # The parts never exceed the whole they were measured inside.
    whole = float(re.search(r"Timing home: deploy (\d+\.\d+) ms\n", result.stderr).group(1))
    assert sum(float(ms) for _, ms, _ in found) <= whole, result.stderr
    plain = subprocess.run([str(GRIP), "apply"], cwd=dots.root, capture_output=True, text=True, check=False)
    assert "Timing " not in plain.stderr
