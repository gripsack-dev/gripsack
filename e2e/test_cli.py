"""The 1.0.0 command set: what `grip --help` lists, and what an unbuilt command says."""
import pytest
from conftest import grip

# docs/spec/cli.md and the RFC's command table, in order.
COMMANDS = ["init", "check", "lock", "update", "sync", "run", "shell", "plan", "apply",
            "rollback", "generations", "status", "gc", "doctor", "self-update"]
RESERVED = {"add": "1.1.0", "remove": "1.1.0", "adopt": "1.1.0", "env": "1.2.0", "hook": "1.2.0"}
UNBUILT = "not yet implemented in this 1.0 development build"


def listed(help_text: str) -> list[str]:
    section = help_text.split("Commands:", 1)[1].split("Options:", 1)[0]
    return [line.split()[0] for line in section.splitlines() if line.strip() and line.split()[0] != "help"]


def test_help_lists_the_0_7_0_command_set(sandbox):
    result = grip("--help")
    assert result.returncode == 0, result.stderr
    assert listed(result.stdout) == COMMANDS


def test_version_names_the_development_build(sandbox):
    result = grip("--version")
    assert result.returncode == 0, result.stderr
    assert result.stdout.split()[:2] == ["grip", "1.0.0-dev"]


BUILT = ("self-update", "init", "check", "lock", "update", "sync", "run", "shell")


@pytest.mark.parametrize("command", [c for c in COMMANDS if c not in BUILT])
def test_unbuilt_commands_fail_with_one_clear_error(sandbox, command):
    result = grip(command)
    assert result.returncode == 2
    assert result.stdout == ""
    assert result.stderr.strip().splitlines() == [f"error: `grip {command}` is {UNBUILT}"]


def test_run_takes_a_command(sandbox):
    result = grip("run")
    assert result.returncode == 2
    assert "<COMMAND>..." in result.stderr
    # With one, it looks for the workspace to run it in.
    result = grip("run", "--", "true")
    assert result.returncode == 2
    assert result.stderr.startswith("error[E0404]: no workspace found")


@pytest.mark.parametrize("command, release", RESERVED.items())
def test_reserved_commands_name_their_release(sandbox, command, release):
    args = {"add": ["x"], "remove": ["x"], "adopt": ["x"], "hook": ["bash"]}.get(command, [])
    result = grip(command, *args)
    assert result.returncode == 2
    assert f"error[E0701]: `grip {command}` is reserved and arrives in {release}" in result.stderr
    assert command not in listed(grip("--help").stdout)


def test_a_command_of_an_earlier_release_is_unknown(sandbox):
    result = grip("why-owns", "x")
    assert result.returncode == 2
    assert "unrecognized subcommand" in result.stderr
