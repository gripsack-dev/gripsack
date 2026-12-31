"""The previous release on what this release writes (#726, docs/spec/decisions.md D-0103).

Each format addition of a release has a stated answer to "what does the
previous `grip` do with this": it refuses with a code and changes nothing, or it
reads what it can and the deployment still stands. This module checks those
answers against the real released binary, so the evidence is repeatable and
follows later format changes.

- The previous release is the binary at `GRIPSACK_OLD_BINARY` (`grip 1.0.4`).
  The `e2e` image fetches its release archive at build time and checks the
  pinned SHA-256 (`Dockerfile`, stage `e2e`). Inside the gate a missing binary
  is a failure; elsewhere the module is skipped.
- Each case builds a workspace and a state directory with the binary under
  test (`GRIPSACK_BIN`), then runs steps with the old binary. A step that
  expects a refusal also asserts the state directory is byte-identical
  afterwards (every entry's kind, mode, bytes and link target); so does a
  read-only success (`changes=False`), except for an empty lock file it may
  create under `locks/`.

Adding a case for a new format addition (one per feature PR): write a
`build(sandbox) -> Dots` that makes the new format with `GRIPSACK_BIN`, list
the old binary's steps with their expected exit and code, add the `Case` to
`CASES` with the issue number, and state the same expectation in the spec
section that introduces the addition (docs/spec/decisions.md D-0103 says
where). The id of the case is the test id: `pytest e2e/test_old_reader.py -k
NAME`.
"""
from __future__ import annotations

import hashlib
import json
import os
import subprocess
from dataclasses import dataclass, field
from pathlib import Path
from typing import Callable

import pytest

from conftest import grip
from homes import Dots

OLD_VERSION = "1.0.4"
OLD = os.environ.get("GRIPSACK_OLD_BINARY")
IN_GATE = os.environ.get("GRIPSACK_E2E_IN_DOCKER") == "1"


def old(*args: str, cwd: Path) -> subprocess.CompletedProcess:
    """Run the previous release's `grip` with the sandbox environment."""
    assert OLD is not None
    return subprocess.run([OLD, *args], cwd=cwd, capture_output=True, text=True, timeout=120, check=False)


def state_bytes(state: Path) -> dict[str, tuple]:
    """Every entry under the state directory: kind, permission bits, and the
    file's SHA-256 or the link's target. Two equal results are the same bytes."""
    found: dict[str, tuple] = {}
    for top, dirs, files in os.walk(state, followlinks=False):
        for name in dirs + files:
            path = Path(top) / name
            info = path.lstat()
            mode = info.st_mode & 0o7777
            if path.is_symlink():
                entry: tuple = ("link", mode, os.readlink(path))
            elif path.is_dir():
                entry = ("dir", mode)
            else:
                entry = ("file", mode, hashlib.sha256(path.read_bytes()).hexdigest())
            found[str(path.relative_to(state))] = entry
    return found


EMPTY = hashlib.sha256(b"").hexdigest()


def without_new_locks(after: dict[str, tuple], before: dict[str, tuple]) -> dict[str, tuple]:
    """`after` less the empty lock files a reader may create under `locks/`
    (a shared `flock` needs its file; `doctor` takes the store lock). They hold
    no state, so a read-only success may leave one; a refusal may not."""
    return {
        name: entry for name, entry in after.items()
        if name in before or not (name.startswith("locks/") and entry[0] == "file" and entry[2] == EMPTY)
    }


@dataclass(frozen=True)
class Step:
    """One command of the old binary. `code` is the diagnostic its stderr must
    name, or None. A refusal (exit 2) never changes the state directory; a
    success changes it only when `changes` says so."""

    args: tuple[str, ...]
    exit: int = 0
    code: str | None = None
    changes: bool = False
    before: Callable[[Dots], None] | None = None
    after: Callable[[Dots], None] | None = None


@dataclass(frozen=True)
class Case:
    name: str
    issue: int
    build: Callable[[Path], Dots]
    steps: tuple[Step, ...] = field(default_factory=tuple)


# The harness's own cases (#726): formats 1.0.4 itself writes or refuses.


def plain_home(sandbox: Path) -> Dots:
    dots = Dots(sandbox, '[tools]\n\n[files]\n"~/.x" = "link"\n')
    dots.write("home/.x", "x\n")
    result = grip("apply", cwd=dots.root)
    assert result.returncode == 0, result.stderr
    return dots


def unknown_key(sandbox: Path) -> Dots:
    dots = plain_home(sandbox)
    dots.manifest('[tools]\n\n[defaults]\nfuture = 1\n\n[files]\n"~/.x" = "link"\n')
    return dots


def unknown_lock_table(sandbox: Path) -> Dots:
    dots = plain_home(sandbox)
    (dots.root / "gripsack.lock").write_text("version = 1\n\n[future]\nx = 1\n")
    return dots


EVERY_STATE_COMMAND = (
    ("status",),
    ("plan",),
    ("apply", "--yes"),
    ("rollback",),
    ("gc",),
    ("doctor",),
    ("doctor", "--repair"),
)


# #945, D-0132: what a path goes back to is in `origins`, which no 1.x reads.
# `format` is therefore `3` from the first apply on, and 1.x refuses each
# command that opens the state directory (E0502) with $HOME and the state
# directory byte-identical. The cases below for the additions of 1.1 to 1.7
# show what 1.0.4 says of the manifest and the lock, before it opens the state.
def whole_directory_real(sandbox: Path) -> Dots:
    dots = Dots(
        sandbox,
        '[tools]\n\n[files]\n"~/.config/plugin" = { link = "plugins/sample/", whole = true }\n',
    )
    dots.write("plugins/sample/main.py", "print('ok')\n", 0o755)
    result = grip("apply", cwd=dots.root)
    assert result.returncode == 0, result.stderr
    return dots


# #613: an external link. A 1.0.x manifest reader refuses the key (E0103).
EXTERNAL = "/opt/vendor/clangd"
EXTERNAL_DECLARED = f'[tools]\n\n[files]\n"~/.local/bin/clangd" = {{ symlink = "{EXTERNAL}" }}\n'


def external_link(sandbox: Path) -> Dots:
    dots = Dots(sandbox, EXTERNAL_DECLARED)
    result = grip("apply", cwd=dots.root)
    assert result.returncode == 0, result.stderr
    dots.manifest("[tools]\n")
    result = grip("apply", cwd=dots.root)
    assert result.returncode == 0, result.stderr
    assert not (sandbox / ".local/bin/clangd").is_symlink()
    dots.manifest(EXTERNAL_DECLARED)
    return dots


def _declaration_removed(dots: Dots) -> None:
    dots.manifest("[tools]\n")


# #610: a command directory. A 1.0.x manifest reader refuses the key (E0102).
BIN_DECLARED = (
    '[tools]\nscripts = { path = "tools", bin = ["hello"] }\n\n'
    '[environments.remote]\nbin = "~/opt/bin"\n'
)


# #944: a live directory of the workspace has a source kind of its own.
def editable_manifest(sandbox: Path) -> Dots:
    dots = Dots(sandbox, '[tools]\nscripts = "editable:tools"\n')
    dots.write("tools/bin/scripts", "#!/bin/sh\necho hello\n", 0o755)
    result = grip("apply", cwd=dots.root)
    assert result.returncode == 0, result.stderr
    return dots


def bin_directory(sandbox: Path) -> Dots:
    dots = Dots(sandbox, BIN_DECLARED)
    dots.write("tools/bin/hello", "#!/bin/sh\necho hello\n", 0o755)
    for env in ("remote", "default"):
        result = grip("apply", env, cwd=dots.root)
        assert result.returncode == 0, result.stderr
    assert (dots.state / "generations/1/commands/hello").is_symlink()
    assert (sandbox / ".local/bin/hello").is_symlink()
    assert not (sandbox / "opt/bin/hello").is_symlink()
    return dots


# #795: generalized hook `inputs`. A 1.0.x manifest reader refuses the key
# (E0102) and changes nothing.
INPUTS_HOOK = '[tools]\n\n[hooks]\nmerge = { run = "hooks/merge.sh", inputs = ["inputs/**"] }\n'


def hook_inputs(sandbox: Path) -> Dots:
    dots = Dots(sandbox, INPUTS_HOOK)
    dots.write("home/.x", "x\n")
    dots.write("hooks/merge.sh", '#!/bin/sh\necho merge >> "$HOME/ran.log"\n')
    dots.write("inputs/a.json", "{}\n")
    result = grip("apply", cwd=dots.root)
    assert result.returncode == 0, result.stderr
    return dots


# #632: an environment's `glibc`. A 1.0.x manifest reader refuses the key
# (E0102) and changes nothing (docs/spec/manifest.md, `[environments.NAME] glibc`).
ENV_GLIBC = '[tools]\n\n[files]\n"~/.x" = "link"\n\n[environments.laptop]\nglibc = "2.39"\n'


def environment_glibc(sandbox: Path) -> Dots:
    dots = plain_home(sandbox)
    dots.manifest(ENV_GLIBC)
    result = grip("apply", cwd=dots.root)
    assert result.returncode == 0, result.stderr
    return dots


# #633: a tool made of parts. A 1.0.x manifest reader refuses a table `url`;
# beside a string `url` it can read, its lock reader finds a `url:` block
# without `url` and refuses it as incomplete (E0202), so it never fetches one
# part as the tool (docs/spec/lock.md, "A tool made of parts"). The lock is
# what grip 1.x wrote: the bytes of the fixture
# crates/gripsack-manifest/tests/fixtures/lock/v1/url-parts.lock (the e2e image
# holds no crate sources).
PARTS_LOCK = """# gripsack.lock. Written by grip; do not edit.
version = 1

[[tool]]
name = "typst-packages"
source = "url:"
spec = "89abcdef01234567"
inferred = ["strip"]

[tool.linux-x86_64]
tree = "2d1f0a6c9e3b4a5d8c7f6e5d4c3b2a1f0e9d8c7b6a5f4e3d2c1b0a9f8e7d6c5b"
bin = {}

[[tool.linux-x86_64.part]]
path = "cetz/0.3.4"
url = "https://packages.typst.org/preview/cetz-0.3.4.tar.gz"
sha256 = "a3f1c2e4b5d6a7f8e9d0c1b2a3f4e5d6c7b8a9f0e1d2c3b4a5f6e7d8c9b0a1f2"
strip = 0

[[tool.linux-x86_64.part]]
path = "tablex/0.0.9"
url = "https://packages.typst.org/preview/tablex-0.0.9.tar.gz"
sha256 = "b4e2d3f5c6e7b8a9f0e1d2c3b4a5f6e7d8c9b0a1f2e3d4c5b6a7f8e9d0c1b2a3"
strip = 0
"""
PARTS_DECLARED = (
    "[tools.typst-packages.url]\n"
    '"cetz/0.3.4" = "https://packages.typst.org/preview/cetz-0.3.4.tar.gz"\n'
    '"tablex/0.0.9" = "https://packages.typst.org/preview/tablex-0.0.9.tar.gz"\n'
)


def url_parts_table(sandbox: Path) -> Dots:
    dots = plain_home(sandbox)
    dots.manifest(PARTS_DECLARED)
    (dots.root / "gripsack.lock").write_text(PARTS_LOCK)
    return dots


def url_parts_lock(sandbox: Path) -> Dots:
    dots = url_parts_table(sandbox)
    dots.manifest('[tools]\ntypst-packages = "url:https://packages.typst.org/preview/cetz-0.3.4.tar.gz"\n')
    return dots


# #611: command launchers. A 1.0.x manifest reader refuses the launcher table
# in `bin` (E0103) and changes nothing; with the launcher removed from the
# manifest, the lock it left is of version 2, which 1.0.4 refuses (E0201)
# before it looks at a block (docs/spec/lock.md).
LAUNCHER_DECLARED = (
    '[tools]\n'
    'runtime = { path = "tools/runtime", bin = [] }\n'
    'server = { path = "tools/server", bin = ['
    '{ tsserver = { run = [{ tool = "runtime", path = "bin/node" }, { path = "lib/tsserver.js" }] } }'
    '] }\n'
)
LAUNCHER_NO_RECIPE = (
    '[tools]\n'
    'runtime = { path = "tools/runtime", bin = [] }\n'
    'server = { path = "tools/server", bin = [] }\n'
)


def command_launcher(sandbox: Path) -> Dots:
    dots = plain_home(sandbox)
    dots.write("tools/runtime/bin/node", "#!/bin/sh\necho node\n", 0o755)
    dots.write("tools/server/lib/tsserver.js", "console.log('ok')\n")
    dots.manifest(LAUNCHER_DECLARED)
    result = grip("lock", cwd=dots.root)
    assert result.returncode == 0, result.stderr
    lock_text = (dots.root / "gripsack.lock").read_text()
    assert "[pin.linux-x86_64.launch]" in lock_text
    assert "bin = {}" in lock_text
    return dots


def _launcher_manifest_without_recipe(dots: Dots) -> None:
    dots.manifest(LAUNCHER_NO_RECIPE)


def project_name_manifest(sandbox: Path) -> Dots:
    dots = plain_home(sandbox)
    proj = sandbox / "proj"
    proj.mkdir()
    (proj / "gripsack.toml").write_text('name = "lc-cpp"\n\n[tools]\n')
    result = grip("check", cwd=proj)
    assert result.returncode == 0, result.stderr
    dots.root = proj
    return dots


def activate_in_manifest(sandbox: Path) -> Dots:
    dots = plain_home(sandbox)
    dots.manifest('[tools]\n\n[environments.cpp]\nactivate_in = ["~/workspace/cpp"]\n')
    result = grip("check", cwd=dots.root)
    assert result.returncode == 0, result.stderr
    return dots


def shared_exclude_manifest(sandbox: Path) -> Dots:
    dots = plain_home(sandbox)
    dots.write("skills/a.py", "a\n")
    dots.write("skills/.venv/x", "x\n")
    dots.manifest(
        '[tools]\n\n'
        '[files]\n'
        'exclude = [".venv"]\n'
        '"~/.skills" = { copy = "skills" }\n'
    )
    result = grip("apply", "--yes", cwd=dots.root)
    assert result.returncode == 0, result.stderr
    return dots


def tool_copy_manifest(sandbox: Path) -> Dots:
    dots = plain_home(sandbox)
    dots.write("fonts/a.otf", "font-v1\n")
    dots.manifest(
        '[tools]\n'
        'fonts = { path = "fonts", bin = [] }\n\n'
        '[files]\n'
        '"~/.x" = "link"\n'
        '"~/.fonts" = { tool = "fonts", as = "copy" }\n'
    )
    assert grip("lock", cwd=dots.root).returncode == 0
    result = grip("apply", "--yes", cwd=dots.root)
    assert result.returncode == 0, result.stderr
    assert (dots.home / ".fonts/a.otf").read_text() == "font-v1\n"
    return dots


def env_tool_paths_manifest(sandbox: Path) -> Dots:
    dots = plain_home(sandbox)
    dots.write("jdk/version.txt", "v1\n")
    dots.manifest(
        '[tools]\n'
        'jdk = { path = "jdk", bin = [] }\n\n'
        '[env]\n'
        'JAVA_HOME = { tool = "jdk" }\n\n'
        '[files]\n'
        '"~/.x" = "link"\n'
    )
    assert grip("lock", cwd=dots.root).returncode == 0
    result = grip("apply", "--yes", cwd=dots.root)
    assert result.returncode == 0, result.stderr
    assert (dots.state / "current/tools/jdk/version.txt").read_text() == "v1\n"
    return dots


def project_tool_paths_manifest(sandbox: Path) -> Dots:
    dots = plain_home(sandbox)
    proj = sandbox / "proj-tool-paths"
    proj.mkdir()
    (proj / "gripsack.toml").write_text("tool_paths = true\n")
    result = grip("check", cwd=proj)
    assert result.returncode == 0, result.stderr
    dots.root = proj
    return dots


# claim: LOCK-22
# claim: LOCK-24
CASES = (
    Case("origins", 945, plain_home, tuple(
        Step(args, exit=2, code="E0502") for args in EVERY_STATE_COMMAND
    )),
    Case("unknown-manifest-key", 726, unknown_key, tuple(
        Step((command,) if command != "apply" else ("apply", "--yes"), exit=2, code="E0102")
        for command in ("plan", "apply", "gc")
    ) + (Step(("check",), exit=2, code="E0102"),)),
    # docs/spec/lock.md, "Reader": unknown top-level tables are ignored.
    Case("unknown-lock-table", 726, unknown_lock_table, (
        Step(("check",)),
    )),
    Case("external-link", 613, external_link, (
        Step(("check",), exit=2, code="E0103"),
        Step(("plan",), exit=2, code="E0103"),
        Step(("apply", "--yes"), exit=2, code="E0103"),
        Step(("gc",), exit=2, code="E0103"),
    )),
    Case("bin-directory", 610, bin_directory, (
        Step(("check",), exit=2, code="E0102"),
        Step(("plan",), exit=2, code="E0102"),
        Step(("apply", "--yes"), exit=2, code="E0102"),
        Step(("gc",), exit=2, code="E0102"),
    )),
    Case("editable-tool", 944, editable_manifest, (
        Step(("check",), exit=2, code="E0104"),
        Step(("plan",), exit=2, code="E0104"),
        Step(("apply", "--yes"), exit=2, code="E0104"),
    )),
    Case("hook-inputs", 795, hook_inputs, (
        Step(("check",), exit=2, code="E0102"),
        Step(("plan",), exit=2, code="E0102"),
        Step(("apply", "--yes"), exit=2, code="E0102"),
    )),
    Case("environment-glibc", 632, environment_glibc, (
        Step(("check",), exit=2, code="E0102"),
        Step(("plan",), exit=2, code="E0102"),
        Step(("apply", "--yes"), exit=2, code="E0102"),
    )),
    Case("url-parts-manifest", 633, url_parts_table, tuple(
        Step(args, exit=2, code="E0103") for args in (("check",), ("plan",), ("apply", "--yes"))
    )),
    Case("url-parts", 633, url_parts_lock, tuple(
        Step(args, exit=2, code="E0202") for args in (("check",), ("plan",))
    )),
    Case("command-launcher", 611, command_launcher, (
        Step(("check",), exit=2, code="E0103"),
        Step(("plan",), exit=2, code="E0103"),
        Step(("apply", "--yes"), exit=2, code="E0103"),
        # With the launcher removed from the manifest, the lock is still of a
        # version 1.0.4 does not read.
        Step(("check",), exit=2, code="E0201", before=_launcher_manifest_without_recipe),
    )),
    Case("whole-directory-real", 612, whole_directory_real, (
        Step(("check",), exit=2, code="E0102"),
        Step(("plan",), exit=2, code="E0102"),
        Step(("apply", "--yes"), exit=2, code="E0102"),
    ) + tuple(
        Step(args, exit=2, code="E0502", before=_declaration_removed) for args in EVERY_STATE_COMMAND
    )),
    Case("project-name", 690, project_name_manifest, (
        Step(("check",), exit=2, code="E0102"),
    )),
    Case("activate-in", 326, activate_in_manifest, (
        Step(("check",), exit=2, code="E0102"),
        Step(("plan",), exit=2, code="E0102"),
        Step(("apply", "--yes"), exit=2, code="E0102"),
    )),
    Case("shared-exclude", 713, shared_exclude_manifest, (
        Step(("check",), exit=2, code="E0106"),
        Step(("plan",), exit=2, code="E0106"),
        Step(("apply", "--yes"), exit=2, code="E0106"),
    )),
    Case("tool-copy", 711, tool_copy_manifest, (
        Step(("check",), exit=2, code="E0102"),
        Step(("plan",), exit=2, code="E0102"),
        Step(("apply", "--yes"), exit=2, code="E0102"),
    )),
    Case("env-tool-paths", 539, env_tool_paths_manifest, (
        Step(("check",), exit=2, code="E0103"),
        Step(("plan",), exit=2, code="E0103"),
        Step(("apply", "--yes"), exit=2, code="E0103"),
    )),
    Case("project-tool-paths", 687, project_tool_paths_manifest, (
        Step(("check",), exit=2, code="E0102"),
    )),
)


@pytest.fixture
def previous():
    if OLD is None or not Path(OLD).is_file():
        if IN_GATE:
            pytest.fail("GRIPSACK_OLD_BINARY is not set in the e2e image; the old-reader cases need it")
        pytest.skip("GRIPSACK_OLD_BINARY is not set")
    version = subprocess.run([OLD, "--version"], capture_output=True, text=True, check=True).stdout.split()
    assert version[:2] == ["grip", OLD_VERSION], version


@pytest.mark.parametrize("case", CASES, ids=[case.name for case in CASES])
def test_previous_release_reads_or_refuses(sandbox, previous, case: Case):
    dots = case.build(sandbox)
    for number, step in enumerate(case.steps, 1):
        if step.before:
            step.before(dots)
        before = state_bytes(dots.state)
        before_home = state_bytes(dots.home) if step.exit == 2 else None
        result = old(*step.args, cwd=dots.root)
        where = f"{case.name} step {number} `grip {' '.join(step.args)}`"
        assert result.returncode == step.exit, f"{where}: exit {result.returncode}\n{result.stderr}"
        if step.code:
            assert f"[{step.code}]" in result.stderr, f"{where}: no {step.code}\n{result.stderr}"
        if step.exit == 2:
            assert state_bytes(dots.state) == before, f"{where}: a refusal changed the state directory"
            assert state_bytes(dots.home) == before_home, f"{where}: a refusal changed $HOME"
        elif not step.changes:
            assert without_new_locks(state_bytes(dots.state), before) == before, f"{where}: changed the state directory"
        if step.after:
            step.after(dots)
