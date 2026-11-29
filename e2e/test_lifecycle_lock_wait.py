"""#422: a grip that waits for the lifecycle lock says so, and names the holder.

Another process holds `locks/apply.flock` (as an `apply`, `update` or `gc`
would). The waiting command prints one stderr line, then completes normally
once the lock is released. `store-verify` also names its phases on stderr and
ends stdout with a summary line.
"""
import fcntl
import os
import select
import subprocess
import time
from contextlib import contextmanager

import pytest

from conftest import GRIP, confirm_fixture, grip


@contextmanager
def held_lock(sandbox, record=None):
    locks = sandbox / ".local/share/gripsack/locks"
    locks.mkdir(parents=True, exist_ok=True)
    with open(locks / "apply.flock", "a+") as handle:
        fcntl.flock(handle, fcntl.LOCK_EX)
        if record is not None:
            handle.truncate(0)
            handle.write(record)
            handle.flush()
        try:
            yield handle
        finally:
            fcntl.flock(handle, fcntl.LOCK_UN)


def wait_for_stderr(process, needle, timeout=60):
    """Read stderr lines until one contains `needle`; return what was read."""
    seen = b""
    deadline = time.monotonic() + timeout
    while needle.encode() not in seen:
        remaining = deadline - time.monotonic()
        assert remaining > 0, f"no {needle!r} on stderr; saw {seen!r}"
        assert process.poll() is None, f"exited early ({process.returncode}); saw {seen!r}"
        ready, _, _ = select.select([process.stderr], [], [], min(remaining, 0.25))
        if ready:
            seen += os.read(process.stderr.fileno(), 4096)
    return seen


def environment_repo(sandbox):
    repo = sandbox / "ws"
    repo.mkdir()
    (repo / "gripsack.ts").write_text('''import { defineWorkspace, workspace, environment } from "@gripsack/core";
export default defineWorkspace(() => workspace({outputs:[
  environment("dev",{packages:[],target:{os:"linux",arch:"x86_64"}}),
]}));
''')
    return repo


@pytest.mark.parametrize("command", ["store-verify", "run"])
def test_waiting_for_the_lifecycle_lock_is_announced_with_its_holder(sandbox, command):
    repo = environment_repo(sandbox)
    arguments = [str(GRIP.resolve()), "store-verify"] if command == "store-verify" else \
        confirm_fixture([str(GRIP.resolve()), "run", "--env", "dev", "--", "echo", "ran"], cwd=repo)
    with held_lock(sandbox, record=f"pid {os.getpid()}: grip apply\n"):
        process = subprocess.Popen(arguments, cwd=repo, stdout=subprocess.PIPE,
                                   stderr=subprocess.PIPE)
        try:
            seen = wait_for_stderr(process, "waiting for the gripsack lock")
            seen += wait_for_stderr(process, "…") if b"\n" not in seen else b""
            assert f"(held by pid {os.getpid()}: grip apply)".encode() in seen, seen
            time.sleep(0.3)
            assert process.poll() is None, "must block while the lock is held"
        except BaseException:
            process.kill()
            process.communicate(timeout=10)
            raise
    stdout, stderr = process.communicate(timeout=120)
    assert process.returncode == 0, (seen + stderr).decode()
    if command == "store-verify":
        assert stdout.decode().startswith("store: ok"), stdout
    else:
        assert stdout == b"ran\n"
    # The finished command left its own advisory holder record behind.
    record = (sandbox / ".local/share/gripsack/locks/apply.flock").read_text()
    assert record.startswith("pid ") and f": grip {command}" in record, record


def test_a_stale_holder_record_is_not_named(sandbox):
    """A record whose pid is gone says nothing about who holds the lock."""
    dead = subprocess.Popen(["true"])
    dead.wait()
    with held_lock(sandbox, record=f"pid {dead.pid}: grip update\n"):
        process = subprocess.Popen([str(GRIP.resolve()), "store-verify"], cwd=sandbox,
                                   stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        try:
            seen = wait_for_stderr(process, "waiting for the gripsack lock")
        except BaseException:
            process.kill()
            process.communicate(timeout=10)
            raise
    process.communicate(timeout=120)
    assert b"another grip holds it" in seen and b"grip update" not in seen, seen


def test_store_verify_names_phases_on_stderr_and_summarizes_on_stdout(sandbox):
    repo = sandbox / "myenv"
    (repo / "configs").mkdir(parents=True)
    (repo / "configs/a.txt").write_text("a\n")
    (repo / "gripsack.ts").write_text('''import { defineWorkspace, workspace, profile, file, repoFile, identity, symlinkTo } from "@gripsack/core";
export default defineWorkspace(() => workspace({outputs:[
  profile("demo",{files:[file({source:repoFile("configs/a.txt"),content:identity(),destination:symlinkTo("~/.config/a.txt")})]}),
]}));
''')
    applied = grip("apply", cwd=repo)
    assert applied.returncode == 0, applied.stdout + applied.stderr
    clean = grip("store-verify", cwd=sandbox)
    assert clean.returncode == 0, clean.stdout + clean.stderr
    assert "verifying 1 generation…" in clean.stderr
    assert "native store root" in clean.stderr
    assert clean.stdout.startswith("store: ok (") and "verified)" in clean.stdout
    assert "\r" not in clean.stderr
    payload = (sandbox / ".config/a.txt").resolve()
    payload.chmod(0o644)
    payload.write_text("tampered\n")
    broken = grip("store-verify", cwd=sandbox)
    assert broken.returncode != 0
    lines = broken.stdout.splitlines()
    assert "corrupt" in broken.stdout
    assert lines[-1].startswith("store: ") and lines[-1].endswith("1 problem"), broken.stdout
    repaired = grip("store-verify", "--repair", cwd=sandbox)
    assert repaired.stdout.splitlines()[-1].endswith(", 1 repaired"), repaired.stdout
