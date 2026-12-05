"""The release artifact and matched helper on the offline dotfiles fixture (#485).

Set GRIPSACK_BIN and GRIPSACK_E2E_CONDA_HELPER to test release bytes. No request
leaves loopback. Registration is explicit: a clone alone is not the home
workspace on current releases (#588).
"""
import json
import os
from pathlib import Path
from stat import S_IMODE

import pytest
from conda import HELPER
from dotfiles import checkout, commands, world
from envs import tree_digest
from github import ANACONDA, API, MIRROR, WEB, Github


class Machine:
    def __init__(self, github, home):
        home.mkdir()
        self.github = github
        self.home = home
        self.dots = home / "dots"
        self.state = home / "state"
        self.env = {"HOME": str(home), "GRIPSACK_HOME": str(self.state), "GRIPSACK_CONDA_HELPER": HELPER}

    def grip(self, *args, error=None):
        result = self.github.run(*args, cwd=self.dots, env=self.env, stdin="")
        if error is None:
            assert result.returncode == 0, (args, result.stderr)
        else:
            assert result.returncode == 2 and f"error[{error}]" in result.stderr, (args, result.stderr)
        return result

    def seed(self):
        originals = {".bashrc": (0o640, b"# original shell\nexport A=1\n"),
                     ".profile": (0o600, b"# original login\n"),
                     ".config/nvim/lazy-lock.json": (0o600, b'{"original":true}\n'),
                     ".config/bat/config": (0o664, b"original colors\n")}
        for name, (mode, text) in originals.items():
            path = self.home / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(text)
            path.chmod(mode)
        link = self.home / ".config/tmux/tmux.conf"
        link.parent.mkdir(parents=True)
        link.symlink_to("../personal.conf")
        return originals, link

    def hooks(self):
        return (self.home / ".cache/gripsack-hooks.log").read_text().splitlines()

    def deployed(self):
        plan = json.loads(self.grip("plan", "--json").stdout)["plan"]
        assert plan["nothing"]
        snapshot = {}
        for entry in plan["destinations"]:
            name = entry["destination"]
            path = self.home / name[2:] if name.startswith("~/") else Path(name)
            body = (path.read_bytes() if path.is_file() else
                    {str(f.relative_to(path)): f.read_bytes() for f in path.rglob("*") if f.is_file()})
            snapshot[name] = (os.readlink(path) if path.is_symlink() else None, S_IMODE(path.stat().st_mode), body)
        return snapshot


@pytest.fixture
def locked(sandbox):
    fake = Github(sandbox / "servers")
    try:
        releases = world(fake)
        author = Machine(fake, sandbox / "author")
        checkout(author.home)
        author.grip("lock")
        yield fake, releases, (author.dots / "gripsack.lock").read_bytes()
    finally:
        fake.stop()


def test_rollback_restores_the_foreign_home(sandbox, locked):
    fake, _, lock = locked
    machine = Machine(fake, sandbox / "owner")
    originals, link = machine.seed()
    machine.dots.mkdir()
    (machine.dots / "gripsack.toml").write_text("[tools]\n")
    machine.grip("init", "--home")
    machine.grip("apply", "--yes")
    machine.grip("rollback", error="E0503")  # Only the empty managed generation exists.

    checkout(machine.home)
    (machine.dots / "gripsack.lock").write_bytes(lock)
    machine.grip("apply", "--locked", "--yes", "--take-over")
    assert {p.name for p in (machine.home / ".local/bin").iterdir()} == commands()
    assert machine.hooks() == ["clangd-gcc15"]
    before = machine.deployed()
    for name in (".bashrc", ".profile"):
        assert originals[name][1] in (machine.home / name).read_bytes()
        assert (machine.home / name).read_bytes().count(b">>> gripsack ") == 1
    assert (machine.home / ".config/nvim/lazy-lock.json").read_bytes() != originals[".config/nvim/lazy-lock.json"][1]
    assert os.readlink(link) != "../personal.conf"
    again = machine.grip("apply", "--locked", "--yes")
    assert not (again.stdout or again.stderr)
    assert machine.hooks() == ["clangd-gcc15"] and machine.deployed() == before
    machine.grip("plan", "--check")
    machine.grip("rollback", "1")
    for name, (mode, body) in originals.items():
        path = machine.home / name
        assert not path.is_symlink() and (S_IMODE(path.stat().st_mode), path.read_bytes()) == (mode, body)
    assert os.readlink(link) == "../personal.conf"
    assert all(not os.path.lexists(machine.home / ".local/bin" / name) for name in commands())
    assert (machine.dots / "gripsack.lock").read_bytes() == lock


def test_new_machines_and_mirrors(sandbox, locked):
    fake, releases, lock = locked
    stores = {}
    for case, environment, mirrored in [("direct", "space", False), ("desktop", "desktop", False),
                                        ("mirror", "space", True), ("laptop", "laptop", True)]:
        machine = Machine(fake, sandbox / case)
        checkout(machine.home, mirrors=case != "direct")
        machine.seed()
        (machine.dots / "gripsack.lock").write_bytes(lock)
        machine.grip("init", "--home")
        checked = machine.grip("check")
        assert not (checked.stdout or checked.stderr)
        fake.unreachable = {WEB, API, ANACONDA} if mirrored else set()
        start, tunnels = len(fake.requests), len(fake.tunnels)
        machine.grip("apply", environment, "--locked", "--yes", "--take-over")
        assert set(fake.tunnels[tunnels:]) == ({MIRROR} if mirrored else {WEB, ANACONDA})
        assert all("/repodata." not in path and "/releases?" not in path for _, path, _, _ in fake.requests[start:])
        assert {p.name for p in (machine.home / ".local/bin").iterdir()} == commands()
        assert sorted(machine.hooks()) == (["clangd-gcc15"] if case == "desktop" else ["clangd-gcc15", "secrets"])
        snapshot = machine.deployed()
        hooks, requests = machine.hooks(), len(fake.requests)
        again = machine.grip("apply", environment, "--locked", "--yes", "--take-over")
        assert not (again.stdout or again.stderr)
        machine.grip("plan", "--check")
        assert machine.deployed() == snapshot and machine.hooks() == hooks and len(fake.requests) == requests
        assert os.readlink(machine.state / "current") == "generations/1"
        store = machine.state / "store"
        for rel in releases.values():
            tree = store / rel.tree
            files = {str(p.relative_to(tree)): (p.read_bytes(), bool(p.stat().st_mode & 0o100))
                     for p in tree.rglob("*") if p.is_file()}
            assert tree_digest(files) == rel.tree
        stores[case] = {p.name for p in store.iterdir()}
        if case == "laptop":
            machine.grip("apply", "space", "--locked", "--yes")
            machine.grip("apply", "laptop", "--locked", "--yes")
            assert machine.deployed() == snapshot
            for name in (".bashrc", ".profile"):
                assert (machine.home / name).read_bytes().count(b">>> gripsack ") == 1
        assert (machine.dots / "gripsack.lock").read_bytes() == lock
    # Compare the same environment, not different machines' overlay files.
    assert stores["direct"] == stores["mirror"]

    machine = Machine(fake, sandbox / "different-bytes")
    checkout(machine.home)
    (machine.dots / "gripsack.lock").write_bytes(lock)
    originals, _ = machine.seed()
    machine.grip("init", "--home")
    path = releases["atuin"].download().removeprefix(f"https://{WEB}/")
    fake.serve(MIRROR, f"/github/{path}", b"not the pinned archive")
    tunnels = len(fake.tunnels)
    refused = machine.grip("apply", "space", "--locked", "--yes", "--take-over", error="E0301")
    assert "upstream is never asked instead" in refused.stderr
    assert set(fake.tunnels[tunnels:]) == {MIRROR}
    assert not os.path.lexists(machine.state / "current")
    assert (machine.dots / "gripsack.lock").read_bytes() == lock
    for name, (mode, body) in originals.items():
        path = machine.home / name
        assert not path.is_symlink() and (S_IMODE(path.stat().st_mode), path.read_bytes()) == (mode, body)
