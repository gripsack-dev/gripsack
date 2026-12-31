"""A tool on another GitHub (docs/spec/lock.md, `LOCK-13`; store.md, Credentials)."""
import shutil
import tomllib

import pytest
from github import API, ENTERPRISE, WEB, Github, Release

CANARY = "ghp-canary-enterprise-0123456789"
PUBLIC = "ghp-canary-public-0123456789"


@pytest.fixture
def github(tmp_path):
    github = Github(tmp_path / "github")
    yield github
    github.stop()


# claim: LOCK-13
def test_enterprise_release(sandbox, github):
    release = github.publish(Release("acme/hello", "hello", "1.2.0"), host=ENTERPRISE)
    # github.com has a repository of the same name with a newer release:
    # a request that went there would lock it.
    github.publish(Release("acme/hello", "hello", "9.9.9"))
    tokens = {"GH_HOST": ENTERPRISE, "GH_ENTERPRISE_TOKEN": CANARY, "GH_TOKEN": PUBLIC}
    api = sandbox / "api"
    api.mkdir()
    (api / "gripsack.toml").write_text(
        f'[tools]\nhello = {{ github = "acme/hello", host = "{ENTERPRISE}" }}\n')

    result = github.run("lock", cwd=api, env=tokens)
    assert (result.returncode, result.stdout) == (0, ""), result.stderr
    assert result.stderr == f"      Locked hello v1.2.0 ({release.asset})   hello\n"
    # Listed and fetched from that host's API, with a token, the asset asked
    # for as bytes; no other host saw a connection.
    route = f"/api/v3/repos/acme/hello/releases/assets/{release.id}"
    assert [(host, path.split("?")[0], token) for host, path, token, _ in github.requests] == [
        (ENTERPRISE, "/api/v3/repos/acme/hello/releases", True),
        (ENTERPRISE, route, True),
    ]
    assert github.requests[1][3] == "application/octet-stream"
    assert set(github.tunnels) == {ENTERPRISE}

    # The lock: the host, the asset's number, upstream's URL composed as for
    # github.com, and the same digests the bytes have anywhere.
    text = (api / "gripsack.lock").read_text()
    [tool] = tomllib.loads(text)["pin"]
    assert (tool["source"], tool["host"]) == ("github:acme/hello", ENTERPRISE)
    assert tool["linux-x86_64"] == {
        "version": "v1.2.0",
        "inferred": ["asset", "strip", "bin", "abi"],
        "trust_grade": "upstream_digest",
        "url": release.download(ENTERPRISE),
        "asset_id": release.id,
        "sha256": release.sha256,
        "tree": release.tree,
        "strip": 1,
        "bin": {"hello": "hello"},
    }
    for secret in (CANARY, PUBLIC):
        assert secret not in text and secret not in result.stderr

    # A second machine fetches it from the lock: the same route, checked
    # against the same digests, and again no other host.
    second = sandbox / "second"
    clone = second / "api"
    clone.mkdir(parents=True)
    for name in ("gripsack.toml", "gripsack.lock"):
        shutil.copy(api / name, clone / name)
    machine = {"HOME": str(second), "GRIPSACK_HOME": str(second / ".local/share/gripsack"), **tokens}
    asked = len(github.requests)
    result = github.run("--locked", "run", "--", "hello", cwd=clone, env=machine)
    assert (result.returncode, result.stdout, result.stderr) == (0, "hello 1.2.0\n", "")
    assert [(host, path, token, accept) for host, path, token, accept in github.requests[asked:]] == [
        (ENTERPRISE, route, True, "application/octet-stream"),
    ]
    store = second / ".local/share/gripsack/store"
    assert [entry.name for entry in store.iterdir()] == [release.tree]
    assert API not in github.tunnels and WEB not in github.tunnels

    # Other bytes at the route are not the lock's: refused before unpacking.
    third = sandbox / "third"
    machine = {"HOME": str(third), "GRIPSACK_HOME": str(third / ".local/share/gripsack"), **tokens}
    release.archive = Release("acme/hello", "hello", "6.6.6").archive
    result = github.run("--locked", "sync", cwd=clone, env=machine)
    assert result.returncode == 2
    assert "error[E0301]" in result.stderr, result.stderr
    assert release.sha256 in result.stderr
    assert list((third / ".local/share/gripsack/store").iterdir()) == []
    for secret in (CANARY, PUBLIC):
        assert secret not in result.stderr
