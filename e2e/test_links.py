"""Links whose destination is outside `~` (docs/spec/deploy.md, `DEP-15`).

`generations/N/root/P` serves the absolute destination `/P`, as `home/P` serves
`~/P`: the destination is a stable link through `current/root/`, and the link of
the generation resolves into the tool's tree in the store.
"""
import os
import shutil
import subprocess
import tempfile
from pathlib import Path

from envs import ReleaseHost, Tool, run
from homes import Dots

HELLO = Tool("hello")


# claim: DEP-15
def test_absolute_destination_into_a_tool(sandbox):
    host = ReleaseHost(sandbox / "release-host")
    # Outside the sandbox's `~`: a directory of its own under /tmp.
    outside = Path(tempfile.mkdtemp(prefix="gripsack-root-", dir="/tmp")).resolve()
    try:
        url = host.serve(HELLO)
        destination = outside / "share/hello/README"
        dots = Dots(sandbox)
        dots.manifest(f'[tools]\nhello = "url:{url}"\n\n[files]\n"{destination}" = {{ tool = "hello", path = "README" }}\n')
        (dots.root / "gripsack.lock").write_text("version = 2\n" + HELLO.block(url))
        result = run("apply", "--locked", cwd=dots.root, host=host)
        assert result.returncode == 0, result.stderr

        # A stable link through `current/root/`, which resolves to the tool's file.
        state = dots.state
        assert destination.is_symlink()
        assert Path(os.readlink(destination)) == state / f"current/root{destination}"
        served = state / f"generations/1/root{destination}"
        assert Path(os.readlink(served)) == state / "store" / HELLO.tree / "README"
        assert destination.read_text() == "hello\n"
        assert destination.resolve() == (state / "store" / HELLO.tree / "README").resolve()

        # Nothing else to do; unmanaged, the link goes with the directories made
        # for it, and what was there stays.
        assert run("plan", "--check", cwd=dots.root, host=host).returncode == 0
        dots.manifest(f'[tools]\nhello = "url:{url}"\n')
        result = run("apply", "--locked", cwd=dots.root, host=host)
        assert result.returncode == 0, result.stderr
        assert not destination.is_symlink() and not destination.exists()
        assert outside.is_dir() and not list(outside.iterdir())
    finally:
        host.stop()
        shutil.rmtree(outside)


def _hops(home: Path, state: Path, rest: str) -> tuple[str, str]:
    """`readlink` of `~/REST`, then of the generation's link it names."""
    public = os.readlink(home / rest)
    return public, os.readlink(public)


# claim: CLI-10
def test_external_symlink(sandbox):
    """`{ symlink = "/PATH" }` (#613): a link to a path Gripsack does not
    manage. Its target is never read; only `doctor` looks it up, and says so
    as an advisory."""
    import json

    from conftest import grip

    vendor = sandbox / "vendor"
    target = vendor / "bin/clangd"
    other = vendor / "bin/clangd-18"
    rest = ".local/bin/clangd"
    link = sandbox / rest

    def manifest(to: Path) -> str:
        return f'[tools]\n\n[files]\n"~/{rest}" = {{ symlink = "{to}" }}\n'

    dots = Dots(sandbox, manifest(target))
    state = dots.state

    # Dangling from the start: previewed, applied, applied again.
    planned = json.loads(grip("plan", "--json", cwd=dots.root).stdout)["plan"]
    [entry] = planned["destinations"]
    assert {key: entry[key] for key in ("destination", "action", "mode", "kind", "source", "tool", "target")} == {
        "destination": f"~/{rest}", "action": "install", "mode": "link", "kind": "external-link",
        "source": None, "tool": None, "target": str(target),
    }
    result = grip("apply", cwd=dots.root)
    assert result.returncode == 0, result.stderr
    assert _hops(sandbox, state, rest) == (str(state / f"current/home/{rest}"), str(target))
    inode = link.lstat().st_ino
    assert grip("plan", "--check", cwd=dots.root).returncode == 0
    doctor = grip("doctor", cwd=dots.root)
    assert doctor.returncode == 0, doctor.stderr
    assert "W0517" in doctor.stderr and str(target) in doctor.stderr

    # The target appears, changes and goes: only the advisory follows it.
    target.parent.mkdir(parents=True)
    target.write_text("#!/bin/sh\necho one\n")
    target.chmod(0o750)
    assert link.read_text() == "#!/bin/sh\necho one\n"
    assert "W0517" not in grip("doctor", cwd=dots.root).stderr
    target.write_text("#!/bin/sh\necho two\n")
    assert grip("plan", "--check", cwd=dots.root).returncode == 0
    target.unlink()
    assert grip("plan", "--check", cwd=dots.root).returncode == 0
    assert "W0517" in grip("doctor", cwd=dots.root).stderr

    # Another target, then back, both missing: two hops of text, one inode.
    dots.manifest(manifest(other))
    assert grip("apply", cwd=dots.root).returncode == 0
    assert _hops(sandbox, state, rest)[1] == str(other)
    assert grip("rollback", cwd=dots.root).returncode == 0
    assert _hops(sandbox, state, rest) == (str(state / f"current/home/{rest}"), str(target))
    assert link.lstat().st_ino == inode

    # A link made straight to the target is not Gripsack's, though both
    # name the same bytes.
    target.write_text("#!/bin/sh\necho three\n")
    target.chmod(0o750)
    link.unlink()
    link.symlink_to(target)
    refused = grip("plan", "--check", cwd=dots.root)
    assert refused.returncode != 0
    dots.manifest(manifest(other))
    refused = grip("apply", cwd=dots.root)
    assert refused.returncode != 0 and "E0501" in refused.stderr, refused.stderr
    # Taken over explicitly: kept as a link, never followed.
    taken = grip("apply", "--take-over", str(link), cwd=dots.root)
    assert taken.returncode == 0, taken.stderr
    assert _hops(sandbox, state, rest)[1] == str(other)
    # Unmanaged again: nothing stood there first. The user's link is kept as
    # it was, to `target`.
    dots.manifest("[tools]\n")
    assert grip("apply", cwd=dots.root).returncode == 0
    assert not link.is_symlink()
    [copy] = [path for path in (state / "private").rglob("clangd") if path.is_symlink()]
    assert os.readlink(copy) == str(target)
    assert str(copy) in grip("status", cwd=dots.root).stdout

    # Neither gc nor a repair touches what the link named.
    assert grip("gc", cwd=dots.root).returncode == 0
    assert grip("doctor", "--repair", cwd=dots.root).returncode == 0
    assert target.read_text() == "#!/bin/sh\necho three\n"
    assert target.stat().st_mode & 0o7777 == 0o750
    assert not other.exists()


# claim: CLI-10
def test_external_symlink_restores_a_dangling_original(sandbox):
    """A dangling link of the user's is taken over as a link and comes back
    dangling, without anything resolving it."""
    from conftest import grip

    rest = ".local/bin/tool"
    link = sandbox / rest
    link.parent.mkdir(parents=True)
    link.symlink_to(sandbox / "nowhere/tool")
    dots = Dots(sandbox, f'[tools]\n\n[files]\n"~/{rest}" = {{ symlink = "{sandbox}/vendor/tool" }}\n')
    result = grip("apply", "--take-over", str(link), cwd=dots.root)
    assert result.returncode == 0, result.stderr
    assert os.readlink(os.readlink(link)) == f"{sandbox}/vendor/tool"
    dots.manifest("[tools]\n")
    assert grip("apply", cwd=dots.root).returncode == 0
    assert os.readlink(link) == str(sandbox / "nowhere/tool")
    assert not (sandbox / "nowhere").exists() and not (sandbox / "vendor").exists()


# claim: CLI-12
def test_bin_directory(sandbox):
    """An environment's command directory (#610) with the real binary: the
    commands move there and back, a client whose PATH holds only that
    directory finds them, hooks find them through their generation, and what
    else stands there is the user's."""
    from conftest import grip

    manifest = (
        '[tools]\nscripts = { path = "tools", bin = ["hello"] }\n\n'
        '[hooks]\nprobe = "probe.sh"\n\n'
        '[environments.remote]\nbin = "~/opt/bin"\n\n'
        '[environments.alias]\nbin = "~/alias/bin"\n'
    )
    dots = Dots(sandbox, manifest)
    dots.write("tools/bin/hello", "#!/bin/sh\necho hello one\n", 0o755)
    dots.write("probe.sh", '#!/bin/sh -e\nhello >> "$HOME/ran.log"\n'
               'echo "${PATH%%:*}" >> "$HOME/path.log"\n')
    local, opt = sandbox / ".local/bin", sandbox / "opt/bin"
    opt.mkdir(parents=True)
    mine = opt / "mine"
    mine.write_text("#!/bin/sh\necho mine\n")
    mine.chmod(0o755)

    def client(directory: Path) -> str:
        """A non-interactive shell whose PATH is only `directory`."""
        done = subprocess.run(["/bin/sh", "-c", "hello"], env={"PATH": str(directory), "HOME": str(sandbox)},
                              capture_output=True, text=True, check=False)
        return done.stdout

    def apply(*args: str) -> subprocess.CompletedProcess:
        return grip("apply", *args, cwd=dots.root)

    def lines(name: str) -> list[str]:
        return (sandbox / name).read_text().splitlines()

    # The default: `~/.local/bin`, as 1.0.
    result = apply()
    assert result.returncode == 0, result.stderr
    assert os.readlink(local / "hello") == str(dots.state / "current/bin/hello")
    assert lines("path.log") == [str(local)]
    assert not (dots.state / "generations/1/commands").exists()

    # `remote`: the command moves; the hook runs again and finds it through
    # its generation's `commands/`; the user's program stays.
    result = apply("remote")
    assert result.returncode == 0, result.stderr
    assert not (local / "hello").exists() and not (local / "hello").is_symlink()
    assert os.readlink(opt / "hello") == str(dots.state / "current/home/opt/bin/hello")
    assert client(opt) == "hello one\n"
    assert lines("ran.log") == ["hello one", "hello one"]
    assert lines("path.log")[-1] == str(dots.state / "generations/2/commands")
    assert mine.read_text() == "#!/bin/sh\necho mine\n"
    assert grip("plan", "--check", cwd=dots.root).returncode == 0
    assert grip("status", cwd=dots.root).returncode == 0
    assert grip("doctor", cwd=dots.root).returncode == 0

    # An update keeps the public link: one inode, the new program.
    inode = (opt / "hello").lstat().st_ino
    dots.write("tools/bin/hello", "#!/bin/sh\necho hello two\n", 0o755)
    result = apply("remote")
    assert result.returncode == 0, result.stderr
    assert (opt / "hello").lstat().st_ino == inode
    assert client(opt) == "hello two\n"

    # Back to the default, then a rollback puts it in `~/opt/bin` again.
    result = apply("default")
    assert result.returncode == 0, result.stderr
    assert not (opt / "hello").is_symlink() and client(local) == "hello two\n"
    result = grip("rollback", cwd=dots.root)
    assert result.returncode == 0, result.stderr
    assert client(opt) == "hello two\n" and not (local / "hello").is_symlink()
    assert mine.is_file()

    # A foreign program at the command's path is drift: refused, kept.
    assert apply("default").returncode == 0
    theirs = opt / "hello"
    theirs.write_text("#!/bin/sh\necho theirs\n")
    theirs.chmod(0o755)
    result = apply("remote")
    assert result.returncode == 2 and "[E0501]" in result.stderr, result.stderr
    assert theirs.read_text() == "#!/bin/sh\necho theirs\n"
    theirs.unlink()

    # A command directory that is a link into the workspace: `E0507`.
    (sandbox / "alias").symlink_to(dots.root)
    (dots.root / "bin").mkdir()
    result = apply("alias")
    assert result.returncode == 2 and "[E0507]" in result.stderr, result.stderr
    assert list((dots.root / "bin").iterdir()) == []

    # An unwritable parent, where permissions bind (not as root).
    if os.geteuid() != 0:
        locked = sandbox / "opt"
        locked.chmod(0o555)
        (opt).chmod(0o555)
        try:
            result = apply("remote")
            assert result.returncode == 2, result.stderr
        finally:
            opt.chmod(0o755)
            locked.chmod(0o755)


# claim: CLI-13
def test_home_launcher(sandbox, tmp_path):
    """Home command launchers (#611): `plan --json` emits `kind: "launcher",
    source: ""`; direct home link and `#!/usr/bin/env COMMAND` hook invoke the
    same derived launcher under an empty caller env and decoy PATH; updating
    the interpreter pin, running `gc` with the old generation kept, stopping
    the server, and rolling back runs the old interpreter offline."""
    import io
    import json
    import subprocess
    import tarfile
    from envs import ReleaseHost, run
    from homes import Dots

    def archive_bytes(entries: dict[str, tuple[bytes, int]]) -> bytes:
        buf = io.BytesIO()
        with tarfile.open(fileobj=buf, mode="w") as tf:
            for rel, (data, mode) in entries.items():
                info = tarfile.TarInfo(rel)
                info.size = len(data)
                info.mode = mode
                tf.addfile(info, io.BytesIO(data))
        return buf.getvalue()

    rt_v1 = archive_bytes({
        "rt/bin/node": (
            b"#!/bin/sh\n"
            b"if [ -n \"${PROBE_LOG-}\" ]; then printf 'v1\\n' >> \"$PROBE_LOG\"; fi\n"
            b"printf 'v1\\0'\nfor a in \"$@\"; do printf '%s\\0' \"$a\"; done\n",
            0o755,
        ),
    })
    rt_v2 = archive_bytes({
        "rt/bin/node": (
            b"#!/bin/sh\n"
            b"if [ -n \"${PROBE_LOG-}\" ]; then printf 'v2\\n' >> \"$PROBE_LOG\"; fi\n"
            b"printf 'v2\\0'\nfor a in \"$@\"; do printf '%s\\0' \"$a\"; done\n",
            0o755,
        ),
    })
    srv_tar = archive_bytes({
        "srv/lib/tsserver.js": (b"console.log('srv')\n", 0o644),
        "srv/meta/m.txt": (b"meta\n", 0o644),
    })

    host = ReleaseHost(tmp_path / "host")
    host.served["/rt.tar"] = rt_v1
    host.served["/srv.tar"] = srv_tar
    try:
        manifest = (
            "[tools]\n"
            f'runtime = {{ url = "{host.base}/rt.tar", bin = [] }}\n'
            f'server = {{ url = "{host.base}/srv.tar", bin = ['
            '{ tsserver = { run = [{ tool = "runtime", path = "bin/node" }, "--metapath", { path = "meta" }, { path = "lib/tsserver.js" }, { home = ".cache/ts", prefix = "--cache=" }] } }'
            "] }\n\n"
            "[hooks]\n"
            'probe = { run = "hooks/probe.sh", env = { PROBE_LOG = "~/.probe.log" } }\n'
        )
        dots = Dots(sandbox, manifest)
        # Hook runs via `#!/usr/bin/env tsserver`, resolving to the same launcher
        # and hashing the derived launcher identity into its Interpreter atom.
        dots.write(
            "hooks/probe.sh",
            "#!/usr/bin/env tsserver\n"
            "# probe payload\n",
        )

        # Lock and inspect `plan --json`.
        lock = run("lock", cwd=dots.root, host=host)
        assert lock.returncode == 0, lock.stderr
        plan_res = run("plan", "--json", cwd=dots.root, host=host)
        assert plan_res.returncode == 0, f"{plan_res.stdout}\n{plan_res.stderr}"
        planned = json.loads(plan_res.stdout)["plan"]
        launcher_rows = [
            d for d in planned["destinations"] if d["destination"] == "~/.local/bin/tsserver"
        ]
        assert len(launcher_rows) == 1
        row = launcher_rows[0]
        assert {k: row[k] for k in ("mode", "kind", "source", "tool", "action")} == {
            "mode": "link",
            "kind": "launcher",
            "source": "",
            "tool": "server",
            "action": "install",
        }

        # Apply generation 1.
        applied = run("apply", cwd=dots.root, host=host)
        assert applied.returncode == 0, applied.stderr
        assert run("plan", "--check", cwd=dots.root, host=host).returncode == 0

        # Decoy PATH + minimal env: launch `~/.local/bin/tsserver` directly.
        decoy_bin = tmp_path / "decoy"
        decoy_bin.mkdir()
        (decoy_bin / "node").write_text("#!/bin/sh\necho DECOY; exit 99\n")
        (decoy_bin / "node").chmod(0o755)

        link = sandbox / ".local/bin/tsserver"
        assert link.is_symlink()
        direct = subprocess.run(
            [str(link), "caller 'x' $HOME", ""],
            env={"HOME": str(sandbox), "PATH": str(decoy_bin)},
            capture_output=True,
            text=True,
            check=False,
        )
        assert direct.returncode == 0, direct.stderr
        words = direct.stdout.removesuffix("\0").split("\0")
        assert words[0] == "v1"
        assert words[1] == "--metapath"
        assert (Path(words[2]) / "m.txt").read_text() == "meta\n"
        assert words[3].endswith("/lib/tsserver.js")
        assert words[4] == f"--cache={sandbox}/.cache/ts"
        assert words[5:] == ["caller 'x' $HOME", ""]

        # `#!/usr/bin/env tsserver` hook ran the v1 launcher!
        assert (sandbox / ".probe.log").read_text().splitlines() == ["v1"]

        # Update interpreter pin to v2, apply generation 2, run GC keeping
        # generation 1, then stop the server completely (offline!).
        host.served["/rt.tar"] = rt_v2
        upd = run("update", "runtime", cwd=dots.root, host=host)
        assert upd.returncode == 0, upd.stderr
        applied2 = run("apply", cwd=dots.root, host=host)
        assert applied2.returncode == 0, applied2.stderr

        direct2 = subprocess.run(
            [str(link)],
            env={"HOME": str(sandbox), "PATH": str(decoy_bin)},
            capture_output=True,
            text=True,
            check=False,
        )
        assert direct2.returncode == 0, direct2.stderr
        assert direct2.stdout.removesuffix("\0").split("\0")[0] == "v2"
        # `#!/usr/bin/env tsserver` hook automatically re-ran on interpreter pin update!
        assert (sandbox / ".probe.log").read_text().splitlines() == ["v1", "v2"]

        gc_res = run("gc", cwd=dots.root, host=host)
        assert gc_res.returncode == 0, gc_res.stderr
    finally:
        host.stop()

    # Completely offline: roll back to generation 1 and invoke the old v1 launcher!
    rb = run("rollback", cwd=dots.root)
    assert rb.returncode == 0, rb.stderr
    direct_rb = subprocess.run(
        [str(sandbox / ".local/bin/tsserver"), "after-rollback"],
        env={"HOME": str(sandbox), "PATH": str(tmp_path / "decoy")},
        capture_output=True,
        text=True,
        check=False,
    )
    assert direct_rb.returncode == 0, direct_rb.stderr
    rb_words = direct_rb.stdout.removesuffix("\0").split("\0")
    assert rb_words[0] == "v1"
    assert rb_words[-1] == "after-rollback"


def test_shared_exclude(sandbox):
    """[files] exclude applies to link, copy, and whole=true trees while
    keeping [home] exclude separate (#713)."""
    from homes import Dots, apply

    dots = Dots(
        sandbox,
        '[home]\n'
        'exclude = [".DS_Store"]\n\n'
        '[files]\n'
        'exclude = [".venv", "__pycache__"]\n'
        '"~/.claude/skills" = { copy = "skills", exclude = ["*.bak"] }\n'
        '"~/.config/nvim" = { link = "nvim" }\n'
        '"~/.bundle" = { link = "bundle/", whole = true, exclude = ["*.log"] }\n',
    )
    dots.write("home/.venv/keep", "from-home\n")
    dots.write("home/.DS_Store", "ignored\n")
    dots.write("skills/main.py", "ok\n")
    dots.write("skills/.venv/bin/python", "skip\n")
    dots.write("skills/__pycache__/main.pyc", "skip\n")
    dots.write("skills/old.bak", "skip\n")
    dots.write("nvim/init.lua", "lua\n")
    dots.write("nvim/__pycache__/x.pyc", "skip\n")
    dots.write("bundle/a.txt", "a\n")
    dots.write("bundle/.venv/x", "skip\n")
    dots.write("bundle/debug.log", "skip\n")

    res = apply()
    assert res.returncode == 0, res.stderr

    # home/ keeps `.venv` (separate `[home] exclude`), drops `.DS_Store`.
    assert (sandbox / ".venv/keep").read_text() == "from-home\n"
    assert not (sandbox / ".DS_Store").exists()
    # Copy & link trees drop `.venv`, `__pycache__`, and per-entry excludes.
    assert (sandbox / ".claude/skills/main.py").read_text() == "ok\n"
    assert not (sandbox / ".claude/skills/.venv").exists()
    assert not (sandbox / ".claude/skills/__pycache__").exists()
    assert not (sandbox / ".claude/skills/old.bak").exists()
    assert (sandbox / ".config/nvim/init.lua").read_text() == "lua\n"
    assert not (sandbox / ".config/nvim/__pycache__").exists()
    # Whole-directory link tree excludes both `[files] exclude` and entry `exclude`.
    assert (sandbox / ".bundle").is_symlink()
    assert (sandbox / ".bundle/a.txt").read_text() == "a\n"
    assert not (sandbox / ".bundle/.venv").exists()
    assert not (sandbox / ".bundle/debug.log").exists()


# claim: DEP-56
def test_tool_copy_foreign_file_survives(sandbox, tmp_path):
    """Copying out of a tool tree (`as = "copy"`, #711): `plan --json` emits
    mode copy + kind + tool + source; a consumer file (`.uuid`) written beside
    the copied files survives apply, tool update (changing one file and
    removing one), and rollback."""
    import io
    import json
    import tarfile
    from envs import ReleaseHost, run
    from homes import Dots

    def archive_bytes(entries: dict[str, bytes]) -> bytes:
        buf = io.BytesIO()
        with tarfile.open(fileobj=buf, mode="w") as tf:
            for rel, data in entries.items():
                info = tarfile.TarInfo(rel)
                info.size = len(data)
                info.mode = 0o644
                tf.addfile(info, io.BytesIO(data))
        return buf.getvalue()

    v1 = archive_bytes({
        "inter/extras/otf/Inter-Regular.otf": b"regular-v1",
        "inter/extras/otf/Inter-Bold.otf": b"bold-v1",
        "inter/extras/otf/README.txt": b"skip-me",
        "inter/themes/dark.tmTheme": b"dark-theme-v1",
    })
    v2 = archive_bytes({
        "inter/extras/otf/Inter-Regular.otf": b"regular-v2",
        "inter/extras/otf/README.txt": b"skip-me",
        "inter/themes/dark.tmTheme": b"dark-theme-v2",
    })

    host = ReleaseHost(tmp_path / "host")
    host.served["/inter.tar"] = v1
    try:
        dots = Dots(
            sandbox,
            '[tools]\n'
            f'inter = {{ url = "{host.base}/inter.tar", bin = [] }}\n\n'
            '[files]\n'
            '"~/.local/share/fonts/inter" = { tool = "inter", path = "extras/otf", as = "copy", exclude = ["*.txt"] }\n'
            '"~/.config/bat/default.theme" = { tool = "inter", path = "themes/*.tmTheme", as = "copy" }\n',
        )
        assert run("lock", cwd=dots.root, host=host).returncode == 0
        assert run("sync", cwd=dots.root, host=host).returncode == 0

        # Check `plan --json` reports mode="copy", kind="file", tool="inter", source inside tree.
        plan = run("plan", "--json", cwd=dots.root, host=host)
        assert plan.returncode == 0, plan.stderr
        payload = json.loads(plan.stdout)["plan"]
        assert payload["format"] == 1
        by_dest = {d["destination"]: d for d in payload["destinations"]}
        assert by_dest["~/.local/share/fonts/inter/Inter-Regular.otf"]["mode"] == "copy"
        assert by_dest["~/.local/share/fonts/inter/Inter-Regular.otf"]["kind"] == "file"
        assert by_dest["~/.local/share/fonts/inter/Inter-Regular.otf"]["tool"] == "inter"
        assert by_dest["~/.local/share/fonts/inter/Inter-Regular.otf"]["source"] == "extras/otf/Inter-Regular.otf"
        assert by_dest["~/.config/bat/default.theme"]["mode"] == "copy"
        assert by_dest["~/.config/bat/default.theme"]["tool"] == "inter"
        assert by_dest["~/.config/bat/default.theme"]["source"] == "themes/dark.tmTheme"
        assert "~/.local/share/fonts/inter/README.txt" not in by_dest

        # Apply generation 1.
        assert run("apply", cwd=dots.root, host=host).returncode == 0
        fonts = sandbox / ".local/share/fonts/inter"
        assert not fonts.is_symlink()
        assert (fonts / "Inter-Regular.otf").read_bytes() == b"regular-v1"
        assert (fonts / "Inter-Bold.otf").read_bytes() == b"bold-v1"
        assert not (fonts / "README.txt").exists()
        assert (sandbox / ".config/bat/default.theme").read_bytes() == b"dark-theme-v1"

        # Consumer (fontconfig) writes `.uuid` beside copied files.
        uuid_file = fonts / ".uuid"
        uuid_file.write_text("consumer-uuid-1234\n")

        # Update tool to v2 (updates Regular, removes Bold) and apply generation 2.
        host.served["/inter.tar"] = v2
        assert run("update", "inter", cwd=dots.root, host=host).returncode == 0
        assert run("apply", cwd=dots.root, host=host).returncode == 0
        assert (fonts / "Inter-Regular.otf").read_bytes() == b"regular-v2"
        assert not (fonts / "Inter-Bold.otf").exists()
        assert (sandbox / ".config/bat/default.theme").read_bytes() == b"dark-theme-v2"
        assert uuid_file.read_text() == "consumer-uuid-1234\n"

        # Rollback to generation 1 restores Bold + Regular v1 while keeping `.uuid`.
        assert run("rollback", cwd=dots.root, host=host).returncode == 0
        assert (fonts / "Inter-Regular.otf").read_bytes() == b"regular-v1"
        assert (fonts / "Inter-Bold.otf").read_bytes() == b"bold-v1"
        assert uuid_file.read_text() == "consumer-uuid-1234\n"
    finally:
        host.stop()


