"""#428: `grip update --refresh` re-pins only what this grip captured.

After installing a new grip, its embedded SDK no longer matches the lock's
`definitions.frontend`, and every plan/apply refuses. `--refresh` rewrites the
captured definitions (and the lock format) and nothing else: no output is
resolved, so a floating pin with a newer upstream stays where it was.
"""
import json

from conftest import grip, make_toolchain_tarball


def workspace(sandbox):
    repo = sandbox / "ws"
    repo.mkdir()
    archive = make_toolchain_tarball(sandbox / "tool.tar.gz", {"bin/tool": b"#!/bin/sh\necho v1\n"})
    (repo / "gripsack.ts").write_text('''import { defineWorkspace, workspace, pkg, provider, tarball } from "@gripsack/core";
export default defineWorkspace(() => workspace({outputs:[
  pkg("tool",{producer:provider(tarball(''' + json.dumps(archive.as_uri()) + ''')),
    commands:{tool:"bin/tool"},target:{os:"linux",arch:"x86_64"},layout:{kind:"relocatable"}}),
]}));
''')
    return repo, archive


def ok(result):
    assert result.returncode == 0, result.stdout + result.stderr
    return result


def test_refresh_moves_only_captured_definitions(sandbox):
    repo, archive = workspace(sandbox)
    ok(grip("update", cwd=repo))
    lock_path = repo / "gripsack.lock"
    current = json.loads(lock_path.read_text())

    # A lock written by another grip: same pins, a different embedded SDK.
    stale = json.loads(json.dumps(current))
    frontend = stale["definitions"]["frontend"]
    stale["definitions"]["frontend"] = frontend[:-1] + ("0" if frontend[-1] != "0" else "1")
    lock_path.write_text(json.dumps(stale, indent=2) + "\n")
    # ...and the pinned upstream has moved on since.
    make_toolchain_tarball(archive, {"bin/tool": b"#!/bin/sh\necho v2\n"})
    stale_bytes = lock_path.read_bytes()

    refused = grip("build", "tool", cwd=repo)
    assert refused.returncode != 0
    message = refused.stdout + refused.stderr
    assert "this grip's SDK differs" in message and "grip update --refresh" in message, message

    check = grip("update", "--refresh", "--check", cwd=repo)
    assert check.returncode == 1, check.stdout + check.stderr
    assert lock_path.read_bytes() == stale_bytes

    refreshed = ok(grip("update", "--refresh", cwd=repo))
    assert "workspace frontend/import pins" in refreshed.stdout
    after = json.loads(lock_path.read_text())
    assert after["definitions"] == current["definitions"]
    # Everything but the definitions is untouched: the v2 upstream is not pinned.
    assert {k: v for k, v in after.items() if k != "definitions"} == \
        {k: v for k, v in stale.items() if k != "definitions"}

    again = grip("update", "--refresh", "--check", cwd=repo)
    assert again.returncode == 0, again.stdout + again.stderr
    settled = lock_path.read_bytes()
    noop = ok(grip("update", "--refresh", cwd=repo))
    assert "nothing to refresh" in noop.stdout
    assert lock_path.read_bytes() == settled
    ok(grip("build", "tool", cwd=repo))
    # A bare update is still the command that moves the floating pin.
    moved = ok(grip("update", cwd=repo))
    assert "bumped" in moved.stdout, moved.stdout


def test_refresh_needs_a_lock_and_takes_no_outputs(sandbox):
    repo, _ = workspace(sandbox)
    missing = grip("update", "--refresh", cwd=repo)
    assert missing.returncode != 0
    assert "no gripsack.lock to refresh" in missing.stdout + missing.stderr
    assert not (repo / "gripsack.lock").exists()
    both = grip("update", "--refresh", "tool", cwd=repo)
    assert both.returncode == 2 and "cannot be used with" in both.stderr, both.stderr
