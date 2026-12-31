"""`grip adopt PATH` with the real binary (docs/spec/authoring.md, #487, ADOPT-5)."""
import hashlib
import os
from pathlib import Path

import pytest

from conftest import grip


def snapshot_tree(root: Path) -> dict[str, tuple[str, int, str]]:
    """Snapshot every entry under `root` (kind, mode, digest-or-link-target)."""
    if not root.exists():
        return {}
    snap: dict[str, tuple[str, int, str]] = {}
    for dirpath, dirnames, filenames in os.walk(root, followlinks=False):
        dirnames.sort()
        filenames.sort()
        base = Path(dirpath)
        for name in dirnames:
            p = base / name
            rel = str(p.relative_to(root))
            st = os.lstat(p)
            if os.path.islink(p):
                snap[rel] = ("link", st.st_mode & 0o7777, os.readlink(p))
            else:
                snap[rel] = ("dir", st.st_mode & 0o7777, "")
        for name in filenames:
            p = base / name
            rel = str(p.relative_to(root))
            st = os.lstat(p)
            if os.path.islink(p):
                snap[rel] = ("link", st.st_mode & 0o7777, os.readlink(p))
            else:
                snap[rel] = ("file", st.st_mode & 0o7777, hashlib.sha256(p.read_bytes()).hexdigest())
    return snap


# claim: ADOPT-5
def test_adopt_directory_and_apply_without_takeover(sandbox):
    dot = sandbox / "dotfiles"
    dot.mkdir()
    assert grip("init", "--home", cwd=dot).returncode == 0
    (dot / "gripsack.toml").write_text(
        "[tools]\n\n"
        "[files]\n"
        "exclude = [\"**/*.bak\"]\n"
    )

    # Create a 20-file directory under ~/.config/helix plus one excluded .bak file and an empty subdir.
    helix = sandbox / ".config" / "helix"
    (helix / "themes").mkdir(parents=True)
    (helix / "empty-dir").mkdir()
    for i in range(20):
        f = helix / "themes" / f"theme-{i:02d}.toml"
        f.write_text(f"# theme {i}\n")
        os.chmod(f, 0o755 if i == 0 else 0o644)
    (helix / "themes" / "ignored.bak").write_text("backup\n")

    state = sandbox / ".local/share/gripsack"
    home_before = snapshot_tree(helix)
    state_before = snapshot_tree(state)

    # Adopt the whole directory: $HOME and $GRIPSACK_HOME must remain byte-identical!
    res = grip("adopt", str(helix), cwd=sandbox)
    assert (res.returncode, res.stdout) == (0, ""), res.stderr
    assert "Adopted 20 files into home/.config/helix" in res.stderr
    assert "20 destinations will be linked, none taken over" in res.stderr
    assert "Left out 1 excluded file" in res.stderr
    assert "= run `grip apply`" in res.stderr

    assert snapshot_tree(helix) == home_before
    assert snapshot_tree(state) == state_before
    assert not (dot / "home/.config/helix/themes/ignored.bak").exists()
    assert not (dot / "home/.config/helix/empty-dir").exists()
    # Executable bit preserved on theme-00.toml.
    assert (dot / "home/.config/helix/themes/theme-00.toml").stat().st_mode & 0o111 != 0

    # `grip apply` installs all 20 links WITHOUT `--take-over`!
    plan = grip("plan", "--check", cwd=sandbox)
    assert plan.returncode == 1
    applied = grip("apply", cwd=sandbox)
    assert applied.returncode == 0, applied.stderr
    assert (helix / "themes/theme-00.toml").is_symlink()
    assert (helix / "themes/theme-00.toml").read_text() == "# theme 0\n"
    assert grip("plan", "--check", cwd=sandbox).returncode == 0

    # Re-adopting already-met links succeeds with exit 0 and writes nothing.
    again = grip("adopt", str(helix), cwd=sandbox)
    assert again.returncode == 0, again.stderr
    assert "Unchanged 20 destinations already met" in again.stderr


# claim: DEP-59
@pytest.mark.parametrize("copy", [False, True], ids=["link", "copy"])
def test_adopted_file_returns_on_rollback(sandbox, copy):
    """#921: adopt, apply, rollback leaves the home as it was, mode included."""
    dot = sandbox / "dotfiles"
    dot.mkdir()
    assert grip("init", "--home", cwd=dot).returncode == 0
    (dot / "gripsack.toml").write_text("[tools]\n\n[files]\n")
    (dot / "home").mkdir(exist_ok=True)
    (dot / "home/.other").write_text("other\n")
    first = grip("apply", cwd=sandbox)
    assert first.returncode == 0, first.stderr

    mine = sandbox / ".mine"
    mine.write_text("precious\n")
    os.chmod(mine, 0o640)
    before = snapshot_tree(sandbox)[".mine"]
    adopted = grip("adopt", *(["--copy"] if copy else []), str(mine), cwd=sandbox)
    assert adopted.returncode == 0, adopted.stderr
    applied = grip("apply", cwd=sandbox)
    assert applied.returncode == 0, applied.stderr
    assert mine.is_symlink() != copy

    back = grip("rollback", cwd=sandbox)
    assert back.returncode == 0, back.stderr
    assert snapshot_tree(sandbox)[".mine"] == before


# claim: ADOPT-5
def test_adopt_refusals_and_private_copy(sandbox):
    dot = sandbox / "dotfiles"
    dot.mkdir()
    assert grip("init", "--home", cwd=dot).returncode == 0
    (dot / "gripsack.toml").write_text(
        "[tools]\n\n"
        "[files]\n"
        "\"~/.profile\" = \"block\"\n"
        "\"~/.extlink\" = { symlink = \"/opt/external\" }\n"
    )
    (dot / "home/.profile").write_text("export FOO=1\n")

    # 1. Private 0600 file is refused without --copy (E0707), then succeeds with --copy.
    secret = sandbox / ".netrc"
    secret.write_text("machine example login u\n")
    os.chmod(secret, 0o600)

    state = sandbox / ".local/share/gripsack"
    home_before = snapshot_tree(sandbox / ".netrc")
    state_before = snapshot_tree(state)

    refused = grip("adopt", str(secret), cwd=sandbox)
    assert refused.returncode == 2
    assert "error[E0707]" in refused.stderr
    assert "--copy" in refused.stderr
    assert not (dot / "home/.netrc").exists()

    adopted = grip("adopt", "--copy", str(secret), cwd=sandbox)
    assert (adopted.returncode, adopted.stdout) == (0, ""), adopted.stderr
    assert "1 destination will be copied, none taken over" in adopted.stderr
    assert snapshot_tree(sandbox / ".netrc") == home_before
    assert snapshot_tree(state) == state_before
    assert '"~/.netrc"   = "copy"' in (dot / "gripsack.toml").read_text()

    # Apply succeeds without `--take-over` and keeps `~/.netrc` private (0600).
    assert grip("apply", cwd=sandbox).returncode == 0
    assert (secret.stat().st_mode & 0o777) == 0o600
    assert grip("plan", "--check", cwd=sandbox).returncode == 0

    # Edit the deployed copy in $HOME -> drift -> `grip adopt` overwrites workspace source!
    secret.write_text("machine example login u2\n")
    assert grip("plan", "--check", cwd=sandbox).returncode == 1
    state_after_apply = snapshot_tree(state)
    ov = grip("adopt", str(secret), cwd=sandbox)
    assert ov.returncode == 0, ov.stderr
    assert (dot / "home/.netrc").read_text() == "machine example login u2\n"
    assert snapshot_tree(state) == state_after_apply
    # Next apply succeeds without `--take-over` and plan --check is 0!
    assert grip("apply", cwd=sandbox).returncode == 0
    assert grip("plan", "--check", cwd=sandbox).returncode == 0

    # 2. Block destination, external link, unmanaged symlink, and outside-~ are refused with E0707.
    for path in (sandbox / ".profile", sandbox / ".extlink", Path("/etc/hosts")):
        res = grip("adopt", str(path), cwd=sandbox)
        assert res.returncode == 2, f"{path}: {res.stderr}"
        assert "error[E0707]" in res.stderr

    # Unmanaged symlink with absolute target suggests `{ symlink = "..." }`.
    raw_link = sandbox / ".mylink"
    raw_link.symlink_to("/opt/my-target")
    res = grip("adopt", str(raw_link), cwd=sandbox)
    assert res.returncode == 2
    assert "error[E0707]" in res.stderr
    assert 'symlink = "/opt/my-target"' in res.stderr

    # 3. Conflict: different file already in `home/.bashrc` refuses with E0708 and overwrites nothing.
    (dot / "home/.bashrc").write_text("# workspace\n")
    (sandbox / ".bashrc").write_text("# live\n")
    conflict = grip("adopt", str(sandbox / ".bashrc"), cwd=sandbox)
    assert conflict.returncode == 2
    assert "error[E0708]" in conflict.stderr
    assert (dot / "home/.bashrc").read_text() == "# workspace\n"
