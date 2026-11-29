"""#420: `store-verify --repair` followed by `apply` converges with no manual step.

#414 was "repair removed an entry, the next apply refused with E301". The
binding comparison was fixed in 0.60; these cases pin the sequence itself for
the entries repair can remove. Case B (a fetched producer entry) is
`test_store_hygiene.py::test_store_verify_covers_native_package_payloads`.
"""
from __future__ import annotations

import json
import os
from pathlib import Path
import platform
import subprocess

import pytest

from conftest import GRIP, grip, make_toolchain_tarball, run_grip
from test_http_policy import HttpFixture
from test_package_conda_offline import original_archive, pixi_documents, workspace_command
from test_package_sharing import recipient
from test_workspace_gnu_loader import shell_payload

pytestmark = pytest.mark.skipif(
    platform.system() != "Linux" or platform.machine() != "x86_64",
    reason="native Linux x86_64 fixtures",
)


def tamper(path: Path, data: bytes = b"tampered\n") -> None:
    path.chmod(0o644)  # store payloads are read-only (0016 §D3)
    path.write_bytes(data)


def store_root(path: Path, store: Path) -> Path:
    return next(parent for parent in [path, *path.parents] if parent.parent == store)


def repair_then_apply(run, store: Path, corrupted: Path):
    """The #414 sequence; returns the repair output for the caller's checks."""
    target = store_root(corrupted, store)
    refused = run("store-verify", code=None)
    assert refused.returncode != 0, refused.stdout + refused.stderr
    repaired = run("store-verify", "--repair", code=None)
    assert not target.exists(), repaired.stdout + repaired.stderr
    run("apply")
    clean = run("store-verify")
    assert clean.returncode == 0
    return repaired


@pytest.mark.native_integration
def test_repair_of_a_conda_prefix_then_apply_converges(sandbox):
    """Case A: a `workspace-conda` prefix behind a profile command."""
    env = recipient(sandbox / "isolated home")
    state = Path(env["GRIPSACK_HOME"])
    store = state / "store"
    archive = original_archive(sandbox)
    server = HttpFixture(tls=True)
    server.archive = archive.read_bytes()

    def run(*arguments, code=0):
        result = run_grip([str(GRIP.resolve()), *arguments], env=env, cwd=repo,
                          capture_output=True, text=True, timeout=300)
        if code is not None:
            assert result.returncode == code, result.stdout + result.stderr
        return result

    try:
        repo = sandbox / "workspace"
        repo.mkdir()
        (repo / "env.toml").write_text('[env]\nname = "repair-conda"\n\n[eval]\n'
            + f'env = {{ SSL_CERT_FILE = {json.dumps(str(server.cert))} }}\n')
        pixi_documents(repo, "pixi", server, archive)
        (repo / "gripsack.ts").write_text('''import {
  defineWorkspace, workspace, pkg, provider, pixi, inputFile, environment, profile,
} from "@gripsack/core";
const target = {os:"linux",arch:"x86_64",abi:"gnu"} as const;
export default defineWorkspace(() => workspace({
  inputs: [inputFile("m", "pixi.toml"), inputFile("l", "pixi.lock")],
  outputs: [
    pkg("data", {producer: provider(pixi.fromLock({manifest:"m",lock:"l",environment:"default"})),
      commands: {probe: "bin/probe"}, target, layout:{kind:"prefix_materialized"}}),
    environment("dev", {packages:["data"], target}),
    profile("personal", {environment:"dev"}),
  ],
}));
''')
        run("update")
        run("apply")
        prefixes = sorted(store.glob("*-workspace-conda*"))
        assert prefixes, sorted(p.name for p in store.iterdir())
        value = next(p for prefix in prefixes for p in prefix.rglob("share/value"))
        tamper(value)
        repair_then_apply(run, store, value)
        # Run the republished prefix's own command: a managed launcher execs
        # from a sealed memfd, which this /proc/self/exe-relative probe can't
        # use (#437).
        [prefix] = sorted(store.glob("*-workspace-conda*"))
        probe = next(prefix.rglob("bin/probe"))
        result = subprocess.run([str(probe)], env=env, capture_output=True, text=True, timeout=60)
        assert result.returncode == 0 and result.stdout.startswith("conda-prefix="), \
            result.stdout + result.stderr
        assert (probe.parent.parent / "share/value").read_text().endswith("/retained-value\n")
    finally:
        server.close()


def test_repair_of_a_runtime_dependency_receipt_then_apply_converges(sandbox):
    """Case C: the dependency's own `workspace-package` receipt is removed, so the
    next apply rewrites it and every dependent's `runtime_receipts` digest of it
    is recomputed. A managed launcher carries that digest as well."""
    libraries = sandbox / "host-libraries"
    libraries.mkdir()
    tools = make_toolchain_tarball(sandbox / "tools.tar.gz", shell_payload())
    repo = sandbox / "workspace"
    repo.mkdir()
    store = sandbox / ".local/share/gripsack/store"
    bin_directory = sandbox / "launchers"

    def declare(app_archive=None):
        app = "" if app_archive is None else (
            'pkg("app",{producer:provider(tarball(' + json.dumps(app_archive.as_uri()) + ')),'
            'commands:{app:"bin/app"},runtime:["tools"],target,layout:{kind:"relocatable"}}),')
        packages = '["tools","app"]' if app_archive else '["tools"]'
        launchers = (',launchers:{directory:' + json.dumps(str(bin_directory)) + ',commands:["app"]}'
                     if app_archive else "")
        (repo / "gripsack.ts").write_text('''import {
  defineWorkspace, workspace, pkg, provider, tarball, environment, profile,
} from "@gripsack/core";
export default defineWorkspace(() => {
  const target = {os:"linux",arch:"x86_64",abi:"gnu"} as const;
  return workspace({outputs:[
    pkg("tools",{producer:provider(tarball(''' + json.dumps(tools.as_uri()) + ''')),
      commands:{probe:"bin/probe"},target,layout:{kind:"relocatable"},
      hostRuntime:{libraryDirectories:[''' + json.dumps(str(libraries)) + ''']}}),
    ''' + app + '''
    environment("dev",{packages:''' + packages + ''',target}),
    profile("personal",{environment:"dev"''' + launchers + '''}),
  ]});
});
''')

    def run(*arguments, code=0):
        result = grip(*arguments, cwd=repo)
        if code is not None:
            assert result.returncode == code, result.stdout + result.stderr
        return result

    declare()
    run("update")
    built = json.loads(run("build", "tools", "--json").stdout)["outputs"][0]
    interpreter = Path(built["path"]) / "bin/probe"
    app = make_toolchain_tarball(sandbox / "app.tar.gz", {
        "bin/app": f"#!{interpreter}\necho app-ran\n".encode(),
    })
    declare(app)
    run("update")
    run("apply")
    launcher = bin_directory / "app"
    first = subprocess.run([str(launcher)], capture_output=True, text=True, timeout=60)
    assert first.returncode == 0 and first.stdout == "app-ran\n", first.stdout + first.stderr

    receipts = {
        json.loads(path.read_text())["package"]: path
        for path in store.glob("*-workspace-package/package.json")
    }
    dependents = [json.loads(p.read_text()) for p in receipts.values()
                  if json.loads(p.read_text()).get("runtime_receipts")]
    assert dependents, ("fixture must produce a dependent with runtime_receipts: "
                        + repr([sorted(json.loads(p.read_text())) for p in receipts.values()]))
    [dependency] = dependents[0]["runtime_receipts"]
    # Repair cannot remove an unreadable receipt (that stays ambiguous by
    # design); what it removes is the dependency's producer, which makes the
    # next apply republish the dependency and rewrite its receipt.
    tools_receipt = json.loads(receipts[dependency].read_text())
    payload = Path(tools_receipt["producer_payload"])
    victim = next(p for p in sorted(payload.rglob("*")) if p.is_file() and p.name != "probe")
    tamper(victim)
    repair_then_apply(run, store, victim)
    again = subprocess.run([str(launcher)], capture_output=True, text=True, timeout=60)
    assert again.returncode == 0 and again.stdout == "app-ran\n", again.stdout + again.stderr
