"""`--json` across every reporting command (`#327`, docs/spec/cli.md).

Every reporting command emits strictly one JSON document on stdout in both
success and failure (`{"diagnostics": [...], ...}`) and writes no prose to
stderr. `update --check --json` lists every declared tool once.
"""
import json

import pytest
from conftest import grip
from github import Github, Release
from homes import Dots


@pytest.fixture
def github(tmp_path):
    host = Github(tmp_path / "github")
    yield host
    host.stop()


def parse_one(result, expected_code: int):
    assert result.returncode == expected_code, (result.returncode, result.stdout, result.stderr)
    assert result.stderr == "", f"unexpected stderr under --json: {result.stderr!r}"
    lines = result.stdout.splitlines()
    assert len(lines) == 1, f"expected one JSON line on stdout, got: {result.stdout!r}"
    doc = json.loads(lines[0])
    assert isinstance(doc.get("diagnostics"), list), doc
    return doc


def test_lock_update_sync_env_json(sandbox, github):
    github.publish(Release("acme/alpha", "alpha", "1.0.0"))
    github.publish(Release("acme/beta", "beta", "1.0.0"))
    project = sandbox / "proj"
    project.mkdir()
    (project / "gripsack.toml").write_text(
        '[tools]\nalpha = "github:acme/alpha"\nbeta = "github:acme/beta"\n'
    )

    # check --json (settled vs error)
    doc = parse_one(grip("check", "--json", cwd=project), 0)
    assert doc["diagnostics"] == []

    # lock --check --json: exit 1 with both pending tools
    doc = parse_one(grip("lock", "--check", "--json", cwd=project), 1)
    assert doc["lock"]["format"] == 1
    assert doc["lock"]["check"] is True
    assert doc["lock"]["changed"] is True
    assert [(t["name"], t["action"]) for t in doc["lock"]["tools"]] == [
        ("alpha", "lock"),
        ("beta", "lock"),
    ]

    # lock --json: locks both tools
    doc = parse_one(github.run("lock", "--json", cwd=project), 0)
    assert doc["lock"]["format"] == 1
    assert doc["lock"]["check"] is False
    assert doc["lock"]["changed"] is True
    assert [(t["name"], t["action"], t["new"]) for t in doc["lock"]["tools"]] == [
        ("alpha", "lock", "v1.0.0"),
        ("beta", "lock", "v1.0.0"),
    ]

    # Publish v2.0.0 for alpha only; beta stays at v1.0.0.
    github.publish(Release("acme/alpha", "alpha", "2.0.0"))

    # update --check --json lists EVERY declared tool once (one moved, one unchanged).
    doc = parse_one(github.run("update", "--check", "--json", cwd=project), 1)
    assert doc["update"]["format"] == 1
    assert doc["update"]["check"] is True
    assert doc["update"]["changed"] is True
    assert [(t["name"], t["action"], t["old"], t["new"]) for t in doc["update"]["tools"]] == [
        ("alpha", "update", "v1.0.0", "v2.0.0"),
        ("beta", "unchanged", "v1.0.0", "v1.0.0"),
    ]

    # update --json writes the update and reports every tool once.
    doc = parse_one(github.run("update", "--json", cwd=project), 0)
    assert doc["update"]["check"] is False
    assert doc["update"]["changed"] is True
    assert [t["name"] for t in doc["update"]["tools"]] == ["alpha", "beta"]

    # update --check --json after settling exits 0 and still lists every tool once.
    doc = parse_one(github.run("update", "--check", "--json", cwd=project), 0)
    assert doc["update"]["changed"] is False
    assert [(t["name"], t["action"]) for t in doc["update"]["tools"]] == [
        ("alpha", "unchanged"),
        ("beta", "unchanged"),
    ]

    # sync --json prepares the environment
    doc = parse_one(github.run("sync", "--json", cwd=project), 0)
    assert doc["sync"] == {"format": 1, "environment": "default", "tools": ["alpha", "beta"]}

    # env --json keeps its shipped contract
    doc = parse_one(grip("env", "--json", cwd=project), 0)
    assert doc["environment"] == "default"
    assert doc["prepared"] is True

    # Failure under --json: still one JSON document on stdout, nothing on stderr
    doc = parse_one(grip("sync", "-e", "missing", "--json", cwd=project), 2)
    assert "sync" not in doc
    assert [d["code"] for d in doc["diagnostics"]] == ["E0402"]


def test_home_lifecycle_and_maintenance_json(sandbox):
    dots = Dots(
        sandbox,
        '[tools]\n\n[files]\n"~/.app" = "copy"\n\n[hooks]\ngreet = "hooks/greet.sh"\n',
    )
    dots.write("home/.bashrc", "export X=1\n")
    dots.write("home/.app", "v1\n")
    dots.write("hooks/greet.sh", "#!/bin/sh\ntrue\n")

    # status / generations / doctor / gc before first apply
    doc = parse_one(grip("generations", "--json"), 0)
    assert doc["generations"] == {"format": 1, "generations": []}

    doc = parse_one(grip("status", "--json"), 0)
    assert doc["status"]["format"] == 1
    assert doc["status"]["generation"] is None
    assert doc["status"]["home"]["state"] == "changes"

    doc = parse_one(grip("doctor", "--json"), 0)
    assert doc["doctor"]["format"] == 1
    assert doc["doctor"]["exists"] is False

    doc = parse_one(grip("gc", "--dry-run", "--json"), 0)
    assert doc["gc"]["format"] == 1
    assert doc["gc"]["dry_run"] is True
    assert doc["gc"]["pruned"] == []

    # apply --json creates generation 1 and runs hook
    doc = parse_one(grip("apply", "--json"), 0)
    assert doc["apply"]["format"] == 1
    assert doc["apply"]["environment"] == "default"
    assert doc["apply"]["outcome"] == "applied"
    assert doc["apply"]["generation"] == 1
    assert doc["apply"]["staged"] == 1
    assert doc["apply"]["hooks"]["succeeded"] == ["greet"]

    # generations --json lists generation 1 as current
    doc = parse_one(grip("generations", "--json"), 0)
    assert len(doc["generations"]["generations"]) == 1
    gen1 = doc["generations"]["generations"][0]
    assert (gen1["number"], gen1["environment"], gen1["current"], gen1["reachable"]) == (
        1,
        "default",
        True,
        True,
    )

    # status --json and status PATH --json
    doc = parse_one(grip("status", "--json"), 0)
    assert doc["status"]["generation"] == 1
    assert doc["status"]["environment"] == "default"
    assert doc["status"]["home"]["state"] == "settled"

    doc = parse_one(grip("status", "~/.bashrc", "--json"), 0)
    assert doc["status"]["format"] == 1
    assert doc["status"]["destination"] == "~/.bashrc"
    assert doc["status"]["managed"] is True
    assert doc["status"]["generation"] == 1
    assert doc["status"]["mode"] == "link"
    assert doc["status"]["layer"] == "default"

    # Make generation 2 and 3, then rollback --json to generation 2
    dots.write("home/.bashrc", "export X=2\n")
    doc = parse_one(grip("apply", "--json"), 0)
    assert doc["apply"]["generation"] == 2

    dots.write("home/.bashrc", "export X=3\n")
    doc = parse_one(grip("apply", "--json"), 0)
    assert doc["apply"]["generation"] == 3

    doc = parse_one(grip("rollback", "2", "--json"), 0)
    assert doc["rollback"]["format"] == 1
    assert doc["rollback"]["generation"] == 2

    # gc --dry-run --json and gc --json: keeps newest (3) and current (2), prunes 1
    doc = parse_one(grip("gc", "--dry-run", "--keep", "1", "--json"), 0)
    assert doc["gc"]["dry_run"] is True
    assert doc["gc"]["pruned"] == [1]
    assert doc["gc"]["kept"]["generations"] == [2, 3]
    assert doc["gc"]["kept"]["current"] == 2
    assert doc["gc"]["kept"]["generation_objects"] > 0

    # gc --dry-run text reports what stays and why, by root (#792).
    dry_text = grip("gc", "--dry-run", "--keep", "1")
    assert dry_text.returncode == 0, dry_text.stderr
    assert "Kept by generations 2 to 3 (current 2):" in dry_text.stderr

    doc = parse_one(grip("gc", "--keep", "1", "--json"), 0)
    assert doc["gc"]["dry_run"] is False
    assert doc["gc"]["pruned"] == [1]

    # doctor --store --json and doctor --repair --json
    doc = parse_one(grip("doctor", "--store", "--json"), 0)
    assert doc["doctor"]["exists"] is True
    assert doc["doctor"]["store"] is True
    assert doc["doctor"]["repair"] is False
    assert doc["doctor"]["findings"] == 0
    assert doc["doctor"]["repaired"] is None

    doc = parse_one(grip("doctor", "--repair", "--json"), 0)
    assert doc["doctor"]["repair"] is True
    assert doc["doctor"]["repaired"] is not None

    # Failing hook under apply --json: exit 3, E0505 in diagnostics AND apply payload present
    dots.write("hooks/greet.sh", "#!/bin/sh\nexit 1\n")
    doc = parse_one(grip("apply", "--json"), 3)
    assert [d["code"] for d in doc["diagnostics"] if d["severity"] == "error"] == ["E0505"]
    assert doc["apply"]["hooks"]["failed"][0]["name"] == "greet"

    # Refused rollback --json: exit 2, one JSON doc on stdout, empty stderr
    doc = parse_one(grip("rollback", "99", "--json"), 2)
    assert "rollback" not in doc
    assert [d["code"] for d in doc["diagnostics"]] == ["E0503"]
