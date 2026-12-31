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


def sources(manifest: dict) -> tuple[list[str], list[str], list[str]]:
    """The files `[files]`, whole-directory sources, and the hooks of every layer name, relative to the workspace."""
    layers = [manifest, *manifest.get("environments", {}).values()]
    files, dirs, hooks = [], [], []
    for layer in layers:
        for destination, rule in layer.get("files", {}).items():
            if isinstance(rule, str) and destination.startswith("~/"):
                files.append("home/" + destination.removeprefix("~/"))
            elif isinstance(rule, dict):
                if rule.get("whole") is True and "link" in rule:
                    dirs.append(rule["link"].rstrip("/"))
                else:
                    named = (rule.get(mode) for mode in ("copy", "link", "block", "seed", "patch"))
                    files.extend(source for source in named if isinstance(source, str))
        for hook in layer.get("hooks", {}).values():
            hooks.append(hook if isinstance(hook, str) else hook["run"])
    return files, dirs, hooks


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
        files, dirs, hooks = sources(tomllib.loads(example.text))
        for relative in files:
            dots.write(relative, "")
        for relative in dirs:
            (dots.root / relative).mkdir(parents=True, exist_ok=True)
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


# claim: CLI-6
@pytest.mark.parametrize(
    "session_env",
    [
        {"XDG_RUNTIME_DIR": "runtime"},
        {"DBUS_SESSION_BUS_ADDRESS": "unix:path=/run/user/1000/bus"},
        {},
    ],
    ids=["xdg_runtime_dir", "dbus_session_bus", "no_session"],
)
def test_systemd_user_timer_recipe(sandbox, monkeypatch, session_env):
    """The documented timer recipe (`enable-timers.sh`) runs `systemctl --user`
    under `grip apply` when either session transport variable is set (#818)."""
    dots = Dots(
        sandbox,
        '[tools]\n'
        'systemctl = { path = "stub-bin", bin = ["systemctl"] }\n\n'
        '[files]\n'
        '"~/.config/systemd/user/backup.service" = "copy"\n'
        '"~/.config/systemd/user/backup.timer" = "copy"\n\n'
        '[hooks]\n'
        'timers = "hooks/enable-timers.sh"\n',
    )
    dots.write("home/.config/systemd/user/backup.service", "[Service]\nExecStart=/bin/true\n")
    dots.write("home/.config/systemd/user/backup.timer", "[Timer]\nOnCalendar=daily\n")
    dots.write(
        "hooks/enable-timers.sh",
        "#!/bin/sh\nsystemctl --user daemon-reload\nsystemctl --user enable --now backup.timer\n",
        0o755,
    )
    dots.write(
        "stub-bin/systemctl",
        '#!/bin/sh\n'
        'if [ -z "$XDG_RUNTIME_DIR" ] && [ -z "$DBUS_SESSION_BUS_ADDRESS" ]; then\n'
        '  echo "Failed to connect to user scope bus via local transport" >&2\n'
        '  exit 1\n'
        'fi\n'
        'printf "%s\\n" "$*" >> "$HOME/systemctl.log"\n',
        0o755,
    )
    monkeypatch.delenv("XDG_RUNTIME_DIR", raising=False)
    monkeypatch.delenv("DBUS_SESSION_BUS_ADDRESS", raising=False)
    for name, value in session_env.items():
        monkeypatch.setenv(name, str(sandbox / value) if name == "XDG_RUNTIME_DIR" else value)

    result = grip("apply")
    if session_env:
        assert result.returncode == 0, result.stderr
        assert (sandbox / "systemctl.log").read_text().splitlines() == [
            "--user daemon-reload",
            "--user enable --now backup.timer",
        ]
    else:
        assert result.returncode == 3, result.stderr
        assert "E0505" in result.stderr
        assert "Failed to connect to user scope bus" in result.stderr
        assert not (sandbox / "systemctl.log").exists()
