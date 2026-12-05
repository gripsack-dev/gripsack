"""A fake GitHub for `grip lock` and `grip update` (docs/spec/lock.md, store.md).

`grip` composes the URLs of github.com, of api.github.com and of another
GitHub's `/api/v3/` itself, so the fake cannot be a loopback URL in the file.
It is one HTTPS server whose certificate names those hosts, behind a CONNECT
proxy that `HTTPS_PROXY` names and that sends every tunnel to it: a proxy that
re-signs TLS with an authority of its own (store.md, `NET-5`). The proxy
records the hosts that were asked and the head of every `CONNECT`; the server
records each request with its host, its target as it was written, whether it
carried a token and what it accepted, and all of its headers.

Beside the releases it serves what the other sources of a tool ask for: a
redirect, a plain file for a `url:` tool, a Conda channel, and a repository
for a `git:` tool through git's own `http-backend`. A host can be private:
without its token it answers 404, as GitHub does, and with another 401.

A download mirror (store.md, "Download mirrors") is one more host: `mirror`
makes a path prefix of MIRROR serve what an upstream host serves, and a file
`serve`d on MIRROR itself stands in for other bytes. The proxy refuses a
tunnel to any host in `unreachable`, as a network that only reaches its
mirror does.

A release's asset is a real program: a static x86_64 ELF executable, built
here byte by byte, that prints one line and exits.
"""
from __future__ import annotations

import gzip
import hashlib
import http.server
import io
import json
import os
import select
import socket
import ssl
import subprocess
import tarfile
import threading
from pathlib import Path

from conftest import GRIP
from envs import tree_digest

API = "api.github.com"
WEB = "github.com"
ENTERPRISE = "ghe.corp.example"
# Where github.com and another GitHub send a download, a plain file host
# and a git host: none of them an API, so none of them ever sees a token.
OBJECTS = "objects.githubusercontent.com"
STORAGE = "storage.corp.example"
FILES = "downloads.example.org"
GIT = "git.example.org"
CONDA = "conda.example.org"
# Where the default channel, `conda-forge`, is served from.
ANACONDA = "conda.anaconda.org"
MIRROR = "mirror.corp.example"
HOSTS = (API, WEB, ENTERPRISE, OBJECTS, STORAGE, FILES, GIT, CONDA, ANACONDA, MIRROR)


def static_program(line: str) -> bytes:
    """A static ELF executable for Linux x86_64 that writes `line` and exits 0."""
    message = line.encode() + b"\n"
    base, headers = 0x400000, 64 + 56
    code = (
        b"\xb8\x01\x00\x00\x00"  # mov eax, 1 (write)
        b"\xbf\x01\x00\x00\x00"  # mov edi, 1 (stdout)
        b"\x48\x8d\x35\x10\x00\x00\x00"  # lea rsi, [rip + 16]: the message
        + b"\xba" + len(message).to_bytes(4, "little")  # mov edx, len
        + b"\x0f\x05"  # syscall
        b"\xb8\x3c\x00\x00\x00"  # mov eax, 60 (exit)
        b"\x31\xff"  # xor edi, edi
        b"\x0f\x05"  # syscall
    )
    assert len(code) == 17 + 16
    size = headers + len(code) + len(message)
    header = b"\x7fELF" + bytes([2, 1, 1, 0]) + bytes(8)
    header += (2).to_bytes(2, "little") + (62).to_bytes(2, "little") + (1).to_bytes(4, "little")
    header += (base + headers).to_bytes(8, "little") + (64).to_bytes(8, "little") + bytes(8)
    header += bytes(4) + (64).to_bytes(2, "little") + (56).to_bytes(2, "little") + (1).to_bytes(2, "little")
    header += bytes(6)
    load = (1).to_bytes(4, "little") + (5).to_bytes(4, "little") + bytes(8)
    load += base.to_bytes(8, "little") * 2 + size.to_bytes(8, "little") * 2 + (0x1000).to_bytes(8, "little")
    return header + load + code + message


class Release:
    """One release of `OWNER/REPO`: the tag and one asset for Linux x86_64 musl,
    an archive with one top-level directory that holds the program `name`.
    `programs` names other programs instead, `files` adds files (path ->
    bytes, executable)."""

    def __init__(self, repo: str, name: str, version: str, *, prerelease: bool = False,
                 programs: list[str] | None = None, files: dict[str, tuple[bytes, bool]] | None = None):
        self.repo, self.name, self.version, self.prerelease = repo, name, version, prerelease
        self.tag = f"v{version}"
        self.asset = f"{name}-{version}-x86_64-unknown-linux-musl.tar.gz"
        self.program = static_program(f"{name} {version}")
        self.files = {command: (self.program if command == name else static_program(f"{command} {version}"), True)
                      for command in (programs if programs is not None else [name])}
        self.files["README.md"] = (f"{name}\n".encode(), False)
        self.files.update(files or {})
        buffer = io.BytesIO()
        with gzip.GzipFile(fileobj=buffer, mode="wb", mtime=0) as packed, tarfile.open(fileobj=packed, mode="w") as tar:
            for path, (content, executable) in sorted(self.files.items()):
                info = tarfile.TarInfo(f"{name}-{version}/{path}")
                info.size, info.mode = len(content), 0o755 if executable else 0o644
                tar.addfile(info, io.BytesIO(content))
        self.archive = buffer.getvalue()
        self.sha256 = hashlib.sha256(self.archive).hexdigest()
        # The tree the lock names is the archive's without its top directory.
        self.tree = tree_digest(self.files)
        self.id = int(self.sha256[:6], 16)

    def download(self, host: str = WEB) -> str:
        return f"https://{host}/{self.repo}/releases/download/{self.tag}/{self.asset}"


class Site:
    """`https://HOST` of the fake as the place a Conda channel is served from
    (`conda.Channel`): what the channel puts in `served` is a file of HOST."""

    def __init__(self, github: Github, host: str):
        self.base = f"https://{host}"
        files = github.files

        class Served(dict):
            def __setitem__(self, path: str, body: bytes):
                files[(host, path)] = body

        self.served = Served()


class Github:
    """The server and the proxy. `publish` adds a release, newest first."""

    def __init__(self, directory: Path):
        self.directory = directory
        self.releases: dict[tuple[str, str], list[Release]] = {}
        # (host, path, carried a token, the Accept header)
        self.requests: list[tuple[str, str, bool, str]] = []
        # The headers of each request, in the order of `requests`.
        self.headers: list[dict[str, str]] = []
        self.tunnels: list[str] = []
        # The whole head of every CONNECT the proxy received.
        self.connects: list[str] = []
        self.refuse = False
        # Hosts the proxy opens no tunnel to.
        self.unreachable: set[str] = set()
        # A path prefix of MIRROR -> (the upstream host, its path prefix).
        self.mirrored: dict[str, tuple[str, str]] = {}
        # (host, path) -> the URL it redirects to; (host, path) -> a file.
        self.redirects: dict[tuple[str, str], str] = {}
        self.files: dict[tuple[str, str], bytes] = {}
        # A private host and its token: a request without one is 404, with
        # another 401.
        self.private: dict[str, str] = {}
        # The directory of bare repositories, and the hosts that serve them:
        # GIT, and github.com for a repository named as on GitHub.
        self.repositories: Path | None = None
        self.git_hosts: set[str] = set()
        owner = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def _seen(self) -> tuple[str, str]:
                host = self.headers.get("Host", "").split(":")[0]
                # The target as it was written: inside a tunnel it is the
                # origin form, so an absolute one matches no route here.
                token = self.headers.get("Authorization") is not None
                owner.requests.append((host, self.path, token, self.headers.get("Accept", "")))
                owner.headers.append(dict(self.headers.items()))
                return owner.upstream(host, self.path)

            def _send(self, status: int, body: bytes = b"", headers: dict[str, str] | None = None):
                self.send_response(status)
                for name, value in (headers or {}).items():
                    self.send_header(name, value)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def _refused(self, host: str) -> bool:
                """Whether a private host turned the request away."""
                expected = owner.private.get(host)
                given = self.headers.get("Authorization")
                if expected is None or given == f"Bearer {expected}":
                    return False
                self._send(404 if given is None else 401)
                return True

            def do_GET(self):
                host, path = self._seen()
                if self._refused(host):
                    return
                if owner.is_git(host, path):
                    return self._git(path, b"")
                target = owner.redirects.get((host, path))
                if target is not None:
                    return self._send(302, headers={"Location": target})
                body = owner.files.get((host, path))
                if body is None:
                    body = owner.answer(host, path, self.headers.get("Accept", ""))
                self._send(200 if body is not None else 404, body or b"")

            def do_HEAD(self):
                """What a Conda client asks before it downloads: whether a
                file is there, and its length."""
                host, path = self._seen()
                body = owner.files.get((host, path))
                if body is None:
                    body = owner.answer(host, path, self.headers.get("Accept", ""))
                self.send_response(200 if body is not None else 404)
                self.send_header("Content-Length", str(len(body or b"")))
                self.end_headers()

            def do_POST(self):
                host, path = self._seen()
                body = self.rfile.read(int(self.headers.get("Content-Length", "0")))
                if owner.is_git(host, path):
                    return self._git(path, body)
                self._send(405)

            def _git(self, target: str, body: bytes):
                """git's smart HTTP protocol, by its own CGI program."""
                path, _, query = target.partition("?")
                environment = {
                    "PATH": os.environ["PATH"],
                    "GIT_PROJECT_ROOT": str(owner.repositories),
                    "GIT_HTTP_EXPORT_ALL": "1",
                    "GIT_CONFIG_NOSYSTEM": "1",
                    "HOME": str(owner.repositories),
                    "REQUEST_METHOD": self.command,
                    "PATH_INFO": path,
                    "QUERY_STRING": query,
                    "CONTENT_TYPE": self.headers.get("Content-Type", ""),
                    "CONTENT_LENGTH": str(len(body)),
                    "GIT_PROTOCOL": self.headers.get("Git-Protocol", ""),
                }
                if self.headers.get("Content-Encoding"):
                    environment["HTTP_CONTENT_ENCODING"] = self.headers["Content-Encoding"]
                done = subprocess.run(["git", "http-backend"], input=body, env=environment,
                                      capture_output=True, check=False)
                head, _, payload = done.stdout.partition(b"\r\n\r\n")
                fields = dict(line.split(": ", 1) for line in head.decode().split("\r\n") if ": " in line)
                status = int(fields.pop("Status", "200 OK").split()[0])
                self._send(status, payload, fields)

            def log_message(self, *_args):
                pass

        self._make_certificates()
        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        context.load_cert_chain(directory / "leaf.pem", directory / "leaf.key")
        self.server.socket = context.wrap_socket(self.server.socket, server_side=True)
        self.port = self.server.server_address[1]
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.proxy = socket.create_server(("127.0.0.1", 0))
        self.proxy_port = self.proxy.getsockname()[1]
        threading.Thread(target=self._accept, daemon=True).start()

    def _make_certificates(self):
        """An authority of this test alone and a certificate for the three hosts under it."""
        d = self.directory
        d.mkdir(parents=True, exist_ok=True)
        names = ",".join(f"DNS:{host}" for host in HOSTS)
        (d / "leaf.cnf").write_text(
            f"basicConstraints=CA:FALSE\nsubjectAltName={names}\nextendedKeyUsage=serverAuth\n")
        (d / "ca.cnf").write_text(
            "[req]\ndistinguished_name=dn\nx509_extensions=v3\nprompt=no\n[dn]\nCN=gripsack-e2e-authority\n"
            "[v3]\nbasicConstraints=critical,CA:TRUE\nkeyUsage=critical,keyCertSign,cRLSign\n")
        commands = [
            ["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2", "-config", "ca.cnf",
             "-keyout", "ca.key", "-out", "ca.pem"],
            ["openssl", "req", "-newkey", "rsa:2048", "-nodes", "-subj", f"/CN={API}",
             "-keyout", "leaf.key", "-out", "leaf.csr"],
            ["openssl", "x509", "-req", "-in", "leaf.csr", "-CA", "ca.pem", "-CAkey", "ca.key", "-CAcreateserial",
             "-days", "2", "-extfile", "leaf.cnf", "-out", "leaf.pem"],
        ]
        for command in commands:
            subprocess.run(command, cwd=d, check=True, capture_output=True)

    def _accept(self):
        while True:
            try:
                client, _ = self.proxy.accept()
            except OSError:
                return
            threading.Thread(target=self._tunnel, args=(client,), daemon=True).start()

    def _tunnel(self, client: socket.socket):
        """`CONNECT HOST:443`: whatever the host, the tunnel ends at the server."""
        try:
            head = b""
            while b"\r\n\r\n" not in head:
                chunk = client.recv(4096)
                if not chunk:
                    return
                head += chunk
            self.connects.append(head.decode(errors="replace"))
            words = head.split(b"\r\n")[0].decode().split()
            if len(words) < 2 or words[0] != "CONNECT":
                client.sendall(b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\n\r\n")
                return
            self.tunnels.append(words[1].rsplit(":", 1)[0])
            if self.tunnels[-1] in self.unreachable:
                client.sendall(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n")
                return
            if self.refuse:
                client.sendall(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n")
                return
            with socket.create_connection(("127.0.0.1", self.port)) as upstream:
                client.sendall(b"HTTP/1.1 200 Connection established\r\n\r\n")
                pair = [client, upstream]
                while True:
                    readable, _, _ = select.select(pair, [], [], 30)
                    if not readable:
                        return
                    for source in readable:
                        data = source.recv(65536)
                        if not data:
                            return
                        (upstream if source is client else client).sendall(data)
        except OSError:
            pass
        finally:
            client.close()

    def mirror(self, prefix: str, host: str, path: str = "/") -> str:
        """`https://MIRROR/PREFIX/…` serves what `https://HOST/PATH…` does; the mirror's URL."""
        self.mirrored[prefix] = (host, path)
        return f"https://{MIRROR}{prefix}"

    def upstream(self, host: str, path: str) -> tuple[str, str]:
        """Where a request is answered from: a mirrored path of MIRROR is its
        upstream's, unless MIRROR has a file of its own there."""
        if host != MIRROR or (host, path.split("?")[0]) in self.files:
            return host, path
        for prefix, (origin, below) in self.mirrored.items():
            if path.startswith(prefix):
                return origin, below + path[len(prefix):]
        return host, path

    def publish(self, release: Release, host: str = WEB) -> Release:
        self.releases.setdefault((host, release.repo), []).insert(0, release)
        return release

    def serve(self, host: str, path: str, body: bytes) -> str:
        """A file at `https://HOST/PATH`; its URL."""
        self.files[(host, path)] = body
        return f"https://{host}{path}"

    def redirect(self, host: str, path: str, target: str):
        """`https://HOST/PATH` answers 302 with `target`."""
        self.redirects[(host, path)] = target

    def answer(self, host: str, path: str, accept: str) -> bytes | None:
        """The release list of an API, an asset's bytes from the web host of
        github.com, or from another GitHub's API when bytes were asked for."""
        for (web, repo), releases in self.releases.items():
            enterprise = web != WEB
            api, prefix = (web, f"/api/v3/repos/{repo}") if enterprise else (API, f"/repos/{repo}")
            if host == api and path.startswith(f"{prefix}/releases?"):
                if "page=1" not in path.split("?", 1)[1].split("&"):
                    return b"[]"
                return json.dumps([
                    {"tag_name": release.tag, "draft": False, "prerelease": release.prerelease,
                     "assets": [{"name": release.asset, "id": release.id, "digest": f"sha256:{release.sha256}"}]}
                    for release in releases
                ]).encode()
            for release in releases:
                if enterprise:
                    route = f"{prefix}/releases/assets/{release.id}"
                    if host == api and path == route and accept == "application/octet-stream":
                        return release.archive
                elif host == WEB and path == f"/{repo}/releases/download/{release.tag}/{release.asset}":
                    return release.archive
        return None

    def is_git(self, host: str, path: str) -> bool:
        """Whether a request is git's: anything of GIT, and on another host
        that serves repositories, git's own routes."""
        if self.repositories is None or host not in self.git_hosts:
            return False
        route = path.split("?")[0]
        return host == GIT or route.endswith(("/info/refs", "/git-upload-pack"))

    def repository(self, name: str, files: dict[str, tuple[bytes, bool]], host: str = GIT) -> tuple[str, str]:
        """A repository with one commit of `files` (path -> bytes, executable),
        served to git at `https://GIT/NAME.git`, or at `https://HOST/NAME` on
        another host such as github.com: its URL and its commit."""
        root = self.directory / "git"
        work = root / "work" / name
        work.mkdir(parents=True)
        for path, (content, executable) in files.items():
            (work / path).parent.mkdir(parents=True, exist_ok=True)
            (work / path).write_bytes(content)
            (work / path).chmod(0o755 if executable else 0o644)

        def git(*args: str, cwd: Path) -> str:
            environment = {"PATH": os.environ["PATH"], "HOME": str(root), "GIT_CONFIG_NOSYSTEM": "1"}
            environment.update(GIT_AUTHOR_DATE="2000-01-01T00:00:00Z", GIT_COMMITTER_DATE="2000-01-01T00:00:00Z")
            identity = ["-c", "user.name=e2e", "-c", "user.email=e2e@example.invalid",
                        "-c", "init.defaultBranch=main"]
            done = subprocess.run(["git", *identity, *args], cwd=cwd, env=environment,
                                  capture_output=True, text=True, check=True)
            return done.stdout.strip()

        git("init", "--quiet", cwd=work)
        git("add", ".", cwd=work)
        git("commit", "--quiet", "-m", "one", cwd=work)
        commit = git("rev-parse", "HEAD", cwd=work)
        served = root / "served"
        bare = served / f"{name}.git"
        bare.parent.mkdir(parents=True, exist_ok=True)
        git("clone", "--quiet", "--bare", str(work), str(bare), cwd=root)
        # A commit is fetched by its name, as a forge allows.
        git("config", "uploadpack.allowAnySHA1InWant", "true", cwd=bare)
        self.repositories = served
        self.git_hosts.add(host)
        return (f"https://{GIT}/{name}.git" if host == GIT else f"https://{host}/{name}"), commit

    def environment(self, env: dict[str, str] | None = None, *, trust: bool = True) -> dict[str, str]:
        """This process's environment with the proxy of the fake and, unless
        `trust` is off, its authority."""
        environment = {name: value for name, value in os.environ.items()
                       if "proxy" not in name.lower() and not name.startswith(("GH_", "GITHUB_", "SSL_CERT_"))}
        environment["HTTPS_PROXY"] = f"http://127.0.0.1:{self.proxy_port}"
        if trust:
            environment["SSL_CERT_FILE"] = str(self.directory / "ca.pem")
        environment.update(env or {})
        return environment

    def run(self, *args: str, cwd: Path, env: dict[str, str] | None = None,
            timeout: int = 60, trust: bool = True, stdin: str | None = None,
            user: int | None = None) -> subprocess.CompletedProcess:
        """`grip` in `cwd`, reaching every host through the proxy; `stdin` is
        all it can read, and `user` the uid and gid it runs as."""
        ids = {"user": user, "group": user, "extra_groups": []} if user is not None else {}
        return subprocess.run([str(GRIP), *args], cwd=cwd, env=self.environment(env, trust=trust),
                              input=stdin, capture_output=True, text=True, timeout=timeout, check=False,
                              **ids)

    def stop(self):
        self.proxy.close()
        self.server.shutdown()
        self.server.server_close()
