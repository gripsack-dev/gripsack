"""`grip self-update` against the fake GitHub of `github.py` (docs/spec/cli.md).

Self-update reaches GitHub through `Net`, like every other request: the
newest release from the API's `releases/latest`, the archive and its
`.sha256` sidecar from github.com, all through the `CONNECT` proxy that
`HTTPS_PROXY` names, trusting the authority `SSL_CERT_FILE` names
(docs/spec/store.md, #520). The release's `grip` is a script that prints its
version, as `fake_release.py` builds it for the installer.
"""
import hashlib
import json
import shutil
import subprocess

import pytest
from conftest import GRIP
from fake_release import TARGET, peer, tarball
from github import API, WEB, Github

REPO = "gripsack-dev/gripsack"
LATEST = f"/repos/{REPO}/releases/latest"


@pytest.fixture
def github(tmp_path):
    github = Github(tmp_path / "github")
    yield github
    github.stop()


@pytest.fixture
def exe(sandbox):
    path = sandbox / "bin/grip"
    path.parent.mkdir()
    shutil.copyfile(GRIP.resolve(), path)
    path.chmod(0o755)
    return path


def current_version(exe) -> str:
    return subprocess.run([str(exe), "--version"], capture_output=True, text=True, check=True).stdout.split()[1]


def publish(github, version: str, *, latest: bool = True, corrupt_checksum: bool = False,
            prerelease: bool = False):
    """The release `core-vVERSION`: its archive and sidecar on github.com,
    and the API's `releases/latest` naming it when `latest`."""
    name = f"gripsack-{version}-{TARGET}.tar.gz"
    data = tarball(version)
    digest = "0" * 64 if corrupt_checksum else hashlib.sha256(data).hexdigest()
    base = f"/{REPO}/releases/download/core-v{version}/{name}"
    github.serve(WEB, base, data)
    github.serve(WEB, base + ".sha256", f"{digest}  {name}\n".encode())
    if latest:
        answer = {"tag_name": f"core-v{version}", "draft": False, "prerelease": prerelease}
        github.serve(API, LATEST, json.dumps(answer).encode())


def downloads(github) -> list[str]:
    return [path for _, path, _, _ in github.requests if path.endswith(".tar.gz")]


def leftovers(exe) -> list[str]:
    """What is beside the binary, but for the lock's file."""
    return [p.name for p in exe.parent.iterdir() if p.name != exe.name and not p.name.endswith(".flock")]


def self_update(exe, github, sandbox, *args, env=None, trust=True):
    environment = {"HOME": str(sandbox), "GRIPSACK_HOME": str(sandbox / ".local/share/gripsack"),
                   "PATH": "/usr/bin:/bin", **(env or {})}
    return subprocess.run([str(exe), "self-update", *args], env=github.environment(environment, trust=trust),
                          capture_output=True, text=True, timeout=120)


def test_replaces_an_older_binary_through_the_proxy(github, exe, sandbox):
    publish(github, "99.0.0")
    result = self_update(exe, github, sandbox)
    assert result.returncode == 0, result.stderr
    assert exe.read_bytes() == peer("99.0.0")
    assert {host for host, _, _, _ in github.requests} == {API, WEB}
    assert leftovers(exe) == []


def test_the_api_alone_gets_the_token(github, exe, sandbox):
    publish(github, "99.0.0")
    result = self_update(exe, github, sandbox, env={"GH_TOKEN": "canary"})
    assert result.returncode == 0, result.stderr
    carried = {(host, path) for host, path, token, _ in github.requests if token}
    assert carried == {(API, LATEST)}


def test_an_untrusted_authority_is_refused(github, exe, sandbox):
    publish(github, "99.0.0")
    before = exe.read_bytes()
    result = self_update(exe, github, sandbox, trust=False)
    assert result.returncode != 0
    assert "latest release" in result.stderr
    assert exe.read_bytes() == before


def test_check_reports_without_replacing(github, exe, sandbox):
    publish(github, "99.0.0")
    before = exe.read_bytes()
    result = self_update(exe, github, sandbox, "--check")
    # A newer release is the difference a `--check` exits 1 for (docs/spec/cli.md).
    assert result.returncode == 1, result.stderr
    assert "99.0.0" in result.stdout
    assert exe.read_bytes() == before
    assert not downloads(github)


def test_same_version_is_a_no_op_without_reinstall(github, exe, sandbox):
    current = current_version(exe)
    publish(github, current)
    before = exe.read_bytes()
    # A candidate build is a pre-release, which only `--version` names.
    result = self_update(exe, github, sandbox, *(["--version", current] if "-" in current else []))
    assert result.returncode == 0, result.stderr
    assert "is current" in result.stdout
    assert exe.read_bytes() == before
    assert not downloads(github)


def test_checksum_mismatch_preserves_the_installed_binary(github, exe, sandbox):
    publish(github, "99.0.0", corrupt_checksum=True)
    before = exe.read_bytes()
    result = self_update(exe, github, sandbox)
    assert result.returncode != 0
    assert "checksum mismatch" in result.stderr
    assert exe.read_bytes() == before
    assert leftovers(exe) == []


def test_a_pre_release_is_installed_only_when_named(github, exe, sandbox):
    publish(github, "99.0.0-rc.10", prerelease=True)
    before = exe.read_bytes()
    result = self_update(exe, github, sandbox)
    assert result.returncode != 0, result.stdout
    assert "pre-release" in result.stderr
    assert exe.read_bytes() == before
    result = self_update(exe, github, sandbox, "--version", "99.0.0-rc.10")
    assert result.returncode == 0, result.stderr
    assert exe.read_bytes() == peer("99.0.0-rc.10")


def test_check_refuses_an_unpublished_explicit_version(github, exe, sandbox):
    """#379: a requested version is not a published one."""
    publish(github, "99.0.0")
    before = exe.read_bytes()
    result = self_update(exe, github, sandbox, "--check", "--version", "99.99.99")
    assert result.returncode != 0, result.stdout
    assert "not found" in result.stderr
    assert "available" not in result.stdout
    assert exe.read_bytes() == before
    assert not downloads(github)


def test_check_reports_a_published_explicit_version(github, exe, sandbox):
    publish(github, "99.0.0")
    publish(github, "98.0.0", latest=False)
    result = self_update(exe, github, sandbox, "--check", "--version", "98.0.0")
    assert result.returncode == 1, result.stderr
    assert "98.0.0 available" in result.stdout
    assert not downloads(github)


def test_an_older_explicit_version_is_refused(github, exe, sandbox):
    publish(github, "0.0.1", latest=False)
    before = exe.read_bytes()
    result = self_update(exe, github, sandbox, "--version", "0.0.1")
    assert result.returncode != 0, result.stdout
    assert "does not downgrade" in result.stderr
    assert exe.read_bytes() == before


def test_check_with_unreachable_metadata_never_claims_availability(github, exe, sandbox):
    github.refuse = True
    for extra in ([], ["--version", "99.0.0"]):
        result = self_update(exe, github, sandbox, "--check", *extra)
        assert result.returncode != 0, result.stdout
        assert "available" not in result.stdout
