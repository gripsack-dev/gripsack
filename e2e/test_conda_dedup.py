"""`conda:` tools with the real binary and the real helper (docs/spec/store.md, env.md).

A Conda channel on a loopback HTTPS host (`conda.py`), offline: `grip lock`
solves through the helper, the archives become Package objects, each tool's
prefix is built from them by hard link, and `grip run` starts the tool's
commands from its prefix.
"""
import os
from pathlib import Path

import pytest
from conda import HELPER, PLACEHOLDER, Channel, Package, prefix_digest, probe
from envs import ReleaseHost, run
from homes import Dots

pytestmark = pytest.mark.skipif(not os.path.exists(HELPER), reason="no Conda helper in this image")


@pytest.fixture
def host(tmp_path):
    host = ReleaseHost(tmp_path / "release-host")
    yield host
    host.stop()


def libgreet() -> Package:
    return Package("libgreet", "0.1", {"share/greet/msg.txt": (b"greetings\n", 0o644)})


def hello(probe_bytes: bytes | None = None) -> Package:
    files = {
        "bin/hello": (f"#!/bin/sh\ncat {PLACEHOLDER}/share/greet/msg.txt\n".encode(), 0o755),
        "etc/conda/activate.d/hello.sh": (b"export HELLO_ACTIVATED=1\n", 0o644),
    }
    if probe_bytes is not None:
        files["bin/probe"] = (probe_bytes, 0o755)
    return Package("hello", "1.2", files, depends=["libgreet"], rewritten=["bin/hello"])


def bye() -> Package:
    return Package("bye", "3.0", {"bin/bye": (b"#!/bin/sh\necho bye\n", 0o755)}, depends=["libgreet"])


def project(sandbox: Path, channel: Channel, tools: str) -> Path:
    directory = sandbox / "api"
    directory.mkdir(exist_ok=True)
    (directory / "gripsack.toml").write_text(f'[defaults]\nglibc = "2.28"\n\n[tools]\n{tools}')
    return directory


def env(host: ReleaseHost) -> dict[str, str]:
    return {"GRIPSACK_CONDA_HELPER": HELPER}


def store(sandbox: Path) -> Path:
    return sandbox / ".local/share/gripsack/store"


def test_home_can_deploy_a_file_from_another_environments_conda_prefix(sandbox, host):
    channel = Channel(host, [libgreet(), hello()])
    dots = Dots(sandbox, f'''[environments.toolshed.tools]
hello = {{ conda = "hello", channels = ["{channel.url}"] }}
[files]
"~/message" = {{ tool = "hello", path = "share/greet/msg.txt" }}
''')
    for args in [("lock",), ("plan",), ("apply", "--locked"), ("plan", "--check")]:
        result = run(*args, cwd=dots.root, host=host, env=env(host))
        assert result.returncode == 0, (args, result.stderr)
    prefix = prefix_digest([channel.sha256("hello"), channel.sha256("libgreet")])
    assert (sandbox / "message").resolve() == store(sandbox) / prefix / "share/greet/msg.txt"
    assert (sandbox / "message").read_bytes() == b"greetings\n"


def test_a_conda_tool_is_locked_and_runs_from_its_prefix(sandbox, host, tmp_path):
    probe_bytes = probe(tmp_path / "probe")
    channel = Channel(host, [libgreet(), hello(probe_bytes)])
    api = project(sandbox, channel, f'hello = {{ conda = "hello", channels = ["{channel.url}"] }}\n')
    locked = run("lock", cwd=api, host=host, env=env(host), timeout=180)
    assert locked.returncode == 0, locked.stderr
    # W0308: the activation script is named and not run.
    assert "warning[W0308]" in locked.stderr
    assert "etc/conda/activate.d/hello.sh" in locked.stderr
    lock = (api / "gripsack.lock").read_text()
    assert f"{channel.url}/linux-64/hello-1.2-h0_0.tar.bz2" in lock
    assert channel.sha256("libgreet") in lock

    # The rewritten script names the prefix it is in.
    result = run("run", "--", "hello", cwd=api, host=host, env=env(host))
    assert (result.returncode, result.stdout) == (0, "greetings\n"), result.stderr
    prefix = store(sandbox) / prefix_digest([channel.sha256("hello"), channel.sha256("libgreet")])
    assert f"cat {prefix}/share/greet/msg.txt" in (prefix / "bin/hello").read_text()
    assert (prefix / "bin/hello").stat().st_mode & 0o777 == 0o555
    # Nothing was activated.
    result = run("run", "--", "sh", "-c", 'echo "${HELLO_ACTIVATED-unset}"', cwd=api, host=host, env=env(host))
    assert result.stdout == "unset\n", result.stderr

    # #437: a program that finds its data through `/proc/self/exe` runs.
    if probe_bytes is not None:
        result = run("run", "--", "probe", cwd=api, host=host, env=env(host))
        assert (result.returncode, result.stdout) == (0, "greetings\n"), result.stderr


# claim: STORE-9
def test_shared_package(sandbox, host):
    channel = Channel(host, [libgreet(), hello(), bye()])
    tools = (
        f'hello = {{ conda = "hello", channels = ["{channel.url}"] }}\n'
        f'bye = {{ conda = "bye", channels = ["{channel.url}"] }}\n'
    )
    api = project(sandbox, channel, tools)
    locked = run("lock", cwd=api, host=host, env=env(host), timeout=180)
    assert locked.returncode == 0, locked.stderr
    for command, said in [("hello", "greetings\n"), ("bye", "bye\n")]:
        result = run("run", "--", command, cwd=api, host=host, env=env(host))
        assert (result.returncode, result.stdout) == (0, said), result.stderr

    # Each archive was downloaded once, the shared one too.
    shared = "/chan/linux-64/libgreet-0.1-h0_0.tar.bz2"
    assert host.requests.count(shared) == 1, host.requests
    first = store(sandbox) / prefix_digest([channel.sha256("hello"), channel.sha256("libgreet")])
    second = store(sandbox) / prefix_digest([channel.sha256("bye"), channel.sha256("libgreet")])
    package = store(sandbox) / channel.sha256("libgreet")
    inodes = {(path / "share/greet/msg.txt").stat().st_ino for path in (first, second, package)}
    assert len(inodes) == 1
    # Each prefix records its packages, the shared one with its tree.
    for prefix in (first, second):
        record = (prefix / "conda-meta/gripsack-packages").read_text()
        assert channel.sha256("libgreet") in record
