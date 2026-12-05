"""Generations (docs/spec/deploy.md): apply, an edit kept and not destroyed,
rollback, and a switch that moves the content of every link at once.
"""
import os
import subprocess

import pytest
from conftest import grip
from homes import Dots, apply, plan_check, replace

COPY = '[tools]\n\n[files]\n"~/.config/app.toml" = "copy"\n'


def test_rollback_to_an_empty_generation_restores_the_foreign_home(sandbox):
    dots = Dots(sandbox)
    profile = sandbox / ".profile"
    profile.write_bytes(b"export USER_SETTING=1\n")
    profile.chmod(0o640)
    app = sandbox / ".config/app.toml"
    app.write_bytes(b"original = true\n")
    app.chmod(0o600)
    link = sandbox / ".toolrc"
    link.symlink_to("my-original-target")

    # An empty *managed* home still has the user's own files. With only
    # generation 1, the implicit rollback has no predecessor.
    assert apply().returncode == 0
    refused = grip("rollback")
    assert refused.returncode == 2 and "E0503" in refused.stderr

    dots.manifest(COPY + '"~/.profile" = "block"\n')
    dots.write("home/.profile", "export FROM_DOTFILES=1\n")
    dots.write("home/.config/app.toml", "managed = true\n")
    dots.write("home/.toolrc", "managed\n")
    dots.write("home/.new-file", "only in generation 2\n")
    installed = apply("--yes", "--take-over")
    assert installed.returncode == 0, installed.stderr
    assert profile.read_bytes().startswith(b"export USER_SETTING=1\n")
    assert b"export FROM_DOTFILES=1\n" in profile.read_bytes()
    assert app.read_bytes() == b"managed = true\n"
    assert link.read_text() == "managed\n"
    assert (sandbox / ".new-file").is_symlink()
    assert apply("--yes").returncode == 0 and dots.generations() == [1, 2]

    restored = grip("rollback", "1")
    assert restored.returncode == 0, restored.stderr
    assert dots.current() == 1
    assert profile.read_bytes() == b"export USER_SETTING=1\n" and not profile.is_symlink()
    assert profile.stat().st_mode & 0o7777 == 0o640
    assert app.read_bytes() == b"original = true\n" and not app.is_symlink()
    assert app.stat().st_mode & 0o7777 == 0o600
    assert os.readlink(link) == "my-original-target"
    assert not os.path.lexists(sandbox / ".new-file")


# claim: T4
def test_update_changes_no_inode(sandbox):
    dots = Dots(sandbox)
    dots.write("home/.bashrc", "one\n")
    dots.write("home/.config/nvim/init.lua", "one\n")
    assert apply().returncode == 0
    links = [sandbox / ".bashrc", sandbox / ".config/nvim/init.lua"]
    before = [path.lstat().st_ino for path in links]
    dots.write("home/.bashrc", "two\n")
    dots.write("home/.config/nvim/init.lua", "two\n")
    result = apply()
    assert result.returncode == 0, result.stderr
    assert [path.lstat().st_ino for path in links] == before
    assert [path.read_text() for path in links] == ["two\n", "two\n"]
    assert dots.generations() == [1, 2]


def test_apply_edit_apply_rollback(sandbox):
    dots = Dots(sandbox, COPY)
    dots.write("home/.config/app.toml", "a = 1\n")
    dots.write("home/.bashrc", "one\n")
    result = grip("plan")
    assert result.returncode == 0
    assert "install ~/.config/app.toml (copy)" in result.stderr
    assert dots.generations() == [], "plan writes nothing"
    result = apply()
    assert (result.returncode, result.stderr) == (0, "Applied generation 1\n")
    app = sandbox / ".config/app.toml"
    assert app.read_text() == "a = 1\n" and not app.is_symlink()

    # An edit of the copy is refused, and nothing changes.
    app.write_text("mine\n")
    dots.write("home/.config/app.toml", "a = 2\n")
    result = apply()
    assert result.returncode == 2
    assert "E0501" in result.stderr and "--take-over" in result.stderr
    assert app.read_text() == "mine\n"
    assert dots.generations() == [1]
    # Taken over: the edit is displaced, not destroyed.
    result = apply("--take-over", str(app))
    assert result.returncode == 0, result.stderr
    assert app.read_text() == "a = 2\n"
    kept = [path for path in (dots.state / "private").rglob("app.toml") if path.read_text() == "mine\n"]
    assert kept, "the edit is kept under private/"
    assert (sandbox / ".bashrc").read_text() == "one\n"

    # Back: generation 1's copy, and the edit stays kept; forward again.
    result = grip("rollback")
    assert result.returncode == 0, result.stderr
    assert "Rolled back to generation 1" in result.stderr
    assert app.read_text() == "a = 1\n"
    assert plan_check().returncode == 1
    result = grip("rollback", "2")
    assert result.returncode == 0, result.stderr
    assert app.read_text() == "a = 2\n"
    assert plan_check().returncode == 0
    result = grip("rollback", "9")
    assert result.returncode == 2 and "E0503" in result.stderr

    # No longer managed: the copy goes, and what it displaced comes back.
    dots.manifest("[tools]\n")
    os.unlink(dots.root / "home/.config/app.toml")
    result = apply()
    assert result.returncode == 0, result.stderr
    assert app.read_text() == "mine\n"
    leftovers = [path for path in sandbox.rglob(".gripsack.*")]
    assert leftovers == []


def test_a_copy_on_another_filesystem(sandbox):
    mount = sandbox / "mnt"
    mount.mkdir()
    done = subprocess.run(["mount", "-t", "tmpfs", "tmpfs", str(mount)], capture_output=True, check=False)
    if done.returncode != 0:
        pytest.skip("cannot mount a tmpfs here")
    try:
        target = mount / "app.ini"
        target.write_text("theirs\n")
        dots = Dots(sandbox, f'[tools]\n\n[files]\n"{target}" = {{ copy = "app.ini" }}\n')
        dots.write("app.ini", "ours\n")
        result = apply("--take-over")
        assert result.returncode == 0, result.stderr
        assert target.read_text() == "ours\n"
        dots.write("app.ini", "ours 2\n")
        assert apply().returncode == 0
        assert target.read_text() == "ours 2\n"
        dots.manifest("[tools]\n")
        assert apply().returncode == 0
        assert target.read_text() == "theirs\n"
        assert [path.name for path in mount.iterdir()] == ["app.ini"]
    finally:
        subprocess.run(["umount", str(mount)], check=False)
