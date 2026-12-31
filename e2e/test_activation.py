"""Shell activation, `grip env`, `grip hook`, `activate_in`, live-view GC, and direnv (#326, #796, #797, #688)."""
from __future__ import annotations

import json
import os
import shutil
import subprocess
from pathlib import Path

import pytest

from conftest import GRIP, grip
from envs import ReleaseHost, Tool, run

HELLO = Tool("hello")
EXTRA = Tool("extra", "9.0")


@pytest.fixture
def host(tmp_path):
    srv = ReleaseHost(tmp_path / "release-host")
    yield srv
    srv.stop()


def state(sandbox: Path) -> Path:
    return sandbox / ".local/share/gripsack"


def make_project(sandbox: Path, host: ReleaseHost, *, name: str = "api", manifest_extra: str = "") -> Path:
    directory = sandbox / name
    directory.mkdir(parents=True, exist_ok=True)
    hello, extra = host.serve(HELLO), host.serve(EXTRA)
    (directory / "gripsack.toml").write_text(
        f"""\
{manifest_extra}[tools]
hello = "url:{hello}"

[env]
GREETING = "good day"
CFLAGS = "-O2 -Wall"
CACHE = "~/.cache/hello"

[environments.cpp.tools]
extra = "url:{extra}"

[environments.cpp.env]
GREETING = "bonjour"
"""
    )
    (directory / "gripsack.lock").write_text("version = 2\n" + EXTRA.block(extra) + HELLO.block(hello))
    return directory


def run_shell(shell: str, script: str, *, cwd: Path, env: dict[str, str]) -> subprocess.CompletedProcess:
    exe = shutil.which(shell)
    assert exe is not None, f"shell `{shell}` must be installed in the e2e image"
    cmd = [exe, "-c", script]
    return subprocess.run(cmd, cwd=cwd, env=env, capture_output=True, text=True, timeout=60, check=False)


# claim: ENV-9
@pytest.mark.parametrize("shell", ["bash", "zsh", "fish"])
def test_path_is_appended_never_moved(sandbox: Path, shell: str):
    """With ~/.local/bin first, last, middle, and absent, `grip hook` leaves PATH
    unchanged in the first three cases and appends it as the last entry in the fourth."""
    local_bin = str(sandbox / ".local/bin")
    grip_dir = str(GRIP.parent)
    cases = [
        ("first", f"{local_bin}:{grip_dir}:/usr/bin:/bin", f"{local_bin}:{grip_dir}:/usr/bin:/bin"),
        ("last", f"{grip_dir}:/usr/bin:/bin:{local_bin}", f"{grip_dir}:/usr/bin:/bin:{local_bin}"),
        ("middle", f"{grip_dir}:{local_bin}:/usr/bin:/bin", f"{grip_dir}:{local_bin}:/usr/bin:/bin"),
        ("absent", f"{grip_dir}:/usr/bin:/bin", f"{grip_dir}:/usr/bin:/bin:{local_bin}"),
    ]
    for label, start_path, expected_path in cases:
        env = {
            "HOME": str(sandbox),
            "PATH": start_path,
            "XDG_CONFIG_HOME": str(sandbox / ".config"),
            "XDG_DATA_HOME": str(sandbox / ".local/share"),
        }
        if shell == "fish":
            script = 'grip hook fish | source; string join ":" $PATH'
        else:
            script = f'eval "$(grip hook {shell})"; printf "%s\\n" "$PATH"'
        proc = run_shell(shell, script, cwd=sandbox, env=env)
        assert proc.returncode == 0, f"{shell}/{label}: {proc.stderr}"
        assert proc.stdout.strip() == expected_path, f"{shell}/{label}: got {proc.stdout!r}"


@pytest.mark.parametrize("shell", ["bash", "zsh", "fish"])
def test_cd_activation_and_exact_restore(sandbox: Path, host: ReleaseHost, shell: str):
    """cd in and out switches PATH and variables in bash, zsh and fish, restores prior
    values and unset variables exactly, prints one line for an unprepared project,
    sources home session env, and honours `activate_in`."""
    # Home workspace with session [env] and [environments.cpp] activate_in = ["~/workspace/cpp"]
    home_ws = sandbox / "dots"
    home_ws.mkdir()
    extra_url = host.serve(EXTRA)
    (home_ws / "gripsack.toml").write_text(
        f"""\
[env]
HOME_SESSION_VAR = "from-home-session"

[environments.cpp]
activate_in = ["~/workspace/cpp"]

[environments.cpp.tools]
extra = "url:{extra_url}"

[environments.cpp.env]
CPP_MODE = "active-cpp"
"""
    )
    (home_ws / "gripsack.lock").write_text("version = 2\n" + EXTRA.block(extra_url))
    assert grip("init", "--home", cwd=home_ws).returncode == 0
    assert grip("apply", "--yes", cwd=home_ws).returncode == 0
    assert run("--home", "sync", "-e", "cpp", cwd=home_ws, host=host).returncode == 0

    # Prepared project A (with explicit prompt name) and unprepared project B
    proj_a = make_project(sandbox, host, name="proj_a", manifest_extra='name = "alpha"\n')
    assert run("sync", cwd=proj_a, host=host).returncode == 0

    proj_unprepared = make_project(sandbox, host, name="proj_unprepared")
    # Modify GREETING so proj_unprepared has a different, unprepared EnvDigest
    (proj_unprepared / "gripsack.toml").write_text(
        (proj_unprepared / "gripsack.toml").read_text().replace("good day", "never synced")
    )

    leetcode = sandbox / "workspace/cpp/leetcode"
    leetcode.mkdir(parents=True)
    # A project nested inside ~/workspace/cpp overrides activate_in
    nested_proj = make_project(sandbox, host, name="workspace/cpp/nested")
    assert run("sync", cwd=nested_proj, host=host).returncode == 0

    outside = sandbox / "outside"
    outside.mkdir()

    base_path = f"{GRIP.parent}:/usr/local/bin:/usr/bin:/bin"
    expected_restored_path = f"{base_path}:{sandbox / '.local/bin'}"
    env = {
        "HOME": str(sandbox),
        "PATH": base_path,
        "XDG_CONFIG_HOME": str(sandbox / ".config"),
        "XDG_DATA_HOME": str(sandbox / ".local/share"),
        "GREETING": "user's original $value",
        "EMPTY_BEFORE": "",
    }

    if shell == "fish":
        script = f"""
grip hook fish | source
echo "INIT|$HOME_SESSION_VAR|$PATH"
cd {proj_a}
echo "IN_A|"(hello)"|$GREETING|$CFLAGS|$CACHE|$GRIPSACK_SHELL|$GRIP_ENV|$GRIPSACK_ENV_ID"
cd {outside}
set -l has_cache (set -q CACHE; and echo yes; or echo no)
set -l has_shell (set -q GRIPSACK_SHELL; and echo yes; or echo no)
echo "OUT_A|$GREETING|$has_cache|$has_shell|$PATH"
cd {leetcode}
echo "IN_CPP|"(extra)"|$CPP_MODE|$GRIPSACK_SHELL"
cd {nested_proj}
echo "IN_NESTED|"(hello)"|$GRIPSACK_SHELL|"(set -q CPP_MODE; and echo yes; or echo no)
cd {outside}
echo "OUT_ALL|$GREETING|$PATH"
cd {proj_unprepared}
echo "IN_UNPREP|$GREETING|$PATH"
"""
    else:
        script = f"""
eval "$(grip hook {shell})"
printf 'INIT|%s|%s\\n' "$HOME_SESSION_VAR" "$PATH"
cd {proj_a}
printf 'IN_A|%s|%s|%s|%s|%s|%s|%s\\n' "$(hello)" "$GREETING" "$CFLAGS" "$CACHE" "$GRIPSACK_SHELL" "$GRIP_ENV" "$GRIPSACK_ENV_ID"
cd {outside}
has_cache="${{CACHE+yes}}"; has_cache="${{has_cache:-no}}"
has_shell="${{GRIPSACK_SHELL+yes}}"; has_shell="${{has_shell:-no}}"
printf 'OUT_A|%s|%s|%s|%s\\n' "$GREETING" "$has_cache" "$has_shell" "$PATH"
cd {leetcode}
printf 'IN_CPP|%s|%s|%s\\n' "$(extra)" "$CPP_MODE" "$GRIPSACK_SHELL"
cd {nested_proj}
has_cpp="${{CPP_MODE+yes}}"; has_cpp="${{has_cpp:-no}}"
printf 'IN_NESTED|%s|%s|%s\\n' "$(hello)" "$GRIPSACK_SHELL" "$has_cpp"
cd {outside}
printf 'OUT_ALL|%s|%s\\n' "$GREETING" "$PATH"
cd {proj_unprepared}
printf 'IN_UNPREP|%s|%s\\n' "$GREETING" "$PATH"
"""

    proc = run_shell(shell, script, cwd=outside, env=env)
    assert proc.returncode == 0, f"{shell} failed:\nstdout:\n{proc.stdout}\nstderr:\n{proc.stderr}"
    lines = dict(line.split("|", 1) for line in proc.stdout.strip().splitlines())

    # 1. Home session [env] sourced and ~/.local/bin appended once
    assert lines["INIT"] == f"from-home-session|{expected_restored_path}"

    # 2. Prepared project A activated
    a_parts = lines["IN_A"].split("|")
    assert a_parts[0] == "hello 1.2.3"
    assert a_parts[1] == "good day"
    assert a_parts[2] == "-O2 -Wall"
    assert a_parts[3] == str(sandbox / ".cache/hello")
    assert a_parts[4] == "alpha"
    assert a_parts[5] == "default"
    assert a_parts[6].startswith("1-") and len(a_parts[6]) == 18

    # 3. Leaving project A restored exact prior value, unset vars, and PATH
    assert lines["OUT_A"] == f"user's original $value|no|no|{expected_restored_path}"

    # 4. ~/workspace/cpp/leetcode activated home's cpp via activate_in
    assert lines["IN_CPP"] == "extra 9.0|active-cpp|cpp"

    # 5. Project inside ~/workspace/cpp overrode activate_in and cleaned up CPP_MODE
    assert lines["IN_NESTED"] == "hello 1.2.3|nested|no"

    # 6. Leaving restored original environment
    assert lines["OUT_ALL"] == f"user's original $value|{expected_restored_path}"

    # 7. Unprepared project changed nothing and printed exactly one stderr note
    assert lines["IN_UNPREP"] == f"user's original $value|{expected_restored_path}"
    stderr_lines = [l for l in proc.stderr.splitlines() if l.strip()]
    assert len(stderr_lines) == 1, stderr_lines
    assert "not prepared" in stderr_lines[0] and "grip sync" in stderr_lines[0]


def test_env_json_and_read_only(sandbox: Path, host: ReleaseHost):
    """`grip env --json` exposes id, prepared, and command provenance without fetching,
    writing, or creating roots (ENV-7, #796, #797)."""
    api = sandbox / "api"
    local_bin = api / "tools/local/bin/greet"
    local_bin.parent.mkdir(parents=True)
    local_bin.write_text("#!/bin/sh\necho local-hi\n")
    local_bin.chmod(0o755)
    hello_url = host.serve(HELLO)
    (api / "gripsack.toml").write_text(
        f"""\
[tools]
hello = "url:{hello_url}"
local = {{ editable = "tools/local", bin = [
  {{ hi = "bin/greet" }},
  {{ wrapped = {{ run = [{{ path = "bin/greet" }}, "arg"] }} }},
] }}
"""
    )
    assert run("lock", cwd=api, host=host).returncode == 0
    # Wipe store/envs/roots so nothing is prepared and verify `grip env` touches nothing.
    if state(sandbox).exists():
        shutil.rmtree(state(sandbox))
    host.requests.clear()

    # 1. `grip env` unprepared: empty stdout, 1-line stderr note, exit 0, zero writes/requests.
    unprep = run("env", cwd=api, host=host)
    assert unprep.returncode == 0, unprep.stderr
    assert unprep.stdout == ""
    assert "not prepared" in unprep.stderr
    assert host.requests == []
    assert not state(sandbox).exists()

    # 2. `grip env --json` before sync: prepared=false, valid id and commands, zero writes/requests.
    q1 = run("env", "--json", cwd=api, host=host)
    assert q1.returncode == 0, q1.stderr
    data1 = json.loads(q1.stdout)
    assert data1["diagnostics"] == []
    assert data1["environment"] == "default"
    assert data1["prepared"] is False
    assert data1["root"] == str(api)
    # claim: ENV-24
    assert data1["purity"] == "live_editable"
    assert data1["tools"] == [
        {"name": "hello", "purity": "hermetic"},
        {"name": "local", "purity": "live_editable"},
    ]
    assert data1["id"].startswith("1-") and len(data1["id"]) == 18
    assert data1["commands"] == [
        {"name": "hello", "tool": "hello", "path": "bin/hello"},
        {"name": "hi", "tool": "local", "path": "bin/greet"},
        {"name": "wrapped", "tool": "local", "path": ""},
    ]
    assert host.requests == []
    assert not state(sandbox).exists()

    # 3. After `grip sync`, `grip env --json` flips prepared=true with identical id,
    #    and matches GRIPSACK_ENV_ID and the executable `grip run` starts.
    assert run("sync", cwd=api, host=host).returncode == 0
    q2 = run("env", "--json", cwd=api, host=host)
    assert q2.returncode == 0, q2.stderr
    data2 = json.loads(q2.stdout)
    assert data2["prepared"] is True
    assert data2["id"] == data1["id"]
    assert data2["commands"] == data1["commands"]

    probe = run("run", "--locked", "--", "sh", "-c", 'printf "%s|%s\\n" "$GRIPSACK_ENV_ID" "$(command -v hi)"', cwd=api)
    assert probe.returncode == 0, probe.stderr
    run_id, hi_link = probe.stdout.strip().split("|", 1)
    assert run_id == data2["id"]
    assert Path(hi_link).resolve() == local_bin.resolve()


def test_gc_keeps_live_view_on_process_path(sandbox: Path, host: ReleaseHost):
    """`grip gc` keeps a superseded `envs/DIGEST` and its store object while a live
    process has that view on its PATH (`/proc/*/environ`), and drops both after exit (#326)."""
    api = make_project(sandbox, host)
    assert run("sync", cwd=api, host=host).returncode == 0
    [old_env] = sorted((state(sandbox) / "envs").iterdir())
    old_digest = old_env.name

    # Hold a live process whose `/proc/<pid>/environ` has the old view on PATH.
    holder = subprocess.Popen(
        ["sleep", "60"],
        env={"PATH": f"{old_env / 'bin'}:/usr/bin:/bin", "HOME": str(sandbox)},
    )
    try:
        # Supersede the project's environment (different [env] + drop `hello`, keep only `extra`).
        (api / "gripsack.toml").write_text(
            f"""\
[tools]
extra = "url:{host.url(EXTRA)}"

[env]
GREETING = "v2"
"""
        )
        assert run("sync", cwd=api, host=host).returncode == 0
        envs_now = {p.name for p in (state(sandbox) / "envs").iterdir()}
        assert old_digest in envs_now and len(envs_now) == 2

        # Run `gc` while holder is alive: old view AND HELLO's store tree stay!
        gc1 = grip("gc", cwd=sandbox)
        assert gc1.returncode == 0, gc1.stderr
        assert (state(sandbox) / "envs" / old_digest).is_dir()
        assert (state(sandbox) / "store" / HELLO.tree).is_dir()
    finally:
        holder.terminate()
        holder.wait(timeout=10)

    # Once the live process has exited, `gc` reclaims the superseded view and HELLO's store tree.
    gc2 = grip("gc", cwd=sandbox)
    assert gc2.returncode == 0, gc2.stderr
    assert not (state(sandbox) / "envs" / old_digest).exists()
    assert not (state(sandbox) / "store" / HELLO.tree).exists()


def test_direnv_use_gripsack(sandbox: Path, host: ReleaseHost):
    """The documented 3-line direnv `use_gripsack()` library function loads default and
    named environments via read-only `grip env` (#688)."""
    api = make_project(sandbox, host)
    assert run("sync", cwd=api, host=host).returncode == 0
    assert run("sync", "-e", "cpp", cwd=api, host=host).returncode == 0

    script = f"""
set -eu
WATCHED=""
watch_file() {{ WATCHED="$*"; }}
use_gripsack() {{
  watch_file gripsack.toml gripsack.lock
  eval "$(grip env ${{1:+-e "$1"}})"
}}
cd {api}
(
  use_gripsack
  printf 'DEF|%s|%s|%s|%s\\n' "$WATCHED" "$(hello)" "$GREETING" "$GRIPSACK_SHELL"
)
(
  use_gripsack cpp
  printf 'CPP|%s|%s|%s|%s\\n' "$WATCHED" "$(extra)" "$GREETING" "$GRIPSACK_SHELL"
)
"""
    env = {
        "HOME": str(sandbox),
        "PATH": f"{GRIP.parent}:/usr/local/bin:/usr/bin:/bin",
        "XDG_CONFIG_HOME": str(sandbox / ".config"),
        "XDG_DATA_HOME": str(sandbox / ".local/share"),
    }
    proc = run_shell("bash", script, cwd=api, env=env)
    assert proc.returncode == 0, proc.stderr
    assert proc.stdout.splitlines() == [
        "DEF|gripsack.toml gripsack.lock|hello 1.2.3|good day|api",
        "CPP|gripsack.toml gripsack.lock|extra 9.0|bonjour|api:cpp",
    ]
