"""The 1.0.0 command set: what `grip --help` lists, and that each is built."""
import pytest
from conftest import grip

# docs/spec/cli.md and the RFC's command table, in order.
COMMANDS = ["init", "check", "lock", "update", "sync", "run", "shell", "plan", "apply",
            "rollback", "generations", "status", "gc", "doctor", "self-update"]
RESERVED = {"add": "1.1.0", "remove": "1.1.0", "adopt": "1.1.0", "env": "1.2.0", "hook": "1.2.0"}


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
    assert result.stdout.split()[:2] == ["grip", "1.0.0-rc.1"]


def test_the_state_commands_answer_without_a_state_directory(sandbox):
    """`generations`, `status` and `doctor` are built: on a machine with no
    state directory each says so, exits 0 and makes none."""
    state = sandbox / ".local/share/gripsack"
    result = grip("generations")
    assert (result.returncode, result.stdout, result.stderr) == (
        0, "No generation yet: `grip apply` makes the first\n", "")
    result = grip("status")
    assert result.returncode == 0, result.stderr
    assert result.stdout == (
        "No generation yet: `grip apply` makes the first\n"
        "Workspace: none; `grip init --home DIR` makes one\n"
    )
    result = grip("doctor", "--store")
    assert (result.returncode, result.stdout) == (0, "")
    assert result.stderr == f"No state directory at {state}: nothing to check\n"
    assert not state.exists()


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
    # Whatever follows the name: the arguments it will take, or none.
    for args in ([], ["x", "-e", "cpp"], ["--help-me"]):
        result = grip(command, *args)
        assert result.returncode == 2
        assert result.stdout == ""
        assert result.stderr.startswith(f"error[E0701]: `grip {command}` is reserved and arrives in {release}\n |\n = help: ")
    assert command not in listed(grip("--help").stdout)


def test_a_command_of_an_earlier_release_is_unknown(sandbox):
    result = grip("why-owns", "x")
    assert result.returncode == 2
    assert "unrecognized subcommand" in result.stderr


def test_the_options_have_one_spelling_each(sandbox):
    """docs/spec/cli.md, Global options: `-C` and `--yes` have no second form."""
    for args in (["--dir", ".", "check"], ["-y", "check"], ["-v", "check"]):
        result = grip(*args)
        assert result.returncode == 2
        assert "unexpected argument" in result.stderr
    assert grip("--yes", "--verbose", "-C", str(sandbox), "check").returncode == 2  # E0404, not a usage error
    assert "E0404" in grip("--yes", "--verbose", "-C", str(sandbox), "check").stderr
