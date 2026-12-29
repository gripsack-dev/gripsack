"""`grip add` and `grip remove` with the real binary (docs/spec/authoring.md, #486, #800)."""
import hashlib
import io
import tarfile
import pytest
from conftest import grip
from github import Github, Release, static_program


@pytest.fixture
def github(tmp_path):
    gh = Github(tmp_path / "github")
    yield gh
    gh.stop()


def make_archive(entries: dict[str, tuple[bytes, int]]) -> bytes:
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode="w:gz") as tar:
        for path, (data, mode) in entries.items():
            info = tarfile.TarInfo(name=path)
            info.size = len(data)
            info.mode = mode
            tar.addfile(info, io.BytesIO(data))
    return buf.getvalue()


def test_add_and_remove_preserve_formatting_and_round_trip(sandbox, github):
    r_hello = github.publish(Release("acme/hello", "hello", "1.0.0"))
    r_bat = github.publish(Release("sharkdp/bat", "bat", "0.26.1"))

    project = sandbox / "proj"
    project.mkdir()
    initial = (
        "# Project tools\n"
        "[tools]\n"
        "hello   = \"github:acme/hello\"\n"
        "existing = \"github:acme/hello\"\n"
    )
    # Wait: give unique names to test alignment cleanly.
    r_fd = github.publish(Release("sharkdp/fd", "fd", "10.2.0"))
    initial = (
        "# Project tools\n"
        "[tools]\n"
        "hello = \"github:acme/hello\"\n"
        "fd    = \"github:sharkdp/fd\"\n"
        "\n"
        "# Environment variables\n"
        "[env]\n"
        "GREETING = \"hi\"\n"
    )
    (project / "gripsack.toml").write_text(initial)
    assert github.run("lock", cwd=project).returncode == 0
    lock_before = (project / "gripsack.lock").read_text()

    # Add using OWNER/REPO shorthand: aligns `=` column and writes explicit `github:`.
    res = github.run("add", "sharkdp/bat", cwd=project)
    assert (res.returncode, res.stdout) == (0, ""), res.stderr
    assert f"       Added bat v0.26.1 ({r_bat.asset})   bat\n" == res.stderr

    after_add = (project / "gripsack.toml").read_text()
    expected = (
        "# Project tools\n"
        "[tools]\n"
        "hello = \"github:acme/hello\"\n"
        "fd    = \"github:sharkdp/fd\"\n"
        "bat   = \"github:sharkdp/bat\"\n"
        "\n"
        "# Environment variables\n"
        "[env]\n"
        "GREETING = \"hi\"\n"
    )
    assert after_add == expected
    assert "name = \"bat\"" in (project / "gripsack.lock").read_text()

    # Added tool runs immediately under --locked.
    ran = github.run("--locked", "run", "--", "bat", cwd=project)
    assert (ran.returncode, ran.stdout) == (0, "bat 0.26.1\n")

    # Remove restores BOTH gripsack.toml and gripsack.lock byte-for-byte!
    rm = github.run("remove", "bat", cwd=project)
    assert (rm.returncode, rm.stdout) == (0, ""), rm.stderr
    assert rm.stderr == "     Removed bat\n"
    assert (project / "gripsack.toml").read_text() == initial
    assert (project / "gripsack.lock").read_text() == lock_before

    # Adding to a new environment creates `[environments.docs.tools]` and says `(new environment)`.
    res_env = github.run("add", "-e", "docs", "github:sharkdp/bat", cwd=project)
    assert res_env.returncode == 0, res_env.stderr
    assert "(new environment)" in res_env.stderr
    assert "[environments.docs.tools]\nbat = \"github:sharkdp/bat\"\n" in (
        project / "gripsack.toml"
    ).read_text()
    assert r_hello.asset and r_fd.asset


def make_release(repo: str, name: str, version: str, extra: dict[str, tuple[bytes, int]]) -> Release:
    rel = Release(repo, name, version)
    entries = {f"{name}-{version}/{name}": (static_program(f"{name} {version}"), 0o755)}
    for k, v in extra.items():
        entries[f"{name}-{version}/{k}"] = v
    rel.archive = make_archive(entries)
    rel.sha256 = hashlib.sha256(rel.archive).hexdigest()
    return rel


# claim: EDIT-4
def test_refused_changes_nothing(sandbox, github):
    # Release with a broken path on v2.0.0 vs v1.0.0 (#800).
    github.publish(make_release("acme/helper", "helper", "1.0.0", {"libhelper.so.1": (b"so1", 0o644)}))

    project = sandbox / "proj"
    project.mkdir()
    manifest = (
        "[tools]\n"
        "helper = \"github:acme/helper@1.0\"\n"
        "\n"
        "[env]\n"
        "HELPER_LIB = { tool = \"helper\", path = \"libhelper.so.1\" }\n"
    )
    (project / "gripsack.toml").write_text(manifest)
    assert github.run("lock", cwd=project).returncode == 0
    lock_before = (project / "gripsack.lock").read_text()

    # `--locked` refuses both `add` and `remove` with E0220.
    for cmd in (["--locked", "add", "github:acme/other"], ["--locked", "remove", "helper"]):
        res = github.run(*cmd, cwd=project)
        assert res.returncode == 2
        assert "error[E0220]" in res.stderr
        assert (project / "gripsack.toml").read_text() == manifest
        assert (project / "gripsack.lock").read_text() == lock_before

    # E0705: cannot remove tool referenced by [env].
    res = github.run("remove", "helper", cwd=project)
    assert res.returncode == 2
    assert "error[E0705]" in res.stderr
    assert (project / "gripsack.toml").read_text() == manifest
    assert (project / "gripsack.lock").read_text() == lock_before

    # E0704: unknown tool with did-you-mean.
    res = github.run("remove", "helpre", cwd=project)
    assert res.returncode == 2
    assert "error[E0704]" in res.stderr
    assert "helper" in res.stderr
    assert (project / "gripsack.toml").read_text() == manifest
    assert (project / "gripsack.lock").read_text() == lock_before

    # E0703: already declared with a different source.
    res = github.run("add", "github:other/helper", cwd=project)
    assert res.returncode == 2
    assert "error[E0703]" in res.stderr
    assert (project / "gripsack.toml").read_text() == manifest
    assert (project / "gripsack.lock").read_text() == lock_before

    # #800: in-place re-pin to v2.0.0 where `libhelper.so.1` is gone refuses with E0126
    # and leaves both gripsack.toml and gripsack.lock byte-identical!
    github.publish(make_release("acme/helper", "helper", "2.0.0", {"libhelper.so.2": (b"so2", 0o644)}))
    res = github.run("add", "github:acme/helper@2.0", cwd=project)
    assert res.returncode == 2
    assert "error[E0126]" in res.stderr
    assert (project / "gripsack.toml").read_text() == manifest
    assert (project / "gripsack.lock").read_text() == lock_before


def test_home_workspace_prints_apply_hint(sandbox, github):
    github.publish(Release("sharkdp/bat", "bat", "0.26.1"))
    dot = sandbox / "dotfiles"
    dot.mkdir()
    assert grip("init", "--home", cwd=dot).returncode == 0

    res = github.run("add", "sharkdp/bat", cwd=dot)
    assert res.returncode == 0, res.stderr
    assert "Added bat" in res.stderr
    assert "run `grip apply` to deploy" in res.stderr

    rm = github.run("remove", "bat", cwd=dot)
    assert rm.returncode == 0, rm.stderr
    assert "Removed bat" in rm.stderr
    assert "run `grip apply` to deploy" in rm.stderr
