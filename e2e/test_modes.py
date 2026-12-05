"""Who reaches what in the state directory (docs/spec/store.md, "Shared and private"; D-0060).

Every link in `$HOME` and every command resolves into `$GRIPSACK_HOME/store`, so
another account passes through the state directory by name, as it would have read
the file the link replaced. Everything else is the owner's: `private/`, the
prepared environments, the roots and the locks.

`grip sync` and `grip run` make the state directory here. `apply` is not built
yet (#479), so the generation and the links that resolve through `current` are
made by hand, with the modes store.md gives them, and so is the object under
`private/`.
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
    """What the owner would have made: `path` is theirs, with these bits."""
    os.lchown(path, OWNER, OWNER)
    if bits is not None:
        path.chmod(bits)
    return path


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

        def grip(*args: str):
            return as_user(OWNER, str(GRIP), *args, cwd=project, env=variables)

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

        # What `apply` will make: a generation whose `home/` and `bin/` link into
        # the store, `current`, and the links of `$HOME` through it.
        generation = state / "generations/1"
        generation.mkdir()
        owned(generation, 0o711)
        for directory in ("home", "home/.config", "home/.config/hello", "bin", "session"):
            (generation / directory).mkdir()
            owned(generation / directory, 0o700 if directory == "session" else 0o711)
        (generation / "home/.config/hello/README").symlink_to(tree / "README")
        (generation / "bin/hello").symlink_to(tree / "bin/hello")
        (generation / "session/env.sh").write_text("export TOKEN=secret\n")
        owned(generation / "session/env.sh", 0o600)
        (generation / "manifest").write_text('{"format": 1, "env": null, "mirrors": [], "slots": []}')
        owned(generation / "manifest", 0o600)
        (state / "current").symlink_to("generations/1")
        deployed = home / ".config/hello/README"
        command = home / ".local/bin/hello"
        for link, target in ((deployed, "current/home/.config/hello/README"), (command, "current/bin/hello")):
            link.parent.mkdir(parents=True, exist_ok=True)
            link.symlink_to(state / target)
        for path in (generation / "home/.config/hello/README", generation / "bin/hello", state / "current",
                     deployed, command):
            owned(path)
        # What `Keep` will make: a displaced private file, sealed like any object.
        kept = state / "private" / ("0" * 64)
        kept.mkdir()
        (kept / "id_ed25519").write_text("key\n")
        owned(kept / "id_ed25519", 0o444)
        owned(kept, 0o555)

        # Another user reads a deployed link and runs a linked command, as they
        # would the files the links replaced, and an environment's command where
        # the store keeps it.
        assert other("cat", str(deployed)).stdout == "hello\n"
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
        secrets = [kept / "id_ed25519", generation / "manifest", generation / "session/env.sh",
                   prepared / "env.sh", prepared / "bin/hello", state / "locks/store", *roots]
        for secret in secrets:
            assert secret.exists() or secret.is_symlink(), secret
            assert other("cat", str(secret)).returncode != 0, secret
        assert denied(str(prepared / "bin/hello"))

        # `chmod 700` closes all of it, and Gripsack leaves the mode alone.
        state.chmod(0o700)
        assert grip("run", "--", "hello").stdout == "hello 1.2.3\n"
        assert mode(state) == 0o700
        for attempt in (["cat", str(deployed)], [str(command)], [str(tree / "bin/hello")],
                        ["cat", str(tree / "README")], ["cat", str(kept / "id_ed25519")]):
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
            assert "chmod go-w" in refused.stderr or "chmod 700" in refused.stderr
            assert mode(directory) == bits
            directory.chmod(restored)
        assert grip("sync").returncode == 0
    finally:
        host.stop()
        shutil.rmtree(base)
