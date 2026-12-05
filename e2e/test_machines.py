"""Machines (docs/spec/machines.md): one home workspace, an environment per
machine, built from layers, and switching between them.
"""
from conftest import grip
from homes import Dots, apply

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

