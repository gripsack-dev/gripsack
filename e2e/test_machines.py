"""Machines (docs/spec/machines.md): one home workspace, an environment per
machine, built from layers, and switching between them.
"""
from conftest import grip
from homes import Dots, apply


def test_first_apply_registers_only_with_consent(sandbox):
    dots = sandbox / "dots"
    layer = dots / "home.inside"
    layer.mkdir(parents=True)
    (dots / "gripsack.toml").write_text("[tools]\n[environments.inside]\n")
    (layer / ".setting").write_text("from inside\n")
    assert grip("lock", cwd=dots).returncode == 0
    link = sandbox / ".config/gripsack"
    args = ("apply", "inside", "--locked", "--take-over")
    for flags in ((), ("--yes", "--home")):
        refused = grip(*args, *flags, cwd=dots)
        assert refused.returncode == 2 and "E0404" in refused.stderr
        assert not link.is_symlink() and not (sandbox / ".setting").exists()

    applied = grip(*args, "--yes", cwd=layer)
    assert applied.returncode == 0, applied.stderr
    assert link.is_symlink() and link.resolve() == dots
    assert (sandbox / ".setting").read_text() == "from inside\n"

    # A different project cannot replace this machine's choice.
    other = sandbox / "other"
    other.mkdir()
    (other / "gripsack.toml").write_text("not toml")
    again = grip(*args, "--yes", cwd=other)
    assert again.returncode == 0, again.stderr
    assert link.resolve() == dots and (sandbox / ".setting").read_text() == "from inside\n"


LAYERS = """[tools]

[files]
"~/.bashrc" = "block"

[environments.work]

[environments.laptop]
extends = ["work"]
"""

MARKER = ">>> gripsack "


def blocks(text: str) -> int:
    return sum(1 for line in text.splitlines() if MARKER in line)


# claim: MACH-9
def test_switch_and_back(sandbox):
    dots = Dots(sandbox, LAYERS)
    dots.write("home/.bashrc", "export EVERY=1\n")
    dots.write("home/.config/app/app.toml", "every = true\n")
    dots.write("home.work/.config/git/identity", "[user]\nemail = me@corp.example\n")
    dots.write("home.laptop/.bashrc", "export LAPTOP=1\n")
    bashrc = sandbox / ".bashrc"
    bashrc.write_text("# mine\nalias ll='ls -l'\n")

    result = apply()
    assert result.returncode == 0, result.stderr
    before = {
        path: (path.is_symlink(), path.read_text())
        for path in (bashrc, sandbox / ".config/app/app.toml")
    }
    assert not (sandbox / ".config/git/identity").exists()
    assert blocks(bashrc.read_text()) == 1 and "EVERY" in bashrc.read_text()

    # The laptop: its layers' files, and its own content in the one block.
    result = apply("laptop")
    assert result.returncode == 0, result.stderr
    assert (sandbox / ".config/git/identity").read_text() == "[user]\nemail = me@corp.example\n"
    text = bashrc.read_text()
    assert blocks(text) == 1, text
    assert "LAPTOP" in text and "EVERY" not in text and "# mine\nalias ll='ls -l'\n" in text
    # A plain apply keeps the environment of the current generation.
    result = apply()
    assert result.returncode == 0, result.stderr
    assert (sandbox / ".config/git/identity").exists()

    # Back to the default: as it was, with one block.
    result = apply("default")
    assert result.returncode == 0, result.stderr
    assert not (sandbox / ".config/git/identity").exists()
    after = {path: (path.is_symlink(), path.read_text()) for path in before}
    assert after == before
    assert blocks(bashrc.read_text()) == 1


EVERY_ENVIRONMENT = """[tools]

[environments.work.hooks]
setup = { run = "hooks/setup.sh" }

[environments.work.files]
"~/.gitconfig" = { copy = "conf/gitconfig" }

[environments.laptop]
extends = ["work"]

[environments.laptop.files]
"~/.config/app/app.toml" = { copy = "conf/missing.toml" }
"""


# claim: MACH-10
# claim: HOOK-1
def test_check_covers_every_environment(sandbox):
    dots = Dots(sandbox, EVERY_ENVIRONMENT)
    dots.write("hooks/setup.sh", "#!/usr/bin/env nosuch\n", 0o755)
    dots.write("conf/gitconfig", "[user]\n")
    dots.write("home.work/.gitconfig", "[user]\n")
    # Nothing is applied: the default is what this machine would get, and
    # check answers for work and laptop all the same.
    result = grip("check", cwd=dots.root)
    assert result.returncode == 2, result.stderr
    for code in ("E0125", "E0126", "E0128"):
        assert f"[{code}]" in result.stderr, result.stderr
    assert not (sandbox / ".local/share/gripsack").exists(), "check made no state directory"

    # Fixed, the file passes.
    dots.write("hooks/setup.sh", "#!/bin/sh\n", 0o755)
    dots.write("conf/missing.toml", "")
    (dots.root / "home.work/.gitconfig").unlink()
    result = grip("check", cwd=dots.root)
    assert result.returncode == 0, result.stderr
