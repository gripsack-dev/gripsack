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
        dots.write("gripsack.lock", "version = 2\n" + tool.block(url))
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
    dots = Dots(sandbox, '[tools]\nscripts = { editable = "tools", bin = ["hi"] }\n')
    source = dots.write("tools/bin/hi", "#!/bin/sh\n", 0o755)
    result = apply()
    assert result.returncode == 0, result.stderr
    source.unlink()
    result = grip("doctor", "--repair")
    assert result.returncode == 2 and "E0508" in result.stderr, result.stderr
    assert "`editable:` tool whose source is missing" in result.stderr and str(source) in result.stderr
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
        (ws / "gripsack.lock").write_text("version = 2\n" + tool.block(url))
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


def _conda_home(sandbox):
    """Deploy a home workspace with a real offline Conda tool and return
    `(host, dots, prefix_dir, helper_env)`."""
    from conda import HELPER, PLACEHOLDER, Channel, Package, prefix_digest

    host = ReleaseHost(sandbox / "conda-host")
    libgreet = Package("libgreet", "0.1", {"share/greet/msg.txt": (b"greetings\n", 0o644)})
    hello = Package(
        "hello",
        "1.2",
        {"bin/hello": (f"#!/bin/sh\ncat {PLACEHOLDER}/share/greet/msg.txt\n".encode(), 0o755)},
        depends=["libgreet"],
        rewritten=["bin/hello"],
    )
    channel = Channel(host, [libgreet, hello])
    dots = Dots(
        sandbox,
        f'[defaults]\nglibc = "2.28"\n\n'
        f'[tools]\nhello = {{ conda = "hello", channels = ["{channel.url}"] }}\n\n'
        '[files]\n"~/greeting" = { tool = "hello", path = "share/greet/msg.txt" }\n',
    )
    helper_env = {"GRIPSACK_CONDA_HELPER": HELPER}
    locked = run("lock", cwd=dots.root, host=host, env=helper_env, timeout=180)
    assert locked.returncode == 0, locked.stderr
    applied = run("apply", "--locked", cwd=dots.root, host=host, env=helper_env, timeout=180)
    assert applied.returncode == 0, applied.stderr
    prefix = dots.state / "store" / prefix_digest([channel.sha256("hello"), channel.sha256("libgreet")])
    return host, dots, prefix, helper_env


# claim: STORE-25
def test_prefix_written_to(sandbox):
    """`doctor --store` detects writes into a recorded Conda prefix (#709)."""
    import json
    import pytest
    from conda import HELPER

    if not os.path.exists(HELPER):
        pytest.skip("no Conda helper in this image")
    host, _dots, prefix, _helper_env = _conda_home(sandbox)
    try:
        record = prefix / "conda-meta/gripsack-tree"
        assert record.is_file()
        assert len(record.read_text().strip()) == 64

        clean = grip("doctor", "--store")
        assert clean.returncode == 0, clean.stderr
        assert "1 Conda prefix verified" in clean.stderr, clean.stderr

        # Simulate a consumer (such as `pip install`) writing into the prefix.
        prefix.chmod(0o755)
        (prefix / "stray.py").write_text("print('mutated')\n")
        prefix.chmod(0o555)

        dirty = grip("doctor", "--store")
        assert dirty.returncode == 2, dirty.stderr
        assert "error[E0601]" in dirty.stderr, dirty.stderr
        assert "assemble it again from its packages" in dirty.stderr, dirty.stderr

        dirty_json = grip("doctor", "--store", "--json")
        assert dirty_json.returncode == 2 and dirty_json.stderr == ""
        doc = json.loads(dirty_json.stdout)
        assert doc["doctor"]["findings"] == 1
        assert doc["doctor"]["prefixes_verified"] == 0
        assert doc["doctor"]["prefixes"] == 0
        assert [d["code"] for d in doc["diagnostics"]] == ["E0601"]
    finally:
        host.stop()


# claim: STORE-27
def test_prefix_repaired_in_place(sandbox):
    """`doctor --repair` reassembles a differing deployed Conda prefix in place (#709)."""
    import subprocess
    import pytest
    from conda import HELPER

    if not os.path.exists(HELPER):
        pytest.skip("no Conda helper in this image")
    host, dots, prefix, helper_env = _conda_home(sandbox)
    try:
        recorded_before = (prefix / "conda-meta/gripsack-tree").read_text().strip()
        original_ino = prefix.stat().st_ino
        greeting_link = sandbox / "greeting"
        greeting_ino = greeting_link.lstat().st_ino
        cmd_link = sandbox / ".local/bin/hello"

        # Tamper with the prefix: add a stray file AND overwrite its relocated script.
        prefix.chmod(0o755)
        (prefix / "stray.py").write_text("mutated\n")
        bin_dir = prefix / "bin"
        bin_dir.chmod(0o755)
        (bin_dir / "hello").chmod(0o644)
        (bin_dir / "hello").write_text("#!/bin/sh\necho tampered\n")
        (bin_dir / "hello").chmod(0o555)
        bin_dir.chmod(0o555)
        prefix.chmod(0o555)

        repaired = run("doctor", "--repair", cwd=dots.root, host=host, env=helper_env, timeout=180)
        assert repaired.returncode == 0, repaired.stderr
        assert "(verified replacement)" in repaired.stderr, repaired.stderr

        # Prefix was atomically exchanged with a fresh directory matching the recorded digest.
        assert prefix.stat().st_ino != original_ino
        assert not (prefix / "stray.py").exists()
        assert (prefix / "conda-meta/gripsack-tree").read_text().strip() == recorded_before

        # Every destination resolving into the prefix still resolves and works.
        assert greeting_link.lstat().st_ino == greeting_ino
        assert greeting_link.read_text() == "greetings\n"
        out = subprocess.run([str(cmd_link)], capture_output=True, text=True, check=True)
        assert out.stdout == "greetings\n"

        clean = grip("doctor", "--store")
        assert clean.returncode == 0, clean.stderr
        assert "1 Conda prefix verified" in clean.stderr, clean.stderr
    finally:
        host.stop()
