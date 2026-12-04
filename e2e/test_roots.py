"""Process roots (docs/spec/env.md, D-0010): a root is live while its lock is held.

`grip run` does not stay behind. The command is the process, and it and its heirs
hold the lock on `roots/processes/ID` that `grip gc` tries to take.
"""
import fcntl
import os
import subprocess
import time

import pytest
from conftest import GRIP
from envs import ReleaseHost, Tool, environment, run

# A tool that leaves a child behind: the child outlives the tool, which exits at once.
DAEMON = Tool("daemon", script='#!/bin/sh\nsleep 600 </dev/null >/dev/null 2>&1 &\necho $!\n')


@pytest.fixture
def host(tmp_path):
    host = ReleaseHost(tmp_path / "release-host")
    yield host
    host.stop()


def collectable(root) -> bool:
    """What `gc` asks of a root: whether its lock can be taken."""
    with open(root) as file:
        try:
            fcntl.flock(file, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            return False
        return True


def wait_until(condition, seconds=10.0):
    deadline = time.monotonic() + seconds
    while not condition():
        assert time.monotonic() < deadline, "timed out"
        time.sleep(0.02)


# claim: ENV-6
def test_dead_supervisor_live_child(sandbox, host):
    project = sandbox / "api"
    project.mkdir()
    url = host.serve(DAEMON)
    (project / "gripsack.toml").write_text(f'[tools]\ndaemon = "url:{url}"\n')
    (project / "gripsack.lock").write_text("version = 1\n" + DAEMON.block(url))
    roots = sandbox / ".local/share/gripsack/roots/processes"

    # `grip run` became the tool, the tool started a child and exited: the
    # process `grip` was is gone, and the child still uses the environment.
    result = run("run", "--", "daemon", cwd=project, host=host)
    assert result.returncode == 0, result.stderr
    child = int(result.stdout)
    try:
        [root] = roots.iterdir()
        # The root says what it keeps: the prepared environment and the tool's tree.
        kind, digest = root.read_text().splitlines()[0].split()
        assert kind == "env"
        assert (sandbox / ".local/share/gripsack/envs" / digest).is_dir()
        assert root.read_text().splitlines()[1:] == [DAEMON.tree]
        assert root.stat().st_mode & 0o777 == 0o600
        # A live heir: not collectable, however long ago the supervisor died.
        os.kill(child, 0)
        assert not collectable(root)

        # While the tool runs, a second launch gets a root of its own.
        waiting = subprocess.Popen(
            [str(GRIP), "run", "--", "sh", "-c", "read line"],
            cwd=project, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, env=environment(host))
        wait_until(lambda: len(list(roots.iterdir())) == 2)
        [second] = [entry for entry in roots.iterdir() if entry != root]
        wait_until(lambda: not collectable(second))
        # The store lock was released before the tool started: `gc` is not kept out by a running tool.
        with open(sandbox / ".local/share/gripsack/locks/store") as store:
            fcntl.flock(store, fcntl.LOCK_EX | fcntl.LOCK_NB)
        waiting.communicate(b"\n")
        assert waiting.returncode == 0
        wait_until(lambda: collectable(second))
        assert not collectable(root)
    finally:
        os.kill(child, 9)
    # The last heir has exited: the kernel released the lock, and the root is collectable.
    wait_until(lambda: collectable(root))
