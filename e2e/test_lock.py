"""`grip lock` and `grip update` with the real binary (docs/spec/lock.md, cli.md).

GitHub is a fake behind a proxy (`github.py`): the release list comes from its
API, the asset is an archive with one top-level directory around a real static
program, and what `grip` infers from it is checked against the archive.
"""
import json
import threading
import tomllib

import pytest
from conftest import grip
from github import API, ENTERPRISE, FILES, Github, Release

HELLO = "acme/hello"
EXTRA = "acme/extra"


@pytest.fixture
def github(tmp_path):
    github = Github(tmp_path / "github")
    yield github
    github.stop()


def project(sandbox, text: str, name: str = "api"):
    directory = sandbox / name
    directory.mkdir()
    (directory / "gripsack.toml").write_text(text)
    return directory


def lock_of(directory) -> dict:
    return tomllib.loads((directory / "gripsack.lock").read_text())


def block(directory, name: str) -> str:
    """The text of the block of `name` in the lock, as it is on disk."""
    text = (directory / "gripsack.lock").read_text()
    start = text.index(f'[[pin]]\nname = "{name}"')
    end = text.find("[[pin]]", start + 1)
    return text[start:] if end < 0 else text[start:end]


@pytest.mark.parametrize("inside", [True, False], ids=["in-workspace", "outside-workspace"])
def test_local_tool_refuses_the_first_link_in_its_directory(sandbox, inside):
    text = '[tools]\nlocal = "path:vendor/alias/bin"\n'
    directory = project(sandbox, text)
    vendor = directory / "vendor"
    vendor.mkdir()
    physical = (directory if inside else sandbox) / "tree"
    (physical / "bin").mkdir(parents=True)
    (vendor / "alias").symlink_to("second")
    (vendor / "second").symlink_to(physical)

    result = grip("lock", cwd=directory)
    assert result.returncode == 2
    assert "error[E0404]" in result.stderr
    assert f"through symlink `{vendor}/alias`" in result.stderr
    assert "physical directory relative to the workspace" in result.stderr
    assert not (directory / "gripsack.lock").exists()
    if inside:
        (directory / "gripsack.toml").write_text(text.replace("vendor/alias", "tree"))
        assert grip("lock", cwd=directory).returncode == 0


def test_a_github_tool_is_locked_and_the_lock_round_trips(sandbox, github):
    release = github.publish(Release(HELLO, "hello", "1.2.0"))
    github.publish(Release(HELLO, "hello", "2.0.0-rc1", prerelease=True))
    api = project(sandbox, '[tools]\nhello = "github:acme/hello"\n')

    result = github.run("lock", cwd=api)
    assert (result.returncode, result.stdout) == (0, ""), result.stderr
    # The line of each tool is what `lock` says, on a terminal or not;
    # `Locking 1 tool` is progress and is not written to a pipe.
    assert result.stderr == f"      Locked hello v1.2.0 ({release.asset})   hello\n"
    # The list from the API, the asset from the web host, and nothing else.
    assert [(host, path.split("?")[0]) for host, path, _, _ in github.requests] == [
        ("api.github.com", "/repos/acme/hello/releases"),
        ("github.com", f"/acme/hello/releases/download/v1.2.0/{release.asset}"),
    ]

    # Everything needed to fetch and use the same bytes again: the release,
    # the digests of the download and of the tree without its top directory,
    # and the command that was found in it.
    lock = lock_of(api)
    assert lock["version"] == 2
    [tool] = lock["pin"]
    assert (tool["name"], tool["source"]) == ("hello", "github:acme/hello")
    assert tool["linux-x86_64"] == {
        "version": "v1.2.0",
        "inferred": ["asset", "strip", "bin", "abi"],
        "trust_grade": "upstream_digest",
        "url": release.download(),
        "sha256": release.sha256,
        "tree": release.tree,
        "strip": 1,
        "bin": {"hello": "hello"},
    }

    # It round-trips: the reader accepts it, it answers the file, and a
    # second `grip lock` asks nothing and leaves every byte.
    text = (api / "gripsack.lock").read_text()
    asked = len(github.requests)
    for command in (["check", "--locked"], ["lock", "--check"], ["--locked", "lock"], ["lock"]):
        result = github.run(*command, cwd=api)
        assert (result.returncode, result.stdout, result.stderr) == (0, "", ""), command
    assert (api / "gripsack.lock").read_text() == text
    assert len(github.requests) == asked
    assert not (api / "gripsack.lock.tmp").exists()

    # And it is what an environment is prepared from: the program runs.
    result = github.run("--locked", "run", "--", "hello", cwd=api)
    assert (result.returncode, result.stdout, result.stderr) == (0, "hello 1.2.0\n", "")
    store = sandbox / ".local/share/gripsack/store"
    assert [entry.name for entry in store.iterdir()] == [release.tree]
    assert (store / release.tree / "hello").read_bytes() == release.program


def test_lock_check_exits_1_while_the_lock_is_stale(sandbox, github):
    github.publish(Release(HELLO, "hello", "1.2.0"))
    api = project(sandbox, '[tools]\nhello = "github:acme/hello"\n')

    # No lock yet: a difference, said without a request and without a file.
    result = github.run("lock", "--check", cwd=api)
    assert (result.returncode, result.stdout, result.stderr) == (1, "", "  Would lock hello\n")
    assert github.requests == [] and github.tunnels == []
    assert not (api / "gripsack.lock").exists()
    result = github.run("--locked", "lock", cwd=api)
    assert result.returncode == 2
    assert result.stderr.startswith(
        "error[E0220]: the lock is not settled and `--locked` forbids completing it: `hello`\n")

    assert github.run("lock", cwd=api).returncode == 0
    assert github.run("lock", "--check", cwd=api).returncode == 0

    # The declaration changes, a tool joins, a tool leaves: stale each time.
    text = (api / "gripsack.lock").read_text()
    asked = len(github.requests)
    (api / "gripsack.toml").write_text('[tools]\nhello = "github:acme/hello@1"\nextra = "github:acme/extra"\n')
    result = github.run("lock", "--check", cwd=api)
    assert (result.returncode, result.stderr) == (1, "  Would lock extra\n  Would lock hello\n")
    (api / "gripsack.toml").write_text("[tools]\n")
    result = github.run("lock", "--check", cwd=api)
    assert (result.returncode, result.stderr) == (1, "  Would drop hello\n")
    assert (api / "gripsack.lock").read_text() == text
    assert len(github.requests) == asked

    result = github.run("lock", cwd=api)
    assert (result.returncode, result.stderr) == (0, "     Dropped hello\n")
    assert lock_of(api) == {"version": 2}
    assert len(github.requests) == asked


def test_update_moves_only_the_tool_it_names(sandbox, github):
    github.publish(Release(HELLO, "hello", "1.2.0"))
    github.publish(Release(EXTRA, "extra", "9.0.0"))
    api = project(sandbox, '[tools]\nhello = "github:acme/hello"\nextra = "github:acme/extra"\n')
    result = github.run("lock", cwd=api)
    assert result.returncode == 0, result.stderr
    assert result.stderr.count("      Locked ") == 2 and "Locking" not in result.stderr
    before = {name: block(api, name) for name in ("hello", "extra")}

    # Nothing newer: an update finds every pin where it is.
    result = github.run("update", "--check", cwd=api)
    assert (result.returncode, result.stdout) == (0, ""), result.stderr
    text = (api / "gripsack.lock").read_text()
    assert github.run("update", cwd=api).returncode == 0
    assert (api / "gripsack.lock").read_text() == text

    newer = github.publish(Release(HELLO, "hello", "1.3.0"))
    github.publish(Release(EXTRA, "extra", "9.1.0"))
    # Completing the lock moves no pin.
    assert github.run("lock", cwd=api).returncode == 0
    assert (api / "gripsack.lock").read_text() == text

    # `--check` reports and writes nothing.
    result = github.run("update", "--check", "hello", cwd=api)
    assert (result.returncode, result.stdout) == (1, "")
    assert result.stderr == "Would update hello v1.2.0 → v1.3.0\n"
    assert (api / "gripsack.lock").read_text() == text

    # `--verbose` writes the progress to a pipe as well.
    result = github.run("--verbose", "update", "hello", cwd=api)
    assert (result.returncode, result.stdout) == (0, "")
    advice = 'Project environment `default` changed; reconfigure its build directories (`cmake -B build --fresh` or a new build directory).\n'
    assert result.stderr == "     Locking 1 tool\n     Updated hello v1.2.0 → v1.3.0\n" + advice
    assert 'version = "v1.3.0"' in block(api, "hello")
    assert newer.sha256 in block(api, "hello")
    # The other tool's block is the bytes it was.
    assert block(api, "extra") == before["extra"]

    # A name the file does not declare moves nothing.
    text = (api / "gripsack.lock").read_text()
    result = github.run("update", "hullo", cwd=api)
    assert result.returncode == 2
    assert result.stderr.startswith(
        "error[E0221]: `grip update` names `hullo`, which `gripsack.toml` does not declare\n")
    assert "help: name a tool the file declares: `extra`, `hello`" in result.stderr
    assert (api / "gripsack.lock").read_text() == text
    # `--locked` forbids moving a pin.
    result = github.run("--locked", "update", cwd=api)
    assert result.returncode == 2 and result.stderr.startswith("error[E0220]")

    # Without a name every pin moves.
    result = github.run("update", cwd=api)
    assert result.returncode == 0
    assert result.stderr == "     Updated extra v9.0.0 → v9.1.0\n" + advice
    assert 'version = "v9.1.0"' in block(api, "extra")
    result = github.run("--locked", "run", "--", "extra", cwd=api)
    assert (result.returncode, result.stdout) == (0, "extra 9.1.0\n")


def test_a_command_completes_the_lock_unless_locked(sandbox, github):
    release = github.publish(Release(HELLO, "hello", "1.2.0"))
    api = project(sandbox, '[tools]\nhello = "github:acme/hello"\n')
    # `--locked` forbids it, before anything is asked.
    result = github.run("--locked", "run", "--", "hello", cwd=api)
    assert result.returncode == 2 and result.stderr.startswith("error[E0220]")
    assert github.requests == [] and not (api / "gripsack.lock").exists()
    # Without it the command locks what is missing, as the RFC's first
    # example shows, and then runs. What it locked is progress: written to a
    # terminal, and to a pipe only under `--verbose`.
    result = github.run("--verbose", "run", "--", "hello", cwd=api)
    assert (result.returncode, result.stdout) == (0, "hello 1.2.0\n")
    assert result.stderr == (
        "     Locking 1 tool\n"
        f"      Locked hello v1.2.0 ({release.asset})   hello\n"
    )
    assert lock_of(api)["pin"][0]["linux-x86_64"]["version"] == "v1.2.0"
    # The second run has nothing to say.
    result = github.run("run", "--", "hello", cwd=api)
    assert (result.returncode, result.stdout, result.stderr) == (0, "hello 1.2.0\n", "")


def test_what_cannot_be_locked_is_a_diagnostic_and_writes_nothing(sandbox, github):
    github.publish(Release(HELLO, "hello", "1.2.0"))
    cases = [
        ('hello = "github:acme/hello@3"', "E0222"),
        ('hello = { github = "acme/hello", asset = "*.zip" }', "E0213"),
        ('hello = { github = "acme/hello", bin = ["hullo"] }', "E0214"),
        ('hello = "github:acme/absent"', "E0305"),
        ('hello = "conda:python"', "E0307"),
        (f'hello = {{ github = "acme/hello", host = "{ENTERPRISE}" }}', "E0305"),
    ]
    for number, (declaration, code) in enumerate(cases):
        api = project(sandbox, f"[tools]\n{declaration}\n", name=f"api{number}")
        result = github.run("lock", cwd=api)
        assert result.returncode == 2, declaration
        assert result.stdout == ""
        assert f"error[{code}]" in result.stderr, result.stderr
        assert "= help: " in result.stderr, result.stderr
        assert not (api / "gripsack.lock").exists()
    store = sandbox / ".local/share/gripsack/store"
    assert not store.exists() or list(store.iterdir()) == []
    assert list((sandbox / ".local/share/gripsack/staging").iterdir()) == []


# claim: LOCK-17
def test_concurrent_release_order(sandbox, github):
    names = [f"tool{i}" for i in range(8)]
    github.publish(Release("acme/kept", "kept", "1.0.0"))
    for name in names:
        github.publish(Release(f"acme/{name}", name, "1.0.0"))

    base = '[tools]\nkept = "github:acme/kept"\n'
    directory = project(sandbox, base)
    assert github.run("lock", cwd=directory).returncode == 0
    lock = directory / "gripsack.lock"
    seed = lock.read_bytes().replace(b'name = "kept"', b'name = "kept" # untouched')
    (directory / "gripsack.toml").write_text(base + "".join(
        f'{name} = "github:acme/{name}"\n' for name in reversed(names)))
    answer = github.answer
    outcomes = []
    # Exercise two full windows, reversing completion within each. Waiting
    # for the second window before releasing the first would deadlock.
    for order in (names[:4][::-1] + names[4:][::-1], names):
        lock.write_bytes(seed)
        cv = threading.Condition()
        arrived, finished = set(), []

        def delayed(host, path, accept):
            if host != API:
                return answer(host, path, accept)
            name = path.split("/")[3]
            with cv:
                if path.endswith("&page=2"):
                    # Page two acknowledges that grip received page one.
                    finished.append(name)
                    cv.notify_all()
                    return b"[]"
                arrived.add(name)
                cv.notify_all()
                wave = names[:4] if name in names[:4] else names[4:]
                if not cv.wait_for(lambda: arrived.issuperset(wave) and
                                   name == order[len(finished)], timeout=5):
                    return None
                releases = json.loads(answer(host, path, accept))
                return json.dumps(releases + [{"tag_name": "unused", "draft": True}] * 99).encode()

        github.answer = delayed
        result = github.run("lock", cwd=directory)
        assert result.returncode == 0, result.stderr
        assert finished == order
        assert [line.split()[1] for line in result.stderr.splitlines()] == names
        assert block(directory, "kept").rstrip().encode() == seed[seed.index(b"[[pin]]"):].rstrip()
        outcomes.append((result.stderr, lock.read_bytes()))
    assert outcomes[0] == outcomes[1]


# claim: LOCK-17
@pytest.mark.parametrize(("status", "headers"), [
    (429, {"Retry-After": "120"}),
    (403, {"Retry-After": "Tue, 01 Jan 2069 00:00:00 GMT"}),
    (200, {"X-RateLimit-Remaining": "0", "X-RateLimit-Reset": "4102444800", "Retry-After": "0"}),
])
def test_shared_release_cooldown(sandbox, github, status, headers):
    base = '[tools]\nlocal = { path = "bin", bin = [] }\n'
    directory = project(sandbox, base)
    (directory / "bin").mkdir()
    assert github.run("lock", cwd=directory).returncode == 0
    lock = directory / "gripsack.lock"
    before = lock.read_bytes()
    names = [f"tool{i}" for i in range(10)]
    for name in names:
        github.publish(Release(f"acme/{name}", name, "1.0.0"))
    github.publish(Release("acme/other", "other", "1.0.0"), host=ENTERPRISE)
    (directory / "gripsack.toml").write_text(base + "".join(
        f'{name} = "github:acme/{name}"\n' for name in names)
        + f'zzother = {{ github = "acme/other", host = "{ENTERPRISE}" }}\n')

    # These four were already admitted when the host announced a cooldown.
    # Later tools on it must be refused without even sending their requests.
    admitted = names[:4]
    wave = threading.Barrier(len(admitted), timeout=5)
    answer = github.answer

    def delayed(host, path, accept):
        if host == API and path.split("/")[3] in admitted:
            wave.wait()
        return answer(host, path, accept)

    github.answer = delayed
    github.response_headers[API, "/repos/acme/tool0/releases?per_page=100&page=1"] = status, headers
    result = github.run("lock", cwd=directory)
    assert result.returncode == 2, result.stderr
    refused = [line.split("`")[1] for line in result.stderr.splitlines() if line.startswith("error[E0305]")]
    assert refused == ([] if status == 200 else ["tool0"]) + names[len(admitted):]
    assert sorted(path.split("/")[3] for host, path, _, _ in github.requests if host == API) == admitted
    assert any(host == ENTERPRISE and "/assets/" in path for host, path, _, _ in github.requests)
    assert lock.read_bytes() == before and not (directory / "gripsack.lock.tmp").exists()


def tar_gz(top: str, files: dict[str, bytes]) -> bytes:
    """A gzipped tar of `files` under one top-level directory `top`."""
    import io
    import tarfile
    archive = io.BytesIO()
    with tarfile.open(fileobj=archive, mode="w:gz") as tar:
        for path, content in files.items():
            info = tarfile.TarInfo(f"{top}/{path}")
            info.size, info.mode, info.mtime = len(content), 0o644, 0
            tar.addfile(info, io.BytesIO(content))
    return archive.getvalue()


# claim: CLI-11
def test_url_parts(sandbox, github):
    regular = github.serve(FILES, "/mono/v2/MartianMono-Regular.ttf", b"regular weight")
    bold = github.serve(FILES, "/mono/v2/MartianMono-Bold.ttf", b"bold weight")
    package = github.serve(FILES, "/preview/cetz-0.3.4.tar.gz",
                           tar_gz("cetz", {"lib.typ": b"#let a = 1\n", "typst.toml": b"[package]\n"}))
    tool = (
        "[tools.assets.url]\n"
        f'"fonts/Regular.ttf" = "{regular}"\n'
        f'"cetz/0.3.4" = "{package}"\n'
        f'"fonts/Bold.ttf" = "{bold}"\n'
    )
    dots = sandbox / "dots"
    dots.mkdir()
    (dots / "gripsack.toml").write_text(
        tool + '\n[files]\n"~/.local/share/assets" = { tool = "assets" }\n')

    # Three parts, sorted by path, and the same bytes on every run.
    result = github.run("lock", cwd=dots)
    assert result.returncode == 0, result.stderr
    text = (dots / "gripsack.lock").read_text()
    locked = lock_of(dots)["pin"][0]
    assert locked["source"] == "url:"
    platform = locked["linux-x86_64"]
    assert [part["path"] for part in platform["part"]] == ["cetz/0.3.4", "fonts/Bold.ttf", "fonts/Regular.ttf"]
    assert [part["strip"] for part in platform["part"]] == [1, 0, 0]
    assert "url" not in platform and "sha256" not in platform and platform["bin"] == {}
    (dots / "gripsack.lock").unlink()
    assert github.run("lock", cwd=dots).returncode == 0
    assert (dots / "gripsack.lock").read_text() == text

    # One `{ tool = "NAME" }` line deploys the whole tree.
    for args in (("init", "--home"), ("apply",)):
        result = github.run(*args, cwd=dots)
        assert result.returncode == 0, (args, result.stderr)
    deployed = sandbox / ".local/share/assets"
    assert (deployed / "fonts/Regular.ttf").read_bytes() == b"regular weight"
    assert (deployed / "fonts/Bold.ttf").read_bytes() == b"bold weight"
    assert (deployed / "cetz/0.3.4/lib.typ").read_bytes() == b"#let a = 1\n"

    # Another machine, with an empty store, assembles the tree the lock names.
    result = github.run("--locked", "sync", cwd=dots, env={"GRIPSACK_HOME": str(sandbox / "second")})
    assert result.returncode == 0, result.stderr
    assert (sandbox / "second/store" / platform["tree"]).is_dir()

    # Upstream moves one part: a machine without the tree refuses it, and
    # publishes nothing.
    github.serve(FILES, "/mono/v2/MartianMono-Bold.ttf", b"bold weight, moved")
    fresh = {"GRIPSACK_HOME": str(sandbox / "other-state")}
    result = github.run("--locked", "sync", cwd=dots, env=fresh)
    assert result.returncode != 0 and "E0301" in result.stderr, result.stderr
    store = sandbox / "other-state/store"
    assert not store.exists() or not any(store.iterdir())

    # `update` re-pins only that part, and says so.
    old = {part["path"]: part["sha256"] for part in platform["part"]}
    result = github.run("update", "assets", cwd=dots)
    assert result.returncode == 0, result.stderr
    moved = {part["path"]: part["sha256"] for part in lock_of(dots)["pin"][0]["linux-x86_64"]["part"]}
    assert [path for path in moved if moved[path] != old[path]] == ["fonts/Bold.ttf"]
    assert result.stderr.startswith("     Updated assets\n"), result.stderr
    assert f"fonts/Bold.ttf: {old['fonts/Bold.ttf'][:12]} → {moved['fonts/Bold.ttf'][:12]}\n" in result.stderr
    assert "Regular" not in result.stderr and "cetz" not in result.stderr

    # Overlapping paths, and paths equal but for case: `check` refuses both.
    for first, second in (("fonts", "fonts/Bold.ttf"), ("Fonts/Bold.ttf", "fonts/bold.ttf")):
        (dots / "gripsack.toml").write_text(
            f'[tools.assets.url]\n"{first}" = "{regular}"\n"{second}" = "{bold}"\n')
        result = github.run("check", cwd=dots)
        assert result.returncode == 2 and "error[E0129]" in result.stderr, result.stderr


def test_update_check_reports_held_tools(sandbox, github):
    """`update --check` reports github: tools held back by their manifest requirement (#799)."""
    github.publish(Release("acme/editor", "editor", "1.2.3"))
    github.publish(Release("acme/helper", "helper", "1.2.3"))
    github.publish(Release("acme/series", "series", "2.0.0"))
    api = project(
        sandbox,
        '[tools]\n'
        'editor = "github:acme/editor@v1.2.3"\n'
        'helper = "github:acme/helper@1.2"\n'
        'series = "github:acme/series@2"\n',
    )
    assert github.run("lock", cwd=api).returncode == 0
    locked_text = (api / "gripsack.lock").read_text()

    # Exact tag held behind a newer stable release; pre-releases and later
    # releases of an older series do not count as newer.
    github.publish(Release("acme/editor", "editor", "2.0.0"))
    github.publish(Release("acme/editor", "editor", "3.0.0-rc1", prerelease=True))
    github.publish(Release("acme/series", "series", "1.2.5"))
    github.publish(Release("acme/series", "series", "3.0.0-rc1", prerelease=True))

    # Nothing moves: exit 0, yet `Held` is reported for `editor` only.
    result = github.run("update", "--check", cwd=api)
    assert (result.returncode, result.stdout) == (0, ""), result.stderr
    assert result.stderr == "        Held editor v1.2.3 (newest v2.0.0; the file says @v1.2.3)\n"
    assert (api / "gripsack.lock").read_text() == locked_text

    doc = json.loads(github.run("update", "--check", "--json", cwd=api).stdout)
    assert doc["update"]["changed"] is False
    assert doc["update"]["held"] == [
        {"name": "editor", "version": "v1.2.3", "newest": "v2.0.0", "requirement": "v1.2.3"},
    ]

    # Numeric prefix can move within 1.2 AND is still held behind 2.0.0.
    github.publish(Release("acme/helper", "helper", "1.2.4"))
    github.publish(Release("acme/helper", "helper", "2.0.0"))
    github.publish(Release("acme/helper", "helper", "4.0.0-rc1", prerelease=True))

    result = github.run("update", "--check", cwd=api)
    assert (result.returncode, result.stdout) == (1, ""), result.stderr
    assert result.stderr == (
        "Would update helper v1.2.3 → v1.2.4\n"
        "        Held editor v1.2.3 (newest v2.0.0; the file says @v1.2.3)\n"
        "        Held helper v1.2.4 (newest v2.0.0; the file says @1.2)\n"
    )
    assert (api / "gripsack.lock").read_text() == locked_text

    json_res = github.run("update", "--check", "--json", cwd=api)
    assert json_res.returncode == 1 and json_res.stderr == ""
    doc = json.loads(json_res.stdout)
    assert doc["update"]["changed"] is True
    assert doc["update"]["held"] == [
        {"name": "editor", "version": "v1.2.3", "newest": "v2.0.0", "requirement": "v1.2.3"},
        {"name": "helper", "version": "v1.2.4", "newest": "v2.0.0", "requirement": "1.2"},
    ]

    # A failed lookup exits 2 with E0305 and never reads as "nothing newer".
    github.response_headers[API, "/repos/acme/editor/releases?per_page=100&page=1"] = (500, {})
    failed = github.run("update", "--check", cwd=api)
    assert failed.returncode == 2
    assert "error[E0305]" in failed.stderr
    assert (api / "gripsack.lock").read_text() == locked_text

