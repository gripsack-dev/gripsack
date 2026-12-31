"""Machines (docs/spec/machines.md): one home workspace, an environment per
machine, built from layers, and switching between them.
"""
import shutil
import subprocess

from conda import Channel, HELPER, Package
from conftest import grip
from github import CONDA, Github, Release, Site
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


NESTED = """[tools]

[env]
EDITOR = "nvim"
HTTPS_PROXY = "http://proxy.corp.example:3128"

[files]
"~/.config/nvim" = { copy = "nvim" }

[environments.work]

[environments.laptop]
extends = ["work"]

[environments.docked]
extends = ["laptop"]

[environments.minimal]
extends = ["docked"]

[environments.minimal.env]
HTTPS_PROXY = { remove = true }

[environments.minimal.files]
"~/.config/nvim" = { remove = true }
"~/.work" = { remove = true }
"""


# claim: MACH-18
# claim: MACH-19
def test_nested_layers_and_removal(sandbox):
    dots = Dots(sandbox, NESTED)
    dots.write("nvim/init.lua", "-- editor\n")
    dots.write("nvim/lua/a.lua", "-- a\n")
    dots.write("home.work/.work", "work\n")
    dots.write("home.laptop/.laptop", "laptop\n")
    dots.write("home.docked/.docked", "docked\n")
    result = grip("check", cwd=dots.root)
    assert result.returncode == 0, result.stderr

    # Three levels of `extends`: every layer's files.
    result = apply("docked")
    assert result.returncode == 0, result.stderr
    for name in ("work", "laptop", "docked"):
        assert (sandbox / f".{name}").read_text() == f"{name}\n"
    assert (sandbox / ".config/nvim/lua/a.lua").exists()
    session = sandbox / ".local/share/gripsack/current/session/env.sh"
    assert "HTTPS_PROXY" in session.read_text()

    # The one that removes: gone from the home and from the session.
    result = apply("minimal")
    assert result.returncode == 0, result.stderr
    assert not (sandbox / ".work").is_symlink()
    assert not [at for at in (sandbox / ".config/nvim").rglob("*") if not at.is_dir()]
    assert (sandbox / ".laptop").exists() and (sandbox / ".docked").exists()
    assert "HTTPS_PROXY" not in session.read_text() and "EDITOR" in session.read_text()

    # And back.
    result = apply("docked")
    assert result.returncode == 0, result.stderr
    assert (sandbox / ".work").exists() and (sandbox / ".config/nvim/init.lua").exists()

    # A removal that removes nothing is an error, not silence.
    dots.manifest(NESTED.replace('"~/.work" =', '"~/.wrok" ='))
    result = grip("check", cwd=dots.root)
    assert result.returncode == 2 and "[E0135]" in result.stderr, result.stderr
    assert "did you mean `~/.work`?" in result.stderr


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


NEW_MACHINE = """[tools]
hello = "github:acme/hello"

[files]
"~/.bashrc" = "block"

[environments.work]

[environments.laptop]
extends = ["work"]
"""


def test_unregistered_clone(sandbox):
    # Dots calls init --home. Here the first command in the clone must register it.
    origin = sandbox / "origin"
    tree = origin / "home"
    tree.mkdir(parents=True)
    (tree / ".setting").write_text("from the clone\n")
    github = Github(sandbox / "github")
    try:
        github.publish(Release("acme/hello", "hello", "1.2.0"))
        channel = Channel(Site(github, CONDA), [Package("greet", "1.0", {
            "bin/greet": (b"#!/bin/sh\necho greetings\n", 0o755)})])
        (origin / "gripsack.toml").write_text(
            '[defaults]\nglibc = "2.28"\n[tools]\nhello = "github:acme/hello"\n'
            f'greet = {{ conda = "greet", channels = ["{channel.url}"] }}\n[environments.inside]\n')
        env = {"GRIPSACK_CONDA_HELPER": HELPER}
        locked = github.run("lock", cwd=origin, env=env | {"GRIPSACK_HOME": str(sandbox / "builder")})
        assert locked.returncode == 0, locked.stderr
        for args in [("init", "-q"), ("add", "home", "gripsack.toml", "gripsack.lock"),
                     ("-c", "user.name=test", "-c", "user.email=test@example.org", "commit", "-qm", "fixture")]:
            subprocess.run(["git", *args], cwd=origin, check=True)
        clone = sandbox / "dots"
        subprocess.run(["git", "clone", "-q", str(origin), str(clone)], check=True)
        link = sandbox / ".config/gripsack"
        args = ("apply", "inside", "--locked", "--take-over")
        for flags in [(), ("--home", "--yes")]:
            refused = github.run(*args, *flags, cwd=clone, env=env)
            assert refused.returncode == 2 and "E0404" in refused.stderr
            assert not link.is_symlink() and not (sandbox / ".setting").exists()
        for start in [clone, origin]:
            applied = github.run(*args, "--yes", cwd=start, env=env)
            assert applied.returncode == 0, applied.stderr
            assert link.is_symlink() and link.resolve() == clone
            assert (sandbox / ".setting").read_text() == "from the clone\n"
            assert (clone / "gripsack.lock").read_bytes() == (origin / "gripsack.lock").read_bytes()
    finally:
        github.stop()


# claim: MACH-11
def test_new_machine(sandbox):
    github = Github(sandbox / "github")
    try:
        hello = github.publish(Release("acme/hello", "hello", "1.2.0"))
        dots = Dots(sandbox, NEW_MACHINE)
        dots.write("home/.bashrc", "export EVERY=1\n")
        dots.write("home/.config/app/app.toml", "every = true\n")
        dots.write("home.laptop/.config/git/identity", "[user]\nemail = me@laptop.example\n")
        # The lock is made elsewhere: this machine's state directory stays empty.
        elsewhere = {"GRIPSACK_HOME": str(sandbox / "elsewhere")}
        locked = github.run("lock", cwd=dots.root, env=elsewhere)
        assert locked.returncode == 0, locked.stderr
        shutil.rmtree(dots.state, ignore_errors=True)
        assert not dots.state.exists()
        # A home with foreign files where the profile goes.
        (sandbox / ".bashrc").write_text("# mine\n")
        foreign = {
            sandbox / ".config/app/app.toml": "theirs = 1\n",
            sandbox / ".config/git/identity": "[user]\nemail = old@example.org\n",
        }
        for path, text in foreign.items():
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text)

        asked = len(github.requests)
        result = github.run("apply", "laptop", "--locked", "--yes", "--take-over", cwd=dots.root)
        assert result.returncode == 0, result.stderr
        # Only the URLs of the lock: no release list, no other download.
        assert sorted(path for _, path, _, _ in github.requests[asked:]) == [
            hello.download().removeprefix("https://github.com")]
        assert (sandbox / ".config/app/app.toml").read_text() == "every = true\n"
        assert (sandbox / ".config/git/identity").read_text() == "[user]\nemail = me@laptop.example\n"
        bashrc = (sandbox / ".bashrc").read_text()
        assert bashrc.startswith("# mine\n") and blocks(bashrc) == 1 and "EVERY" in bashrc
        generations = dots.generations()
        assert len(generations) == 1, generations

        # A second run does nothing: no request, no generation, no change.
        before = {path: path.read_text() for path in (*foreign, sandbox / ".bashrc")}
        asked = len(github.requests)
        again = github.run("apply", "laptop", "--locked", "--yes", "--take-over", cwd=dots.root)
        assert again.returncode == 0, again.stderr
        assert github.requests[asked:] == []
        assert dots.generations() == generations
        assert {path: path.read_text() for path in before} == before
    finally:
        github.stop()
