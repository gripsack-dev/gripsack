"""Hooks (docs/spec/deploy.md, "Hooks"; D-0038, D-0061): after the convergence,
in name order, at least once for the home they are applied to, again until
they succeed, with the interpreter the first line names.
"""
import json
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
# claim: DEP-49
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
    # generation, and both `plan` (text and JSON) and `apply` agree that every
    # hook runs again (#789), without `plan` mutating home or hook receipts.
    (sandbox / ".config/app.toml").unlink()
    hooks_before = {
        path.name: path.read_bytes() for path in (dots.state / "hooks").iterdir()
    }
    plan_json = json.loads(grip("plan", "--json").stdout)["plan"]
    assert plan_json["new_generation"] is False
    assert plan_json["nothing"] is False
    assert plan_json["hooks"] == ["first", "second"], plan_json
    plan_text = grip("plan")
    assert plan_text.returncode == 0, plan_text.stderr
    assert "  run hook first\n" in plan_text.stderr
    assert "  run hook second\n" in plan_text.stderr
    assert not (sandbox / ".config/app.toml").exists()
    assert {
        path.name: path.read_bytes() for path in (dots.state / "hooks").iterdir()
    } == hooks_before
    assert plan_check().returncode == 1
    result = apply()
    assert result.returncode == 0, result.stderr
    assert "Applied generation 1 again" in result.stderr
    assert (sandbox / ".config/app.toml").read_text() == "a = 1\n"
    assert ran(sandbox) == ["first", "second", "first", "second"]
    assert dots.generations() == [1], "a repair makes no generation"
    assert plan_check().returncode == 0
    final_plan = json.loads(grip("plan", "--json").stdout)["plan"]
    assert final_plan["nothing"] is True and final_plan["hooks"] == []


# claim: DEP-50
def test_an_edited_copy_runs_no_hook(sandbox):
    """#805: an edited copy on an unchanged manifest is drift, not a repair.
    `apply` reports the drift without writing `pending`, printing
    `Applied generation N again`, forgetting hook records or running hooks;
    a drifted copy plus a missing copy is still a repair."""
    manifest = (
        '[tools]\n\n[files]\n'
        '"~/.config/app.toml" = "copy"\n'
        '"~/.config/other.toml" = "copy"\n\n'
        '[hooks]\n'
        'first = "hooks/first.sh"\n'
        'second = "hooks/second.sh"\n'
    )
    dots = Dots(sandbox, manifest)
    dots.write("home/.config/app.toml", "a = 1\n")
    dots.write("home/.config/other.toml", "b = 1\n")
    counting(dots, "first")
    counting(dots, "second")
    assert apply().returncode == 0
    assert ran(sandbox) == ["first", "second"]
    assert apply().returncode == 0
    assert ran(sandbox) == ["first", "second"]

    # Edit one copy: `plan` shows drift and no due hooks, `plan --check` exits 1,
    # and repeated applies report E0501 without repairing or running any hook.
    (sandbox / ".config/app.toml").write_text("a = 2 # mine\n")
    hooks_before = {
        path.name: path.read_bytes() for path in (dots.state / "hooks").iterdir()
    }
    plan_json = json.loads(grip("plan", "--json").stdout)["plan"]
    assert plan_json["new_generation"] is False
    assert plan_json["nothing"] is False
    assert plan_json["hooks"] == [], plan_json
    assert plan_check().returncode == 1

    for _ in range(2):
        result = apply()
        assert result.returncode == 0, result.stderr
        assert "E0501" in result.stderr
        assert "Applied generation 1 again" not in result.stderr
        assert "Ran hook" not in result.stderr
        assert ran(sandbox) == ["first", "second"]
        assert dots.current() == 1 and dots.generations() == [1]
        assert not (dots.state / "pending").exists()
        assert {
            path.name: path.read_bytes() for path in (dots.state / "hooks").iterdir()
        } == hooks_before

    # Contrast: a single previously-failed hook on an unchanged drifted home
    # retries only that hook, not both.
    (dots.state / "hooks/second").unlink()
    retry_plan = json.loads(grip("plan", "--json").stdout)["plan"]
    assert retry_plan["hooks"] == ["second"], retry_plan
    retried = apply()
    assert retried.returncode == 0, retried.stderr
    assert "Applied generation 1 again" not in retried.stderr
    assert ran(sandbox) == ["first", "second", "second"]

    # A drifted copy plus a removed copy IS a repair: `plan` lists both hooks,
    # `apply` puts back the missing copy, keeps the drifted copy and runs both hooks.
    (sandbox / ".config/other.toml").unlink()
    repair_plan = json.loads(grip("plan", "--json").stdout)["plan"]
    assert repair_plan["new_generation"] is False
    assert repair_plan["hooks"] == ["first", "second"], repair_plan
    repaired = apply()
    assert repaired.returncode == 0, repaired.stderr
    assert "E0501" in repaired.stderr
    assert "Applied generation 1 again" in repaired.stderr
    assert (sandbox / ".config/app.toml").read_text() == "a = 2 # mine\n"
    assert (sandbox / ".config/other.toml").read_text() == "b = 1\n"
    assert ran(sandbox) == ["first", "second", "second", "first", "second"]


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
    assert result.returncode == 3, result.stderr
    assert "E0505" in result.stderr and "flaky" in result.stderr
    assert dots.current() == 1, "the generation stands"
    status = grip("status")
    assert status.returncode == 0, status.stderr
    assert status.stdout.startswith("Generation 1 of `default`")
    assert plan_check().returncode == 1, "a failed hook is due"
    (sandbox / "healed").write_text("")
    result = apply()
    assert result.returncode == 0, result.stderr
    assert ran(sandbox) == ["run", "run"]
    assert dots.generations() == [1]
    assert apply().returncode == 0
    assert ran(sandbox) == ["run", "run"], "not again once it exited 0"
    assert plan_check().returncode == 0


def test_refused_apply_is_not_a_hook_failure(sandbox):
    dots = Dots(sandbox, '[hooks]\nh = "hooks/h.sh"\n')
    counting(dots, "h")
    dots.write("home/.bashrc", "wanted\n")
    (sandbox / ".bashrc").write_text("mine\n")
    result = apply()
    assert result.returncode == 2 and "E0501" in result.stderr, result.stderr
    assert dots.current() is None and ran(sandbox) == []
    assert (sandbox / ".bashrc").read_text() == "mine\n"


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


def test_hook_finds_vendor_command_but_prefers_deployed_command(sandbox, monkeypatch):
    dots = Dots(sandbox, '[tools]\nscripts = { path = "tools", bin = ["pick"] }\n'
                '[hooks]\nprobe = "probe.sh"\n')
    dots.write("tools/bin/pick", "#!/bin/sh\necho deployed\n", 0o755)
    dots.write("probe.sh", '#!/bin/sh -e\nvendor_only > "$HOME/ran.log"\npick >> "$HOME/ran.log"\n')
    vendor = sandbox / "vendor-bin"
    vendor.mkdir()
    for name in ("vendor_only", "pick"):
        command = vendor / name
        command.write_text("#!/bin/sh\necho vendor\n")
        command.chmod(0o755)
    monkeypatch.setenv("PATH", str(vendor))
    result = apply()
    assert result.returncode == 0, result.stderr
    assert ran(sandbox) == ["vendor", "deployed"]


def test_hook_launch_environment(sandbox, monkeypatch):
    dots = Dots(sandbox, '[env]\nTERM = "workspace-term"\nUSER = "workspace-user"\n'
                '[hooks]\nprobe = { run = "probe.sh", env = { USER = "hook-user" } }\n')
    dots.write("probe.sh", '#!/bin/sh\n/usr/bin/env -0 > "$HOME/hook.env"\necho ran >> "$HOME/ran.log"\n')
    inherited = {
        "USER": "caller-user", "LOGNAME": "caller-login", "TERM": "caller-term",
        "LANG": "C", "LC_MESSAGES": "C", "LC_TIME": "POSIX",
        "SSH_AUTH_SOCK": str(sandbox / "first-agent.sock"),
        "XDG_RUNTIME_DIR": str(sandbox / "first-runtime"),
        "DBUS_SESSION_BUS_ADDRESS": f"unix:path={sandbox}/first-bus",
        "HTTPS_PROXY": "http://user:proxy-canary@corp.example:8080",
        "https_proxy": "http://corp.example:8081", "ALL_PROXY": "http://corp.example:8082",
        "all_proxy": "http://corp.example:8083", "NO_PROXY": "upper.example", "no_proxy": "lower.example",
        "SSL_CERT_FILE": str(sandbox / "ca.pem"), "SSL_CERT_DIR": str(sandbox / "roots"),
    }
    excluded = ("GH_TOKEN", "GITHUB_ENTERPRISE_TOKEN", "LD_LIBRARY_PATH", "WORKSPACE_PASSWORD",
                "HTTP_PROXY", "GIT_SSH_COMMAND")
    # The recording hook must never see real credentials, even under a regression.
    for name in list(os.environ):
        if name not in ("HOME", "GRIPSACK_HOME"):
            monkeypatch.delenv(name)
    for name, value in inherited.items():
        monkeypatch.setenv(name, value)
    for name in excluded:
        monkeypatch.setenv(name, "excluded-canary")
    monkeypatch.setenv("PATH", "/opt/corp/bin")

    result = apply()
    assert result.returncode == 0, result.stderr
    entries = (sandbox / "hook.env").read_bytes().decode().split("\0")
    observed = dict(entry.split("=", 1) for entry in entries if entry)
    expected = inherited | {
        "USER": "hook-user", "TERM": "workspace-term", "HOME": str(sandbox),
        "PWD": str(sandbox), "GRIP_ENV": "default",
        "PATH": f"{sandbox}/.local/bin:/usr/local/bin:/usr/bin:/bin:/opt/corp/bin",
    }
    assert expected.items() <= observed.items()
    assert not observed.keys() & {*excluded, "GRIPSACK_HOME"}
    markers = (b"proxy-canary", b"excluded-canary", b"first-agent.sock", b"first-runtime", b"first-bus")
    output = (result.stdout + result.stderr).encode()
    assert not any(marker in output for marker in markers)
    for root in (dots.root, dots.state):
        for path in root.rglob("*"):
            if path.is_file() and not path.is_symlink():
                content = path.read_bytes()
                assert not any(marker in content for marker in markers), path

    monkeypatch.setenv("SSH_AUTH_SOCK", str(sandbox / "another-agent.sock"))
    monkeypatch.setenv("XDG_RUNTIME_DIR", str(sandbox / "another-runtime"))
    monkeypatch.setenv("DBUS_SESSION_BUS_ADDRESS", f"unix:path={sandbox}/another-bus")
    monkeypatch.delenv("HTTPS_PROXY")
    assert plan_check().returncode == 0
    assert apply().returncode == 0
    assert ran(sandbox) == ["ran"]
    assert dots.generations() == [1]


WATCHING = (
    '[tools]\n\n[hooks]\nmerge = { run = "hooks/merge.sh", '
    'watch = ["inputs/settings.json", "inputs/fragments/**"] }\n'
)


# claim: DEP-29
def test_a_hook_is_due_when_a_watched_input_changes(sandbox):
    dots = Dots(sandbox, WATCHING)
    dots.write("home/.bashrc", "x\n")
    dots.write(
        "hooks/merge.sh",
        '#!/bin/sh\necho merge >> "$HOME/ran.log"\ntest ! -e "$HOME/broken"\n',
    )
    dots.write("inputs/settings.json", "{}\n")
    dots.write("inputs/fragments/a.json", "a\n")
    dots.write("notes.md", "unrelated\n")
    assert apply().returncode == 0
    assert apply().returncode == 0
    assert ran(sandbox) == ["merge"]
    assert plan_check().returncode == 0
    generations = dots.generations()

    # Unwatched edits, and a watched file rewritten with the same bytes and
    # another mode, change nothing.
    dots.write("notes.md", "changed\n")
    dots.write("inputs/other.txt", "x\n")
    dots.write("inputs/settings.json", "{}\n", 0o600)
    assert plan_check().returncode == 0
    assert apply().returncode == 0
    assert ran(sandbox) == ["merge"] and dots.generations() == generations

    # An edit to a watched file: due, runs once, then settled.
    dots.write("inputs/settings.json", '{"a": 1}\n')
    assert plan_check().returncode == 1
    plan = json.loads(grip("plan", "--json").stdout)["plan"]
    assert plan["nothing"] is False and "merge" in json.dumps(plan["hooks"])
    assert apply().returncode == 0
    assert ran(sandbox) == ["merge"] * 2
    assert apply().returncode == 0 and plan_check().returncode == 0
    assert ran(sandbox) == ["merge"] * 2

    # Adding, renaming and removing a fragment each make it due.
    fragment = dots.write("inputs/fragments/deeper/b.json", "b\n")
    assert plan_check().returncode == 1 and apply().returncode == 0
    fragment.rename(fragment.with_name("c.json"))
    assert plan_check().returncode == 1 and apply().returncode == 0
    (fragment.with_name("c.json")).unlink()
    assert plan_check().returncode == 1 and apply().returncode == 0
    assert ran(sandbox) == ["merge"] * 5
    assert plan_check().returncode == 0

    # It fails once: the generation stands and the next apply retries.
    (sandbox / "broken").write_text("")
    dots.write("inputs/fragments/a.json", "a2\n")
    result = apply()
    assert result.returncode == 3 and "E0505" in result.stderr, result.stderr
    assert plan_check().returncode == 1
    (sandbox / "broken").unlink()
    assert apply().returncode == 0 and plan_check().returncode == 0
    assert ran(sandbox) == ["merge"] * 7

    # Rollback uses the retained hook: the inputs need not be there.
    (dots.root / "inputs").rename(dots.root / "inputs.aside")
    result = grip("rollback")
    assert result.returncode == 0, result.stderr
    (dots.root / "inputs.aside").rename(dots.root / "inputs")

    # A watched path that is a link is refused before anything changes.
    (dots.root / "inputs/settings.json").unlink()
    (dots.root / "inputs/settings.json").symlink_to("other.txt")
    current = dots.current()
    result = apply()
    assert result.returncode != 0 and "E0509" in result.stderr, result.stderr
    assert "`inputs/settings.json` is a link" in result.stderr
    assert dots.current() == current
