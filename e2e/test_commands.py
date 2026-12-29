"""Direct command links (docs/spec/env.md, `ENV-8`; D-0033, #476).

A command in `~/.local/bin` is a symlink that resolves straight to the tool's
own executable in the store: no wrapper, no launcher, no added variable, and
for a Conda tool no file under `etc/conda/activate.d` is opened or run.
"""
import os
import shutil
import subprocess

import pytest
from conda import HELPER, Channel, Package, prefix_digest
from envs import ReleaseHost, Tool, run
from homes import Dots

pytestmark = pytest.mark.skipif(not os.path.exists(HELPER), reason="no Conda helper in this image")

INSPECT_SCRIPT = (
    "#!/bin/sh\n"
    'printf "REAL=%s\\n" "$(readlink -f "$0")"\n'
    "/usr/bin/env -0\n"
)


@pytest.fixture
def host(tmp_path):
    host = ReleaseHost(tmp_path / "release-host")
    yield host
    host.stop()


def _parse_output(raw: bytes) -> tuple[str, dict[str, str]]:
    first, _, rest = raw.partition(b"\n")
    real = first.decode().removeprefix("REAL=")
    observed = {}
    for entry in rest.decode().split("\0"):
        if "=" in entry:
            key, value = entry.split("=", 1)
            observed[key] = value
    return real, observed


# claim: ENV-8
def test_links_are_direct(sandbox, host):
    """A release-asset command and a Conda command started through their links
    in `~/.local/bin` execute directly from the store with the caller's
    environment unchanged, and no `etc/conda/activate.d` script is opened."""
    asset_tool = Tool("direct-asset", script=INSPECT_SCRIPT)
    asset_url = host.serve(asset_tool)

    marker = sandbox / "activate-d-ran"
    conda_pkg = Package(
        "direct-conda",
        "1.0",
        {
            "bin/direct-conda": (INSPECT_SCRIPT.encode(), 0o755),
            "etc/conda/activate.d/hook.sh": (
                f'export CONDA_ACTIVATED=1\ntouch "{marker}"\n'.encode(),
                0o644,
            ),
        },
    )
    channel = Channel(host, [conda_pkg])

    dots = Dots(
        sandbox,
        '[defaults]\nglibc = "2.28"\n\n'
        "[tools]\n"
        f'direct-asset = "url:{asset_url}"\n'
        f'direct-conda = {{ conda = "direct-conda", channels = ["{channel.url}"] }}\n\n'
        "[env]\n"
        'WORKSPACE_ONLY = "should-not-leak-to-link"\n',
    )

    applied = run(
        "apply",
        cwd=dots.root,
        host=host,
        env={"GRIPSACK_CONDA_HELPER": HELPER},
    )
    assert applied.returncode == 0, applied.stderr
    assert "W0308" in applied.stderr, "locking should report the activate.d script"

    store = dots.state / "store"
    prefix = store / prefix_digest([channel.sha256("direct-conda")])
    activate_script = prefix / "etc/conda/activate.d/hook.sh"
    assert activate_script.is_file(), "the package's activate.d script is present in the prefix"

    caller_env = {
        "HOME": str(sandbox),
        "PATH": "/usr/bin:/bin",
        "CALLER_MARKER": "preserved-exact",
    }

    expectations = [
        (sandbox / ".local/bin/direct-asset", store / asset_tool.tree / "bin/direct-asset"),
        (sandbox / ".local/bin/direct-conda", prefix / "bin/direct-conda"),
    ]
    for link, target_exe in expectations:
        assert link.is_symlink(), f"{link} must be a symlink"
        assert link.resolve() == target_exe.resolve()

        proc = subprocess.run(
            [str(link)],
            env=caller_env,
            capture_output=True,
            check=True,
        )
        real, observed = _parse_output(proc.stdout)
        assert real == str(target_exe.resolve())
        assert observed["CALLER_MARKER"] == "preserved-exact"
        assert observed["HOME"] == str(sandbox)
        assert observed["PATH"] == "/usr/bin:/bin"
        for forbidden in (
            "CONDA_PREFIX",
            "CONDA_ACTIVATED",
            "GRIP_ENV",
            "GRIPSACK_SHELL",
            "GRIPSACK_ROOT",
            "GRIPSACK_ENV_ID",
            "WORKSPACE_ONLY",
        ):
            assert forbidden not in observed, f"{link.name} unexpectedly saw {forbidden}"

        if shutil.which("strace"):
            traced = subprocess.run(
                ["strace", "-e", "trace=openat", str(link)],
                env=caller_env,
                capture_output=True,
                check=True,
            )
            assert b"activate.d" not in traced.stderr, traced.stderr

    assert not marker.exists(), "etc/conda/activate.d script must never run"
