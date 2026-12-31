#!/usr/bin/env python3
"""The command surface is one thing in two places (CLI-1): the table of commands
and options in docs/spec/cli.md, and what `grip --help` prints, which
`crates/gripsack/tests/help.rs` holds equal to the snapshots read here. An RFC
proposes a command; from then on the spec is what defines it (D-0126).

Standard library only; run by the `test` gate with the other script tests.
"""
from __future__ import annotations

import re
import unittest
from pathlib import Path

import check_spec

ROOT = Path(__file__).resolve().parent.parent
SPEC = ROOT / "docs/spec/cli.md"
SNAPSHOTS = ROOT / "crates/gripsack/tests/snapshots/help"
OPTION = check_spec.OPTION
# What clap adds to every command, and to `grip` itself.
BUILT_IN = {"-h", "--help", "-V", "--version"}


def spec_table() -> dict[str, str]:
    return check_spec.command_table(SPEC.read_text())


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
    def test_the_commands_are_the_specs_in_its_order(self):
        self.assertEqual(listed(), list(spec_table()))
        self.assertEqual({path.stem for path in SNAPSHOTS.glob("*.txt")}, set(spec_table()) | {"grip"})

    def test_the_global_options_are_the_specs(self):
        self.assertEqual(options(snapshot("grip")) - BUILT_IN, stated_globals())

    def test_each_command_takes_what_the_spec_says(self):
        everywhere = stated_globals() | {"-h", "--help"}
        for name, cell in spec_table().items():
            text = snapshot(name)
            row = set(OPTION.findall(cell))
            second = {"--env"} if "-e" in row else set()
            usage = next(line for line in text.splitlines() if line.startswith("Usage: "))
            with self.subTest(command=name):
                # The row is exactly the command's own options; `--env` is the
                # one second spelling, stated under the table.
                self.assertEqual(options(text), everywhere | row | second)
                # Positionals, without the arguments of options.
                positionals = re.findall(r"`\[?([A-Z]+)\]?(?:\.\.\.)?`", re.sub(r"`--?[\w-]+ [^`]*`", "", cell))
                for word in positionals:
                    self.assertRegex(usage, rf"[\[<]{word}[\]>]", f"{name} takes {word}")
                self.assertEqual(
                    len(re.findall(r"[\[<][A-Z]+[\]>]", usage.replace("[OPTIONS]", ""))),
                    len(positionals),
                    f"{name}: the positionals of the usage line are those of the spec",
                )


if __name__ == "__main__":
    unittest.main()
