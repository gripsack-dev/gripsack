"""`git:` and `path:` tools with the real binary (docs/spec/env.md, lock.md).

A `git:` tool comes from a bare repository on this machine: the file names it
by an `https://` URL, and git's own `insteadOf`, in the sandbox's `~/.gitconfig`,
points that URL at the repository. A `path:` tool is a directory of the
workspace.
"""
import os
import shutil
import subprocess
import tomllib

from envs import run, tree_digest

URL = "https://git.example/acme/hello.git"
HELLO = b'#!/bin/sh\necho "hello from git" "$@"\n'
README = b"hello\n"


def git(*args: str, cwd) -> str:
    environment = {"PATH": os.environ["PATH"], "HOME": str(cwd), "GIT_CONFIG_NOSYSTEM": "1"}
    identity = ["-c", "user.name=e2e", "-c", "user.email=e2e@example.invalid", "-c", "init.defaultBranch=main"]
    result = subprocess.run(["git", *identity, *args], cwd=cwd, env=environment,
                            capture_output=True, text=True, check=True)
    return result.stdout.strip()


def repository(sandbox) -> str:
    """A bare repository with one commit, reached as `URL`; its commit."""
    work = sandbox / "work"
    (work / "bin").mkdir(parents=True)
    (work / "bin/hello").write_bytes(HELLO)
    (work / "bin/hello").chmod(0o755)
    (work / "README").write_bytes(README)
    git("init", "--quiet", cwd=work)
    git("add", ".", cwd=work)
    git("commit", "--quiet", "-m", "one", cwd=work)
    commit = git("rev-parse", "HEAD", cwd=work)
    bare = sandbox / "hello.git"
    git("clone", "--quiet", "--bare", str(work), str(bare), cwd=sandbox)
    # A commit is fetched by its name, as a forge allows.
    git("config", "uploadpack.allowAnySHA1InWant", "true", cwd=bare)
    (sandbox / ".gitconfig").write_text(f'[url "file://{bare}"]\n\tinsteadOf = {URL}\n')
    return commit


def project(sandbox, text: str, name: str = "api"):
    directory = sandbox / name
    directory.mkdir()
    (directory / "gripsack.toml").write_text(text)
    return directory


def objects(state) -> list[str]:
    store = state / "store"
    return sorted(os.listdir(store)) if store.is_dir() else []


# claim: ENV-11
def test_a_git_tool_runs_from_the_locked_tree(sandbox):
    commit = repository(sandbox)
    api = project(sandbox, f'[tools]\nhello = {{ git = "{URL}", bin = ["hello"] }}\n')
    state = sandbox / ".local/share/gripsack"

    # The launch completes the lock (the remote's HEAD), fetches and runs.
    result = run("run", "--", "hello", "a", cwd=api)
    assert (result.returncode, result.stdout) == (0, "hello from git a\n"), result.stderr
    tool = tomllib.loads((api / "gripsack.lock").read_text())["tool"][0]
    assert tool["rev"] == commit
    # The tree is the checkout without git's own directory, by the digest a
    # second implementation computes.
    tree = tree_digest({"bin/hello": (HELLO, True), "README": (README, False)})
    assert tool["linux-x86_64"]["tree"] == tree
    assert objects(state) == [tree]
    assert sorted(os.listdir(state / "store" / tree)) == ["README", "bin"]
    assert os.listdir(state / "staging") == []

    # A second machine has the lock and nothing else: the same object.
    lock = (api / "gripsack.lock").read_text()
    second = sandbox / "second-state"
    machine = {"GRIPSACK_HOME": str(second)}
    result = run("--locked", "sync", cwd=api, env=machine)
    assert result.returncode == 0, result.stderr
    assert objects(second) == [tree]
    assert (api / "gripsack.lock").read_text() == lock

    # With the object in the store the repository is not asked again.
    shutil.rmtree(sandbox / "hello.git")
    for environment in ({}, machine):
        result = run("--locked", "run", "--", "hello", cwd=api, env=environment)
        assert (result.returncode, result.stdout) == (0, "hello from git\n"), result.stderr

    # A machine without the object and without the repository says which
    # tool did not arrive, and prepares nothing.
    third = sandbox / "third-state"
    result = run("--locked", "sync", cwd=api, env={"GRIPSACK_HOME": str(third)})
    assert result.returncode == 2
    assert result.stderr.startswith(f"error[E0305]: `hello` was not fetched from `{URL}`: git fetch failed"), result.stderr
    assert objects(third) == [] and os.listdir(third / "staging") == [] and os.listdir(third / "envs") == []


# claim: ENV-12
def test_a_path_tool_runs_from_the_workspace(sandbox):
    manifest = '[tools]\nscripts = { path = "tools/scripts", bin = [{ hi = "greet" }] }\n'
    state = sandbox / ".local/share/gripsack"

    def workspace(name: str, word: str):
        directory = project(sandbox, manifest, name)
        (directory / "tools/scripts").mkdir(parents=True)
        script = directory / "tools/scripts/greet"
        script.write_text(f'#!/bin/sh\necho "{word}" "$@"\n')
        script.chmod(0o755)
        return directory

    api = workspace("api", "hi from api")
    result = run("run", "--", "hi", "there", cwd=api)
    assert (result.returncode, result.stdout) == (0, "hi from api there\n"), result.stderr
    # Only what `bin` names is a command, and nothing is copied.
    lock = tomllib.loads((api / "gripsack.lock").read_text())["tool"][0]
    assert lock["linux-x86_64"]["bin"] == {"hi": "greet"}
    assert objects(state) == []
    (environment,) = os.listdir(state / "envs")
    assert os.readlink(state / "envs" / environment / "bin/hi") == str(api / "tools/scripts/greet")
    assert run("run", "--", "greet", cwd=api).returncode == 2

    # The tree is the workspace's as it is now.
    (api / "tools/scripts/greet").write_text('#!/bin/sh\necho "edited"\n')
    assert run("run", "--", "hi", cwd=api).stdout == "edited\n"

    # The same file in another workspace runs that workspace's script.
    web = workspace("web", "hi from web")
    assert run("run", "--", "hi", cwd=web).stdout == "hi from web\n"
    assert run("run", "--", "hi", cwd=api).stdout == "edited\n"
    assert len(os.listdir(state / "envs")) == 2
