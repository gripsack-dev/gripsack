"""`grip plan --check` (docs/spec/cli.md, `CLI-7`): 0 exactly when an apply
at that moment would create no generation, write nothing and run no hook.
"""
from conftest import grip
from homes import Dots, apply, plan_check, root_warning


def snapshot(root):
    """Every name below `root` with its inode, mode and mtime; the lock
    files a command takes are not what it writes."""
    found = {}
    for path in sorted(root.rglob("*")):
        if "/locks" in str(path):
            continue
        stat = path.lstat()
        found[str(path)] = (stat.st_ino, stat.st_mode, stat.st_mtime_ns)
    return found


# claim: CLI-7
def test_agrees_with_apply(sandbox):
    dots = Dots(sandbox, '[tools]\n\n[files]\n"~/.app" = "copy"\n\n[hooks]\nh = "hooks/h.sh"\n')
    dots.write("home/.bashrc", "x\n")
    dots.write("home/.app", "a\n")
    dots.write("hooks/h.sh", "#!/bin/sh\ntrue\n")
    steps = [
        lambda: None,
        lambda: None,
        lambda: (sandbox / ".app").unlink(),
        lambda: dots.write("home/.bashrc", "y\n"),
        lambda: None,
    ]
    for step in steps:
        step()
        before = snapshot(sandbox)
        checked = plan_check()
        assert checked.returncode in (0, 1), checked.stderr
        assert snapshot(sandbox) == before, "plan --check wrote"
        generations = dots.generations()
        result = apply()
        assert result.returncode == 0, result.stderr
        if checked.returncode == 0:
            assert dots.generations() == generations
            assert result.stderr == root_warning()
            assert snapshot(sandbox) == before, "plan --check said 0, and apply wrote"
        else:
            assert snapshot(sandbox) != before, "plan --check said 1, and apply wrote nothing"
    assert plan_check().returncode == 0


def test_plan_json_is_the_plan(sandbox):
    """`grip plan --json`: the plan itself, format 1 (docs/spec/cli.md), and nothing written."""
    import json

    dots = Dots(sandbox, '[tools]\n\n[files]\n"~/.app" = "copy"\n"~/.profile" = "block"\n')
    dots.write("home/.bashrc", "x\n")
    dots.write("home/.app", "a\n")
    dots.write("home/.profile", "export A=1\n")
    dots.write("home/bin/run", "#!/bin/sh\n", 0o755)
    (sandbox / ".app").write_text("mine\n")
    before = snapshot(sandbox)
    result = grip("plan", "--json")
    assert result.returncode == 0, result.stderr
    assert snapshot(sandbox) == before, "plan --json wrote"
    assert result.stderr == ""
    found = json.loads(result.stdout)
    assert found["diagnostics"] == []
    plan = found["plan"]
    assert {key: plan[key] for key in ("format", "environment", "new_generation", "pending", "nothing", "hooks",
                                      "unprobed")} == {
        "format": 1, "environment": "default", "new_generation": True, "pending": False, "nothing": False,
        "hooks": [], "unprobed": []}
    by = {entry["destination"]: entry for entry in plan["destinations"]}
    assert by["~/.bashrc"] == {"destination": "~/.bashrc", "action": "install", "mode": "link", "kind": "file",
                               "source": "home/.bashrc", "tool": None, "takes_over": False, "unprobed": False}
    assert by["~/bin/run"]["kind"] == "executable"
    assert by["~/.profile"]["mode"] == "block"
    # A foreign file without consent: the apply would refuse it.
    assert (by["~/.app"]["action"], by["~/.app"]["mode"]) == ("drift", "copy")

    # Applied with the take-over, every destination is listed with nothing to do.
    assert apply("--take-over").returncode == 0
    plan = json.loads(grip("plan", "--json").stdout)["plan"]
    assert plan["nothing"] is True and plan["new_generation"] is False
    assert {entry["action"] for entry in plan["destinations"]} == {"nothing"}
    assert len(plan["destinations"]) == 4

    # A removal between two planned sources must not consume the next source.
    (dots.root / "home/.bashrc").unlink()
    result = grip("plan", "--json")
    assert result.returncode == 0, result.stderr
    rows = json.loads(result.stdout)["plan"]["destinations"]
    assert [(row["destination"], row["kind"], row["source"]) for row in rows] == [
        ("~/.app", "file", "home/.app"),
        ("~/.bashrc", None, None),
        ("~/.profile", "file", "home/.profile"),
        ("~/bin/run", "executable", "home/bin/run"),
    ]


def _drvfs_base():
    """Find a writable directory on a real WSL drvfs (9p without metadata) mount, if present."""
    import os
    from pathlib import Path

    override = os.environ.get("GRIPSACK_E2E_DRVFS_DIR")
    if override:
        candidate = Path(override)
        if candidate.is_dir() and os.access(candidate, os.W_OK):
            return candidate
    try:
        mounts = Path("/proc/mounts").read_text()
    except OSError:
        return None
    for line in mounts.splitlines():
        parts = line.split()
        if len(parts) < 4:
            continue
        target, fstype, opts = parts[1], parts[2], parts[3]
        if fstype != "9p" or "drvfs" not in opts or "metadata" in opts.split(","):
            continue
        for sub in ("Temp", "Windows/Temp", ""):
            candidate = Path(target) / sub if sub else Path(target)
            if candidate.is_dir() and os.access(candidate, os.R_OK | os.W_OK | os.X_OK):
                return candidate
    return None


def test_drvfs_settles_after_apply(sandbox):
    """On a real drvfs mount without permission bits, `plan --check` exits 0 after `apply` (#578)."""
    import json
    import shutil
    import tempfile
    from pathlib import Path

    import pytest

    base = _drvfs_base()
    if base is None:
        pytest.skip("no writable drvfs mount without metadata available")
    scratch = Path(tempfile.mkdtemp(prefix="gripsack-drvfs-", dir=base))
    try:
        dest = scratch / "app.ini"
        dots = Dots(sandbox, f'[tools]\n\n[files]\n"{dest}" = {{ copy = "files/app.ini" }}\n')
        dots.write("files/app.ini", "a = 1\n")
        applied = apply()
        assert applied.returncode == 0, applied.stderr
        assert dest.read_text() == "a = 1\n"
        # After one apply, `$GRIPSACK_HOME/modeless` records `scratch`, so
        # `plan --check` exits 0 and `plan --json` reports nothing unprobed.
        checked = plan_check()
        assert checked.returncode == 0, checked.stderr
        plan = json.loads(grip("plan", "--json").stdout)["plan"]
        assert plan["nothing"] is True, plan
        assert plan["unprobed"] == [], plan
        assert [row["unprobed"] for row in plan["destinations"]] == [False]
        # Editing the file on drvfs is still caught as drift.
        dest.write_text("a = 2\n")
        assert plan_check().returncode == 1
        plan = json.loads(grip("plan", "--json").stdout)["plan"]
        assert plan["destinations"][0]["action"] == "drift"
        assert plan["destinations"][0]["unprobed"] is False
    finally:
        shutil.rmtree(scratch, ignore_errors=True)
