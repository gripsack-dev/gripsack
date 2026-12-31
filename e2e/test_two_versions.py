"""Two versions of one tool in one lock, and who vouches for each pin (#943)."""
import json

import pytest
from github import FILES, WEB, Github, Release

MANIFEST = """\
[environments.py311.tools]
python = "github:acme/python@3.11"

[environments.py312.tools]
python = "github:acme/python@3.12"
"""


@pytest.fixture
def github(tmp_path):
    site = Github(tmp_path / "github")
    try:
        yield site
    finally:
        site.stop()


@pytest.fixture
def workspace(sandbox, github):
    for version in ("3.11.9", "3.12.4"):
        github.publish(Release("acme/python", "python", version))
    directory = sandbox / "workspace"
    directory.mkdir()
    (directory / "gripsack.toml").write_text(MANIFEST)
    return directory


def said(github, workspace, environment):
    made = github.run("run", "--locked", "-e", environment, "--", "python", cwd=workspace)
    assert made.returncode == 0, made.stderr
    return made.stdout.strip()


# claim: LOCK-26
def test_two_versions_run_side_by_side(workspace, github):
    made = github.run("lock", cwd=workspace)
    assert made.returncode == 0, made.stderr
    lock = workspace / "gripsack.lock"
    text = lock.read_text()
    assert text.count("[[pin]]\nname = \"python\"\n") == 2
    assert github.run("lock", "--check", cwd=workspace).returncode == 0
    assert said(github, workspace, "py311") == "python 3.11.9"
    assert said(github, workspace, "py312") == "python 3.12.4"

    # A newer 3.12 moves one pin and not the other.
    github.publish(Release("acme/python", "python", "3.12.5"))
    moved = github.run("update", cwd=workspace)
    assert moved.returncode == 0, moved.stderr
    assert moved.stderr.count("Updated python") == 1, moved.stderr
    assert said(github, workspace, "py311") == "python 3.11.9"
    assert said(github, workspace, "py312") == "python 3.12.5"

    # Without the second declaration its pin leaves the lock.
    manifest = workspace / "gripsack.toml"
    manifest.write_text(MANIFEST.split("\n\n")[0] + "\n")
    assert github.run("lock", cwd=workspace).returncode == 0
    assert lock.read_text().count("[[pin]]") == 1
    assert "3.11.9" in lock.read_text()


# claim: LOCK-27
def test_the_grade_of_every_pin_is_reviewed(workspace, github):
    signed = github.publish(Release("acme/signed", "signed", "1.0.0"))
    github.serve(WEB, f"/acme/signed/releases/download/v1.0.0/{signed.asset}.sha256",
                 f"{signed.sha256}  {signed.asset}\n".encode())
    plain = Release("acme/plain", "plain", "1.0.0")
    url = github.serve(FILES, "/plain.tar.gz", plain.archive)
    manifest = workspace / "gripsack.toml"
    manifest.write_text(f'[tools]\nsigned = "github:acme/signed"\nplain = "url:{url}"\n\n{MANIFEST}')
    made = github.run("lock", cwd=workspace)
    assert made.returncode == 0, made.stderr

    checked = github.run("update", "--check", "--json", cwd=workspace)
    assert checked.returncode == 0, checked.stdout + checked.stderr
    tools = json.loads(checked.stdout)["update"]["tools"]
    assert sorted((tool["name"], tool["trust_grade"]) for tool in tools) == [
        ("plain", "mirror_tofu"),
        ("python", "upstream_digest"),
        ("python", "upstream_digest"),
        ("signed", "attested"),
    ]

    # A checksum that says something else refuses the download.
    github.serve(WEB, f"/acme/signed/releases/download/v1.0.0/{signed.asset}.sha256", b"0" * 64)
    before = (workspace / "gripsack.lock").read_bytes()
    refused = github.run("update", "signed", cwd=workspace)
    assert refused.returncode == 2 and "E0301" in refused.stderr, refused.stderr
    assert (workspace / "gripsack.lock").read_bytes() == before
