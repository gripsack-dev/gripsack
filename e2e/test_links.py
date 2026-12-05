"""Links whose destination is outside `~` (docs/spec/deploy.md, `DEP-15`).

`generations/N/root/P` serves the absolute destination `/P`, as `home/P` serves
`~/P`: the destination is a stable link through `current/root/`, and the link of
the generation resolves into the tool's tree in the store.
"""
import os
import shutil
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
