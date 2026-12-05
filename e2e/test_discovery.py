"""Workspace discovery (docs/spec/cli.md): the nearest `gripsack.toml` at or above the
current directory or `-C DIR`, else the home workspace; `--home` skips the search.
"""
import json
import os
import shutil
import subprocess
import tempfile
from pathlib import Path

import pytest
from conftest import GRIP, grip

GOOD = '[tools]\nripgrep = "github:BurntSushi/ripgrep"\n'
BAD = '[tools]\nfish = "npm:fish"\n'


def write(directory, text):
    directory.mkdir(parents=True, exist_ok=True)
    (directory / "gripsack.toml").write_text(text)
    return directory


def file_of(result):
    """The file `check --json` blames: which workspace was used."""
    return json.loads(result.stdout)["diagnostics"][0]["file"]


def test_the_nearest_file_is_found_from_any_depth(sandbox):
    project = write(sandbox / "project", BAD)
    deep = project / "one/two/three"
    deep.mkdir(parents=True)
    result = grip("check", cwd=deep)
    assert result.returncode == 2
    # Started below the workspace, the file is shown by its whole path.
    assert result.stderr.startswith(f"error[E0104]: unknown source `npm:`\n --> {project}/gripsack.toml:2:8\n")
    assert grip("check", cwd=project).stderr.startswith("error[E0104]: unknown source `npm:`\n --> gripsack.toml:2:8\n")

    # A workspace inside another is nearer.
    inner = write(project / "one/two", GOOD)
    assert grip("check", cwd=deep).returncode == 0
    assert grip("check", cwd=inner).returncode == 0
    assert grip("check", cwd=project / "one").returncode == 2


def test_dash_c_is_where_the_search_starts(sandbox):
    project = write(sandbox / "project", BAD)
    (project / "src/deep").mkdir(parents=True)
    other = write(sandbox / "other", GOOD)
    assert grip("-C", str(project / "src/deep"), "check", cwd=other).returncode == 2
    assert grip("check", "-C", str(other), cwd=project).returncode == 0
    # Relative to the current directory, and through `..`.
    assert grip("-C", "src/deep", "check", "--json", cwd=project).returncode == 2
    assert file_of(grip("-C", "../project/src", "check", "--json", cwd=other)) == f"{project}/gripsack.toml"
    # A link to the directory is that directory.
    (sandbox / "link").symlink_to(project / "src")
    assert file_of(grip("-C", str(sandbox / "link/deep"), "check", "--json", cwd=other)) == f"{project}/gripsack.toml"

    result = grip("-C", str(sandbox / "absent"), "check", cwd=other)
    assert result.returncode == 2
    assert result.stderr.startswith(f"error[E0404]: no workspace found: `{sandbox}/absent` cannot be read")


def test_outside_a_project_the_home_workspace_is_used(sandbox):
    home = write(sandbox / ".config/gripsack", BAD)
    outside = sandbox / "elsewhere/deep"
    outside.mkdir(parents=True)
    result = grip("check", "--json", cwd=outside)
    assert result.returncode == 2
    assert file_of(result) == f"{home}/gripsack.toml"

    # A project wins over it; `--home` skips the project.
    project = write(sandbox / "project", GOOD)
    assert grip("check", cwd=project).returncode == 0
    result = grip("--home", "check", "--json", cwd=project)
    assert result.returncode == 2
    assert file_of(result) == f"{home}/gripsack.toml"
    assert grip("check", "--home", "-C", str(project), cwd=outside).returncode == 2


def test_the_home_workspace_is_usually_a_link_to_a_repository(sandbox, monkeypatch):
    dotfiles = write(sandbox / "dotfiles", BAD)
    (sandbox / ".config").mkdir()
    (sandbox / ".config/gripsack").symlink_to("../dotfiles")
    outside = sandbox / "elsewhere"
    outside.mkdir()
    assert file_of(grip("check", "--json", cwd=outside)) == f"{dotfiles}/gripsack.toml"
    assert file_of(grip("check", "--json", cwd=sandbox / ".config/gripsack")) == "gripsack.toml"

    # XDG_CONFIG_HOME says where it is.
    xdg = write(sandbox / "xdg/gripsack", GOOD).parent
    monkeypatch.setenv("XDG_CONFIG_HOME", str(xdg))
    assert grip("check", cwd=outside).returncode == 0
    assert grip("check", "--home", cwd=dotfiles).returncode == 0


def test_workspace_link_chain_names_the_first_link_only_when_lookup_fails(sandbox):
    project = write(sandbox / "project", GOOD)
    (project / "nested").mkdir()
    alias = sandbox / "alias"
    alias.symlink_to("second")
    second = sandbox / "second"
    second.symlink_to("project")
    start = alias / "nested"
    assert grip("-C", str(start), "check").returncode == 0

    second.unlink()
    second.symlink_to(project / "gripsack.toml")
    result = grip("-C", str(start), "check", "--json")
    assert result.returncode == 2
    diagnostic, = json.loads(result.stdout)["diagnostics"]
    assert diagnostic["code"] == "E0404"
    assert f"through symlink `{alias}`" in diagnostic["message"]
    assert "physical path" in diagnostic["help"] and "-C DIR" in diagnostic["help"]


def test_broken_home_link_is_reported_only_when_home_is_needed(sandbox):
    project = write(sandbox / "project", GOOD)
    link = sandbox / ".config/gripsack"
    link.parent.mkdir()
    link.symlink_to("../missing")
    result = grip("--home", "check", cwd=project)
    assert result.returncode == 2
    assert f"through symlink `{link}`" in result.stderr
    assert "physical path" in result.stderr
    assert grip("check", cwd=project).returncode == 0


def test_with_neither_one_error_says_how_to_create_either(sandbox):
    outside = sandbox / "elsewhere"
    outside.mkdir()
    for args in (["check"], ["check", "--home"]):
        result = grip(*args, cwd=outside)
        assert result.returncode == 2
        assert result.stdout == ""
        lines = result.stderr.splitlines()
        assert len(lines) == 3 and lines[1] == " |", result.stderr
        assert lines[0].startswith("error[E0404]: no workspace found: ")
        assert f"no home workspace at `{sandbox}/.config/gripsack`" in lines[0]
        assert "= help: run `grip init" in lines[2] and "grip init --home" in lines[2]
    # `--home` in a project does not fall back to the project.
    project = write(sandbox / "project", GOOD)
    assert grip("check", cwd=project).returncode == 0
    assert grip("check", "--home", cwd=project).returncode == 2


# claim: CLI-8
@pytest.mark.skipif(os.geteuid() != 0, reason="needs root to become another user")
def test_a_workspace_below_a_directory_another_user_cannot_list(sandbox):
    """`/home` at `0711`: a user who may pass through a directory and not list
    it finds the workspace below it (#547)."""
    user = 65534  # nobody
    # Not under `tmp_path`, which only its owner enters.
    base = Path(tempfile.mkdtemp(prefix="gripsack-e2e-", dir="/tmp"))
    try:
        base.chmod(0o755)
        closed = base / "home"
        project = write(closed / "u/project", BAD)
        deep = project / "src/deep"
        deep.mkdir(parents=True)
        for directory in (closed / "u", project, project / "src", deep):
            os.chown(directory, user, user)
        closed.chmod(0o711)

        def as_user(*args: str, cwd: Path) -> subprocess.CompletedProcess:
            environment = {"HOME": str(closed / "u"), "PATH": os.environ["PATH"]}
            return subprocess.run([str(GRIP), *args], cwd=cwd, env=environment, user=user, group=user,
                                  extra_groups=[], capture_output=True, text=True, timeout=60, check=False)

        # The user cannot list `home`, and the workspace above the start is found.
        listing = subprocess.run(["ls", str(closed)], user=user, group=user, extra_groups=[],
                                 capture_output=True, check=False)
        assert listing.returncode != 0
        result = as_user("check", cwd=deep)
        assert result.returncode == 2
        assert result.stderr.startswith(f"error[E0104]: unknown source `npm:`\n --> {project}/gripsack.toml:2:8\n")
        # No project: the home workspace, below the same directory.
        write(closed / "u/.config/gripsack", GOOD)
        elsewhere = closed / "u/elsewhere"
        elsewhere.mkdir()
        assert as_user("check", cwd=elsewhere).returncode == 0
    finally:
        shutil.rmtree(base)
