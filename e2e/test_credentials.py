"""Where a token goes, and what is said when none went (docs/spec/store.md,
"Credentials and the network's settings": `NET-2`, `NET-4`, `NET-6`).

One workspace has a tool of every source this build fetches: a release on
github.com, a release on another GitHub, a `url:` file and a `git:`
repository. Every host is the fake of `github.py` behind its proxy, which
records the headers of each request, so "no token" is read off the wire. `git`
is a wrapper in front of the real one that writes down the environment it was
started with.

A `conda:` tool is not part of this: it cannot be locked yet (#495). That the
helper is started without a token is `crates/gripsack-engine`'s to show until
then, and a mirror's requests are the adapter's (`crates/gripsack-host/tests/net.rs`).
"""
import io
import os
import shutil
import tarfile

import pytest
from github import API, ENTERPRISE, FILES, GIT, OBJECTS, STORAGE, WEB, Github, Release

PUBLIC = "ghp-canary-public-0123456789"
PRIVATE = "ghp-canary-enterprise-0123456789"
WRONG = "ghp-canary-wrong-0123456789"
CANARIES = (PUBLIC, PRIVATE, WRONG)
BOTH = {"GH_TOKEN": PUBLIC, "GH_HOST": ENTERPRISE, "GH_ENTERPRISE_TOKEN": PRIVATE}

UNSET = f"help: no token was sent: GH_HOST is unset; set GH_HOST={ENTERPRISE} and GH_ENTERPRISE_TOKEN"
OTHER = f"help: no token was sent: GH_HOST is other.corp.example; set GH_HOST={ENTERPRISE} and GH_ENTERPRISE_TOKEN"
TOKEN = "help: no token was sent: set GH_ENTERPRISE_TOKEN"
CARRIED = "help: the token from GH_ENTERPRISE_TOKEN was refused: "


@pytest.fixture
def github(tmp_path):
    github = Github(tmp_path / "github")
    yield github
    github.stop()


def script_archive(name: str) -> bytes:
    """A tar with the command `bin/NAME`, a script that prints its name."""
    archive = io.BytesIO()
    with tarfile.open(fileobj=archive, mode="w") as tar:
        content = f'#!/bin/sh\necho "{name}"\n'.encode()
        info = tarfile.TarInfo(f"bin/{name}")
        info.size, info.mode = len(content), 0o755
        tar.addfile(info, io.BytesIO(content))
    return archive.getvalue()


def recording_git(sandbox) -> tuple[dict[str, str], os.PathLike]:
    """A `git` first on `PATH` that appends its environment to a file and
    becomes the real one: the variables to run `grip` with, and the file."""
    real = shutil.which("git")
    directory = sandbox / "wrapper"
    directory.mkdir()
    log = sandbox / "git-environment"
    wrapper = directory / "git"
    wrapper.write_text(f'#!/bin/sh\nenv >> "{log}"\nexec "{real}" "$@"\n')
    wrapper.chmod(0o755)
    return {"PATH": f"{directory}{os.pathsep}{os.environ['PATH']}"}, log


def every_source(sandbox, github):
    """The workspace with a tool of every source, and the fake set up as
    the hosts behave: a download is a redirect to a storage host."""
    hello = github.publish(Release("acme/hello", "hello", "1.2.0"))
    corp = github.publish(Release("acme/corp", "corp", "3.0.0"), host=ENTERPRISE)
    github.redirect(WEB, f"/acme/hello/releases/download/{hello.tag}/{hello.asset}",
                    f"https://{OBJECTS}/signed/{hello.id}?token=signature")
    github.serve(OBJECTS, f"/signed/{hello.id}?token=signature", hello.archive)
    github.redirect(ENTERPRISE, f"/api/v3/repos/acme/corp/releases/assets/{corp.id}",
                    f"https://{STORAGE}/blob/{corp.id}")
    github.serve(STORAGE, f"/blob/{corp.id}", corp.archive)
    plain = github.serve(FILES, "/tools/plain.tar", script_archive("plain"))
    repository, _ = github.repository(
        "acme/repo", {"bin/repo": (b'#!/bin/sh\necho "repo"\n', True)})
    api = sandbox / "api"
    api.mkdir()
    (api / "gripsack.toml").write_text(
        "[tools]\n"
        'hello = "github:acme/hello"\n'
        f'corp = {{ github = "acme/corp", host = "{ENTERPRISE}" }}\n'
        f'plain = "url:{plain}"\n'
        f'repo = {{ git = "{repository}", bin = ["repo"] }}\n')
    return api


def carried(github, since: int = 0) -> list[tuple[str, str, str]]:
    """The requests that carried an `Authorization` header: host, path, value."""
    return [
        (host, path.split("?")[0], headers["Authorization"])
        for (host, path, _, _), headers in zip(github.requests[since:], github.headers[since:])
        if "Authorization" in headers
    ]


def files_under(directory):
    for root, _, names in os.walk(directory):
        for name in names:
            path = os.path.join(root, name)
            if os.path.isfile(path) and not os.path.islink(path):
                yield path


# claim: NET-2
def test_token_reaches_only_its_api(sandbox, github):
    api = every_source(sandbox, github)
    path, git_environment = recording_git(sandbox)
    environment = {**BOTH, **path}

    result = github.run("sync", cwd=api, env=environment)
    assert result.returncode == 0, result.stderr
    for command in ("hello", "corp", "plain", "repo"):
        ran = github.run("--locked", "run", "--", command, cwd=api, env=environment)
        assert ran.returncode == 0 and ran.stdout.startswith(command), ran.stderr

    # The only requests with a token are those of the two APIs, each with
    # its own.
    corp = github.releases[(ENTERPRISE, "acme/corp")][0]
    assert sorted(carried(github)) == [
        (API, "/repos/acme/hello/releases", f"Bearer {PUBLIC}"),
        (ENTERPRISE, "/api/v3/repos/acme/corp/releases", f"Bearer {PRIVATE}"),
        (ENTERPRISE, f"/api/v3/repos/acme/corp/releases/assets/{corp.id}", f"Bearer {PRIVATE}"),
    ]
    # And that is not for want of other requests: the asset host of
    # github.com, both redirect targets, the `url:` host and the `git:`
    # host were all asked, through the proxy, and saw none.
    without = {host for (host, _, token, _) in github.requests if not token}
    assert without == {WEB, OBJECTS, STORAGE, FILES, GIT}
    assert set(github.tunnels) == {API, WEB, ENTERPRISE, OBJECTS, STORAGE, FILES, GIT}
    # Inside a tunnel a request is written as to the origin.
    assert all(target.startswith("/") for _, target, _, _ in github.requests)
    # An asset of an API is asked for as bytes, also from the host the API
    # redirects to; a release list and every other download are not (#522).
    for host, target, _, accept in github.requests:
        asset = (host == ENTERPRISE and "/releases/assets/" in target) or host == STORAGE
        assert (accept == "application/octet-stream") == asset, (host, target, accept)
    # The proxy is somebody else's server: it saw host names and no header
    # of a request.
    heads = "".join(github.connects)
    assert "authorization" not in heads.lower()
    assert not any(canary in heads for canary in CANARIES)
    # `git` reached its host with the proxy and the authority of the run
    # and nothing of the tokens: neither a value nor the name of a variable.
    started = git_environment.read_text()
    assert f"HTTPS_PROXY=http://127.0.0.1:{github.proxy_port}\n" in started
    assert f"GIT_SSL_CAINFO={github.directory / 'ca.pem'}\n" in started
    names = {line.split("=", 1)[0] for line in started.splitlines() if "=" in line}
    assert names <= {"PATH", "HOME", "GIT_TERMINAL_PROMPT", "HTTPS_PROXY", "SSL_CERT_FILE",
                     "GIT_SSL_CAINFO", "PWD", "SHLVL", "_", "OLDPWD"}, names
    assert not any(canary in started for canary in CANARIES)

    # A second machine fetches all of it from the lock: no release list,
    # and a token only with the asset of the other GitHub's API.
    second = sandbox / "second"
    clone = second / "api"
    clone.mkdir(parents=True)
    for name in ("gripsack.toml", "gripsack.lock"):
        shutil.copy(api / name, clone / name)
    machine = {"HOME": str(second), "GRIPSACK_HOME": str(second / ".local/share/gripsack"), **environment}
    asked = len(github.requests)
    result = github.run("--locked", "sync", cwd=clone, env=machine)
    assert (result.returncode, result.stderr) == (0, ""), result.stderr
    assert [(host, value) for host, _, value in carried(github, asked)] == [(ENTERPRISE, f"Bearer {PRIVATE}")]
    assert {host for host, _, _, _ in github.requests[asked:]} == {WEB, OBJECTS, ENTERPRISE, STORAGE, FILES, GIT}


# claim: NET-6
def test_no_token_is_said(sandbox, github):
    release = github.publish(Release("acme/corp", "corp", "3.0.0"), host=ENTERPRISE)
    github.private[ENTERPRISE] = PRIVATE
    api = sandbox / "api"
    api.mkdir()
    (api / "gripsack.toml").write_text(f'[tools]\ncorp = {{ github = "acme/corp", host = "{ENTERPRISE}" }}\n')

    def refused(*command, env, cwd=api):
        asked = len(github.requests)
        result = github.run(*command, cwd=cwd, env=env)
        assert result.returncode == 2, result.stderr
        assert "error[E0305]" in result.stderr and result.stdout == "", result.stderr
        assert not any(canary in result.stderr for canary in CANARIES)
        return result.stderr, carried(github, asked)

    # The release list of a private host. No `GH_HOST`, with a token or not.
    for env in ({}, {"GH_ENTERPRISE_TOKEN": PRIVATE}, {"GH_TOKEN": PUBLIC}):
        stderr, tokens = refused("lock", env=env)
        assert UNSET in stderr and tokens == [], stderr
    # `GH_HOST` names another host: its value and the tool's host.
    stderr, tokens = refused("lock", env={"GH_HOST": "other.corp.example", "GH_ENTERPRISE_TOKEN": PRIVATE})
    assert OTHER in stderr and tokens == [], stderr
    # `GH_HOST` is right and only the token is missing.
    stderr, tokens = refused("lock", env={"GH_HOST": ENTERPRISE})
    assert TOKEN in stderr and tokens == [], stderr
    # A request that carried a token names the variable that supplied it.
    stderr, tokens = refused("lock", env={"GH_HOST": ENTERPRISE, "GH_ENTERPRISE_TOKEN": WRONG})
    assert CARRIED in stderr, stderr
    assert [value for _, _, value in tokens] == [f"Bearer {WRONG}"]
    stderr, _ = refused("lock", env={"GH_HOST": ENTERPRISE, "GITHUB_ENTERPRISE_TOKEN": WRONG})
    assert "the token from GITHUB_ENTERPRISE_TOKEN was refused: " in stderr, stderr
    # A value of `GH_HOST` that is no host name is not repeated.
    stderr, _ = refused("lock", env={"GH_HOST": f"https://user:{WRONG}@{ENTERPRISE}", "GH_ENTERPRISE_TOKEN": PRIVATE})
    assert "help: no token was sent: GH_HOST is not a host name; " in stderr, stderr
    assert not (api / "gripsack.lock").exists()

    # With the lock, on a machine that only fetches the asset: the same
    # lines from `sync`.
    right = {"GH_HOST": ENTERPRISE, "GH_ENTERPRISE_TOKEN": PRIVATE}
    assert github.run("lock", cwd=api, env=right).returncode == 0
    second = sandbox / "second"
    clone = second / "api"
    clone.mkdir(parents=True)
    for name in ("gripsack.toml", "gripsack.lock"):
        shutil.copy(api / name, clone / name)
    machine = {"HOME": str(second), "GRIPSACK_HOME": str(second / ".local/share/gripsack")}
    for env, line in [
        ({}, UNSET),
        ({"GH_HOST": "other.corp.example", "GH_ENTERPRISE_TOKEN": PRIVATE}, OTHER),
        ({"GH_HOST": ENTERPRISE}, TOKEN),
        ({"GH_HOST": ENTERPRISE, "GH_ENTERPRISE_TOKEN": WRONG}, CARRIED),
    ]:
        stderr, _ = refused("--locked", "sync", env={**machine, **env}, cwd=clone)
        assert line in stderr, stderr
        assert f"/api/v3/repos/acme/corp/releases/assets/{release.id}" in stderr
    assert list((second / ".local/share/gripsack/store").iterdir()) == []
    # And with the token it is fetched.
    result = github.run("--locked", "run", "--", "corp", cwd=clone, env={**machine, **right})
    assert (result.returncode, result.stdout) == (0, "corp 3.0.0\n"), result.stderr


# claim: NET-6
def test_apply_reports_the_refused_request(sandbox, github):
    home = sandbox / ".config/gripsack"
    home.mkdir(parents=True)
    (home / "gripsack.toml").write_text(f'[tools]\ncorp = {{ github = "acme/corp", host = "{ENTERPRISE}" }}\n')
    release = github.publish(Release("acme/corp", "corp", "3.0.0"), host=ENTERPRISE)
    result = github.run("lock", cwd=home, env={"GRIPSACK_HOME": str(sandbox / "lock-machine")})
    assert result.returncode == 0, result.stderr
    path = f"/api/v3/repos/acme/corp/releases/assets/{release.id}"

    def denied(env, status, help, authorization):
        before = len(github.requests)
        result = github.run("--locked", "apply", cwd=home, env=env)
        assert (result.returncode, result.stdout) == (2, ""), result.stderr
        assert f"error[E0305]" in result.stderr and f"status {status}" in result.stderr
        assert f"help: {help}" in result.stderr
        assert all(canary not in result.stderr for canary in CANARIES)
        assert [h.get("Authorization") for h in github.headers[before:]] == authorization

    # Even with a public token, an empty Enterprise variable means no
    # header; its long-name fallback and the short-name winner are distinct.
    for status in (401, 403):
        github.statuses[ENTERPRISE, path] = status
        env = {"GH_HOST": ENTERPRISE, "GH_TOKEN": PUBLIC, "GH_ENTERPRISE_TOKEN": ""}
        denied(env, status, f"no token was sent (set GH_ENTERPRISE_TOKEN or GITHUB_ENTERPRISE_TOKEN for {ENTERPRISE})", [None])
        env["GITHUB_ENTERPRISE_TOKEN"] = PRIVATE
        denied(env, status, "the token from GITHUB_ENTERPRISE_TOKEN was refused", [f"Bearer {PRIVATE}"])
        env["GH_ENTERPRISE_TOKEN"] = WRONG
        denied(env, status, "the token from GH_ENTERPRISE_TOKEN was refused", [f"Bearer {WRONG}"])

    del github.statuses[ENTERPRISE, path]
    github.redirect(ENTERPRISE, path, f"https://{STORAGE}/file?signature={WRONG}")
    github.statuses[STORAGE, f"/file?signature={WRONG}"] = 403
    denied(BOTH, 403, "no token was sent: GitHub tokens are only sent to their own API", [f"Bearer {PRIVATE}", None])

    # Conversely a redirect into the public API may not gain its token.
    github.redirect(ENTERPRISE, path, f"https://{API}/asset")
    github.statuses[API, "/asset"] = 401
    denied(BOTH, 401, f"no token was sent to {API}: a redirect cannot acquire a GitHub token", [f"Bearer {PRIVATE}", None])

    # The public API uses a different pair of variables.
    (home / "gripsack.toml").write_text('[tools]\ncorp = "github:acme/corp"\n')
    github.statuses[API, "/repos/acme/corp/releases?per_page=100&page=1"] = 403
    for env, help, header in [
        ({"GH_HOST": ENTERPRISE, "GH_ENTERPRISE_TOKEN": PRIVATE}, f"no token was sent (set GH_TOKEN or GITHUB_TOKEN for {API})", None),
        ({"GH_TOKEN": "", "GITHUB_TOKEN": PUBLIC}, "the token from GITHUB_TOKEN was refused", f"Bearer {PUBLIC}"),
        ({"GH_TOKEN": WRONG, "GITHUB_TOKEN": PUBLIC}, "the token from GH_TOKEN was refused", f"Bearer {WRONG}"),
    ]:
        result = github.run("lock", cwd=home, env=env)
        assert result.returncode == 2 and f"help: {help}" in result.stderr, result.stderr
        assert github.headers[-1].get("Authorization") == header
        assert all(canary not in result.stdout + result.stderr for canary in CANARIES)


# claim: NET-4
def test_canary_is_never_written(sandbox, github):
    api = every_source(sandbox, github)
    github.private[ENTERPRISE] = PRIVATE
    path, git_environment = recording_git(sandbox)
    output = []

    def run(*command, env, cwd=api):
        result = github.run(*command, cwd=cwd, env={**path, **env})
        output.append(result.stdout + result.stderr)
        return result

    # Requests that fail with a token attached: refused by the server, and
    # a certificate nobody trusts.
    wrong = {"GH_TOKEN": PUBLIC, "GH_HOST": ENTERPRISE, "GH_ENTERPRISE_TOKEN": WRONG}
    assert run("lock", env=wrong).returncode == 2
    result = github.run("lock", cwd=api, env={**path, **BOTH}, trust=False)
    output.append(result.stdout + result.stderr)
    assert result.returncode == 2
    # Then everything a command does with them when it goes well, with the
    # diagnostics as JSON too.
    assert run("sync", env=BOTH).returncode == 0
    assert run("update", env=BOTH).returncode == 0
    assert run("--locked", "run", "--", "corp", env=BOTH).stdout == "corp 3.0.0\n"
    assert run("check", "--json", env=BOTH).returncode == 0
    # A fetch from the lock that is refused with a token attached.
    second = sandbox / "second"
    clone = second / "api"
    clone.mkdir(parents=True)
    for name in ("gripsack.toml", "gripsack.lock"):
        shutil.copy(api / name, clone / name)
    machine = {"HOME": str(second), "GRIPSACK_HOME": str(second / ".local/share/gripsack")}
    assert run("--locked", "sync", env={**machine, **wrong}, cwd=clone).returncode == 2

    # The tokens did go out: the test shows something.
    values = {value for _, _, value in carried(github)}
    assert values == {f"Bearer {PUBLIC}", f"Bearer {PRIVATE}", f"Bearer {WRONG}"}
    # No output has one, and no file: the workspaces, both state
    # directories, the homes, and what `git` was started with. The fake's
    # own directory holds its certificates and repositories only.
    printed = "".join(output)
    assert "E0305" in printed
    for canary in CANARIES:
        assert canary not in printed
    scanned = 0
    for file in files_under(sandbox):
        if file.startswith(str(github.directory)):
            continue
        scanned += 1
        with open(file, "rb") as handle:
            content = handle.read()
        for canary in CANARIES:
            assert canary.encode() not in content, file
    assert scanned > 10 and git_environment.exists()
    assert os.path.exists(api / "gripsack.lock")
    assert os.path.isdir(sandbox / ".local/share/gripsack/store")
