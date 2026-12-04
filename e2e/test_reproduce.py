"""The lock alone reproduces the trees (docs/spec/lock.md, `LOCK-9`)."""
import shutil

import pytest
from envs import tree_digest
from github import Github, Release


@pytest.fixture
def github(tmp_path):
    github = Github(tmp_path / "github")
    yield github
    github.stop()


def store_of(home):
    return home / ".local/share/gripsack/store"


def digest_of(tree) -> str:
    """The tree digest of a store object, computed here from its files."""
    files = {
        str(path.relative_to(tree)): (path.read_bytes(), bool(path.stat().st_mode & 0o100))
        for path in tree.rglob("*") if path.is_file()
    }
    return tree_digest(files)


# claim: LOCK-9
def test_second_machine(sandbox, github):
    hello = github.publish(Release("acme/hello", "hello", "1.2.0"))
    extra = github.publish(Release("acme/extra", "extra", "9.0.0"))
    # One tool by its release, one by the URL of a download.
    manifest = f'[tools]\nhello = "github:acme/hello"\nextra = "url:{extra.download()}"\n'

    # The first machine locks and prepares.
    first = sandbox / "first"
    api = first / "api"
    api.mkdir(parents=True)
    (api / "gripsack.toml").write_text(manifest)
    machine = {"HOME": str(first), "GRIPSACK_HOME": str(first / ".local/share/gripsack")}
    assert github.run("sync", cwd=api, env=machine).returncode == 0
    trees = sorted([hello.tree, extra.tree])
    assert sorted(entry.name for entry in store_of(first).iterdir()) == trees

    # Upstream moves on; the lock does not.
    github.publish(Release("acme/hello", "hello", "1.3.0"))

    # The second machine has the two files and nothing else: an empty state
    # directory, and `--locked`, so only the lock can say what to fetch.
    second = sandbox / "second"
    clone = second / "api"
    clone.mkdir(parents=True)
    for name in ("gripsack.toml", "gripsack.lock"):
        shutil.copy(api / name, clone / name)
    machine = {"HOME": str(second), "GRIPSACK_HOME": str(second / ".local/share/gripsack")}
    asked = len(github.requests)
    result = github.run("--locked", "sync", cwd=clone, env=machine)
    assert (result.returncode, result.stderr) == (0, "")
    # No release was listed: the downloads the lock names, and nothing else.
    assert sorted(path for _, path, _, _ in github.requests[asked:]) == sorted(
        release.download().removeprefix("https://github.com") for release in (hello, extra))

    # The same tree digests, as names and as what the files hash to.
    assert sorted(entry.name for entry in store_of(second).iterdir()) == trees
    for home in (first, second):
        for tree in store_of(home).iterdir():
            assert digest_of(tree) == tree.name
    assert (clone / "gripsack.lock").read_bytes() == (api / "gripsack.lock").read_bytes()
    result = github.run("--locked", "run", "--", "hello", cwd=clone, env=machine)
    assert (result.returncode, result.stdout) == (0, "hello 1.2.0\n")
