"""#431: an interactive consumer under a job-control shell must exit cleanly.

A job-control child (`bash -i`) puts itself in its own process group and takes
the terminal, so the supervising grip is a background group when the child
exits. Reclaiming the terminal then needs SIGTTOU blocked; without it the
kernel stops grip, the outer shell reports `[1]+ Stopped`, the tty is not
restored and the process lease is never released. Piped stdin never reaches
this path, so it needs a real pty and a real job-control outer shell.
"""
import fcntl
import os
import pty
import re
import select
import shutil
import subprocess
import termios
import time

import pytest

from conftest import GRIP

BASH = shutil.which("bash")


def workspace(repo):
    repo.mkdir(parents=True)
    (repo / "gripsack.ts").write_text('''import { defineWorkspace, workspace, environment, lit } from "@gripsack/core";
export default defineWorkspace(() => workspace({outputs:[
  environment("dev",{packages:[],target:{os:"linux",arch:"x86_64"},env:{IN_ENV:lit("yes")}}),
]}));
''')


def session_grips(session):
    """(pid, state) of grip processes left in the outer shell's session."""
    found = []
    for entry in os.listdir("/proc"):
        if not entry.isdigit():
            continue
        try:
            stat = open(f"/proc/{entry}/stat").read()
            argv0 = open(f"/proc/{entry}/cmdline", "rb").read().split(b"\0")[0]
        except OSError:
            continue
        fields = stat.rsplit(")", 1)[1].split()
        if int(fields[3]) == session and os.fsdecode(argv0) == str(GRIP.resolve()):
            found.append((int(entry), fields[0]))
    return found


class Terminal:
    """An interactive outer bash on its own pty, as a user's terminal runs it."""

    def __init__(self, cwd):
        self.master, slave = pty.openpty()
        self.buffer = b""

        def claim():
            os.setsid()
            fcntl.ioctl(0, termios.TIOCSCTTY, 0)

        environment = dict(os.environ, PS1="outer$ ", TERM="dumb", SHELL=BASH)
        self.process = subprocess.Popen(
            [BASH, "--norc", "--noprofile", "-i"], cwd=cwd, env=environment,
            stdin=slave, stdout=slave, stderr=slave, preexec_fn=claim, close_fds=True,
        )
        os.close(slave)

    def send(self, line):
        os.write(self.master, line.encode() + b"\n")

    def expect(self, pattern, timeout=120):
        deadline = time.monotonic() + timeout
        compiled = re.compile(pattern.encode())
        while not (found := compiled.search(self.buffer)):
            remaining = deadline - time.monotonic()
            assert remaining > 0, f"timed out waiting for {pattern!r}:\n{self.text}"
            ready, _, _ = select.select([self.master], [], [], min(remaining, 0.5))
            if ready:
                try:
                    self.buffer += os.read(self.master, 65536)
                except OSError:  # EIO: the outer shell is gone
                    break
        assert found, f"{pattern!r} not found:\n{self.text}"
        return found

    @property
    def text(self):
        return self.buffer.decode(errors="replace")

    def close(self):
        if self.process.poll() is None:
            self.process.kill()
            self.process.wait(timeout=10)
        os.close(self.master)


@pytest.mark.skipif(BASH is None, reason="needs bash for a job-control shell")
@pytest.mark.parametrize("command", [
    ["shell", "--yes", "dev"],
    ["run", "--yes", "--env", "dev", "--", BASH or "bash", "--norc", "-i"],
], ids=["shell", "run-bash-i"])
def test_job_control_child_exit_leaves_no_stopped_supervisor(sandbox, command):
    repo = sandbox / "ws"
    workspace(repo)
    terminal = Terminal(repo)
    try:
        terminal.expect(r"outer\$ ")
        terminal.send(" ".join([str(GRIP.resolve()), *command]))
        terminal.send('echo "INNER:$IN_ENV:$$"')
        inner = int(terminal.expect(r"INNER:yes:(\d+)").group(1))
        # The child shell owns the terminal: grip is now a background group.
        assert os.tcgetpgrp(terminal.master) == os.getpgid(inner)
        terminal.send("exit 7")
        terminal.send('echo "OUTER:$?"; jobs; echo "JOBS:END"')
        status = terminal.expect(r"\nOUTER:(\d+)\r?\n").group(1)
        terminal.expect(r"\nJOBS:END\r?\n")
        assert "Stopped" not in terminal.text, terminal.text
        assert status == b"7", terminal.text
        # The supervisor gave the terminal back to the outer shell and exited.
        assert os.tcgetpgrp(terminal.master) == terminal.process.pid
        assert session_grips(terminal.process.pid) == []
        staging = sandbox / ".local/share/gripsack/workspace-staging"
        assert not staging.exists() or list(staging.iterdir()) == []
    finally:
        terminal.close()


@pytest.mark.skipif(BASH is None, reason="needs bash for a job-control shell")
def test_ctrl_z_then_fg_still_relays_job_control(sandbox):
    """A non-job-control child stops with its group on ^Z: grip relays the stop
    to the outer shell, and `fg` resumes both to a normal exit."""
    repo = sandbox / "ws"
    workspace(repo)
    marker = sandbox / "started"
    terminal = Terminal(repo)
    try:
        terminal.expect(r"outer\$ ")
        terminal.send(f"{GRIP.resolve()} run --yes --env dev -- /bin/sh -c "
                      f"'touch {marker}; sleep 3; echo SLEPT:$IN_ENV'")
        deadline = time.monotonic() + 120
        while not marker.exists():
            assert time.monotonic() < deadline, terminal.text
            time.sleep(0.05)
        os.write(terminal.master, b"\x1a")
        terminal.expect(r"Stopped")
        assert [state for _, state in session_grips(terminal.process.pid)] == ["T"]
        terminal.send("fg")
        terminal.expect(r"\nSLEPT:yes\r?\n")
        terminal.send('echo "OUTER:$?"')
        assert terminal.expect(r"\nOUTER:(\d+)\r?\n").group(1) == b"0"
        assert session_grips(terminal.process.pid) == []
    finally:
        terminal.close()
