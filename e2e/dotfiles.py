"""Offline release-gate inputs: the public example dotfiles, their 27 releases,
Git repository, package channel and mirror. Real upstream asset choices are an
owner check (#485); these fixtures verify the installed result, not the catalog.
"""
from __future__ import annotations

import shutil
from collections.abc import Sequence
from pathlib import Path

from conda import Channel, Package
from github import ANACONDA, WEB, Github, Release, Site

FIXTURE = Path(__file__).resolve().parent / "fixtures" / "dotfiles"
WINDOWS = "/mnt/c/Users/me"

# repository, tool name, version, the commands of its archive
RELEASES = [
    ("fish-shell/fish-shell", "fish", "4.2.0", ["fish", "fish_indent", "fish_key_reader"]),
    ("starship/starship", "starship", "1.24.0", ["starship"]),
    ("atuinsh/atuin", "atuin", "18.10.0", ["atuin"]),
    ("stropdev/strop", "strop", "0.9.0", ["strop"]),
    ("neovim/neovim", "nvim", "0.11.5", ["nvim"]),
    ("gitui-org/gitui", "gitui", "0.27.0", ["gitui"]),
    ("jesseduffield/lazygit", "lazygit", "0.56.0", ["lazygit"]),
    ("agavra/tuicr", "tuicr", "0.3.1", ["tuicr"]),
    ("modem-dev/hunk", "hunk", "0.2.0", ["hunk"]),
    ("dlvhdr/gh-dash", "gh-dash", "4.18.0", ["gh-dash"]),
    ("max-sixty/worktrunk", "worktrunk", "0.9.3", ["wt"]),
    ("sxyazi/yazi", "yazi", "25.5.31", ["yazi", "ya"]),
    ("sharkdp/bat", "bat", "0.26.0", ["bat"]),
    ("BurntSushi/ripgrep", "ripgrep", "15.1.0", ["rg"]),
    ("sharkdp/fd", "fd", "10.3.0", ["fd"]),
    ("eza-community/eza", "eza", "0.23.4", ["eza"]),
    ("fastfetch-cli/fastfetch", "fastfetch", "2.55.0", ["fastfetch", "flashfetch"]),
    ("ajeetdsouza/zoxide", "zoxide", "0.9.8", ["zoxide"]),
    ("bootandy/dust", "dust", "1.2.3", ["dust"]),
    ("dalance/procs", "procs", "0.14.10", ["procs"]),
    ("ClementTsang/bottom", "bottom", "0.11.4", ["btm"]),
    ("chmln/sd", "sd", "1.0.0", ["sd"]),
    ("dandavison/delta", "delta", "0.18.2", ["delta"]),
    ("sharkdp/hyperfine", "hyperfine", "1.20.0", ["hyperfine"]),
    ("ducaale/xh", "xh", "0.25.0", ["xh", "xhs"]),
    ("herdrdev/herdr", "herdr", "0.4.0", ["herdr"]),
    ("HalFrgrd/flyline", "flyline", "0.4.1", []),
]
LIBFLYLINE = "libflyline.so.0.4.1"


def _script(line: str) -> bytes:
    return f'#!/bin/sh\necho "{line}" "$@"\n'.encode()


def _package(name: str, version: str, commands: Sequence[str] = (), depends: Sequence[str] = (),
             files: dict[str, tuple[bytes, int]] | None = None) -> Package:
    contents = {f"bin/{command}": (_script(f"{command} {version}"), 0o755) for command in commands}
    if not commands and not files:
        contents[f"share/{name}/{name}.txt"] = (f"{name} {version}\n".encode(), 0o644)
    contents.update(files or {})
    return Package(name, version, contents, depends=list(depends))


def _library(name: str, version: str, depends: Sequence[str] = ()) -> Package:
    module = name.replace("-", "_")
    return _package(name, version, depends=["python", *depends], files={
        f"lib/python3.13/site-packages/{module}/__init__.py": (f"__version__ = '{version}'\n".encode(), 0o644)})


PACKAGES = [
    _package("helix", "25.07.1", ["hx"]),
    _package("tmux", "3.5a", ["tmux"]),
    _package("htop", "3.4.1", ["htop"]),
    _package("gh", "2.83.0", ["gh"]),
    # The hook's interpreter: the machine's own shell stands in for bash.
    _package("bash", "5.2.37", files={"bin/bash": (b'#!/bin/sh\nexec /bin/sh "$@"\n', 0o755)}),
    _package("python", "3.12.8", ["python", "python3"]),
    _package("python", "3.13.1", ["python", "python3"]),
    _package("ipython", "9.7.0", ["ipython"], depends=["python"]),
    _package("pytest", "8.4.2", ["pytest"], depends=["python"]),
    _package("ruff", "0.14.2", ["ruff"]),
    *(_library(name, version) for name, version in [
        ("numpy", "2.3.4"), ("pandas", "2.3.3"), ("polars", "1.35.1"), ("scipy", "1.16.3"),
        ("httpx", "0.28.1"), ("requests", "2.32.5"), ("rich", "14.2.0"), ("typer", "0.20.0"),
        ("tomli-w", "1.2.0"), ("jinja2", "3.1.6"), ("beautifulsoup4", "4.14.2"), ("openpyxl", "3.1.5"),
        ("tabulate", "0.9.0"), ("tqdm", "4.67.1")]),
    _library("pyyaml", "6.0.3", depends=["yaml"]),
    _package("yaml", "0.2.5", files={"lib/libyaml-0.so.2.0.9": (b"yaml 0.2.5\n", 0o644)}),
    _package("yaml", "0.2.6", files={"lib/libyaml-0.so.2.0.10": (b"yaml 0.2.6\n", 0o644)}),
    _package("gcc", "14.3.0", ["gcc"]),
    _package("gcc", "15.2.0", ["gcc"]),
    _package("gxx", "15.2.0", ["g++"], depends=["gcc 15.2.0"]),
    _package("cmake", "4.1.2", ["cmake"]),
    _package("ninja", "1.13.1", ["ninja"]),
    _package("make", "4.4.1", ["make"]),
    _package("sysroot_linux-64", "2.39", files={
        "x86_64-conda-linux-gnu/sysroot/usr/include/stdio.h": (b"/* sysroot */\n", 0o644)}),
]

# The commands each Conda tool of the default environment links, as the
# file says or as its package has them.
CONDA_COMMANDS = {
    "helix": ["hx"], "tmux": ["tmux"], "htop": ["htop"], "gh": ["gh"], "bash": [],
    "python": ["python", "python3", "ipython", "pytest", "ruff"],
}


def world(github: Github) -> dict[str, Release]:
    """Publish everything the dotfiles lock against, and the work mirror."""
    releases = {}
    for repo, name, version, programs in RELEASES:
        files = {LIBFLYLINE: (b"\x7fELF flyline\n", False)} if name == "flyline" else None
        releases[name] = github.publish(Release(repo, name, version, programs=programs, files=files))
    tpm_files = {"tpm": (b'#!/bin/sh\necho "tpm" "$@"\n', True),
                 "scripts/install_plugins.sh": (b"#!/bin/sh\nexit 0\n", True),
                 "README.md": (b"tpm\n", False)}
    github.repository("tmux-plugins/tpm", tpm_files, host=WEB)
    Channel(Site(github, ANACONDA), PACKAGES, name="conda-forge")
    github.mirror("/github/", WEB)
    github.mirror("/conda/", ANACONDA)
    return releases


def commands() -> set[str]:
    return ({command for _, _, _, programs in RELEASES for command in programs}
            | {command for programs in CONDA_COMMANDS.values() for command in programs})


def checkout(home: Path, *, mirrors: bool = True) -> Path:
    """Copy the example into its isolated machine. The direct control differs
    only by lacking the work mirror rules; Windows destinations stay local."""
    dots = home / "dots"
    shutil.copytree(FIXTURE, dots, symlinks=True, dirs_exist_ok=True)
    manifest = dots / "gripsack.toml"
    text = manifest.read_text().replace(WINDOWS, str(home / WINDOWS.lstrip("/")))
    if not mirrors:
        lines = []
        omit = False
        for line in text.splitlines(keepends=True):
            if line.startswith("["):
                omit = line.startswith("[environments.work.mirrors]")
            if not omit:
                lines.append(line)
        text = "".join(lines)
    manifest.write_text(text)
    return dots
