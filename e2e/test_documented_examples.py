"""Documented examples run as written (docs/spec/cli.md, `CLI-6`).

Every ```toml block of the README, the 1.0 RFC, the specs and `examples/` is
a `gripsack.toml`, unless its first line is a comment naming another file
(`# ~/.config/starship.toml`, `# gripsack.lock`). Each is written into a home
workspace, with an empty file for every source its `[files]` and `[hooks]`
name, and `grip check` must accept it. A block that must be refused says so
on the line before it, `<!-- example: fails E0123 -->`, and `grip check` must
refuse it with that code.

A block introduced as a whole file is at most as long as the RFC says the
first example a user reads is.
"""
from __future__ import annotations

import re
import tomllib
from dataclasses import dataclass
from pathlib import Path

import pytest
from conftest import _REPO_ROOT as ROOT
from conftest import grip
from homes import Dots

RFC = ROOT / "docs/rfcs/2026-12-04-gripsack-0-7.md"
FENCE = re.compile(r"^```toml\s*$")
FAILS = re.compile(r"<!-- example: fails ([EW]\d{4}) -->")
OTHER_FILE = re.compile(r"#\s*(\S+)")
WHOLE = re.compile(r"\bwhole\b[^.]*\bfile\b", re.I)


@dataclass(frozen=True)
class Example:
    where: str
    text: str
    fails: str | None
    whole: bool


def documents() -> list[Path]:
    found = [ROOT / "README.md", RFC, *sorted((ROOT / "docs/spec").glob("*.md"))]
    return found + sorted((ROOT / "examples").rglob("*.md")) if (ROOT / "examples").is_dir() else found


def blocks(path: Path) -> list[Example]:
    lines = path.read_text().splitlines()
    found = []
    number = 0
    while number < len(lines):
        if FENCE.match(lines[number]):
            end = next(k for k in range(number + 1, len(lines)) if lines[k].startswith("```"))
            body = lines[number + 1:end]
            before = [line for line in lines[:number] if line.strip()][-1:] or [""]
            first = OTHER_FILE.match(body[0]) if body else None
            if not (first and first.group(1).rstrip(",.") != "gripsack.toml"):
                fails = FAILS.search(before[0])
                found.append(Example(
                    f"{path.relative_to(ROOT)}:{number + 1}",
                    "\n".join(body) + "\n",
                    fails.group(1) if fails else None,
                    bool(WHOLE.search(before[0])),
                ))
            number = end
        number += 1
    return found


def examples() -> list[Example]:
    found = [example for path in documents() for example in blocks(path)]
    if (ROOT / "examples").is_dir():
        for path in sorted((ROOT / "examples").rglob("gripsack.toml")):
            found.append(Example(str(path.relative_to(ROOT)), path.read_text(), None, True))
    return found


def sources(manifest: dict) -> tuple[list[str], list[str]]:
    """The files `[files]` and the hooks of every layer name, relative to the workspace."""
    layers = [manifest, *manifest.get("environments", {}).values()]
    files, hooks = [], []
    for layer in layers:
        for destination, rule in layer.get("files", {}).items():
            if isinstance(rule, str) and destination.startswith("~/"):
                files.append("home/" + destination.removeprefix("~/"))
            elif isinstance(rule, dict):
                files.extend(rule[mode] for mode in ("copy", "link", "block") if mode in rule)
        for hook in layer.get("hooks", {}).values():
            hooks.append(hook if isinstance(hook, str) else hook["run"])
    return files, hooks


def stated_length() -> int:
    """`The first example a user reads is N lines`, from the RFC's design goals."""
    stated = re.search(r"The first example a user reads is (\d+) lines", RFC.read_text())
    assert stated, f"{RFC.name} no longer states how long the first example is"
    return int(stated.group(1))


@pytest.mark.parametrize("example", examples(), ids=lambda example: example.where)
# claim: CLI-6
def test_all(sandbox, example):
    dots = Dots(sandbox)
    dots.manifest(example.text)
    if example.fails is None:
        files, hooks = sources(tomllib.loads(example.text))
        for relative in files:
            dots.write(relative, "")
        for relative in hooks:
            dots.write(relative, "#!/bin/sh\n", 0o755)
    result = grip("check", cwd=dots.root)
    if example.fails is None:
        assert result.returncode == 0, f"{example.where}:\n{result.stderr}"
    else:
        assert result.returncode == 2, f"{example.where} must fail with {example.fails}:\n{result.stderr}"
        assert f"[{example.fails}]" in result.stderr, result.stderr
    if example.whole:
        length = len(example.text.splitlines())
        assert length <= stated_length(), f"{example.where} is a whole file of {length} lines; the RFC promises {stated_length()}"


def test_the_documents_have_examples():
    found = examples()
    assert any(example.where.startswith("README.md") and example.whole for example in found)
    assert any(example.where.startswith("docs/rfcs/") for example in found)
    assert any(example.fails for example in found), "no example is marked to fail"
