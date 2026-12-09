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
        (dots.root / "gripsack.lock").write_text("version = 1\n" + HELLO.block(url))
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

        # Nothing else to do; unmanaged, the link goes and nothing else of the
        # directory changes.
        assert run("plan", "--check", cwd=dots.root, host=host).returncode == 0
        dots.manifest(f'[tools]\nhello = "url:{url}"\n')
        result = run("apply", "--locked", cwd=dots.root, host=host)
        assert result.returncode == 0, result.stderr
        assert not destination.is_symlink() and not destination.exists()
        assert (outside / "share/hello").is_dir()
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
    # Unmanaged again: the user's link comes back as it was, to `target`.
    dots.manifest("[tools]\n")
    assert grip("apply", cwd=dots.root).returncode == 0
    assert os.readlink(link) == str(target)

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
