"""`grip sync`, `grip run` and `grip shell` with the real binary (docs/spec/env.md, cli.md).

The workspace's lock is written by hand; its tools come from a loopback HTTPS
host, are verified against the lock and are linked by digest.
"""
import fcntl
import os
from pathlib import Path
import select
import subprocess
import tomllib

import pytest
from conftest import GRIP
from envs import ReleaseHost, Tool, environment, run

HELLO = Tool("hello")
EXTRA = Tool("extra", "9.0")


@pytest.fixture
def host(tmp_path):
    host = ReleaseHost(tmp_path / "release-host")
    yield host
    host.stop()


def project(sandbox, host, *, lock=None, name="api"):
    """A project with `hello` in every environment and `extra` in `cpp`; both are locked."""
    directory = sandbox / name
    directory.mkdir()
    hello, extra = host.serve(HELLO), host.serve(EXTRA)
    (directory / "gripsack.toml").write_text(f"""\
[tools]
hello = "url:{hello}"

[env]
GREETING = "good day"
CACHE = "~/.cache/hello"

[environments.cpp.tools]
extra = "url:{extra}"

[environments.cpp.env]
GREETING = "bonjour"
""")
    blocks = lock if lock is not None else [EXTRA.block(extra), HELLO.block(hello)]
    (directory / "gripsack.lock").write_text("version = 2\n" + "".join(blocks))
    return directory


def state(sandbox):
    return sandbox / ".local/share/gripsack"


def test_run_prints_the_locked_version(sandbox, host):
    api = project(sandbox, host)
    result = run("run", "--", "hello", "--version", cwd=api, host=host)
    assert (result.returncode, result.stdout, result.stderr) == (0, "hello 1.2.3 --version\n", "")
    # Only the tool of the default environment was fetched, once, and it is
    # in the store under the tree digest the lock names.
    assert host.requests == ["/hello.tar"]
    assert os.listdir(state(sandbox) / "store") == [HELLO.tree]
    program = state(sandbox) / "store" / HELLO.tree / "bin/hello"
    assert program.stat().st_mode & 0o777 == 0o555

    # The command is a link to the tool's own program, by digest.
    [prepared] = (state(sandbox) / "envs").iterdir()
    assert os.readlink(prepared / "bin/hello") == str(program)

    # A second run asks for nothing, and the status is the command's own.
    result = run("run", "--", "sh", "-c", 'hello; echo "$GREETING"; exit 7', cwd=api, host=host)
    assert (result.returncode, result.stdout, result.stderr) == (7, "hello 1.2.3\ngood day\n", "")
    assert host.requests == ["/hello.tar"]

    # From a directory below, with `-C`, and with the server gone.
    host.stop()
    (api / "src").mkdir()
    assert run("run", "--", "hello", cwd=api / "src").stdout == "hello 1.2.3\n"
    assert run("-C", str(api), "run", "hello", cwd=sandbox).stdout == "hello 1.2.3\n"


def test_a_named_environment_has_the_default_and_its_own(sandbox, host):
    api = project(sandbox, host)
    script = 'hello; extra; echo "$GREETING|$GRIP_ENV|$CACHE"'
    result = run("run", "-e", "cpp", "--", "sh", "-c", script, cwd=api, host=host)
    assert result.stdout == f"hello 1.2.3\nextra 9.0\nbonjour|cpp|{sandbox}/.cache/hello\n", result.stderr
    # `-e default` is the default, which has no `extra`.
    result = run("run", "-e", "default", "--", "extra", cwd=api, host=host)
    assert result.returncode == 2
    assert result.stdout == ""
    assert result.stderr == (
        "error[E0403]: `extra` is not a command of the environment `default` and is not on `PATH`\n"
        " |\n"
        " = help: add the tool that has it to `[tools]`, or install it on this machine\n"
    )
    result = run("run", "-e", "rust", "--", "hello", cwd=api, host=host)
    assert result.returncode == 2
    assert result.stderr == "error[E0402]: unknown environment `rust`\n |\n = help: the file has `default`, `cpp`\n"


def test_the_caller_keeps_its_environment_and_its_path(sandbox, host):
    api = project(sandbox, host)
    script = 'echo "$MARKER"; echo "$PATH"'
    result = run("run", "--", "sh", "-c", script, cwd=api, host=host,
                 env={"MARKER": "kept", "PATH": "/usr/local/bin:/usr/bin:/bin"})
    marker, path = result.stdout.splitlines()
    assert marker == "kept"
    [prepared] = (state(sandbox) / "envs").iterdir()
    # The environment's commands first, then the caller's `PATH` as it was.
    assert path == f"{prepared}/bin:/usr/local/bin:/usr/bin:/bin"


# claim: ENV-10
def test_the_shell_names_itself(sandbox, host):
    api = project(sandbox, host)
    names = 'echo "$GRIPSACK_SHELL|$GRIPSACK_ROOT|$GRIP_ENV"\n'
    sh = {"SHELL": "/bin/sh"}

    def shell(*args, cwd=api, stdin=names, env=sh):
        result = run("shell", *args, cwd=cwd, host=host, env=env, stdin=stdin)
        assert result.returncode == 0, result.stderr
        return result.stdout.splitlines()

    assert shell() == [f"api|{api}|default"]
    assert shell("-e", "cpp") == [f"api:cpp|{api}|cpp"]
    # `run` exports the same names.
    result = run("run", "-e", "cpp", "--", "sh", "-c", names, cwd=api, host=host)
    assert result.stdout.splitlines() == [f"api:cpp|{api}|cpp"]

    # Top-level `name` overrides the directory name in GRIPSACK_SHELL (#690).
    named = project(sandbox, host, name="codecrafters-interpreter-cpp")
    (named / "gripsack.toml").write_text('name = "lc-cpp"\n' + (named / "gripsack.toml").read_text())
    assert shell(cwd=named) == [f"lc-cpp|{named}|default"]
    assert shell("-e", "cpp", cwd=named) == [f"lc-cpp:cpp|{named}|cpp"]
    result = run("run", "-e", "cpp", "--", "sh", "-c", names, cwd=named, host=host)
    assert result.stdout.splitlines() == [f"lc-cpp:cpp|{named}|cpp"]

    # Inside a shell, another shell replaces the names; leaving it gives the outer ones back.
    other = project(sandbox, host, name="web")
    nested = f"{names}(cd {other} && echo '{names.strip()}' | grip shell -e cpp)\n{names}"
    path = {"PATH": f"{GRIP.parent}:{os.environ['PATH']}", **sh}
    assert shell(stdin=nested, env=path) == [f"api|{api}|default", f"web:cpp|{other}|cpp", f"api|{api}|default"]

    # The home workspace has no project name to show and refuses top-level `name` (#690).
    home = sandbox / ".config/gripsack"
    home.mkdir(parents=True)
    (home / "gripsack.toml").write_text('name = "myhome"\n[environments.work.env]\nX = "1"\n')
    bad_home = run("check", cwd=sandbox)
    assert bad_home.returncode == 2 and "[E0134]" in bad_home.stderr, bad_home.stderr
    (home / "gripsack.toml").write_text("[environments.work.env]\nX = \"1\"\n")
    assert shell(cwd=sandbox) == [f"default|{home}|default"]
    assert shell("-e", "work", cwd=sandbox) == [f"work|{home}|work"]
    # `--home` from inside a project is the home workspace too.
    assert shell("--home", cwd=api) == [f"default|{home}|default"]

    # The shell is the user's, and it is the process: its status is `grip`'s.
    result = run("shell", cwd=api, host=host, env=sh, stdin="exit 3\n")
    assert result.returncode == 3


def test_sync_prepares_and_starts_nothing(sandbox, host):
    api = project(sandbox, host)
    result = run("sync", "-e", "cpp", cwd=api, host=host)
    assert (result.returncode, result.stdout, result.stderr) == (0, "", "")
    assert sorted(host.requests) == ["/extra.tar", "/hello.tar"]
    assert sorted(os.listdir(state(sandbox) / "store")) == sorted([HELLO.tree, EXTRA.tree])
    [prepared] = (state(sandbox) / "envs").iterdir()
    assert sorted(os.listdir(prepared)) == ["bin", "env.fish", "env.sh"]
    assert sorted(os.listdir(prepared / "bin")) == ["extra", "hello"]
    assert (prepared / "env.sh").read_text() == "export CACHE=\"$HOME\"/'.cache/hello'\nexport GREETING='bonjour'\n"
    # No process was started, so no root was written; nothing is left in staging.
    assert os.listdir(state(sandbox) / "roots/processes") == []
    assert os.listdir(state(sandbox) / "staging") == []
    # Private to the owner: the directory holds the values of `[env]`.
    assert (state(sandbox) / "envs").stat().st_mode & 0o777 == 0o700

    # Offline from here: the environment runs without the host.
    host.stop()
    assert run("run", "-e", "cpp", "--", "extra", cwd=api).stdout == "extra 9.0\n"
    assert run("sync", "-e", "cpp", cwd=api).returncode == 0


def test_locked_refuses_before_anything_is_fetched(sandbox, host):
    # The lock has lost the block of `hello`.
    api = project(sandbox, host, lock=[EXTRA.block(host.url(EXTRA))])
    result = run("--locked", "run", "--", "hello", "--version", cwd=api, host=host)
    assert result.returncode == 2
    assert result.stdout == ""
    assert result.stderr.startswith(
        "error[E0220]: the lock is not settled and `--locked` forbids completing it: `hello`\n"
    ), result.stderr
    assert "help: run `grip lock` and commit `gripsack.lock`, or drop `--locked`" in result.stderr
    for command in (["--locked", "sync"], ["--locked", "shell"], ["check", "--locked"]):
        assert run(*command, cwd=api, host=host).returncode == 2
    assert host.requests == []
    assert not (state(sandbox) / "store").exists() or os.listdir(state(sandbox) / "store") == []

    # Without `--locked` the command completes the lock (docs/spec/env.md,
    # step 1) and runs. The block it writes is the one written by hand here.
    result = run("run", "--", "hello", cwd=api, host=host)
    assert (result.returncode, result.stdout) == (0, "hello 1.2.3\n")
    # What completing the lock says is progress: stderr is a pipe here, so
    # the command's output is all there is (docs/spec/cli.md, Rendering).
    assert result.stderr == ""
    assert api.joinpath("gripsack.lock").read_text() == (
        "# gripsack.lock. Written by grip; do not edit.\nversion = 2\n"
        + EXTRA.block(host.url(EXTRA)) + HELLO.block(host.url(HELLO)))
    assert host.requests == ["/hello.tar"]

    # A settled lock passes `--locked`, also for an environment that needs only part of it.
    api.joinpath("gripsack.lock").write_text(
        "version = 2\n" + EXTRA.block(host.url(EXTRA)) + HELLO.block(host.url(HELLO)))
    assert run("--locked", "run", "--", "hello", cwd=api, host=host).stdout == "hello 1.2.3\n"


def test_pending_launch_rereads_both_files_after_taking_the_writer_lock(sandbox, host):
    api = project(sandbox, host, lock=[])
    assert run('run', '--', 'hello', cwd=api, host=host).returncode == 0
    manifest, lock = api / 'gripsack.toml', api / 'gripsack.lock'
    settled = lock.read_bytes()
    text = manifest.read_text()
    lock.write_text('version = 2\n')
    [writer] = (state(sandbox) / 'locks').glob('workspace-*')
    with writer.open('rb') as guard:
        fcntl.flock(guard, fcntl.LOCK_EX)
        child = subprocess.Popen([GRIP, '--verbose', 'run', '--', 'sh', '-c', 'echo "$GREETING"'],
                                 cwd=api, env=environment(host), stdout=subprocess.PIPE,
                                 stderr=subprocess.PIPE, text=True)
        try:
            assert select.select([child.stderr], [], [], 10)[0]
            assert 'Locking 2 tools' in child.stderr.readline()
            # Another writer settled it, and the author replaced the file,
            # while the launch was between preflight and exclusive flock.
            lock.write_bytes(settled)
            manifest.write_text(text.replace('good day', 'from the writer snapshot'))
            fcntl.flock(guard, fcntl.LOCK_UN)
            stdout, stderr = child.communicate(timeout=10)
            assert (child.returncode, stdout) == (0, 'from the writer snapshot\n'), stderr
            assert 'Locked' not in stderr and lock.read_bytes() == settled
        finally:
            child.kill()
            child.wait()


def test_launch_uses_the_pair_that_completed_the_lock(sandbox, host):
    # The resolution request is after the writer took the workspace lock
    # and read both inputs, but before it publishes the completed lock.
    kept = EXTRA.block(host.url(EXTRA)) + '# keep this too\n'
    api = project(sandbox, host, lock=[kept])
    manifest = api / 'gripsack.toml'
    replacement = api / 'edited.toml'
    replacement.write_text('# edited while locking\n[tools\n')
    host.before_get = lambda _: replacement.replace(manifest)
    result = run('run', '--', 'hello', cwd=api, host=host)
    assert (result.returncode, result.stdout) == (0, 'hello 1.2.3\n'), result.stderr
    assert kept in (api / 'gripsack.lock').read_text()
    assert host.requests == ['/hello.tar']

    # No cross-launch cache: the next launch diagnoses the replacement,
    # with a span in *its* text, and does not run the child or ask the host.
    bad = run('run', '--', 'hello', cwd=api, host=host)
    assert bad.returncode == 2 and not bad.stdout
    assert 'E0101' in bad.stderr and '[tools' in bad.stderr
    assert host.requests == ['/hello.tar']


def test_bytes_the_lock_does_not_name_are_not_used(sandbox, host):
    # The host serves an archive with another digest than the lock's.
    api = project(sandbox, host)
    host.served["/hello.tar"] = Tool("hello", "6.6.6").archive
    result = run("run", "--", "hello", cwd=api, host=host)
    assert result.returncode == 2
    assert result.stdout == ""
    assert result.stderr.startswith("error[E0301]: `hello` was not fetched: "), result.stderr
    assert HELLO.sha256 in result.stderr
    assert os.listdir(state(sandbox) / "store") == []
    assert os.listdir(state(sandbox) / "envs") == []
    assert os.listdir(state(sandbox) / "staging") == []

    # A host that is gone: E0305, and still nothing.
    host.stop()
    result = run("sync", cwd=api, host=host)
    assert result.returncode == 2
    assert result.stderr.startswith("error[E0305]: `hello` was not fetched: "), result.stderr


def test_a_command_two_tools_expose_is_refused_with_both_names(sandbox, host):
    clash = EXTRA.block(host.url(EXTRA), bin='{ extra = "bin/extra", hello = "bin/extra" }')
    api = project(sandbox, host, lock=[clash, HELLO.block(host.url(HELLO))])
    result = run("run", "-e", "cpp", "--", "hello", cwd=api, host=host)
    assert result.returncode == 2
    assert result.stderr.startswith("error[E0215]: `extra` and `hello` both expose the command `hello`\n"), result.stderr
    assert 'help: give one of them another name: `bin = [{ NAME = "bin/hello" }]` in `hello`' in result.stderr
    assert host.requests == []
    # `check` finds it offline, whichever environment is in use.
    result = run("check", cwd=api)
    assert result.returncode == 2
    assert result.stderr.count("error[E0215]") == 1
    # The default environment has only one of the two.
    assert run("run", "--", "hello", cwd=api, host=host).stdout == "hello 1.2.3\n"


def test_without_a_workspace_there_is_nothing_to_run(sandbox):
    result = run("run", "--", "true", cwd=sandbox)
    assert result.returncode == 2
    assert result.stderr.startswith("error[E0404]: no workspace found"), result.stderr


# claim: CLI-13
def test_launchers(sandbox, host):
    """Command launchers (#611) via `grip run` and `grip sync`: scratch tool
    and interpreter trees with a non-executable script, an argument-recording
    executable, a sandbox Conda prefix with `-I -X pycache_prefix=...`, decoy
    PATH, exact argv boundaries, non-zero exit propagation, and refusal on
    non-executable programs or stale locked recipes."""
    import subprocess
    from pathlib import Path
    from conda import HELPER, Channel, Package

    api = sandbox / "launcher-proj"
    (api / "tools/runtime/bin").mkdir(parents=True)
    (api / "tools/server/lib").mkdir(parents=True)
    (api / "tools/server/meta").mkdir(parents=True)

    # Executable interpreter: records argv NUL-delimited, reads --metapath if
    # given, and exits with $EXIT_CODE if requested.
    node = api / "tools/runtime/bin/node"
    node.write_text(
        "#!/bin/sh\n"
        "for a in \"$@\"; do printf '%s\\0' \"$a\"; done\n"
        "if [ -n \"${EXIT_CODE-}\" ]; then exit \"$EXIT_CODE\"; fi\n"
    )
    node.chmod(0o755)

    # Non-executable JS script (must work as an argument, never as a program).
    script_js = api / "tools/server/lib/tsserver.js"
    script_js.write_text("console.log('tsserver')\n")
    script_js.chmod(0o644)
    (api / "tools/server/meta/info.txt").write_text("meta-data\n")

    # Decoy interpreter on PATH must never be executed.
    decoy_bin = sandbox / "decoy-bin"
    decoy_bin.mkdir()
    decoy = decoy_bin / "node"
    decoy.write_text("#!/bin/sh\necho DECOY; exit 99\n")
    decoy.chmod(0o755)

    extra_tools = ""
    extra_env = {"PATH": str(decoy_bin)}
    has_conda = os.path.exists(HELPER)
    if has_conda:
        py_pkg = Package(
            "pyfake",
            "3.13.1",
            {
                "bin/python3": (
                    b"#!/bin/sh\n"
                    b"for a in \"$@\"; do printf '%s\\0' \"$a\"; done\n",
                    0o755,
                )
            },
        )
        channel = Channel(host, [py_pkg])
        extra_tools = (
            f'pyfake = {{ conda = "pyfake", channels = ["{channel.url}"], bin = ['
            '{ py = { run = [{ path = "bin/python3" }, "-I", "-X", { home = ".cache/grip-py", prefix = "pycache_prefix=" }] } }'
            "] }\n"
        )
        extra_env["GRIPSACK_CONDA_HELPER"] = HELPER

    manifest_text = (
        '[defaults]\nglibc = "2.28"\n\n'
        "[tools]\n"
        'runtime = { path = "tools/runtime", bin = [] }\n'
        'server = { path = "tools/server", bin = ['
        '{ tsserver = { run = [{ tool = "runtime", path = "bin/node" }, "--metapath", { path = "meta" }, { path = "lib/tsserver.js" }, { home = ".cache/ts", prefix = "--cache=" }] } }'
        "] }\n"
        f"{extra_tools}"
    )
    (api / "gripsack.toml").write_text(manifest_text)

    lock = run("lock", cwd=api, host=host, env=extra_env)
    assert lock.returncode == 0, lock.stderr
    lock_text = (api / "gripsack.lock").read_text()
    assert "[pin.linux-x86_64.launch]" in lock_text
    assert 'tsserver = [{ tool = "runtime", path = "bin/node" }' in lock_text

    # Launch via `grip run` with adversarial caller args and decoy PATH.
    caller_args = ["", "-n", "arg with 'quotes' $HOME `id` *", "line1\nline2"]
    res = run("run", "--", "tsserver", *caller_args, cwd=api, host=host, env=extra_env)
    assert res.returncode == 0, res.stderr
    parts = res.stdout.rstrip("\0").split("\0")
    trees = {pin["name"]: pin["linux-x86_64"].get("tree") for pin in tomllib.loads(lock_text)["pin"]}
    server = state(sandbox) / "store" / trees["server"]
    assert parts == [
        "--metapath",
        str(server / "meta"),
        str(server / "lib/tsserver.js"),
        f"--cache={sandbox}/.cache/ts",
        *caller_args,
    ]
    # Verify --metapath points to the real data directory with our file.
    assert (Path(parts[1]) / "info.txt").read_text() == "meta-data\n"

    # Non-zero exit status propagates faithfully.
    nonzero = run(
        "run", "--", "tsserver", cwd=api, host=host, env={**extra_env, "EXIT_CODE": "42"}
    )
    assert nonzero.returncode == 42

    # Sandbox Conda launcher passes `-I -X pycache_prefix=$HOME/.cache/grip-py`
    # outside the read-only store prefix, with zero writes into the prefix.
    if has_conda:
        py_res = run("run", "--", "py", "script.py", cwd=api, host=host, env=extra_env)
        assert py_res.returncode == 0, py_res.stderr
        py_parts = py_res.stdout.rstrip("\0").split("\0")
        assert py_parts == [
            "-I",
            "-X",
            f"pycache_prefix={sandbox}/.cache/grip-py",
            "script.py",
        ]
        assert str(state(sandbox) / "store") not in py_parts[2]

    # Running the prepared launcher directly under an empty caller environment
    # (only HOME + decoy PATH) still works without `grip`.
    [prepared] = (state(sandbox) / "envs").iterdir()
    direct = subprocess.run(
        [str(prepared / "bin/tsserver"), "direct arg"],
        env={"HOME": str(sandbox), "PATH": str(decoy_bin)},
        capture_output=True,
        text=True,
        check=False,
    )
    assert direct.returncode == 0, direct.stderr
    assert direct.stdout.rstrip("\0").split("\0")[-1] == "direct arg"

    # Stale launcher recipe under `--locked` is refused before publication.
    (api / "gripsack.toml").write_text(manifest_text.replace("--metapath", "--other"))
    stale = run("sync", "--locked", cwd=api, host=host, env=extra_env)
    assert stale.returncode == 2 and "E0220" in stale.stderr, stale.stderr

    # Non-executable JS script as PROGRAM is refused with E0214.
    (api / "gripsack.toml").write_text(
        '[tools]\n'
        'server = { path = "tools/server", bin = [{ bad = { run = [{ path = "lib/tsserver.js" }] } }] }\n'
    )
    bad = run("sync", cwd=api, host=host, env=extra_env)
    assert bad.returncode == 2 and "E0214" in bad.stderr, bad.stderr


# claim: ENV-15
def test_run_declared(sandbox, host):
    host.serve(HELLO)
    host.serve(EXTRA)
    # Caller PATH holds a host-only `pytest` AND a decoy `hello` executable.
    caller_bin = sandbox / "caller-bin"
    caller_bin.mkdir()
    for name, marker in [("pytest", "host-pytest"), ("hello", "host-decoy-hello"), ("hi", "host-decoy-hi")]:
        script = caller_bin / name
        script.write_text(f"#!/bin/sh\necho {marker} \"$@\"\n")
        script.chmod(0o755)
    caller_env = {"PATH": f"{caller_bin}:{os.environ['PATH']}"}

    # Project declares `hello` (default), alias `hi`, launcher `wrapped`, and layered `extra` in `cpp`.
    api = sandbox / "decl-proj"
    api.mkdir()
    (api / "tools/local/bin").mkdir(parents=True)
    local_bin = api / "tools/local/bin/greet"
    local_bin.write_text("#!/bin/sh\necho env-local \"$@\"\n")
    local_bin.chmod(0o755)
    (api / "gripsack.toml").write_text(
        '[tools]\n'
        f'hello = "url:{host.url(HELLO)}"\n'
        'local = { path = "tools/local", bin = ['
        '{ hi = "bin/greet" }, '
        '{ wrapped = { run = [{ path = "bin/greet" }, "from-launcher"] } }'
        '] }\n\n'
        '[environments.cpp.tools]\n'
        f'extra = "url:{host.url(EXTRA)}"\n'
    )
    # Pre-write lock for `hello` and `extra` without fetching anything yet, and lock `local`.
    lock_res = run("lock", cwd=api, host=host, env=caller_env)
    assert lock_res.returncode == 0, lock_res.stderr
    # Clear store and host requests so we verify `--declared` refuses BEFORE fetching or preparing!
    if (state(sandbox) / "store").exists():
        import shutil
        shutil.rmtree(state(sandbox) / "store")
    if (state(sandbox) / "envs").exists():
        import shutil
        shutil.rmtree(state(sandbox) / "envs")
    host.requests.clear()

    # 1. `--declared` refuses host-only `pytest` with E0406 before fetching or preparing anything.
    refused = run("run", "--locked", "--declared", "--", "pytest", "-q", cwd=api, host=host, env=caller_env)
    assert refused.returncode == 2
    assert "[E0406]" in refused.stderr, refused.stderr
    assert "`pytest` is not a command of the environment `default`" in refused.stderr
    assert host.requests == []
    assert not (state(sandbox) / "store").exists() or os.listdir(state(sandbox) / "store") == []

    # 2. `--declared` refuses path operands (`./hello`, `/bin/sh`) with E0406 before fetching.
    refused_path = run("run", "--locked", "--declared", "--", "./hello", cwd=api, host=host, env=caller_env)
    assert refused_path.returncode == 2
    assert "[E0406]" in refused_path.stderr, refused_path.stderr
    assert host.requests == []

    # 3. `--declared` refuses `extra` in default environment (only in `-e cpp`), before fetching.
    refused_layer = run("run", "--locked", "--declared", "--", "extra", cwd=api, host=host, env=caller_env)
    assert refused_layer.returncode == 2
    assert "[E0406]" in refused_layer.stderr, refused_layer.stderr
    assert host.requests == []

    # 4. Without `--declared`, `grip run -- pytest` still falls back to caller's PATH (default unchanged).
    fallback = run("run", "--locked", "--", "pytest", "-q", cwd=api, host=host, env=caller_env)
    assert (fallback.returncode, fallback.stdout) == (0, "host-pytest -q\n"), fallback.stderr

    # 5. With `--declared`, declared export (`hello`), alias (`hi`), launcher (`wrapped`),
    #    and layered command (`-e cpp -- extra`) execute the environment's own executables (never decoys).
    r_hello = run("run", "--locked", "--declared", "--", "hello", cwd=api, host=host, env=caller_env)
    assert (r_hello.returncode, r_hello.stdout) == (0, "hello 1.2.3\n"), r_hello.stderr
    r_alias = run("run", "--locked", "--declared", "--", "hi", "world", cwd=api, host=host, env=caller_env)
    assert (r_alias.returncode, r_alias.stdout) == (0, "env-local world\n"), r_alias.stderr
    r_launch = run("run", "--locked", "--declared", "--", "wrapped", "arg", cwd=api, host=host, env=caller_env)
    assert (r_launch.returncode, r_launch.stdout) == (0, "env-local from-launcher arg\n"), r_launch.stderr
    r_cpp = run("run", "--locked", "--declared", "-e", "cpp", "--", "extra", cwd=api, host=host, env=caller_env)
    assert (r_cpp.returncode, r_cpp.stdout) == (0, "extra 9.0\n"), r_cpp.stderr

    # 6. If the declared `path:` executable disappears on disk, `--declared` fails rather than
    #    falling through to `caller_bin/hi`!
    local_bin.unlink()
    missing_exec = run("run", "--locked", "--declared", "--", "hi", cwd=api, host=host, env=caller_env)
    assert missing_exec.returncode == 2
    assert "host-decoy-hi" not in missing_exec.stdout


def test_env_id(sandbox, host):
    """GRIPSACK_ENV_ID tracks managed commands, variables and editable: directories (#797, D-0117)."""
    api = project(sandbox, host)
    show = 'printf "%s|%s\\n" "$GRIPSACK_ENV_ID" "$PATH"\n'

    def query(*args, cwd=api):
        r = run("run", *args, "--", "sh", "-c", show, cwd=cwd, host=host)
        assert r.returncode == 0, r.stderr
        env_id, path = r.stdout.strip().split("|", 1)
        env_dir = Path(path.split(":")[0]).parent.name
        assert env_id == f"1-{env_dir[:16]}", (env_id, env_dir)
        return env_id

    id_default = query()
    id_cpp = query("-e", "cpp")
    assert id_default != id_cpp

    # `grip shell` exposes the exact same GRIPSACK_ENV_ID.
    sh_res = run("shell", "-e", "cpp", cwd=api, host=host, env={"SHELL": "/bin/sh"}, stdin='echo "$GRIPSACK_ENV_ID"\n')
    assert sh_res.returncode == 0, sh_res.stderr
    assert sh_res.stdout.strip() == id_cpp

    # Comment-only edit and reordered declarations do NOT change GRIPSACK_ENV_ID.
    toml = (api / "gripsack.toml").read_text()
    (api / "gripsack.toml").write_text("# comment\n" + toml)
    assert query() == id_default
    assert query("-e", "cpp") == id_cpp

    reordered = (
        "[environments.cpp.env]\n"
        'GREETING = "bonjour"\n\n'
        "[environments.cpp.tools]\n"
        f'extra = "url:{host.url(EXTRA)}"\n\n'
        "[env]\n"
        'CACHE = "~/.cache/hello"\n'
        'GREETING = "good day"\n\n'
        "[tools]\n"
        f'hello = "url:{host.url(HELLO)}"\n'
    )
    (api / "gripsack.toml").write_text(reordered)
    assert query() == id_default
    assert query("-e", "cpp") == id_cpp

    # Updating an unrelated environment (`cpp`) leaves default's GRIPSACK_ENV_ID unchanged
    # and changes `cpp`'s GRIPSACK_ENV_ID.
    (api / "gripsack.toml").write_text(reordered.replace('GREETING = "bonjour"', 'GREETING = "salut"'))
    assert query() == id_default
    id_cpp_v2 = query("-e", "cpp")
    assert id_cpp_v2 != id_cpp

    # Changing an inherited top-level variable changes both `default` and `cpp`.
    (api / "gripsack.toml").write_text(
        reordered.replace('CACHE = "~/.cache/hello"', 'CACHE = "~/.cache/hello2"')
    )
    assert query() != id_default
    assert query("-e", "cpp") != id_cpp

    # Two workspaces with one `editable:` tool produce distinct GRIPSACK_ENV_IDs.
    ids = []
    for ws_name in ("ws_a", "ws_b"):
        ws = sandbox / ws_name
        local_bin = ws / "tools/local/bin/local"
        local_bin.parent.mkdir(parents=True)
        local_bin.write_text("#!/bin/sh\necho local\n")
        local_bin.chmod(0o755)
        (ws / "gripsack.toml").write_text('[tools]\nlocal = "editable:tools/local"\n')
        assert run("lock", cwd=ws).returncode == 0
        ids.append(query(cwd=ws))
    assert ids[0] != ids[1]

    # A `path:` tool is its content, wherever the workspace is.
    ids = []
    for ws_name in ("ws_a", "ws_b"):
        ws = sandbox / ws_name
        (ws / "gripsack.toml").write_text('[tools]\nlocal = "path:tools/local"\n')
        assert run("lock", cwd=ws).returncode == 0
        ids.append(query(cwd=ws))
    assert ids[0] == ids[1]


# claim: ENV-16
def test_tool_value(sandbox, tmp_path):
    """Typed `[env]` tool paths and colon-joined lists under `run`, `shell`,
    and `env`, including `bin = []` library tools and glob refusal (`E0126`, #539)."""
    import io
    import tarfile

    def tar_bytes(entries: dict[str, bytes]) -> bytes:
        buf = io.BytesIO()
        with tarfile.open(fileobj=buf, mode="w") as tf:
            for rel, data in entries.items():
                info = tarfile.TarInfo(rel)
                info.size = len(data)
                info.mode = 0o644
                tf.addfile(info, io.BytesIO(data))
        return buf.getvalue()

    host = ReleaseHost(tmp_path / "host")
    host.served["/fmt.tar"] = tar_bytes({"fmt/include/fmt/core.h": b"// fmt\n"})
    host.served["/asio.tar"] = tar_bytes({"asio/include/asio.hpp": b"// asio\n", "asio/lib/python3.13/site.py": b"# py\n"})
    try:
        api = sandbox / "cpp-app"
        api.mkdir()
        (api / "gripsack.toml").write_text(
            "[tools]\n"
            f'fmt = {{ url = "{host.base}/fmt.tar", bin = [] }}\n'
            f'asio = {{ url = "{host.base}/asio.tar", bin = [] }}\n\n'
            "[env]\n"
            'FMT_HOME = { tool = "fmt" }\n'
            'PY_LIB = { tool = "asio", path = "lib/python3.*" }\n'
            'CMAKE_PREFIX_PATH = [{ tool = "fmt" }, { tool = "asio" }, "~/extra"]\n'
        )
        res = run(
            "run", "--", "sh", "-c",
            'printf "%s|%s|%s\\n" "$FMT_HOME" "$PY_LIB" "$CMAKE_PREFIX_PATH"',
            cwd=api, host=host,
        )
        assert res.returncode == 0, res.stderr
        fmt_home, py_lib, cmake_prefix = res.stdout.strip().split("|")
        assert (Path(fmt_home) / "include/fmt/core.h").read_text() == "// fmt\n"
        assert (Path(py_lib) / "site.py").read_text() == "# py\n"
        parts = cmake_prefix.split(":")
        assert len(parts) == 3
        assert parts[0] == fmt_home
        assert (Path(parts[1]) / "include/asio.hpp").read_text() == "// asio\n"
        assert parts[2] == str(sandbox / "extra")

        # Read-only `grip env` emits the exact same resolved exports!
        env_out = run("env", cwd=api, host=host)
        assert env_out.returncode == 0, env_out.stderr
        assert f"export FMT_HOME='{fmt_home}'" in env_out.stdout
        assert f"export PY_LIB='{py_lib}'" in env_out.stdout

        # Non-unique glob (`E0126`) and colon in list member (`E0126`) are refused.
        (api / "gripsack.toml").write_text(
            "[tools]\n"
            f'fmt = {{ url = "{host.base}/fmt.tar", bin = [] }}\n\n'
            "[env]\n"
            'BAD = { tool = "fmt", path = "missing/*.h" }\n'
        )
        bad_glob = run("sync", cwd=api, host=host)
        assert bad_glob.returncode == 2 and "[E0126]" in bad_glob.stderr, bad_glob.stderr

        (api / "gripsack.toml").write_text(
            "[tools]\n"
            f'fmt = {{ url = "{host.base}/fmt.tar", bin = [] }}\n\n'
            "[env]\n"
            'BAD = [{ tool = "fmt" }, "a:b"]\n'
        )
        bad_colon = run("sync", cwd=api, host=host)
        assert bad_colon.returncode == 2 and "[E0126]" in bad_colon.stderr, bad_colon.stderr
    finally:
        host.stop()


# claim: DEP-57
def test_home_tool_value_survives_apply(sandbox, tmp_path):
    """Home `[env]` tool path routes through `$GRIPSACK_HOME/current/tools/NAME`
    so an already-sourced shell follows `apply` and `rollback` (#539)."""
    import io
    import subprocess
    import tarfile
    from homes import Dots

    def tar_bytes(content: bytes) -> bytes:
        buf = io.BytesIO()
        with tarfile.open(fileobj=buf, mode="w") as tf:
            info = tarfile.TarInfo("jdk/version.txt")
            info.size = len(content)
            info.mode = 0o644
            tf.addfile(info, io.BytesIO(content))
        return buf.getvalue()

    host = ReleaseHost(tmp_path / "host")
    host.served["/jdk.tar"] = tar_bytes(b"v1\n")
    try:
        dots = Dots(
            sandbox,
            "[tools]\n"
            f'jdk = {{ url = "{host.base}/jdk.tar", bin = [] }}\n\n'
            "[env]\n"
            'JAVA_HOME = { tool = "jdk" }\n',
        )
        assert run("apply", cwd=dots.root, host=host).returncode == 0
        session = dots.state / "current/session/env.sh"
        java_home = subprocess.run(
            ["/bin/sh", "-c", f'. "{session}" && printf "%s" "$JAVA_HOME"'],
            env={"HOME": str(sandbox)},
            capture_output=True, text=True, check=True,
        ).stdout
        assert java_home == str(dots.state / "current/tools/jdk")
        assert (Path(java_home) / "version.txt").read_text() == "v1\n"

        # Update jdk to v2 and apply generation 2: the ALREADY-CAPTURED JAVA_HOME resolves to v2!
        host.served["/jdk.tar"] = tar_bytes(b"v2\n")
        assert run("update", "jdk", cwd=dots.root, host=host).returncode == 0
        assert run("apply", cwd=dots.root, host=host).returncode == 0
        assert (Path(java_home) / "version.txt").read_text() == "v2\n"

        # Rollback to generation 1: the SAME JAVA_HOME resolves back to v1!
        assert run("rollback", cwd=dots.root, host=host).returncode == 0
        assert (Path(java_home) / "version.txt").read_text() == "v1\n"
    finally:
        host.stop()


# claim: VIEW-2
def test_project_tool_paths(sandbox, tmp_path):
    """Opt-in `tool_paths = true` (#687): maintains `.gripsack/tools/NAME`
    (default) and `.gripsack/environments/ENV/tools/NAME` (named) for all
    tools including `bin = []`; `lock`/`update` does not switch the view until
    `sync`/`run`; unowned `.gripsack` is refused (`E0501`); home workspace
    refuses `tool_paths` (`E0134`); real CMake + Ninja + clangd consume the
    stable project tool link."""
    import io
    import shutil
    import subprocess
    import tarfile

    def tar_bytes(entries: dict[str, bytes]) -> bytes:
        buf = io.BytesIO()
        with tarfile.open(fileobj=buf, mode="w") as tf:
            for rel, data in entries.items():
                info = tarfile.TarInfo(rel)
                info.size = len(data)
                info.mode = 0o644
                tf.addfile(info, io.BytesIO(data))
        return buf.getvalue()

    v1 = tar_bytes({"mylib/include/mylib.hpp": b"#pragma once\ninline int mylib_val() { return 41; }\n"})
    v2 = tar_bytes({"mylib/include/mylib.hpp": b"#pragma once\ninline int mylib_val() { return 42; }\n"})

    host = ReleaseHost(tmp_path / "host")
    host.served["/mylib.tar"] = v1
    try:
        # 1. Home workspace refuses `tool_paths = true` with `E0134`.
        home_ws = sandbox / ".config/gripsack"
        home_ws.mkdir(parents=True)
        (home_ws / "gripsack.toml").write_text("tool_paths = true\n")
        home_res = run("check", cwd=home_ws, host=host)
        assert home_res.returncode == 2 and "[E0134]" in home_res.stderr, home_res.stderr

        # 2. Project with `tool_paths = true` and a `bin = []` C++ header library.
        proj = sandbox / "cpp-service"
        proj.mkdir()
        (proj / "gripsack.toml").write_text(
            "tool_paths = true\n\n"
            "[tools]\n"
            f'mylib = {{ url = "{host.base}/mylib.tar", bin = [] }}\n\n'
            "[environments.alt.tools]\n"
        )
        assert run("lock", cwd=proj, host=host).returncode == 0
        # Bare `lock` does NOT create `.gripsack`.
        assert not (proj / ".gripsack").exists()

        assert run("sync", cwd=proj, host=host).returncode == 0
        link_hdr = proj / ".gripsack/tools/mylib/include/mylib.hpp"
        assert "return 41" in link_hdr.read_text()

        # Real CMake + Ninja + clangd consumer witness (when installed in e2e image).
        if shutil.which("cmake") and shutil.which("ninja") and shutil.which("clangd"):
            (proj / "CMakeLists.txt").write_text(
                "cmake_minimum_required(VERSION 3.20)\n"
                "project(demo LANGUAGES CXX)\n"
                "add_executable(demo main.cpp)\n"
                'target_include_directories(demo PRIVATE "${CMAKE_SOURCE_DIR}/.gripsack/tools/mylib/include")\n'
            )
            (proj / "main.cpp").write_text(
                '#include "mylib.hpp"\n'
                "#include <iostream>\n"
                "int main() { std::cout << mylib_val() << '\\n'; return 0; }\n"
            )
            build = proj / "build"
            subprocess.run(
                ["cmake", "-G", "Ninja", "-DCMAKE_EXPORT_COMPILE_COMMANDS=ON", "-S", str(proj), "-B", str(build)],
                check=True, capture_output=True, text=True,
            )
            subprocess.run(["cmake", "--build", str(build)], check=True, capture_output=True, text=True)
            out = subprocess.run([str(build / "demo")], check=True, capture_output=True, text=True).stdout
            assert out.strip() == "41"
            clangd_res = subprocess.run(
                ["clangd", f"--compile-commands-dir={build}", f"--check={proj / 'main.cpp'}"],
                capture_output=True, text=True, check=False,
            )
            assert clangd_res.returncode == 0, clangd_res.stderr

        # 3. `update` changes the lock ONLY; `.gripsack/tools/mylib` stays at v1 until `sync`!
        host.served["/mylib.tar"] = v2
        assert run("update", "mylib", cwd=proj, host=host).returncode == 0
        assert "return 41" in link_hdr.read_text()

        # Named env `alt` gets v2 without retargeting default (still v1)!
        assert run("sync", "-e", "alt", cwd=proj, host=host).returncode == 0
        alt_hdr = proj / ".gripsack/environments/alt/tools/mylib/include/mylib.hpp"
        assert "return 42" in alt_hdr.read_text()
        assert "return 41" in link_hdr.read_text()

        # Default `sync` switches `.gripsack/tools/mylib` to v2!
        assert run("sync", cwd=proj, host=host).returncode == 0
        assert "return 42" in link_hdr.read_text()

        # 4. Unowned `.gripsack/` in another project is refused (`E0501`) untouched.
        foreign = sandbox / "unowned"
        (foreign / ".gripsack").mkdir(parents=True)
        (foreign / ".gripsack/user.txt").write_text("keep\n")
        (foreign / "gripsack.toml").write_text(
            "tool_paths = true\n\n"
            "[tools]\n"
            f'mylib = {{ url = "{host.base}/mylib.tar", bin = [] }}\n'
        )
        bad = run("sync", cwd=foreign, host=host)
        assert bad.returncode == 2 and "[E0501]" in bad.stderr, bad.stderr
        assert (foreign / ".gripsack/user.txt").read_text() == "keep\n"
        assert not (foreign / ".gripsack/tools").exists()
    finally:
        host.stop()



