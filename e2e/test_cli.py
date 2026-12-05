"""The 1.0.0 command set: what `grip --help` lists, and what an unbuilt command says."""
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


BUILT = ("self-update", "init", "check", "lock", "update", "sync", "run", "shell", "plan", "apply", "rollback",
         "gc")


UNRELEASED = "a release candidate or a build from source can lack a command of its release"
# What to do until 1.0.0 brings the command (docs/spec/cli.md).
UNBUILT_HELP = {
    "generations": "until then, they are the numbered directories of `generations/` in the state directory, "
    "and `grip rollback N` returns to one",
    "status": "until then, `grip plan` lists every destination of the home and `grip plan --check` says whether it is applied",
    "doctor": "until then, `grip check` checks the file and the lock; nothing checks the store again",
}


@pytest.mark.parametrize("command", [c for c in COMMANDS if c not in BUILT])
def test_unbuilt_commands_fail_with_one_clear_error(sandbox, command):
    result = grip(command)
    assert result.returncode == 2
    assert result.stdout == ""
    assert result.stderr == (
        f"error[E0701]: `grip {command}` is not in this build and arrives in 1.0.0\n"
        " |\n"
        f" = help: {UNBUILT_HELP.get(command, UNRELEASED)}\n"
    )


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
