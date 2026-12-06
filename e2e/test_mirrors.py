"""Download mirrors (docs/spec/store.md, "Download mirrors": `MIR-5`).

The fake of `github.py` is GitHub, a file host, a git host and a Conda
channel behind a proxy, and MIRROR is a mirror of all four. One machine locks
and fetches from upstream. A second machine reaches only the mirror: the
proxy refuses a tunnel to any upstream host. Its home workspace routes every
upstream through the mirror, and `apply` makes that the machine's rule; a
project there locks and fetches through it and ends with the same lock and
the same store. A third machine's mirror serves other bytes: nothing is
unpacked or published, and the diagnostic names the rule. A redirect is
routed by the rules too: upstream's answer may send a download to another
upstream host, which the machine asks from the mirror (#566).
"""
import io
import os
import shutil
import tarfile
from pathlib import Path

import pytest
from conda import HELPER, Channel, Package
from github import API, CONDA, FILES, GIT, MIRROR, STORAGE, WEB, Github, Release, Site

UPSTREAM = {API, WEB, FILES, GIT, CONDA}

MIRRORS = """[mirrors]
"https://github.com/" = "https://mirror.corp.example/github/"
"https://api.github.com/" = "https://mirror.corp.example/api/"
"https://downloads.example.org/" = "https://mirror.corp.example/files/"
"https://git.example.org/" = "https://mirror.corp.example/git/"
"https://conda.example.org/" = "https://mirror.corp.example/conda/"
"https://storage.corp.example/" = "https://mirror.corp.example/storage/"
"""


@pytest.fixture
def github(tmp_path):
    github = Github(tmp_path / "github")
    yield github
    github.stop()


def script_archive(name: str, line: str | None = None) -> bytes:
    """A tar with the command `bin/NAME`, a script that prints `line`, else its name."""
    archive = io.BytesIO()
    with tarfile.open(fileobj=archive, mode="w") as tar:
        content = f'#!/bin/sh\necho "{line or name}"\n'.encode()
        info = tarfile.TarInfo(f"bin/{name}")
        info.size, info.mode = len(content), 0o755
        tar.addfile(info, io.BytesIO(content))
    return archive.getvalue()


def machine(root: Path) -> dict[str, str]:
    """The variables of a machine whose home is `root`."""
    root.mkdir(parents=True, exist_ok=True)
    return {"HOME": str(root), "GRIPSACK_HOME": str(root / ".local/share/gripsack"),
            "GRIPSACK_CONDA_HELPER": HELPER}


def store(env: dict[str, str]) -> set[str]:
    found = Path(env["GRIPSACK_HOME"]) / "store"
    return set(os.listdir(found)) if found.exists() else set()


def staged(env: dict[str, str]) -> list[str]:
    found = Path(env["GRIPSACK_HOME"]) / "staging"
    return os.listdir(found) if found.exists() else []


def project(root: Path, manifest: str, lock: str | None = None) -> Path:
    root.mkdir(parents=True)
    (root / "gripsack.toml").write_text(manifest)
    if lock is not None:
        (root / "gripsack.lock").write_text(lock)
    return root


def behind_the_mirror(github: Github, env: dict[str, str]) -> None:
    """A home workspace whose rules send every upstream to MIRROR, applied:
    its generation holds the machine's mirrors."""
    dots = Path(env["HOME"]) / "dots"
    dots.mkdir()
    (dots / "gripsack.toml").write_text(f"[tools]\n\n{MIRRORS}")
    for args in (("init", "--home"), ("apply",)):
        result = github.run(*args, cwd=dots, env=env)
        assert result.returncode == 0, (args, result.stderr)
    generation = Path(env["GRIPSACK_HOME"]) / "current" / "manifest"
    assert "https://mirror.corp.example/github/" in generation.read_text()


# claim: MIR-5
def test_same_bytes_or_refused(sandbox, github):
    github.publish(Release("acme/hello", "hello", "1.2.0"))
    plain = github.serve(FILES, "/tools/plain.tar", script_archive("plain"))
    repository, _ = github.repository("acme/repo", {"bin/repo": (b'#!/bin/sh\necho "repo"\n', True)})
    tools = (
        '[defaults]\nglibc = "2.28"\n\n[tools]\n'
        'hello = "github:acme/hello"\n'
        f'plain = "url:{plain}"\n'
        f'repo = {{ git = "{repository}", bin = ["repo"] }}\n'
    )
    printed = {"hello": "hello 1.2.0\n", "plain": "plain\n", "repo": "repo\n"}
    if os.path.exists(HELPER):
        greet = Package("greet", "1.0", {"bin/greet": (b"#!/bin/sh\necho greetings\n", 0o755)})
        channel = Channel(Site(github, CONDA), [greet])
        tools += f'greet = {{ conda = "greet", channels = ["{channel.url}"] }}\n'
        printed["greet"] = "greetings\n"
    for prefix, host in [("/github/", WEB), ("/api/", API), ("/files/", FILES), ("/git/", GIT),
                         ("/conda/", CONDA)]:
        github.mirror(prefix, host)

    # Upstream: the lock and the store of a machine that reaches every host.
    first = machine(sandbox / "first")
    direct = project(sandbox / "first/api", tools)
    for args in (("lock",), ("sync",)):
        result = github.run(*args, cwd=direct, env=first, timeout=180)
        assert result.returncode == 0, (args, result.stderr)
    lock = (direct / "gripsack.lock").read_text()
    objects = store(first)
    alone = project(sandbox / "first/plain", f'[tools]\nplain = "url:{plain}"\n')
    assert github.run("lock", cwd=alone, env=first).returncode == 0
    assert "mirror.corp.example" not in lock

    # Inside: only the mirror answers. The same lock and the same store,
    # and no tunnel to an upstream host was even asked for.
    github.unreachable = set(UPSTREAM)
    inside = machine(sandbox / "inside") | {"GH_TOKEN": "canary-token"}
    behind_the_mirror(github, inside)
    tunnels, requests = len(github.tunnels), len(github.requests)
    api = project(sandbox / "inside/api", tools)
    for args in (("lock",), ("sync",)):
        result = github.run(*args, cwd=api, env=inside, timeout=180)
        assert result.returncode == 0, (args, result.stderr)
    assert (api / "gripsack.lock").read_text() == lock
    assert store(inside) == objects
    assert set(github.tunnels[tunnels:]) == {MIRROR}
    asked = github.requests[requests:]
    assert asked and {host for host, _, _, _ in asked} == {MIRROR}
    # A mirror never receives a token, also when one is set.
    assert not any(token for _, _, token, _ in asked)
    for command, said in printed.items():
        result = github.run("--locked", "run", "--", command, cwd=api, env=inside)
        assert (result.returncode, result.stdout) == (0, said), (command, result.stderr)

    # Locking for a tool upstream alone has: the mirror has no release list
    # for it, and the diagnostic names the rule and says where to lock.
    github.publish(Release("acme/other", "other", "2.0.0"))
    del github.mirrored["/api/"]
    elsewhere = project(sandbox / "inside/other", '[tools]\nother = "github:acme/other"\n')
    result = github.run("lock", cwd=elsewhere, env=inside)
    assert result.returncode == 2 and "error[E0305]" in result.stderr, result.stderr
    assert '"https://api.github.com/" = "https://mirror.corp.example/api/"' in result.stderr
    assert "lock where upstream is reachable, and use `--locked` here" in result.stderr
    github.mirror("/api/", API)

    # Other bytes: the mirror of a third machine serves another archive for
    # the `url:` tool. Refused with the rule named; nothing is unpacked or
    # published, and upstream is not asked instead.
    github.serve(MIRROR, "/files/tools/plain.tar", script_archive("plain", "not plain"))
    third = machine(sandbox / "third")
    behind_the_mirror(github, third)
    tunnels = len(github.tunnels)
    clone = project(sandbox / "third/plain", f'[tools]\nplain = "url:{plain}"\n',
                    (alone / "gripsack.lock").read_text())
    result = github.run("--locked", "sync", cwd=clone, env=third)
    assert result.returncode == 2 and "error[E0301]" in result.stderr, result.stderr
    assert "https://mirror.corp.example/files/tools/plain.tar" in result.stderr
    assert '"https://downloads.example.org/" = "https://mirror.corp.example/files/"' in result.stderr
    assert store(third) == set() and staged(third) == []
    assert set(github.tunnels[tunnels:]) == {MIRROR}

    # Apply's preparation of the same locked tool must preserve the digest
    # refusal and its mirror-specific help, not report a state directory error.
    dots = Path(third["HOME"]) / "dots"
    (dots / "gripsack.toml").write_text(f'[tools]\nplain = "url:{plain}"\n\n{MIRRORS}')
    shutil.copyfile(clone / "gripsack.lock", dots / "gripsack.lock")
    current = Path(third["GRIPSACK_HOME"]) / "current"
    previous = os.readlink(current)
    applied = github.run("apply", "--locked", cwd=dots, env=third)
    assert applied.returncode == 2 and "error[E0301]" in applied.stderr, applied.stderr
    assert "upstream is never asked instead" in applied.stderr
    assert os.readlink(current) == previous
    assert store(third) == set() and staged(third) == []
    assert set(github.tunnels[tunnels:]) == {MIRROR}
    shutil.rmtree(clone)


# claim: MIR-5
def test_a_redirect_goes_through_the_mirror(sandbox, github):
    """A file host that redirects to a storage host. Behind the mirror, the
    mirror passes the redirect on as upstream gave it, and the machine asks
    the target from the mirror as well: the proxy refuses the storage host."""
    moved = github.serve(STORAGE, "/moved.tar", script_archive("moved"))
    url = f"https://{FILES}/tools/moved.tar"
    github.redirect(FILES, "/tools/moved.tar", moved)
    for prefix, host in [("/files/", FILES), ("/storage/", STORAGE)]:
        github.mirror(prefix, host)

    first = machine(sandbox / "first")
    direct = project(sandbox / "first/moved", f'[tools]\nmoved = "url:{url}"\n')
    for args in (("lock",), ("sync",)):
        result = github.run(*args, cwd=direct, env=first)
        assert result.returncode == 0, (args, result.stderr)
    assert STORAGE in github.tunnels
    objects = store(first)

    github.unreachable = set(UPSTREAM) | {STORAGE}
    inside = machine(sandbox / "inside")
    behind_the_mirror(github, inside)
    tunnels, requests = len(github.tunnels), len(github.requests)
    clone = project(sandbox / "inside/moved", f'[tools]\nmoved = "url:{url}"\n',
                    (direct / "gripsack.lock").read_text())
    result = github.run("--locked", "sync", cwd=clone, env=inside)
    assert result.returncode == 0, result.stderr
    assert store(inside) == objects
    assert set(github.tunnels[tunnels:]) == {MIRROR}
    asked = [(host, path) for host, path, _, _ in github.requests[requests:]]
    assert asked == [(MIRROR, "/files/tools/moved.tar"), (MIRROR, "/storage/moved.tar")], asked
    result = github.run("--locked", "run", "--", "moved", cwd=clone, env=inside)
    assert (result.returncode, result.stdout) == (0, "moved\n"), result.stderr
