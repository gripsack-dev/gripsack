"""#430: pins of outputs that were renamed or removed leave the lock.

Every lock write (bare, targeted or `--refresh`) drops pins whose output this
evaluation no longer declares as a package or service, in this host's os/arch
resolutions only. Another platform's resolution may belong to a machine that
still declares the output, so it is never pruned from here.
"""
import json
import platform

import pytest

from conftest import grip, make_toolchain_tarball

pytestmark = pytest.mark.skipif(
    platform.system() != "Linux" or platform.machine() != "x86_64",
    reason="host resolution key is linux-x86_64",
)

FOREIGN = "macos-aarch64"


def declare(repo, archives, environment=None):
    packages = ",".join(
        f'pkg({json.dumps(name)},{{producer:provider(tarball({json.dumps(path.as_uri())})),'
        f'commands:{{{name.replace("-", "_")}:"bin/tool"}},target,layout:{{kind:"relocatable"}}}})'
        for name, path in archives.items()
    )
    extra = "" if environment is None else (
        f',environment({json.dumps(environment)},{{packages:{json.dumps(list(archives))},target}})')
    (repo / "gripsack.ts").write_text('''import { defineWorkspace, workspace, pkg, provider, tarball, environment } from "@gripsack/core";
const target = {os:"linux",arch:"x86_64"} as const;
export default defineWorkspace(() => workspace({outputs:[''' + packages + extra + ''']}));
''')


def ok(result):
    assert result.returncode == 0, result.stdout + result.stderr
    return result


def pins(lock):
    return {key: {pin["output"]: pin for pin in resolution["pins"]}
            for key, resolution in lock["resolutions"].items()}


@pytest.fixture
def renamed(sandbox):
    """`cpp` and `keep` pinned; then `cpp` is renamed `cpp-toolchain` and the
    old name reused for an environment (the dogfooding repro)."""
    repo = sandbox / "ws"
    repo.mkdir()
    tool = make_toolchain_tarball(sandbox / "tool.tar.gz", {"bin/tool": b"#!/bin/sh\necho t\n"})
    keep = make_toolchain_tarball(sandbox / "keep.tar.gz", {"bin/tool": b"#!/bin/sh\necho k\n"})
    declare(repo, {"cpp": tool, "keep": keep})
    ok(grip("update", cwd=repo))
    lock_path = repo / "gripsack.lock"
    lock = json.loads(lock_path.read_text())
    # Another machine sharing this lock pinned `cpp` for its own platform.
    [native] = lock["resolutions"]
    foreign = json.loads(json.dumps(lock["resolutions"][native]))
    lock["resolutions"][FOREIGN] = foreign
    lock_path.write_text(json.dumps(lock, indent=2) + "\n")
    declare(repo, {"cpp-toolchain": tool, "keep": keep}, environment="cpp")
    return repo, lock_path, native, foreign


def test_targeted_update_drops_the_renamed_outputs_pin_on_this_host_only(renamed):
    repo, lock_path, native, foreign = renamed
    before = pins(json.loads(lock_path.read_text()))
    check = grip("update", "--check", "cpp-toolchain", cwd=repo)
    assert check.returncode == 1, check.stdout + check.stderr
    assert f"cpp ({native})" in check.stdout and "no longer declared" in check.stdout
    assert pins(json.loads(lock_path.read_text())) == before, "--check must not write"

    updated = ok(grip("update", "cpp-toolchain", cwd=repo))
    assert f"cpp ({native})" in updated.stdout
    after = json.loads(lock_path.read_text())
    native_pins = pins(after)[native]
    assert "cpp" not in native_pins and {"cpp-toolchain", "keep"} <= set(native_pins)
    assert native_pins["keep"] == before[native]["keep"], "another output's pin moved"
    # The other platform's resolution is byte-for-byte what it was.
    assert after["resolutions"][FOREIGN] == foreign

    settled = ok(grip("update", "--check", "cpp-toolchain", cwd=repo))
    assert "cpp (" not in settled.stdout


def test_refresh_drops_orphans_without_resolving(renamed):
    repo, lock_path, native, foreign = renamed
    before = json.loads(lock_path.read_text())
    refreshed = ok(grip("update", "--refresh", cwd=repo))
    assert f"cpp ({native})" in refreshed.stdout
    after = json.loads(lock_path.read_text())
    assert "cpp" not in pins(after)[native]
    # Nothing was resolved: `cpp-toolchain` stays unpinned until it is updated.
    assert "cpp-toolchain" not in pins(after)[native]
    assert pins(after)[native]["keep"] == pins(before)[native]["keep"]
    assert after["resolutions"][FOREIGN] == foreign


def test_a_removed_package_is_dropped_by_updating_another_output(sandbox):
    repo = sandbox / "ws"
    repo.mkdir()
    gone = make_toolchain_tarball(sandbox / "gone.tar.gz", {"bin/tool": b"#!/bin/sh\necho g\n"})
    keep = make_toolchain_tarball(sandbox / "keep.tar.gz", {"bin/tool": b"#!/bin/sh\necho k\n"})
    declare(repo, {"gone": gone, "keep": keep})
    ok(grip("update", cwd=repo))
    declare(repo, {"keep": keep})
    ok(grip("update", "keep", cwd=repo))
    lock = json.loads((repo / "gripsack.lock").read_text())
    assert all("gone" not in outputs for outputs in pins(lock).values())
