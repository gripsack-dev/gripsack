"""Variables that extend, unset and point under the home directory, in real
programs and real shells (#942)."""

from __future__ import annotations

import os
import subprocess

import pytest
from conftest import GRIP, grip
from homes import Dots, apply

PROJECT = """[env]
MANPATH = { prepend = ["/base/man"] }
PATH = { prepend = ["~/mine"], append = ["/last"] }
LESS = { unset = true }
PAGER = "less"

[environments.docs.env]
MANPATH = { prepend = ["/docs/man"], append = ["/end"] }
PAGER = { remove = true }
"""

SHOW = 'printf "%s\\n" "$PATH" "${MANPATH-none}" "${LESS-none}" "${PAGER-none}"'


# claim: ENV-18
def test_run_extends_the_callers_variables(sandbox, monkeypatch):
    dots = Dots(sandbox, PROJECT)
    monkeypatch.setenv("LESS", "-R")
    monkeypatch.setenv("PAGER", "more")
    monkeypatch.setenv("MANPATH", "/usr/man:")

    def seen(*args):
        result = grip("run", *args, "--", "/bin/sh", "-c", SHOW, cwd=dots.root)
        assert result.returncode == 0, result.stderr
        return result.stdout.splitlines()

    path, man, less, pager = seen()
    entries = path.split(":")
    assert entries[0].endswith("/bin") and "/envs/" in entries[0], "the commands are first"
    assert entries[1] == str(sandbox / "mine") and entries[-1] == "/last"
    assert ":".join(entries[2:-1]) == os.environ["PATH"]
    assert (man, less, pager) == ("/base/man:/usr/man:", "none", "less")
    # A layer adds outside what the one before it gave; a removal is the
    # caller's value, not none.
    _, man, less, pager = seen("-e", "docs")
    assert (man, less, pager) == ("/docs/man:/base/man:/usr/man::/end", "none", "more")

    monkeypatch.delenv("MANPATH")
    assert seen()[1] == "/base/man", "no separator without a value to separate"


@pytest.mark.parametrize("shell", ["sh", "bash"])
# claim: ENV-19
def test_a_session_file_read_twice_changes_nothing(sandbox, shell):
    dots = Dots(sandbox, PROJECT.replace('"/base/man"', '"/it\'s a man"'))
    result = apply()
    assert result.returncode == 0, result.stderr
    session = dots.state / "current/session"
    read = f". {session}/env.sh"
    show = 'printf "%s\\n" "$PATH" "$MANPATH" "$PAGER" "${LESS-none}"'

    def seen(times, **more):
        env = {"HOME": str(sandbox), "PATH": "/usr/bin:/bin", "LESS": "-R", **more}
        script = "; ".join([read] * times + [show])
        done = subprocess.run([f"/bin/{shell}", "-c", script], env=env, capture_output=True, text=True, timeout=60, check=False)
        assert done.returncode == 0, done.stderr
        return done.stdout.splitlines()

    for times in (1, 2):
        assert seen(times) == [f"{sandbox}/mine:/usr/bin:/bin:/last", "/it's a man", "less", "none"]
        assert seen(times, MANPATH="/a b:/c")[1] == "/it's a man:/a b:/c"


# claim: ENV-20
def test_leaving_a_directory_restores_what_was_extended(sandbox):
    project = sandbox / "project"
    project.mkdir()
    (project / "gripsack.toml").write_text(PROJECT)
    assert grip("sync", cwd=project).returncode == 0
    show = 'printf "%s|" "$PATH" "$MANPATH" "$LESS"; echo'
    hook = 'eval "$(grip hook bash)"'
    script = f"{hook}; {show}; cd {project}; {show}; cd {sandbox}; {show}"
    env = {
        "HOME": str(sandbox),
        "PATH": f"{GRIP.parent}:/usr/bin:/bin",
        "LESS": "-R",
        "MANPATH": "/man",
    }
    done = subprocess.run(["/bin/bash", "-c", script], cwd=sandbox, env=env, capture_output=True, text=True, timeout=60, check=False)
    assert done.returncode == 0, done.stderr
    before, inside, after = done.stdout.splitlines()
    assert before == after
    path, man, less, _ = inside.split("|")
    assert "/envs/" in path.split(":")[0] and path.split(":")[1] == f"{sandbox}/mine" and path.endswith(":/last")
    assert (man, less) == ("/base/man:/man", "")


# claim: HOOK-9
def test_a_hook_extends_its_path(sandbox):
    dots = Dots(sandbox, """[env]
PATH = { append = ["/of-the-env"] }
GREETING = "hello"

[hooks]
own = { run = "hooks/show.sh", env = { PATH = { prepend = ["~/own"] }, GREETING = { append = ["you"] }, LANG = { unset = true } } }
""")
    dots.write("hooks/show.sh", '#!/bin/sh\nprintf "%s\\n" "$PATH" "$GREETING" "${LANG-none}" > "$HOME/seen"\n', 0o755)
    result = apply()
    assert result.returncode == 0, result.stderr
    path, greeting, lang = (sandbox / "seen").read_text().splitlines()
    entries = path.split(":")
    assert entries[:3] == [str(sandbox / ".local/bin"), str(sandbox / "own"), "/usr/local/bin"]
    assert entries[-1] == "/of-the-env"
    assert (greeting, lang) == ("hello:you", "none")
    assert apply().returncode == 0


# claim: DEP-60
def test_a_link_under_the_home_directory(sandbox):
    dots = Dots(sandbox, '[files]\n"~/bin/run" = { symlink = "~/src/tool/run" }\n')
    result = apply()
    assert result.returncode == 0, result.stderr
    target = sandbox / "src/tool/run"
    target.parent.mkdir(parents=True)
    target.write_text("found\n")
    assert (sandbox / "bin/run").read_text() == "found\n"
    # Its own destination and the state directory are refused as before.
    for bad in ("~/bin/run", "~/.local/share/gripsack/store/x"):
        dots.manifest(f'[files]\n"~/bin/run" = {{ symlink = "{bad}" }}\n')
        result = apply()
        assert result.returncode != 0 and "[E0516]" in result.stderr, result.stderr
