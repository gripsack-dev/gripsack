#!/usr/bin/env python3
"""The command surface is one thing in three places (CLI-1): the RFC's command
table, the table of options in docs/spec/cli.md, and what `grip --help` prints,
which `crates/gripsack/tests/help.rs` holds equal to the snapshots read here.

Standard library only; run by the `test` gate with the other script tests.
"""
from __future__ import annotations

import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
RFC = ROOT / "docs/rfcs/2026-12-04-gripsack-0-7.md"
SPEC = ROOT / "docs/spec/cli.md"
SNAPSHOTS = ROOT / "crates/gripsack/tests/snapshots/help"
COMMANDS = ROOT / "crates/gripsack-cli/src/commands/mod.rs"
OPTION = re.compile(r"(?<![\w-])(--?[A-Za-z][\w-]*)")
# What clap adds to every command, and to `grip` itself.
BUILT_IN = {"-h", "--help", "-V", "--version"}


def rows(text: str, heading: str) -> list[list[str]]:
    """The cells of the first table after `heading`, without its two header lines."""
    lines = text.split(heading, 1)[1].splitlines()
    start = next(index for index, line in enumerate(lines) if line.startswith("|"))
    table = []
    for line in lines[start + 2:]:
        if not line.startswith("|"):
            break
        table.append([cell.strip() for cell in line.strip().strip("|").split("|")])
    return table


def rfc_commands() -> tuple[dict[str, str], list[str]]:
    """(synopsis by command of the first release, in order; the names of later releases)."""
    table = rows(RFC.read_text(), "\n## Commands\n")
    first = table[0][2]
    now: dict[str, str] = {}
    later: list[str] = []
    for synopses, _, release in table:
        for synopsis in re.findall(r"`grip ([^`]+)`", synopses):
            name = synopsis.split()[0]
            if release == first:
                now[name] = synopsis
            else:
                later.append(name)
    return now, later


def spec_table() -> dict[str, str]:
    text = SPEC.read_text()
    header = "| Command | Arguments and options |"
    lines = text[text.index(header):].splitlines()[2:]
    table = {}
    for line in lines:
        if not line.startswith("|"):
            break
        command, cell = [cell.strip() for cell in line.strip().strip("|").split("|")]
        table[command.strip("`")] = cell
    return table


def snapshot(name: str) -> str:
    return (SNAPSHOTS / f"{name}.txt").read_text()


def options(help_text: str) -> set[str]:
    """The options a help text lists under `Options:`, in its short or its long layout."""
    found: set[str] = set()
    for line in help_text.split("\nOptions:\n", 1)[1].splitlines():
        if line and not line.startswith(" "):
            break
        if line.strip().startswith("-"):
            # The left column: up to the two spaces before the description.
            left = re.split(r"\s{2,}", line.strip(), maxsplit=1)[0]
            found.update(OPTION.findall(left))
    return found


def stated_globals() -> set[str]:
    line = re.search(r"\*\*Global options:\*\* ([^;]+);", SPEC.read_text()).group(1)
    return set(OPTION.findall(line))


def listed() -> list[str]:
    section = snapshot("grip").split("Commands:\n", 1)[1].split("\nOptions:", 1)[0]
    return [line.split()[0] for line in section.splitlines() if line.strip() and line.split()[0] != "help"]


class CommandTable(unittest.TestCase):
    def test_the_commands_are_the_rfcs_in_its_order(self):
        now, later = rfc_commands()
        self.assertEqual(listed(), list(now))
        self.assertEqual(list(spec_table()), list(now))
        self.assertEqual({path.stem for path in SNAPSHOTS.glob("*.txt")}, set(now) | {"grip"})
        for name in later:
            self.assertNotIn(name, listed(), "a reserved name is not listed")
        reserved = re.search(r"Reserved in 1\.0\.0[^:]*: ([^.]+)\.", SPEC.read_text()).group(1)
        self.assertEqual(re.findall(r"`([a-z-]+)`", reserved), later)

    def test_e0701_names_the_release_of_the_rfc(self):
        """A reserved or unbuilt command's `E0701` names the release the RFC's table gives it."""
        table = rows(RFC.read_text(), "\n## Commands\n")
        release = {}
        for synopses, _, first in table:
            for synopsis in re.findall(r"`grip ([^`]+)`", synopses):
                release[synopsis.split()[0]] = first
        code = COMMANDS.read_text()
        this = re.search(r'const THIS_RELEASE: &str = "([^"]+)";', code).group(1)
        said = dict(re.findall(r'reserved\("([a-z-]+)", "([^"]+)"', code))
        said.update((name, this) for name in re.findall(r'unbuilt\("([a-z-]+)"\)', code))
        self.assertTrue(said)
        for name, version in said.items():
            with self.subTest(command=name):
                self.assertEqual(version, release[name])
        # Every command of this release is built: only `self-update`, which
        # the binary runs before `run` is reached, keeps an `unbuilt` arm.
        self.assertEqual(set(re.findall(r'unbuilt\("([a-z-]+)"\)', code)), {"self-update"})

    def test_the_global_options_are_the_specs(self):
        stated = stated_globals()
        self.assertEqual(options(snapshot("grip")) - BUILT_IN, stated)
        rfc = re.search(r"\nOptions: ([^.]+)\.", RFC.read_text()).group(1)
        self.assertLessEqual(set(OPTION.findall(rfc)), stated, "the RFC's options are all there")

    def test_each_command_takes_what_the_rfc_and_the_spec_say(self):
        now, _ = rfc_commands()
        spec = spec_table()
        everywhere = stated_globals() | {"-h", "--help"}
        for name, synopsis in now.items():
            text = snapshot(name)
            row = set(OPTION.findall(spec[name]))
            second = {"--env"} if "-e" in row else set()
            usage = next(line for line in text.splitlines() if line.startswith("Usage: "))
            with self.subTest(command=name):
                # The spec's row is exactly the command's own options; `--env` is
                # the one second spelling, stated under the table.
                self.assertEqual(options(text), everywhere | row | second)
                # Whatever the RFC's synopsis shows, the command takes.
                self.assertLessEqual(set(OPTION.findall(synopsis)) - {"--"}, row)
                # Positionals: `[DIR]` is `[DIR]`, `NAME…` is `NAME...`.
                for word in re.findall(r"(?<![\w-])\[?([A-Z]+)…?\]?", re.sub(r"--?[\w-]+ \[?[A-Z]+…?\]?", "", synopsis)):
                    self.assertRegex(usage, rf"[\[<]{word}[\]>]", f"{name} takes {word}")
                for word in re.findall(r"`\[?([A-Z]+)\]?(?:\.\.\.)?`", re.sub(r"`--?[\w-]+ [^`]*`", "", spec[name])):
                    self.assertRegex(usage, rf"[\[<]{word}[\]>]", f"{name} takes {word}")
                self.assertEqual(
                    len(re.findall(r"[\[<][A-Z]+[\]>]", usage.replace("[OPTIONS]", ""))),
                    len(re.findall(r"`\[?[A-Z]+\]?(?:\.\.\.)?`", re.sub(r"`--?[\w-]+ [^`]*`", "", spec[name]))),
                    f"{name}: the positionals of the usage line are those of the spec",
                )


if __name__ == "__main__":
    unittest.main()
