"""A deployed digest keeps its name while doctor verifies a fresh source (#708)."""
import os
import pathlib

from conftest import grip
from envs import ReleaseHost, Tool, run
from homes import Dots, apply


def test_repair_deployed_tool_and_workspace_file(sandbox):
    tool = Tool("fonts")
    host = ReleaseHost(sandbox / "release-host")
    try:
        url = host.serve(tool)
        dots = Dots(sandbox, f'[tools]\nfonts = "url:{url}"\n[files]\n'
                    '"~/font" = { tool = "fonts", path = "README" }\n')
        dots.write("gripsack.lock", "version = 1\n" + tool.block(url))
        dots.write("home/.config-file", "config\n")
        result = run("apply", "--locked", cwd=dots.root, host=host)
        assert result.returncode == 0, result.stderr
        assert result.stderr.count("warning[W0515]") == int(os.geteuid() == 0)
        link = sandbox / "font"
        binding = link.lstat().st_ino
        tree = dots.state / "store" / tool.tree
        original = tree.stat().st_ino
        tree.chmod(0o755)
        (tree / ".uuid").write_text("font cache\n")
        tree.chmod(0o555)
        host.served["/fonts.tar"] = b"not the locked archive"
        refused = run("doctor", "--repair", cwd=dots.root, host=host)
        assert refused.returncode == 2 and "E0301" in refused.stderr, refused.stderr
        assert tree.stat().st_ino == original and (tree / ".uuid").exists()
        assert link.read_text() == "fonts\n"

        config = sandbox / ".config-file"
        config.resolve().chmod(0o644)
        config.write_text("changed\n")
        host.serve(tool)
        fixed = run("doctor", "--repair", cwd=dots.root, host=host)
        assert fixed.returncode == 0, fixed.stderr
        assert fixed.stderr.count("(verified replacement)") == 2
        assert tree.stat().st_ino != original and not (tree / ".uuid").exists()
        assert link.lstat().st_ino == binding and link.read_text() == "fonts\n"
        assert config.read_text() == "config\n"
        assert dots.generations() == [1] and dots.current() == 1
        assert grip("doctor", "--store").returncode == 0
    finally:
        host.stop()


def test_repair_reports_the_missing_path_tool_source(sandbox):
    dots = Dots(sandbox, '[tools]\nscripts = { path = "tools", bin = ["hi"] }\n')
    source = dots.write("tools/bin/hi", "#!/bin/sh\n", 0o755)
    result = apply()
    assert result.returncode == 0, result.stderr
    source.unlink()
    result = grip("doctor", "--repair")
    assert result.returncode == 2 and "E0508" in result.stderr, result.stderr
    assert "`path:` tool whose source is missing" in result.stderr and str(source) in result.stderr
    assert dots.current() == 1 and (sandbox / ".local/bin/hi").is_symlink()


def test_repair_defers_held_process_root_across_inherited_fd(sandbox):
    """#790: a background grandchild inheriting the process-root flock FD
    defers `doctor --repair` until it exits, keeping the tree readable."""
    import sys
    import time

    tool = Tool("worker")
    host = ReleaseHost(sandbox / "release-host")
    try:
        url = host.serve(tool)
        ws = sandbox / "proj"
        ws.mkdir()
        (ws / "gripsack.toml").write_text(f'[tools]\nworker = "url:{url}"\n')
        (ws / "gripsack.lock").write_text("version = 1\n" + tool.block(url))
        synced = run("sync", "--locked", cwd=ws, host=host)
        assert synced.returncode == 0, synced.stderr

        tree = sandbox / ".local/share/gripsack" / "store" / tool.tree
        ready = sandbox / "ready"
        release = sandbox / "release"
        still_ok = sandbox / "still_ok"
        child_script = (
            "import os, pathlib, sys, time\n"
            "ready, release, tree, ok = map(pathlib.Path, sys.argv[1:5])\n"
            "ready.write_text(str(os.getpid()))\n"
            "while not release.exists():\n"
            "    time.sleep(0.02)\n"
            "ok.write_text((tree / 'README').read_text())\n"
        )
        # Launch a detached grandchild via `grip run` whose parent exits right
        # away while the grandchild inherits the process root's flock FD.
        launched = run(
            "run",
            "--locked",
            "--",
            "sh",
            "-c",
            f'{sys.executable} -c "{child_script}" "{ready}" "{release}" "{tree}" "{still_ok}" >/dev/null 2>&1 &',
            cwd=ws,
            host=host,
        )
        assert launched.returncode == 0, launched.stderr

        deadline = time.monotonic() + 10.0
        while not ready.exists() and time.monotonic() < deadline:
            time.sleep(0.02)
        assert ready.exists(), "grandchild did not start"
        grandchild_pid = int(ready.read_text().strip())

        try:
            # Corrupt the tool tree by adding a stray file while keeping README readable.
            tree.chmod(0o755)
            (tree / "tamper").write_text("bad\n")
            tree.chmod(0o555)

            deferred = grip("doctor", "--repair", cwd=ws)
            assert deferred.returncode == 2, deferred.stderr
            assert "a running process holds a root for it" in deferred.stderr, deferred.stderr
            assert tree.exists(), "repair must not retire a leased object"
        finally:
            release.write_text("go\n")

        deadline = time.monotonic() + 10.0
        while not still_ok.exists() and time.monotonic() < deadline:
            time.sleep(0.02)
        assert still_ok.exists() and still_ok.read_text() == "worker\n"

        # Wait until the grandchild process has exited (or become a zombie whose
        # FDs are already closed by the kernel).
        deadline = time.monotonic() + 10.0
        while time.monotonic() < deadline:
            try:
                stat = pathlib.Path(f"/proc/{grandchild_pid}/stat").read_text()
            except FileNotFoundError:
                break
            if ") Z " in stat:
                break
            time.sleep(0.02)

        # Now that no process holds the root, `doctor --repair` retires the corrupt tree.
        retired = grip("doctor", "--repair", cwd=ws)
        assert retired.returncode == 0, retired.stderr
        assert "Removed store/" in retired.stderr, retired.stderr
        assert not tree.exists()
    finally:
        host.stop()


def test_equal_manifest_apply_restores_missing_current_object(sandbox):
    """#575: applying an equal manifest restores a missing object of `current`
    without allocating a new generation."""
    import shutil

    dots = Dots(sandbox, "")
    dots.write("home/.bashrc", "export PATH=1\n")
    assert apply().returncode == 0
    assert dots.generations() == [1]

    target = (sandbox / ".bashrc").resolve()
    obj_dir = target.parent
    obj_dir.chmod(0o755)
    shutil.rmtree(obj_dir)
    assert not obj_dir.exists()

    planned = grip("plan", "--check")
    assert planned.returncode != 0
    assert "restore missing objects of the current generation" in planned.stderr, planned.stderr

    diagnosed = grip("doctor")
    assert diagnosed.returncode == 2 and "E0508" in diagnosed.stderr, diagnosed.stderr
    assert "grip apply" in diagnosed.stderr, diagnosed.stderr

    restored = apply()
    assert restored.returncode == 0, restored.stderr
    assert dots.generations() == [1] and dots.current() == 1
    assert (sandbox / ".bashrc").read_text() == "export PATH=1\n"
    assert grip("doctor", "--store").returncode == 0


def test_repair_scoped_with_missing_non_current_generation_gc_hint(sandbox):
    """#489: a missing non-current generation object suggests `grip gc --keep N`
    and never blocks scoped repair of a corrupt current object."""
    import shutil

    dots = Dots(sandbox, "")
    dots.write("home/.bashrc", "gen-one\n")
    assert apply().returncode == 0
    gen1_obj = (sandbox / ".bashrc").resolve().parent

    dots.write("home/.bashrc", "gen-two\n")
    assert apply().returncode == 0
    gen2_obj = (sandbox / ".bashrc").resolve().parent
    assert dots.generations() == [1, 2]

    # Remove gen 1's object and corrupt gen 2's object.
    gen1_obj.chmod(0o755)
    shutil.rmtree(gen1_obj)
    gen2_file = (sandbox / ".bashrc").resolve()
    gen2_file.chmod(0o644)
    gen2_file.write_text("corrupted\n")

    repaired = grip("doctor", "--repair")
    assert repaired.returncode == 2, repaired.stderr
    assert "(verified replacement)" in repaired.stderr, repaired.stderr
    assert "E0508" in repaired.stderr and "grip gc --keep 1" in repaired.stderr, repaired.stderr
    assert (sandbox / ".bashrc").read_text() == "gen-two\n"

    pruned = grip("gc", "--keep", "1")
    assert pruned.returncode == 0, pruned.stderr
    assert grip("doctor", "--store").returncode == 0
