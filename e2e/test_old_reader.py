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


def foreign_format(sandbox: Path) -> Dots:
    dots = plain_home(sandbox)
    (dots.state / "format").write_text("2\n")
    return dots


EVERY_COMMAND = ("status", "plan", "apply", "rollback", "gc", "doctor")
EVERY_WHOLE_COMMAND = (
    ("status",),
    ("plan",),
    ("apply", "--yes"),
    ("rollback",),
    ("gc",),
    ("doctor",),
    ("doctor", "--repair"),
)


# #736 / #612: whole-directory links (`mode: "whole"`). Empirical probing of
# 1.0.4 on format 1 showed `1.0.4 rollback` from a current `whole` generation
# flipped `current` and wrote `pending` before failing in `converge` (`E0509`).
# Writing any `mode: "whole"` generation therefore upgrades `$GRIPSACK_HOME/format`
# to `2` (D-0116), so 1.0.x refuses every command upfront with `E0502` and
# leaves both `$HOME` and `$GRIPSACK_HOME` byte-identical.
WHOLE_OBJECT = "a" * 64
WHOLE_TREE = "b" * 64


def _write_whole_generation(dots: Dots, number: int) -> None:
    store_tree = dots.state / "store" / WHOLE_TREE
    store_tree.mkdir(parents=True, exist_ok=True)
    (store_tree / "main.py").write_text("print('ok')\n")
    gen = dots.state / "generations" / str(number)
    (gen / "home" / ".config").mkdir(parents=True, exist_ok=True)
    os.symlink(str(store_tree), gen / "home" / ".config" / "plugin")
    manifest = {
        "number": number,
        "workspace": str(dots.root),
        "environment": None,
        "entries": [
            {
                "destination": "~/.config/plugin",
                "mode": "whole",
                "object": WHOLE_OBJECT,
                "executable": False,
                "private": False,
                "source": f"store/{WHOLE_TREE}",
            }
        ],
        "hooks": [],
        "mirrors": [],
    }
    (gen / "manifest.json").write_text(json.dumps(manifest))
    (dots.state / "format").write_text("2\n")


def whole_slot_current(sandbox: Path) -> Dots:
    dots = plain_home(sandbox)
    _write_whole_generation(dots, 2)
    cur = dots.state / "current"
    cur.unlink()
    os.symlink("generations/2", cur)
    plugin_dest = dots.home / ".config" / "plugin"
    plugin_dest.parent.mkdir(parents=True, exist_ok=True)
    os.symlink(str(dots.state / "current/home/.config/plugin"), plugin_dest)
    return dots


def whole_slot_pending(sandbox: Path) -> Dots:
    dots = plain_home(sandbox)
    _write_whole_generation(dots, 2)
    pending = dots.state / "pending"
    pending.write_text("2\n")
    pending.chmod(0o600)
    return dots


def whole_slot_inactive(sandbox: Path) -> Dots:
    dots = plain_home(sandbox)
    _write_whole_generation(dots, 2)
    return dots


def whole_directory_real(sandbox: Path) -> Dots:
    dots = Dots(
        sandbox,
        '[tools]\n\n[files]\n"~/.config/plugin" = { link = "plugins/sample/", whole = true }\n',
    )
    dots.write("plugins/sample/main.py", "print('ok')\n", 0o755)
    result = grip("apply", cwd=dots.root)
    assert result.returncode == 0, result.stderr
    assert (dots.state / "format").read_text() == "2\n"
    return dots


def _deployed(dots: Dots) -> None:
    assert (dots.home / ".x").read_text() == "x\n"


# #613: an external link. A 1.0.x manifest reader refuses the key (E0103); a
# generation with one is a normal link slot to 1.0.x (docs/spec/deploy.md, "A
# 1.0.x reader"): read, kept by gc, and served again by a rollback.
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


def _external_kept(dots: Dots) -> None:
    descriptor = dots.state / "generations/1"
    assert descriptor.is_dir(), "gc removed the generation with the external link"
    for path in (dots.state / "store").iterdir():
        if (path / "kind").is_file() and (path / "kind").read_bytes() == b"external-link-v1":
            assert (path / "target").read_bytes() == EXTERNAL.encode()
            return
    raise AssertionError("gc removed the external link's descriptor")


def _external_served(dots: Dots) -> None:
    assert dots.current() == 1
    link = dots.home / ".local/bin/clangd"
    assert os.readlink(link) == str(dots.state / "current/home/.local/bin/clangd")
    assert os.readlink(os.readlink(link)) == EXTERNAL


# #610: a command directory. A 1.0.x manifest reader refuses the key (E0102);
# a generation with one has `bin`, `commands/` and its commands as plain link
# slots (docs/spec/deploy.md, "Commands in another directory"): read, kept by
# gc, and served again by a rollback, with `doctor` finding it whole.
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


def _bin_key_removed(dots: Dots) -> None:
    dots.manifest(BIN_DECLARED.replace('bin = "~/opt/bin"\n', ""))
    # Whoever goes back to 1.x locks again: it refuses this lock (#943).
    (dots.root / "gripsack.lock").unlink()


def _bin_generation_kept(dots: Dots) -> None:
    assert (dots.state / "generations/1/commands/hello").is_symlink(), "gc removed the generation"


def _bin_served(dots: Dots) -> None:
    assert dots.current() == 1
    link = dots.home / "opt/bin/hello"
    assert os.readlink(link) == str(dots.state / "current/home/opt/bin/hello")
    assert subprocess.run([str(link)], capture_output=True, text=True, check=True).stdout == "hello\n"
    assert not (dots.home / ".local/bin/hello").is_symlink()
# #795: generalized hook `inputs`. A 1.0.x manifest reader refuses the key
# (E0102) and changes nothing. With the key removed, 1.0.x reads the 1.3
# generation (ignoring `atoms` and `after`), sees the v2 digest/receipt differ
# from 1.0.x's v1 digest, runs the hook once, and settles (docs/spec/deploy.md,
# "Generalized hook inputs and v2 identity").
INPUTS_HOOK = '[tools]\n\n[hooks]\nmerge = { run = "hooks/merge.sh", inputs = ["inputs/**"] }\n'


def hook_inputs(sandbox: Path) -> Dots:
    dots = Dots(sandbox, INPUTS_HOOK)
    dots.write("home/.x", "x\n")
    dots.write("hooks/merge.sh", '#!/bin/sh\necho merge >> "$HOME/ran.log"\n')
    dots.write("inputs/a.json", "{}\n")
    result = grip("apply", cwd=dots.root)
    assert result.returncode == 0, result.stderr
    return dots


def _inputs_removed(dots: Dots) -> None:
    dots.manifest('[tools]\n\n[hooks]\nmerge = { run = "hooks/merge.sh" }\n')


def _ran_again(dots: Dots) -> None:
    assert (dots.home / "ran.log").read_text().split() == ["merge", "merge"]


# #632: an environment's `glibc`. A 1.0.x manifest reader refuses the key
# (E0102) and changes nothing; with it removed, a file with no `conda:` tool
# has the same lock and generation as before (docs/spec/manifest.md,
# `[environments.NAME] glibc`).
ENV_GLIBC = '[tools]\n\n[files]\n"~/.x" = "link"\n\n[environments.laptop]\nglibc = "2.39"\n'


def environment_glibc(sandbox: Path) -> Dots:
    dots = plain_home(sandbox)
    dots.manifest(ENV_GLIBC)
    result = grip("apply", cwd=dots.root)
    assert result.returncode == 0, result.stderr
    return dots


def _env_glibc_removed(dots: Dots) -> None:
    dots.manifest('[tools]\n\n[files]\n"~/.x" = "link"\n\n[environments.laptop]\n')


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


# #777: working names planned in `pending`. An apply killed in converge leaves
# `pending` in its JSON form with `work`, and what an exchange took out under a
# planned name beside its destination. A 1.0.4 reader sees a capture form with no
# captures and ignores `work` (an untagged enum, no `deny_unknown_fields`): its
# `status` and `doctor` read the state without changing it, and its `apply`
# recovers and removes `pending` (docs/spec/deploy.md, "Working names", D-0107).
WORK_NONCE = "0123456789abcdef"


def planned_work(sandbox: Path) -> Dots:
    dots = plain_home(sandbox)
    name = hashlib.sha256(WORK_NONCE.encode() + b"\0" + b"~/.x").hexdigest()[:16]
    leftover = dots.home / f"gripsack-kept-1-{name}"
    leftover.write_text("what the exchange took out\n")
    pending = dots.state / "pending"
    pending.write_text(f'{{"from":0,"to":1,"captures":[],"work":"{WORK_NONCE}"}}')
    pending.chmod(0o600)
    return dots


def _recovered(dots: Dots) -> None:
    assert not (dots.state / "pending").exists(), "the old binary did not recover"
    assert (dots.home / ".x").is_symlink()
    assert any(path.name.startswith("gripsack-kept-1-") for path in dots.home.iterdir()), "the leftover was removed"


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


def _tool_copy_removed(dots: Dots) -> None:
    dots.manifest('[tools]\n\n[files]\n"~/.x" = "link"\n')


def _tool_copy_rolled_back(dots: Dots) -> None:
    assert not (dots.home / ".fonts/a.otf").exists()
    assert (dots.home / ".x").read_text() == "x\n"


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


def _env_tool_removed(dots: Dots) -> None:
    dots.manifest('[tools]\n\n[files]\n"~/.x" = "link"\n')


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
    Case("reads-1.0-state", 726, plain_home, (
        Step(("status",)),
        Step(("plan", "--check")),
        Step(("doctor",)),
        Step(("apply", "--yes"), changes=True, after=_deployed),
    )),
    Case("unknown-manifest-key", 726, unknown_key, tuple(
        Step((command,) if command != "apply" else ("apply", "--yes"), exit=2, code="E0102")
        for command in ("plan", "apply", "gc")
    ) + (Step(("check",), exit=2, code="E0102"),)),
    # docs/spec/lock.md, "Reader": unknown top-level tables are ignored.
    Case("unknown-lock-table", 726, unknown_lock_table, (
        Step(("check",)),
        Step(("plan", "--check")),
    )),
    Case("foreign-state-format", 726, foreign_format, tuple(
        Step((command,) if command != "apply" else ("apply", "--yes"), exit=2, code="E0502")
        for command in EVERY_COMMAND
    )),
    Case("external-link", 613, external_link, (
        Step(("check",), exit=2, code="E0103"),
        Step(("plan",), exit=2, code="E0103"),
        Step(("apply", "--yes"), exit=2, code="E0103"),
        Step(("gc",), exit=2, code="E0103"),
        Step(("status",), before=_declaration_removed),
        Step(("plan", "--check")),
        Step(("doctor",)),
        Step(("gc",), changes=True, after=_external_kept),
        Step(("rollback",), changes=True, after=_external_served),
    )),
    Case("bin-directory", 610, bin_directory, (
        Step(("check",), exit=2, code="E0102"),
        Step(("plan",), exit=2, code="E0102"),
        Step(("apply", "--yes"), exit=2, code="E0102"),
        Step(("gc",), exit=2, code="E0102"),
        Step(("status",), before=_bin_key_removed),
        Step(("lock",), changes=True),
        # To 1.x a `path:` tool is a live directory and no store tree (#944),
        # so its generation is another one.
        Step(("plan", "--check"), exit=1),
        Step(("doctor",)),
        Step(("gc",), changes=True, after=_bin_generation_kept),
        Step(("rollback",), changes=True, after=_bin_served),
        Step(("status",)),
        Step(("doctor",)),
    )),
    Case("editable-tool", 944, editable_manifest, (
        Step(("check",), exit=2, code="E0104"),
        Step(("plan",), exit=2, code="E0104"),
        Step(("apply", "--yes"), exit=2, code="E0104"),
        Step(("status",)),
    )),
    Case("hook-inputs", 795, hook_inputs, (
        Step(("check",), exit=2, code="E0102"),
        Step(("plan",), exit=2, code="E0102"),
        Step(("apply", "--yes"), exit=2, code="E0102"),
        Step(("status",), before=_inputs_removed),
        Step(("plan", "--check"), exit=1),
        Step(("apply", "--yes"), changes=True, after=_ran_again),
        Step(("plan", "--check")),
    )),
    Case("environment-glibc", 632, environment_glibc, (
        Step(("check",), exit=2, code="E0102"),
        Step(("plan",), exit=2, code="E0102"),
        Step(("apply", "--yes"), exit=2, code="E0102"),
        Step(("status",), before=_env_glibc_removed),
        Step(("plan", "--check")),
        Step(("check",)),
    )),
    Case("planned-work-names", 777, planned_work, (
        Step(("status",)),
        Step(("doctor",)),
        Step(("apply", "--yes"), changes=True, after=_recovered),
        Step(("plan", "--check")),
    )),
    Case("url-parts-manifest", 633, url_parts_table, tuple(
        Step(args, exit=2, code="E0103") for args in (("check",), ("plan",), ("apply", "--yes"))
    )),
    Case("url-parts", 633, url_parts_lock, tuple(
        Step(args, exit=2, code="E0202") for args in (("check",), ("plan",), ("apply", "--yes"))
    )),
    Case("command-launcher", 611, command_launcher, (
        Step(("check",), exit=2, code="E0103"),
        Step(("plan",), exit=2, code="E0103"),
        Step(("apply", "--yes"), exit=2, code="E0103"),
        # With the launcher removed from the manifest, the lock is still of a
        # version 1.0.4 does not read.
        Step(("check",), exit=2, code="E0201", before=_launcher_manifest_without_recipe),
    )),
    Case("whole-slot-current", 736, whole_slot_current, tuple(
        Step(args, exit=2, code="E0502") for args in EVERY_WHOLE_COMMAND
    )),
    Case("whole-slot-pending", 736, whole_slot_pending, tuple(
        Step(args, exit=2, code="E0502") for args in EVERY_WHOLE_COMMAND
    )),
    Case("whole-slot-inactive", 736, whole_slot_inactive, tuple(
        Step(args, exit=2, code="E0502") for args in EVERY_WHOLE_COMMAND
    )),
    Case("whole-directory-real", 612, whole_directory_real, (
        Step(("check",), exit=2, code="E0102"),
        Step(("plan",), exit=2, code="E0102"),
        Step(("apply", "--yes"), exit=2, code="E0102"),
        Step(("status",), exit=2, code="E0502", before=_declaration_removed),
        Step(("plan",), exit=2, code="E0502"),
        Step(("apply", "--yes"), exit=2, code="E0502"),
        Step(("rollback",), exit=2, code="E0502"),
        Step(("gc",), exit=2, code="E0502"),
        Step(("doctor",), exit=2, code="E0502"),
        Step(("doctor", "--repair"), exit=2, code="E0502"),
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
        # Retained generation has ordinary format-1 copy slots: 1.0.4 reads status,
        # checks doctor, and rolls back cleanly.
        Step(("status",), before=_tool_copy_removed),
        Step(("doctor",)),
        Step(("rollback",), changes=True, after=_tool_copy_rolled_back),
    )),
    Case("env-tool-paths", 539, env_tool_paths_manifest, (
        Step(("check",), exit=2, code="E0103"),
        Step(("plan",), exit=2, code="E0103"),
        Step(("apply", "--yes"), exit=2, code="E0103"),
        # Retained generation with `tools/` directory is format 1: 1.0.4 reads
        # status, runs doctor, and rolls back cleanly.
        Step(("status",), before=_env_tool_removed),
        Step(("doctor",)),
        Step(("rollback",), changes=True),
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
