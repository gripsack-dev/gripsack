"""Fetcher e2e: tarball/git/file fetch specs and store dedup identities — split from test_flow.py;
fixture repos come from conftest."""



import os
import sys
import subprocess

from conftest import (
    grip,
    make_workspace_repo,
    make_tarball,
)
from test_complete_pins import pins



def test_deferred_identity_is_stable_across_applies(sandbox):
    """Finding C: fetch kinds whose payload hash isn't knowable up
    front (git) must reuse immutable store objects and satisfy
    on the second apply, not a spurious second generation."""
    import subprocess as sp

    remote = sandbox / "remote"
    remote.mkdir()
    env = dict(
        GIT_AUTHOR_NAME="t",
        GIT_AUTHOR_EMAIL="t@t",
        GIT_COMMITTER_NAME="t",
        GIT_COMMITTER_EMAIL="t@t",
        PATH="/usr/bin:/bin:/usr/local/bin",
        HOME=str(sandbox),
    )
    sp.run(["git", "init", "--quiet"], cwd=remote, env=env, check=True)
    (remote / "bin.txt").write_text("payload\n")
    sp.run(["git", "add", "."], cwd=remote, env=env, check=True)
    sp.run(["git", "commit", "--quiet", "-m", "init"], cwd=remote, env=env, check=True)
    rev = sp.run(
        ["git", "rev-parse", "HEAD"], cwd=remote, env=env, check=True, capture_output=True, text=True
    ).stdout.strip()

    repo = make_workspace_repo(
        sandbox / "myenv",
        f"""
import {{ git, pkg, provider, profile, file, artifactFile, identity, symlinkTo }} from "@gripsack/core";

export default [
  pkg("tool", {{
    producer: provider(git("file://{remote}", "{rev}")), commands: {{}},
    target: {{ os: "linux", arch: "x86_64" }}, layout: {{ kind: "relocatable" }},
  }}),
  profile("tool-profile", {{ files: [file({{
    source: artifactFile("tool", "bin.txt"), content: identity(),
    destination: symlinkTo("~/.local/bin/tool"),
  }})] }}),
];
""",
    )
    updated = grip("update", cwd=repo)
    assert updated.returncode == 0, updated.stdout + updated.stderr
    out = grip("apply", "tool-profile", cwd=repo)
    assert out.returncode == 0, out.stderr
    assert "applied" in out.stdout
    store = sandbox / ".local/share/gripsack/store"
    paths_after_first = sorted(p.name for p in store.iterdir())
    assert paths_after_first
    current = (sandbox / ".local/share/gripsack/current").readlink()

    out = grip("apply", "tool-profile", cwd=repo)
    assert out.returncode == 0, out.stderr
    assert "already satisfied" in out.stdout, out.stdout
    assert sorted(p.name for p in store.iterdir()) == paths_after_first
    assert (sandbox / ".local/share/gripsack/current").readlink() == current


def test_mirror_swap_proves_then_dedups(sandbox):
    """An explicit mirror update proves byte identity before reusing the
    source tree; package receipts may change with the source declaration."""
    payload_a = make_tarball(sandbox / "a.tar.gz", {"bin/hello": b"#!/bin/sh\necho hello\n"})
    payload_b = make_tarball(sandbox / "b.tar.gz", {"bin/hello": b"#!/bin/sh\necho hello\n"})
    assert payload_a != payload_b
    repo = make_workspace_repo(
        sandbox / "myenv",
        f"""
import {{ fileFetch, pkg, provider, profile, file, artifactFile, identity, symlinkTo }} from "@gripsack/core";

export default [
  pkg("hello", {{
    producer: provider(fileFetch("{payload_a}")), commands: {{}},
    target: {{ os: "linux", arch: "x86_64" }}, layout: {{ kind: "relocatable" }},
  }}),
  profile("hello-profile", {{ files: [file({{
    source: artifactFile("hello", "bin/hello"), content: identity(),
    destination: symlinkTo("~/.local/bin/hello"),
  }})] }}),
];
""",
    )
    updated = grip("update", cwd=repo)
    assert updated.returncode == 0, updated.stdout + updated.stderr
    out = grip("apply", "hello-profile", cwd=repo)
    assert out.returncode == 0, out.stderr
    before = (sandbox / ".local/bin/hello").read_bytes()
    pin_before = pins(repo)["hello"]
    assert pin_before["source"]["fetch"]["path"] == str(payload_a)
    store = sandbox / ".local/share/gripsack/store"
    sources_before = sorted(store.glob("*-workspace-source"))
    assert len(sources_before) == 1
    assert (sources_before[0] / "bin/hello").read_bytes() == before

    # the mirror swap: different URL, identical bytes
    output_ts = repo / "outputs" / "hello.ts"
    output_ts.write_text(output_ts.read_text().replace(str(payload_a), str(payload_b)))
    payload_a.unlink()
    updated = grip("update", cwd=repo)
    assert updated.returncode == 0, updated.stdout + updated.stderr
    pin_after = pins(repo)["hello"]
    assert pin_after["source"]["fetch"]["path"] == str(payload_b)
    assert pin_after["resolved"]["tree256"] == pin_before["resolved"]["tree256"]
    out = grip("apply", "hello-profile", cwd=repo)
    assert out.returncode == 0, out.stderr
    assert sorted(store.glob("*-workspace-source")) == sources_before
    assert (sandbox / ".local/bin/hello").is_symlink()
    assert (sandbox / ".local/bin/hello").read_bytes() == before


def test_install_mapping_edit_does_not_refetch(sandbox):
    """0014 §3: install destinations are deploy concerns, not content —
    editing the mapping keeps the content path and skips the fetch."""
    payload = make_tarball(sandbox / "hello.tar.gz", {"bin/hello": b"#!/bin/sh\necho hello\n"})
    repo = make_workspace_repo(
        sandbox / "myenv",
        f"""
import {{ fileFetch, pkg, provider, profile, file, artifactFile, identity, symlinkTo }} from "@gripsack/core";

export default [
  pkg("hello", {{
    producer: provider(fileFetch("{payload}")), commands: {{}},
    target: {{ os: "linux", arch: "x86_64" }}, layout: {{ kind: "relocatable" }},
  }}),
  profile("hello-profile", {{ files: [file({{
    source: artifactFile("hello", "bin/hello"), content: identity(),
    destination: symlinkTo("~/.local/bin/hello"),
  }})] }}),
];
""",
    )
    updated = grip("update", cwd=repo)
    assert updated.returncode == 0, updated.stdout + updated.stderr
    out = grip("apply", "hello-profile", cwd=repo)
    assert out.returncode == 0, out.stderr
    before = (sandbox / ".local/bin/hello").resolve()
    store = sandbox / ".local/share/gripsack/store"
    stored_before = sorted(path.name for path in store.iterdir())

    output_ts = repo / "outputs" / "hello.ts"
    output_ts.write_text(
        output_ts.read_text().replace("~/.local/bin/hello", "~/.local/bin/hello2")
    )
    # Frozen acquisition must reuse the retained tree, not reopen the source.
    payload.unlink()
    out = grip("apply", "hello-profile", cwd=repo)
    assert out.returncode == 0, out.stderr
    assert set(stored_before).issubset(path.name for path in store.iterdir())
    assert "fetched" not in out.stdout
    assert (sandbox / ".local/bin/hello2").is_symlink()
    assert (sandbox / ".local/bin/hello2").resolve() == before


def test_fetch_placeholders_expand_from_host_facts(sandbox):
    """0016 §D1: {system}/{target}/{arch}/{arch.go}/{os} in a fetch URL
    expand from the machine's facts — one spec serves every platform."""
    import hashlib
    import threading
    from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

    payload = make_tarball(sandbox / "pkg.tar.gz", {"bin/demo": b"#!/bin/sh\necho demo\n"})
    blob = payload.read_bytes()
    sha = hashlib.sha256(blob).hexdigest()

    # {system} on this host, per 0016 §D1's table
    machine = {"x86_64": "x86_64", "aarch64": "aarch64", "arm64": "aarch64"}[os.uname().machine]
    system = f"{machine}-{'darwin' if sys.platform == 'darwin' else 'linux'}"

    class Handler(BaseHTTPRequestHandler):
        def do_GET(self):
            if self.path == f"/pkg-{system}.tar.gz":
                self.send_response(200)
                self.send_header("Content-Length", str(len(blob)))
                self.end_headers()
                self.wfile.write(blob)
            else:
                self.send_response(404)
                self.end_headers()

        def log_message(self, *args):
            pass

    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    port = server.server_address[1]

    repo = make_workspace_repo(
        sandbox / "myenv",
        f"""
import {{ tarball, pkg, provider, profile, file, artifactFile, identity, symlinkTo }} from "@gripsack/core";

export default [
  pkg("demo", {{
    producer: provider(tarball("http://127.0.0.1:{port}/pkg-{{system}}.tar.gz")), commands: {{}},
    target: {{ os: "linux", arch: "x86_64" }}, layout: {{ kind: "relocatable" }},
  }}),
  profile("demo-profile", {{ files: [file({{
    source: artifactFile("demo", "bin/demo"), content: identity(),
    destination: symlinkTo("~/.local/bin/demo"),
  }})] }}),
];
""",
    )
    try:
        updated = grip("update", cwd=repo)
        assert updated.returncode == 0, updated.stdout + updated.stderr
        out = grip("apply", "demo-profile", cwd=repo)
    finally:
        server.shutdown()
        server.server_close()
        thread.join()
    # the server only answers the EXPANDED name — a 200 proves the
    # placeholder expanded from host facts
    assert out.returncode == 0, out.stderr
    assert (sandbox / ".local/bin/demo").is_symlink()
    # the lock records the spec verbatim and pins the CONTENT (hash);
    # Platform resolutions keep the declaration separate from acquired identity.
    lock = (repo / "gripsack.lock").read_text()
    assert sha in lock


def test_git_fetch_floats_and_the_lock_pins_head(sandbox):
    """0016 §D2: git(url) without a rev floats to the remote's HEAD —
    pinned into the lockfile by explicit update; a new upstream commit does
    NOT move an apply; `grip update` moves it deliberately."""
    git_env = {
        "GIT_AUTHOR_NAME": "t", "GIT_AUTHOR_EMAIL": "t@t",
        "GIT_COMMITTER_NAME": "t", "GIT_COMMITTER_EMAIL": "t@t",
    }
    remote = sandbox / "remote"
    remote.mkdir()
    for args in (["init", "-q"], ["add", "-A"]):
        subprocess.run(["git", *args], cwd=remote, env=git_env, check=True)
    (remote / "file.txt").write_text("v1\n")
    subprocess.run(["git", "add", "-A"], cwd=remote, env=git_env, check=True)
    subprocess.run(["git", "commit", "-qm", "v1"], cwd=remote, env=git_env, check=True)

    repo = make_workspace_repo(
        sandbox / "myenv",
        f"""
import {{ git, pkg, provider, profile, file, artifactFile, identity, symlinkTo }} from "@gripsack/core";

export default [
  pkg("tool", {{
    producer: provider(git("{remote}")), commands: {{}},
    target: {{ os: "linux", arch: "x86_64" }}, layout: {{ kind: "relocatable" }},
  }}),
  profile("tool-profile", {{ files: [file({{
    source: artifactFile("tool", "file.txt"), content: identity(),
    destination: symlinkTo("~/.local/share/tool/file.txt"),
  }})] }}),
];
""",
    )
    updated = grip("update", cwd=repo)
    assert updated.returncode == 0, updated.stdout + updated.stderr
    out = grip("apply", "tool-profile", cwd=repo)
    assert out.returncode == 0, out.stderr
    deployed = sandbox / ".local/share/tool/file.txt"
    assert deployed.read_text() == "v1\n"

    # upstream moves; an apply must NOT follow (the lock pins HEAD)
    (remote / "file.txt").write_text("v2\n")
    subprocess.run(["git", "commit", "-qam", "v2"], cwd=remote, env=git_env, check=True)
    out = grip("apply", "tool-profile", cwd=repo)
    assert out.returncode == 0, out.stderr
    assert deployed.read_text() == "v1\n"

    # update re-resolves HEAD and moves the pin
    out = grip("update", "tool", cwd=repo)
    assert out.returncode == 0, out.stderr
    out = grip("apply", "tool-profile", cwd=repo)
    assert out.returncode == 0, out.stderr
    assert deployed.read_text() == "v2\n"
