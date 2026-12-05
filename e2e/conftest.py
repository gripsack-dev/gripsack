"""E2E harness: the real `grip` binary against fixtures, offline.

Rules:
- everything under tmp_path; HOME and GRIPSACK_HOME are redirected there, so a
  test can never touch the developer's real profile;
- offline only: sources are local files or a fake release host (`fake_release`).
  Network in e2e is a bug;
- the binary comes from GRIPSACK_BIN (set in docker; the `test` stage has
  already compiled it, so never rebuild from e2e).

The 0.63 flow tests are not carried. Tests for 1.0 are written with the
commands they cover (docs/spec/cli.md claim CLI-6: every documented example runs).
"""

from __future__ import annotations

import os
import shutil
import subprocess
from pathlib import Path

import pytest

# Repo-root-relative default: works from e2e/ (pytest) and the repo root.
_REPO_ROOT = Path(__file__).resolve().parent.parent
GRIP = Path(os.environ.get("GRIPSACK_BIN", str(_REPO_ROOT / "target/debug/grip")))


def _unseal_and_retry(function, path, _error):
    """Published store directories are read-only; restore owner write access on
    the directory that blocks removal, like `chmod -R u+w` before rm."""
    parent = os.path.dirname(path)
    for target in (path, parent):
        try:
            if os.path.isdir(target) and not os.path.islink(target):
                os.chmod(target, os.stat(target).st_mode | 0o700)
        except OSError:
            pass
    function(path)


_rmtree = shutil.rmtree


def _sealed_rmtree(path, *args, **kwargs):
    """`shutil.rmtree` that copes with sealed (read-only) store trees."""
    if "onerror" not in kwargs and "onexc" not in kwargs:
        kwargs["onexc"] = _unseal_and_retry
    return _rmtree(path, *args, **kwargs)


shutil.rmtree = _sealed_rmtree


@pytest.fixture
def sandbox(tmp_path, monkeypatch):
    """Redirect everything gripsack touches into tmp_path."""
    monkeypatch.setenv("HOME", str(tmp_path))
    monkeypatch.setenv("GRIPSACK_HOME", str(tmp_path / ".local/share/gripsack"))
    monkeypatch.delenv("XDG_DATA_HOME", raising=False)
    monkeypatch.delenv("XDG_CONFIG_HOME", raising=False)
    yield tmp_path


@pytest.fixture
def second_mount(sandbox):
    mount = sandbox / "mnt"
    mount.mkdir()
    done = subprocess.run(["mount", "-t", "tmpfs", "tmpfs", str(mount)], capture_output=True, check=False)
    if done.returncode != 0:
        pytest.skip("cannot mount a tmpfs here")
    try:
        yield mount
    finally:
        subprocess.run(["umount", str(mount)], check=True)


def grip(*args: str, cwd: Path | None = None, timeout: int = 60) -> subprocess.CompletedProcess:
    """Run `grip` with the sandbox environment and capture its output."""
    return subprocess.run(
        [str(GRIP), *args], cwd=cwd, capture_output=True, text=True, timeout=timeout, check=False
    )
