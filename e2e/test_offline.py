"""A settled lock and a filled store need no network (docs/spec/lock.md, `LOCK-10`)."""
import pytest
from github import Github, Release


@pytest.fixture
def github(tmp_path):
    github = Github(tmp_path / "github")
    yield github
    github.stop()


# claim: LOCK-10
def test_refusing_server(sandbox, github):
    github.publish(Release("acme/hello", "hello", "1.2.0"))
    github.publish(Release("acme/extra", "extra", "9.0.0"))
    api = sandbox / "api"
    api.mkdir()
    (api / "gripsack.toml").write_text(
        '[tools]\nhello = "github:acme/hello"\n\n[environments.cpp.tools]\nextra = "github:acme/extra"\n')
    assert github.run("sync", "-e", "cpp", cwd=api).returncode == 0
    lock = (api / "gripsack.lock").read_bytes()

    # From here every connection is refused, and each one would be counted:
    # the proxy is the only way out.
    github.refuse = True
    tunnels, requests = len(github.tunnels), len(github.requests)
    commands = [
        (["check"], ""),
        (["check", "--locked"], ""),
        (["lock"], ""),
        (["lock", "--check"], ""),
        (["--locked", "lock"], ""),
        (["sync"], ""),
        (["--locked", "sync", "-e", "cpp"], ""),
        (["run", "--", "hello"], "hello 1.2.0\n"),
        (["--locked", "run", "-e", "cpp", "--", "extra"], "extra 9.0.0\n"),
    ]
    for command, stdout in commands:
        result = github.run(*command, cwd=api)
        assert (result.returncode, result.stdout, result.stderr) == (0, stdout, ""), command
    assert len(github.tunnels) == tunnels
    assert len(github.requests) == requests
    assert (api / "gripsack.lock").read_bytes() == lock

    # The count is not vacuous: a command that must ask is refused there.
    result = github.run("update", cwd=api)
    assert result.returncode == 2 and "error[E0305]" in result.stderr
    assert len(github.tunnels) > tunnels
    assert (api / "gripsack.lock").read_bytes() == lock
