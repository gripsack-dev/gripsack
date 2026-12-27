"""`grip gc` (docs/spec/gc.md) on a real home: two generations, a tool that runs
through a process root, and an environment root written by hand. With
`--keep 1` the old generation and what only it named go; the current
generation still applies with nothing to do, the running tool keeps its files,
every root's environment still resolves, and the project's root keeps its tool
for a `grip run` with no network until its `gripsack.toml` is gone; then the
tool and its prepared environment go.
"""
import fcntl
import os
import subprocess
import time

import pytest
from conftest import GRIP, grip
from envs import ReleaseHost, Tool, environment, run
from homes import Dots, apply, plan_check

# A tool that waits for a line, then reads its own file through the
# environment's link: it fails if `gc` removed its tree meanwhile.
SLOW = Tool("slow", script='#!/bin/sh\nread line\ncat "$0" >/dev/null && echo still-here\n')


@pytest.fixture
def host(tmp_path):
    host = ReleaseHost(tmp_path / "release-host")
    yield host
    host.stop()


def held(root) -> bool:
    """Whether a process holds the lock of its root, as `gc` asks."""
    with open(root) as file:
        try:
            fcntl.flock(file, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            return True
        return False


def wait_until(condition, seconds=10.0):
    deadline = time.monotonic() + seconds
    while not condition():
        assert time.monotonic() < deadline, "timed out"
        time.sleep(0.02)


def test_gc_keeps_what_is_live(sandbox, host):
    dots = Dots(sandbox)
    dots.write("home/.bashrc", "one\n")
    assert apply().returncode == 0
    dots.write("home/.bashrc", "two\n")
    dots.write("home/.vimrc", "set nu\n")
    assert apply().returncode == 0
    assert dots.generations() == [1, 2]
    state = dots.state

    # A project whose tool runs while gc does: its process root is live.
    project = sandbox / "api"
    project.mkdir()
    url = host.serve(SLOW)
    (project / "gripsack.toml").write_text(f'[tools]\nslow = "url:{url}"\n')
    (project / "gripsack.lock").write_text("version = 1\n" + SLOW.block(url))
    running = subprocess.Popen(
        [str(GRIP), "run", "--", "slow"], cwd=project, stdin=subprocess.PIPE,
        stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=environment(host))
    roots = state / "roots/processes"
    wait_until(lambda: roots.is_dir() and len(list(roots.iterdir())) == 1)
    [root] = roots.iterdir()
    wait_until(lambda: len(root.read_text().splitlines()) >= 2 and held(root))
    kind, env = root.read_text().splitlines()[0].split()
    assert kind == "env"
    link = state / "envs" / env / "bin/slow"
    # An environment root, as one is written by hand: it names the same
    # environment, so it outlives the process.
    (state / "roots/environments").mkdir(mode=0o700, exist_ok=True)
    work = state / "roots/environments/work"
    work.write_text(f"env {env}\n")
    work.chmod(0o600)

    # Something nothing names.
    loose = state / "private" / ("0" * 64)
    loose.mkdir()
    (loose / "x").write_text("x\n")

    try:
        dry = grip("gc", "--dry-run", "--keep", "1")
        assert dry.returncode == 0, dry.stderr
        assert "Would prune generation 1" in dry.stderr
        assert f"Would delete private/{'0' * 64}" in dry.stderr
        assert dots.generations() == [1, 2] and loose.exists(), "--dry-run writes nothing"

        result = grip("gc", "--keep", "1")
        assert result.returncode == 0, result.stderr
        assert "Pruned generation 1" in result.stderr
        assert "Deleted" in result.stderr
        assert dots.generations() == [2]
        assert not loose.exists()
        assert list((state / "staging").iterdir()) == []
        # The running tool's tree is still there, through its link.
        assert link.resolve().is_file()
    finally:
        out, err = running.communicate("\n", timeout=30)
    assert running.returncode == 0, err
    assert out.strip() == "still-here"

    # The current generation still applies cleanly: nothing to do.
    assert plan_check().returncode == 0
    result = apply()
    assert result.returncode == 0, result.stderr
    assert (sandbox / ".bashrc").read_text() == "two\n"
    assert (sandbox / ".vimrc").read_text() == "set nu\n"

    # The process ended: its root goes at the next gc, and the environment
    # root keeps the tool, which still runs.
    result = grip("gc", "--keep", "1")
    assert result.returncode == 0, result.stderr
    assert list(roots.iterdir()) == []
    assert work.read_text() == f"env {env}\n"
    assert link.resolve().is_file()
    assert subprocess.run([str(link)], input="\n", capture_output=True, text=True).stdout == "still-here\n"
    requests = len(host.requests)
    ran = run("run", "--", "slow", cwd=project, host=host, stdin="\n")
    assert ran.returncode == 0, ran.stderr
    assert ran.stdout == "still-here\n"
    assert len(host.requests) == requests, "the tool was kept: nothing was downloaded again"

    # A second gc has nothing to do, and the next generation's number is
    # one never given.
    again = grip("gc", "--keep", "1")
    assert again.returncode == 0 and "Nothing to delete" in again.stderr, again.stderr
    assert sorted(os.listdir(state / "generations")) == ["2", "high-water"]
    dots.write("home/.bashrc", "three\n")
    assert apply().returncode == 0
    assert dots.generations() == [2, 3]

    # Without the environment root, the project's own root keeps its tool:
    # with the release host gone, `grip run` works from the store alone.
    work.unlink()
    def project_roots():
        return [root for root in (state / "roots/projects").iterdir()
                if root.read_text().startswith(f"workspace {project.resolve()}\n")]
    [project_root] = project_roots()
    assert project_root.read_text().startswith(
        f"workspace {project.resolve()}\nenvironment default\nenv {env}\n")
    result = grip("gc", "--keep", "1")
    assert result.returncode == 0, result.stderr
    assert link.resolve().is_file()
    host.stop()
    offline = run("run", "--", "slow", cwd=project, host=host, stdin="\n")
    assert offline.returncode == 0, offline.stderr
    assert offline.stdout == "still-here\n"

    # The project is gone: its root keeps nothing, and gc removes it, the
    # tool and the prepared environment (#568).
    (project / "gripsack.toml").unlink()
    dry = grip("gc", "--dry-run", "--keep", "1")
    assert f"Would delete envs/{env}" in dry.stderr, dry.stderr
    result = grip("gc", "--keep", "1")
    assert result.returncode == 0, result.stderr
    assert "and 1 environment" in result.stderr, result.stderr
    assert not project_root.exists()
    assert not link.resolve().exists()
    assert not (state / "envs" / env).exists()


def test_gc_distinguishes_logical_and_reclaimable_space(sandbox):
    """#791: `gc` and `gc --dry-run` distinguish logical bytes from estimated
    reclaimable allocation across hard links, independent copies, sparse files
    and links outside the deletion set."""
    dots = Dots(sandbox)
    assert apply().returncode == 0
    state = dots.state
    payload = b"a" * (256 * 1024)

    def make_object(hex_char: str) -> tuple[str, os.PathLike]:
        digest = hex_char * 64
        directory = state / "store" / digest
        directory.mkdir(mode=0o755)
        return digest, directory

    def alloc_bytes(path) -> int:
        return os.lstat(path).st_blocks * 512

    def fmt_size(n: int) -> str:
        if n < 1024:
            return f"{n} B"
        value = n
        unit = "B"
        tenths = 0
        for next_unit in ("KiB", "MiB", "GiB", "TiB"):
            if value < 1024:
                break
            tenths = ((value % 1024) * 10) // 1024
            value //= 1024
            unit = next_unit
        return f"{value}.{tenths} {unit}"

    # 1. Two objects sharing one 256 KiB inode; one rooted, one scheduled to go.
    d1, dir1 = make_object("1")
    d2, dir2 = make_object("2")
    (dir1 / "blob").write_bytes(payload)
    os.link(dir1 / "blob", dir2 / "blob")
    one_alloc = alloc_bytes(dir1 / "blob")
    (state / "roots/environments").mkdir(mode=0o700, exist_ok=True)
    keep_root = state / "roots/environments/keep"
    keep_root.write_text(f"{d1}\n")
    keep_root.chmod(0o600)

    dry = grip("gc", "--dry-run", "--keep", "1")
    assert dry.returncode == 0, dry.stderr
    assert f"Would delete store/{d2} (256.0 KiB logical)" in dry.stderr, dry.stderr
    assert "Would delete 1 object (256.0 KiB logical, estimated reclaimable 0 B)" in dry.stderr, dry.stderr
    assert "Would free" not in dry.stderr

    # 2. Drop the root so both objects are scheduled: logical is 512 KiB, reclaimable is 1x allocation.
    keep_root.unlink()
    dry = grip("gc", "--dry-run", "--keep", "1")
    assert dry.returncode == 0, dry.stderr
    assert (
        f"Would delete 2 objects (512.0 KiB logical, estimated reclaimable {fmt_size(one_alloc)})"
        in dry.stderr
    ), dry.stderr

    # 3. A link outside the deletion set drops reclaimable back to 0 B.
    outside = sandbox / "outside-hardlink"
    os.link(dir1 / "blob", outside)
    dry = grip("gc", "--dry-run", "--keep", "1")
    assert dry.returncode == 0, dry.stderr
    assert "Would delete 2 objects (512.0 KiB logical, estimated reclaimable 0 B)" in dry.stderr, dry.stderr
    outside.unlink()

    # Delete the shared pair, then test independent copies and a sparse file.
    real = grip("gc", "--keep", "1")
    assert real.returncode == 0, real.stderr
    assert (
        f"Deleted 2 objects (512.0 KiB logical, estimated reclaimable {fmt_size(one_alloc)})"
        in real.stderr
    ), real.stderr

    # 4. Two independent 256 KiB copies: both allocations are reclaimable.
    _, dir3 = make_object("3")
    _, dir4 = make_object("4")
    (dir3 / "blob").write_bytes(payload)
    (dir4 / "blob").write_bytes(payload)
    both_alloc = alloc_bytes(dir3 / "blob") + alloc_bytes(dir4 / "blob")
    dry = grip("gc", "--dry-run", "--keep", "1")
    assert dry.returncode == 0, dry.stderr
    assert (
        f"Would delete 2 objects (512.0 KiB logical, estimated reclaimable {fmt_size(both_alloc)})"
        in dry.stderr
    ), dry.stderr
    assert grip("gc", "--keep", "1").returncode == 0

    # 5. A 4 MiB sparse file: logical is 4.0 MiB, allocation is 0 B.
    _, dir5 = make_object("5")
    sparse = dir5 / "sparse"
    with open(sparse, "wb") as handle:
        handle.truncate(4 * 1024 * 1024)
    sparse_alloc = alloc_bytes(sparse)
    dry = grip("gc", "--dry-run", "--keep", "1")
    assert dry.returncode == 0, dry.stderr
    assert (
        f"Would delete 1 object (4.0 MiB logical, estimated reclaimable {fmt_size(sparse_alloc)})"
        in dry.stderr
    ), dry.stderr
    assert sparse_alloc < 4 * 1024 * 1024
