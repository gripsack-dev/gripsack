"""Hooks (docs/spec/deploy.md, "Hooks"; D-0038, D-0061): after the convergence,
in name order, at least once for the home they are applied to, again until
they succeed, with the interpreter the first line names.
"""
import os
from pathlib import Path

from conftest import grip
from homes import Dots, apply, plan_check, replace

HOOKS = '[tools]\n\n[files]\n"~/.config/app.toml" = "copy"\n\n[hooks]\nfirst = "hooks/first.sh"\nsecond = "hooks/second.sh"\n'


def counting(dots: Dots, name: str, interpreter: str = "/bin/sh") -> None:
    dots.write(f"hooks/{name}.sh", f'#!{interpreter}\necho {name} >> "$HOME/ran.log"\n')


def ran(home: Path) -> list[str]:
    log = home / "ran.log"
    return log.read_text().split() if log.exists() else []


# claim: DEP-16
def test_repair_runs_every_hook(sandbox):
    dots = Dots(sandbox, HOOKS)
    dots.write("home/.config/app.toml", "a = 1\n")
    counting(dots, "first")
    counting(dots, "second")
    result = apply()
    assert result.returncode == 0, result.stderr
    assert ran(sandbox) == ["first", "second"]
    assert plan_check().returncode == 0
    assert apply().returncode == 0
    assert ran(sandbox) == ["first", "second"], "nothing to do runs no hook"

    # One deployed copy removed: the repair is a convergence from no
    # generation, and every hook runs once.
    (sandbox / ".config/app.toml").unlink()
    assert plan_check().returncode == 1
    result = apply()
    assert result.returncode == 0, result.stderr
    assert (sandbox / ".config/app.toml").read_text() == "a = 1\n"
    assert ran(sandbox) == ["first", "second", "first", "second"]
    assert dots.generations() == [1], "a repair makes no generation"
    assert plan_check().returncode == 0


def test_a_rebuilt_home_runs_every_hook_once(sandbox):
    dots = Dots(sandbox, HOOKS)
    dots.write("home/.config/app.toml", "a = 1\n")
    dots.write("home/.bashrc", "alias ll='ls -l'\n")
    counting(dots, "first")
    counting(dots, "second")
    assert apply().returncode == 0
    # The machine is rebuilt; the state directory survived on its own disk.
    for path in (sandbox / ".bashrc", sandbox / ".config/app.toml", sandbox / "ran.log"):
        path.unlink()
    result = apply()
    assert result.returncode == 0, result.stderr
    assert ran(sandbox) == ["first", "second"]
    assert (sandbox / ".bashrc").read_text() == "alias ll='ls -l'\n"
    assert plan_check().returncode == 0


# claim: DEP-17
def test_failed_hook_runs_again(sandbox):
    dots = Dots(sandbox, '[tools]\n\n[hooks]\nflaky = "hooks/flaky.sh"\n')
    dots.write("home/.bashrc", "x\n")
    dots.write(
        "hooks/flaky.sh",
        '#!/bin/sh\necho run >> "$HOME/ran.log"\ntest -e "$HOME/healed"\n',
    )
    result = apply()
    assert result.returncode == 2
    assert "E0505" in result.stderr and "flaky" in result.stderr
    assert dots.current() == 1, "the generation stands"
    assert plan_check().returncode == 1, "a failed hook is due"
    (sandbox / "healed").write_text("")
    result = apply()
    assert result.returncode == 0, result.stderr
    assert ran(sandbox) == ["run", "run"]
    assert dots.generations() == [1]
    assert apply().returncode == 0
    assert ran(sandbox) == ["run", "run"], "not again once it exited 0"
    assert plan_check().returncode == 0


# claim: HOOK-2
def test_interpreters(sandbox):
    machine = sandbox / "machine"
    machine.mkdir()
    interpreter = machine / "interp"
    interpreter.write_text("#!/bin/sh\nexec /bin/sh \"$@\"\n")
    interpreter.chmod(0o755)
    dots = Dots(sandbox, '[tools]\n\n[hooks]\nsetup = "hooks/setup.sh"\n')
    counting(dots, "setup", str(interpreter))
    result = apply()
    assert result.returncode == 0, result.stderr
    assert ran(sandbox) == ["setup"]
    # The machine's interpreter is upgraded: no hook is due.
    replace(interpreter, "#!/bin/sh\n# upgraded\nexec /bin/sh \"$@\"\n")
    interpreter.chmod(0o755)
    assert plan_check().returncode == 0
    assert apply().returncode == 0
    assert ran(sandbox) == ["setup"]

    # A hook whose interpreter is not on this machine refuses plan and apply
    # before a generation is written, and no hook runs.
    counting(dots, "setup", str(machine / "missing"))
    dots.manifest('[tools]\n\n[hooks]\nalpha = "hooks/alpha.sh"\nsetup = "hooks/setup.sh"\n')
    counting(dots, "alpha")
    for command in (("plan",), ("apply",)):
        result = grip(*command)
        assert result.returncode == 2, result.stderr
        assert "E0513" in result.stderr
    assert dots.generations() == [1]
    assert ran(sandbox) == ["setup"]
