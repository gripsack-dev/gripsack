"""Behind a proxy that re-signs TLS (docs/spec/store.md, "Credentials and the
network's settings": `NET-5`).

The fake of `github.py` is that network: every host is reached through a
`CONNECT` proxy, and what answers inside the tunnel presents a certificate
signed by an authority of the proxy's own. `SSL_CERT_FILE` names that
authority. With it the release list, the download, the Conda solve and
download (by the real helper, when the image has it) and the `git` checkout
all succeed; without it each fails and names the certificate.
"""
import io
import os
import shutil
import tarfile

import pytest
from conda import HELPER, Channel, Package
from github import API, CONDA, FILES, GIT, WEB, Github, Release, Site

# The helper the debug build is given; without one there is no Conda tool.
HELPED = {"GRIPSACK_CONDA_HELPER": HELPER}


@pytest.fixture
def github(tmp_path):
    github = Github(tmp_path / "github")
    yield github
    github.stop()


def script_archive(name: str) -> bytes:
    """A tar with the command `bin/NAME`, a script that prints its name."""
    archive = io.BytesIO()
    with tarfile.open(fileobj=archive, mode="w") as tar:
        content = f'#!/bin/sh\necho "{name}"\n'.encode()
        info = tarfile.TarInfo(f"bin/{name}")
        info.size, info.mode = len(content), 0o755
        tar.addfile(info, io.BytesIO(content))
    return archive.getvalue()


# claim: NET-5
def test_intercepting_proxy(sandbox, github):
    github.publish(Release("acme/hello", "hello", "1.2.0"))
    plain = github.serve(FILES, "/tools/plain.tar", script_archive("plain"))
    repository, commit = github.repository(
        "acme/repo", {"bin/repo": (b'#!/bin/sh\necho "repo"\n', True)})
    # One workspace for each way to the network, so that each fails alone.
    sources = {
        "hello": ('hello = "github:acme/hello"', "hello 1.2.0\n", {API, WEB}),
        "plain": (f'plain = "url:{plain}"', "plain\n", {FILES}),
        "repo": (f'repo = {{ git = "{repository}", bin = ["repo"] }}', "repo\n", {GIT}),
    }
    # A failure of the helper is its own code; the others are `E0305`.
    codes = {name: "E0305" for name in sources}
    if os.path.exists(HELPER):
        greet = Package("greet", "1.0", {"bin/greet": (b"#!/bin/sh\necho greetings\n", 0o755)})
        channel = Channel(Site(github, CONDA), [greet])
        sources["greet"] = (f'greet = {{ conda = "greet", channels = ["{channel.url}"] }}', "greetings\n",
                            {CONDA})
        codes["greet"] = "E0307"
    workspaces = {}
    for name, (line, _, _) in sources.items():
        workspaces[name] = sandbox / name
        workspaces[name].mkdir()
        (workspaces[name] / "gripsack.toml").write_text(f"[tools]\n{line}\n")

    # With the authority: the release list and the download, the `url:`
    # download, the Conda solve and download, and git's `ls-remote` and
    # `fetch`, each through the proxy.
    for name, (_, printed, hosts) in sources.items():
        tunnels = len(github.tunnels)
        result = github.run("run", "--", name, cwd=workspaces[name], env=HELPED, timeout=180)
        assert (result.returncode, result.stdout) == (0, printed), result.stderr
        assert set(github.tunnels[tunnels:]) == hosts, name
    assert f'rev = "{commit}"' in (workspaces["repo"] / "gripsack.lock").read_text()
    # git spoke its own protocol with the fake: the list of references and
    # the pack, both inside the tunnel.
    asked = [(target.split("?")[0], headers.get("User-Agent", ""))
             for (host, target, _, _), headers in zip(github.requests, github.headers) if host == GIT]
    assert {target for target, _ in asked} == {"/acme/repo.git/info/refs", "/acme/repo.git/git-upload-pack"}
    assert all(agent.startswith("git/") for _, agent in asked)
    # Inside a tunnel every request is written as to the origin.
    assert all(target.startswith("/") for _, target, _, _ in github.requests)

    # Without the authority, on a machine that has nothing yet. Locking:
    # the release list, the `url:` download and git's `ls-remote` are each
    # refused at the handshake, and the failure names the certificate.
    answered = len(github.requests)
    second = sandbox / "second"
    machine = {"HOME": str(second), "GRIPSACK_HOME": str(second / ".local/share/gripsack"), **HELPED}
    for name in sources:
        fresh = second / f"lock-{name}"
        fresh.mkdir(parents=True)
        shutil.copy(workspaces[name] / "gripsack.toml", fresh / "gripsack.toml")
        tunnels = len(github.tunnels)
        result = github.run("lock", cwd=fresh, env=machine, trust=False, timeout=180)
        assert result.returncode == 2 and f"error[{codes[name]}]" in result.stderr, (name, result.stderr)
        assert "certificate" in result.stderr, (name, result.stderr)
        assert not (fresh / "gripsack.lock").exists()
        # It did go to the proxy: the tunnel was opened and then refused.
        assert len(github.tunnels) > tunnels, name
    # Fetching from a lock: the download of the release, the `url:`
    # download and git's `fetch`.
    for name in sources:
        clone = second / name
        clone.mkdir()
        for file in ("gripsack.toml", "gripsack.lock"):
            shutil.copy(workspaces[name] / file, clone / file)
        tunnels = len(github.tunnels)
        result = github.run("--locked", "sync", cwd=clone, env=machine, trust=False, timeout=180)
        assert result.returncode == 2 and f"error[{codes[name]}]" in result.stderr, (name, result.stderr)
        assert "certificate" in result.stderr, (name, result.stderr)
        assert len(github.tunnels) > tunnels, name
    # Nothing was sent inside a tunnel whose certificate was refused, and
    # nothing reached the store.
    assert len(github.requests) == answered
    assert list((second / ".local/share/gripsack/store").iterdir()) == []

    # The same machine with the authority: all three are fetched.
    for name, (_, printed, _) in sources.items():
        result = github.run("--locked", "run", "--", name, cwd=second / name, env=machine, timeout=180)
        assert (result.returncode, result.stdout, result.stderr) == (0, printed, ""), name
