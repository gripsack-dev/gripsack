"""Who reaches what in the state directory (docs/spec/store.md, "Shared and private"; D-0060).

Every link in `$HOME` and every command resolves into `$GRIPSACK_HOME/store`, so
another account passes through the state directory by name, as it would have read
the file the link replaced. Everything else is the owner's: `private/`, the
prepared environments, the roots and the locks.

The owner's `grip apply` makes all of it: a home workspace with a tool, a link, a
copy, a block, a hook and a variable, and a file of the owner's it takes over.
"""
import os
import shutil
import subprocess
import tempfile
from pathlib import Path

import pytest
from conftest import GRIP
from envs import ReleaseHost, Tool, environment

HELLO = Tool("hello")
OWNER = 65534  # nobody
OTHER = 12345  # no account of the image: a uid alone


def as_user(user: int, *command: str, cwd: Path = Path("/"), env: dict[str, str] | None = None):
    return subprocess.run(list(command), cwd=cwd, env=env, user=user, group=user, extra_groups=[],
                          capture_output=True, text=True, timeout=60, check=False)


def mode(path: Path) -> int:
    return path.lstat().st_mode & 0o7777


def owned(path: Path, bits: int | None = None) -> Path:
    """What the owner made: `path` is theirs, with these bits."""
    os.lchown(path, OWNER, OWNER)
    if bits is not None:
        path.chmod(bits)
    return path


MANIFEST = """[tools]
hello = "url:{url}"

[env]
TOKEN = "secret"

[files]
"~/.config/hello/README" = {{ tool = "hello", path = "README" }}
"~/.config/app.toml" = "copy"
"~/.profile" = "block"

[hooks]
greet = "hooks/greet.sh"
"""


# claim: PRIV-1
@pytest.mark.skipif(os.geteuid() != 0, reason="needs root to become two other users")
def test_another_user_reads_links_only():
    # Not under `tmp_path`, which only its owner enters.
    base = Path(tempfile.mkdtemp(prefix="gripsack-e2e-", dir="/tmp"))
    host = ReleaseHost(base / "release-host")
    try:
        base.chmod(0o755)
        home = base / "home/u"
        project = home / "api"
        project.mkdir(parents=True)
        url = host.serve(HELLO)
        (project / "gripsack.toml").write_text(f'[tools]\nhello = "url:{url}"\n')
        (project / "gripsack.lock").write_text("version = 1\n" + HELLO.block(url))
        for path in (home, project, project / "gripsack.toml", project / "gripsack.lock"):
            owned(path)
        variables = environment(host, {"HOME": str(home)})
        variables.pop("GRIPSACK_HOME", None)
        state = home / ".local/share/gripsack"

        def grip(*args: str, cwd: Path = project):
            return as_user(OWNER, str(GRIP), *args, cwd=cwd, env=variables)

        def other(*command: str):
            return as_user(OTHER, *command, env={"PATH": os.environ["PATH"]})

        def denied(*command: str) -> bool:
            """Whether the other user is refused: the command fails, or cannot even be started."""
            try:
                return other(*command).returncode != 0
            except PermissionError:
                return True

        # The owner's umask is not asked: 0711 where others pass, 0700 elsewhere.
        result = grip("run", "--", "hello")
        assert (result.returncode, result.stdout) == (0, "hello 1.2.3\n"), result.stderr
        assert {name: mode(state / name) for name in ("", "store", "generations")} == {
            "": 0o711, "store": 0o711, "generations": 0o711}
        closed = ("private", "staging", "envs", "roots", "roots/processes", "locks")
        assert {name: mode(state / name) for name in closed} == dict.fromkeys(closed, 0o700)
        assert mode(state / "locks/store") == 0o600
        [prepared] = (state / "envs").iterdir()
        tree = state / "store" / HELLO.tree

        # The owner's home workspace, applied: a tool's command and file, a
        # link, a copy, a block in the owner's profile, a hook, a variable,
        # and the owner's private `~/.gitconfig`, taken over.
        dots = home / "dots"
        files = {
            "gripsack.toml": MANIFEST.format(url=url),
            "gripsack.lock": "version = 1\n" + HELLO.block(url),
            "home/.bashrc": "alias ll='ls -l'\n",
            "home/.gitconfig": "[user]\n",
            "home/.config/app.toml": "a = 1\n",
            "home/.profile": "export B=2\n",
            "hooks/greet.sh": "#!/bin/sh\ntrue\n",
        }
        for relative, text in files.items():
            path = dots / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text)
        (home / ".gitconfig").write_text("[user]\n  name = mine\n")
        (home / ".gitconfig").chmod(0o600)
        (home / ".profile").write_text("export A=1\n")
        for path in (dots, *dots.rglob("*"), home / ".gitconfig", home / ".profile"):
            owned(path)
        result = grip("init", "--home", cwd=dots)
        assert result.returncode == 0, result.stderr
        result = grip("apply", "--locked", "--take-over", str(home / ".gitconfig"), cwd=dots)
        assert result.returncode == 0, result.stderr
        assert "W0515" not in result.stderr, "a real non-root apply is not warned"
        generation = state / "generations/1"
        deployed = home / ".bashrc"
        command = home / ".local/bin/hello"
        readme = home / ".config/hello/README"
        for link in (deployed, home / ".gitconfig", command, readme):
            assert link.is_symlink(), link
        copy = home / ".config/app.toml"
        assert not copy.is_symlink() and copy.read_text() == "a = 1\n"
        assert (home / ".profile").read_text().startswith("export A=1\n")
        # What was taken over is kept under `private/`, never `store/`.
        [kept] = [path for path in (state / "private").rglob(".gitconfig") if path.read_text().endswith("mine\n")]
        assert not [path for path in (state / "store").rglob(".gitconfig") if path.read_text().endswith("mine\n")]
        [copied] = (state / "private").rglob("app.toml")
        [hook] = (state / "private").rglob("greet.sh")
        [block] = (state / "private").rglob(".profile")
        session = [path for path in (generation / "session").iterdir()]
        assert session and any("secret" in path.read_text() for path in session)

        # Another user reads every deployed link and runs the linked command,
        # as they would the files the links replaced.
        assert other("cat", str(deployed)).stdout == "alias ll='ls -l'\n"
        assert other("cat", str(home / ".gitconfig")).stdout == "[user]\n"
        # Whether others enter `~/.config` is the owner's choice, not Gripsack's:
        # `grip init --home` made it `0700`, and this owner opens it.
        (home / ".config").chmod(0o755)
        assert other("cat", str(readme)).stdout == "hello\n"
        assert other(str(command), "there").stdout == "hello 1.2.3 there\n"
        assert other(str(tree / "bin/hello")).stdout == "hello 1.2.3\n"
        assert other("cat", str(tree / "README")).stdout == "hello\n"

        # They list nothing on the way, and write nowhere.
        for directory in (state, state / "store", state / "generations", generation, generation / "home",
                          generation / "bin", *(state / name for name in closed), generation / "session"):
            assert other("ls", str(directory)).returncode != 0, directory
        for directory in (state, state / "store", state / "generations", generation, tree, tree / "bin"):
            assert other("touch", str(directory / "theirs")).returncode != 0, directory
            assert not (directory / "theirs").exists()

        # And they open nothing else, also by a name they know: no displaced
        # file, session file, prepared environment, root or lock.
        roots = list((state / "roots/processes").iterdir())
        assert roots
        secrets = [kept, copied, hook, block, generation / "manifest", *session,
                   prepared / "env.sh", prepared / "bin/hello", state / "locks/store", *roots,
                   *(state / "roots/displaced").iterdir(), *(state / "hooks").iterdir()]
        for secret in secrets:
            assert secret.exists() or secret.is_symlink(), secret
            assert other("cat", str(secret)).returncode != 0, secret
        assert denied(str(prepared / "bin/hello"))

        # `chmod 700` closes all of it, and Gripsack leaves the mode alone.
        state.chmod(0o700)
        assert grip("run", "--", "hello").stdout == "hello 1.2.3\n"
        assert mode(state) == 0o700
        for attempt in (["cat", str(deployed)], [str(command)], [str(tree / "bin/hello")],
                        ["cat", str(tree / "README")], ["cat", str(readme)], ["cat", str(kept)]):
            assert denied(*attempt), attempt
        state.chmod(0o711)
        assert other(str(command)).stdout == "hello 1.2.3\n"

        # A state directory that others can write is refused, and is not repaired.
        for directory, bits, restored in ((state, 0o777, 0o711), (state / "store", 0o733, 0o711),
                                          (state / "private", 0o750, 0o700), (state / "locks", 0o701, 0o700)):
            directory.chmod(bits)
            refused = grip("sync")
            assert refused.returncode != 0 and refused.stdout == ""
            assert refused.stderr.startswith("error[E0509]: "), refused.stderr
            # The help line is the `chmod` to run.
            fix = "go-w" if directory in (state, state / "store") else "700"
            assert f"help: run `chmod {fix} {directory}`, then the command again" in refused.stderr, refused.stderr
            assert mode(directory) == bits
            directory.chmod(restored)
        assert grip("sync").returncode == 0
    finally:
        host.stop()
        shutil.rmtree(base)
