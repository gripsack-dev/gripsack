"""A home workspace in the sandbox, for the deployment commands.

`grip init --home` makes `~/dots` the home workspace; `write` puts files in it;
`deployed` says what stands at a destination.
"""
from __future__ import annotations

import os
from pathlib import Path

from conftest import grip


class Dots:
    def __init__(self, home: Path, manifest: str = "[tools]\n"):
        self.home = home
        self.root = home / "dots"
        self.root.mkdir()
        (self.root / "gripsack.toml").write_text(manifest)
        result = grip("init", "--home", cwd=self.root)
        assert result.returncode == 0, result.stderr
        self.state = home / ".local/share/gripsack"

    def manifest(self, text: str) -> None:
        (self.root / "gripsack.toml").write_text(text)

    def write(self, relative: str, text: str, mode: int = 0o644) -> Path:
        path = self.root / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
        path.chmod(mode)
        return path

    def generations(self) -> list[int]:
        found = self.state / "generations"
        return sorted(int(name) for name in os.listdir(found) if name.isdigit()) if found.exists() else []

    def current(self) -> int | None:
        link = self.state / "current"
        return int(os.readlink(link).rsplit("/", 1)[-1]) if link.is_symlink() else None


def root_warning() -> str:
    if os.geteuid() != 0:
        return ""
    return "warning[W0515]: running as root: read-only modes do not protect the store from root writes\n"


def apply(*args: str):
    return grip("apply", *args)


def plan_check():
    return grip("plan", "--check")


def content(path: Path) -> str:
    return path.read_text()


def replace(path: Path, text: str) -> None:
    """What an editor does: a new file in the link's place, never through it."""
    if path.is_symlink() or path.exists():
        path.unlink()
    path.write_text(text)
