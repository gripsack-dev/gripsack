"""`grip plan --check` (docs/spec/cli.md, `CLI-7`): 0 exactly when an apply
at that moment would create no generation, write nothing and run no hook.
"""
from conftest import grip
from homes import Dots, apply, plan_check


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
            assert result.stderr == ""
            assert snapshot(sandbox) == before, "plan --check said 0, and apply wrote"
        else:
            assert snapshot(sandbox) != before, "plan --check said 1, and apply wrote nothing"
    assert plan_check().returncode == 0
