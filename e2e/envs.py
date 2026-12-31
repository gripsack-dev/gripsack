"""Fixtures for `grip sync`, `grip run` and `grip shell` (docs/spec/env.md).

A workspace whose `gripsack.lock` is written by hand and names tiny tools: one
shell script each, in a tar archive that a loopback HTTPS host serves. The spec
digest and the tree digest are computed here from their definitions in
docs/spec/manifest.md and docs/spec/store.md, so the lock is the one `grip lock`
would write and the binary's own digests are checked against a second
implementation.
"""
from __future__ import annotations

import hashlib
import http.server
import io
import os
import ssl
import subprocess
import tarfile
import threading
from pathlib import Path

from conftest import GRIP


def _framed(tag: int, data: bytes) -> bytes:
    return bytes([tag]) + len(data).to_bytes(8, "little") + data


def spec_digest(url: str) -> str:
    """The spec digest of `NAME = "url:URL"`: the source, then every other field absent."""
    frame = _framed(4, url.encode())
    frame += b"\0\0\0"  # version, asset, bin
    frame += bytes([1]) + (0).to_bytes(8, "little")  # with
    frame += bytes([1]) + (0).to_bytes(8, "little")  # channels
    frame += b"\0"  # glibc
    frame += b"\0\0"  # the defaults that count for this source: none
    return hashlib.sha256(frame).digest()[:8].hex()


def tree_digest(files: dict[str, tuple[bytes, bool]]) -> str:
    """The tree digest of regular files: path -> (bytes, executable)."""
    hasher = hashlib.sha256(b"gripsack-tree-v1\0")
    for path in sorted(files, key=lambda path: path.encode()):
        content, executable = files[path]
        hasher.update(b"x" if executable else b"f")
        hasher.update(len(path.encode()).to_bytes(8, "little") + path.encode())
        hasher.update(hashlib.sha256(content).digest())
    return hasher.hexdigest()


class Tool:
    """One tool: the command `name`, a script that prints `NAME VERSION` and what it was given."""

    def __init__(self, name: str, version: str = "1.2.3", script: str | None = None):
        self.name = name
        body = script if script is not None else f'#!/bin/sh\necho "{name} {version}" "$@"\n'
        self.files = {f"bin/{name}": (body.encode(), True), "README": (f"{name}\n".encode(), False)}
        archive = io.BytesIO()
        with tarfile.open(fileobj=archive, mode="w") as tar:
            for path, (content, executable) in self.files.items():
                info = tarfile.TarInfo(path)
                info.size = len(content)
                info.mode = 0o755 if executable else 0o644
                tar.addfile(info, io.BytesIO(content))
        self.archive = archive.getvalue()
        self.sha256 = hashlib.sha256(self.archive).hexdigest()
        self.tree = tree_digest(self.files)

    def block(self, url: str, *, sha256: str | None = None, bin: str | None = None) -> str:
        commands = bin if bin is not None else f'{{ {self.name} = "bin/{self.name}" }}'
        return f"""
[[pin]]
name = "{self.name}"
source = "url:{url}"
spec = "{spec_digest(url)}"

[pin.linux-x86_64]
inferred = ["strip", "bin", "abi"]
trust_grade = "mirror_tofu"
url = "{url}"
sha256 = "{sha256 or self.sha256}"
tree = "{self.tree}"
strip = 0
bin = {commands}
"""


class ReleaseHost:
    """A loopback HTTPS host that serves the archives and counts what was asked."""

    def __init__(self, directory: Path):
        self.directory = directory
        self.served: dict[str, bytes] = {}
        self.requests: list[str] = []
        self.before_get = None
        host = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                if host.before_get is not None:
                    host.before_get(self.path)
                host.requests.append(self.path)
                body = host.served.get(self.path)
                self.send_response(200 if body is not None else 404)
                self.send_header("Content-Length", str(len(body or b"")))
                self.end_headers()
                self.wfile.write(body or b"")

            def do_HEAD(self):
                host.requests.append(f"HEAD {self.path}")
                body = host.served.get(self.path)
                self.send_response(200 if body is not None else 404)
                self.send_header("Content-Length", str(len(body or b"")))
                self.end_headers()

            def log_message(self, *_args):
                pass

        self._make_certificates()
        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        context.load_cert_chain(directory / "leaf.pem", directory / "leaf.key")
        self.server.socket = context.wrap_socket(self.server.socket, server_side=True)
        self.port = self.server.server_address[1]
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()

    def _make_certificates(self):
        """An authority of this test alone and a certificate for `localhost` under it."""
        d = self.directory
        d.mkdir(parents=True, exist_ok=True)
        (d / "leaf.cnf").write_text(
            "basicConstraints=CA:FALSE\nsubjectAltName=DNS:localhost,IP:127.0.0.1\nextendedKeyUsage=serverAuth\n"
        )
        (d / "ca.cnf").write_text(
            "[req]\ndistinguished_name=dn\nx509_extensions=v3\nprompt=no\n[dn]\nCN=gripsack-e2e-authority\n"
            "[v3]\nbasicConstraints=critical,CA:TRUE\nkeyUsage=critical,keyCertSign,cRLSign\n"
        )
        commands = [
            ["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2", "-config", "ca.cnf",
             "-keyout", "ca.key", "-out", "ca.pem"],
            ["openssl", "req", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=localhost",
             "-keyout", "leaf.key", "-out", "leaf.csr"],
            ["openssl", "x509", "-req", "-in", "leaf.csr", "-CA", "ca.pem", "-CAkey", "ca.key", "-CAcreateserial",
             "-days", "2", "-extfile", "leaf.cnf", "-out", "leaf.pem"],
        ]
        for command in commands:
            subprocess.run(command, cwd=d, check=True, capture_output=True)

    @property
    def authority(self) -> Path:
        return self.directory / "ca.pem"

    @property
    def base(self) -> str:
        return f"https://localhost:{self.port}"

    def url(self, tool: Tool) -> str:
        return f"https://localhost:{self.port}/{tool.name}.tar"

    def serve(self, tool: Tool) -> str:
        self.served[f"/{tool.name}.tar"] = tool.archive
        return self.url(tool)

    def stop(self):
        self.server.shutdown()
        self.server.server_close()


def environment(host: ReleaseHost | None = None, env: dict[str, str] | None = None) -> dict[str, str]:
    """This process's environment without a proxy, trusting the release host's authority."""
    environment = {name: value for name, value in os.environ.items() if "proxy" not in name.lower()}
    if host is not None:
        environment["SSL_CERT_FILE"] = str(host.authority)
    environment.update(env or {})
    return environment


def run(*args: str, cwd: Path, host: ReleaseHost | None = None, env: dict[str, str] | None = None,
        stdin: str | None = None, timeout: int = 60) -> subprocess.CompletedProcess:
    """`grip` in `cwd`, trusting the release host's authority and using no proxy."""
    return subprocess.run([str(GRIP), *args], cwd=cwd, env=environment(host, env), input=stdin,
                          capture_output=True, text=True, timeout=timeout, check=False)
