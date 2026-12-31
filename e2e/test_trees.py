"""`git:`, `path:` and `editable:` tools with the real binary (docs/spec/env.md, lock.md).

A `git:` tool comes from a bare repository on this machine: the file names it
by an `https://` URL, and git's own `insteadOf`, in the sandbox's `~/.gitconfig`,
points that URL at the repository. An `editable:` tool is a directory of the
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
    tool = tomllib.loads((api / "gripsack.lock").read_text())["pin"][0]
    assert tool["linux-x86_64"]["rev"] == commit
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
def test_an_editable_tool_runs_from_the_workspace(sandbox):
    manifest = '[tools]\nscripts = { editable = "tools/scripts", bin = [{ hi = "greet" }] }\n'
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
    lock = tomllib.loads((api / "gripsack.lock").read_text())["pin"][0]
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


# claim: LOCK-31
def test_a_path_tool_runs_from_the_store(sandbox):
    """What the directory held when it was locked runs; an edit is a change
    of the file, which `--locked` refuses and the next command locks."""
    api = project(sandbox, '[tools]\nscripts = { path = "scripts", bin = ["greet"] }\n', "api")
    script = api / "scripts/greet"
    script.parent.mkdir()
    script.write_text("#!/bin/sh\necho one\n")
    script.chmod(0o755)
    state = sandbox / ".local/share/gripsack"
    assert run("run", "--", "greet", cwd=api).stdout == "one\n"
    (first,) = objects(state)
    assert tomllib.loads((api / "gripsack.lock").read_text())["pin"][0]["linux-x86_64"]["tree"] == first
    assert run("lock", "--check", cwd=api).returncode == 0

    script.write_text("#!/bin/sh\necho two\n")
    assert run("lock", "--check", cwd=api).returncode == 1
    refused = run("run", "--locked", "--", "greet", cwd=api)
    assert refused.returncode == 2 and "E0220" in refused.stderr, refused.stderr
    assert run("run", "--", "greet", cwd=api).stdout == "two\n"
    assert len(objects(state)) == 2

    # A link out of the directory cannot be taken; the live kind can use it.
    (api / "scripts/out").symlink_to("/etc/hostname")
    refused = run("lock", cwd=api)
    assert refused.returncode == 2 and "E0303" in refused.stderr and "editable:scripts" in refused.stderr, refused.stderr


# claim: DEP-61
def test_a_path_tool_is_rolled_back_and_an_editable_one_is_not(sandbox):
    import json
    from conftest import grip
    from homes import Dots

    dots = Dots(sandbox, '[tools]\ntaken = { path = "taken", bin = ["taken"] }\n'
                         'live = { editable = "live", bin = ["live"] }\n')

    def says(command: str) -> str:
        return subprocess.run([sandbox / ".local/bin" / command], capture_output=True, text=True, check=True).stdout

    def edit(word: str) -> None:
        for tool in ("taken", "live"):
            dots.write(f"{tool}/bin/{tool}", f"#!/bin/sh\necho {word}\n", 0o755)

    edit("one")
    assert grip("apply", cwd=dots.root).returncode == 0
    edit("two")
    # Before the apply only the live one has moved.
    assert (says("taken"), says("live")) == ("one\n", "two\n")
    assert grip("lock", cwd=dots.root).returncode == 0
    plan = grip("plan", cwd=dots.root)
    assert "live    live (live;" in plan.stderr + plan.stdout, plan.stderr + plan.stdout
    assert grip("apply", cwd=dots.root).returncode == 0
    planned = json.loads(grip("plan", "--json", cwd=dots.root).stdout)["plan"]["destinations"]
    assert {at["tool"]: at.get("purity") for at in planned} == {"taken": None, "live": "live_editable"}
    assert says("taken") == "two\n"
    status = grip("status", cwd=dots.root)
    assert "Live: `live` (live)" in status.stdout, status.stdout
    pins = json.loads(grip("status", "--json", cwd=dots.root).stdout)["status"]["pins"]
    assert {pin["name"]: pin["purity"] for pin in pins} == {"taken": "hermetic", "live": "live_editable"}

    # Back to the first bytes, exactly, with the directory gone too.
    import shutil
    shutil.rmtree(dots.root / "taken")
    assert grip("rollback", cwd=dots.root).returncode == 0
    assert (says("taken"), says("live")) == ("one\n", "two\n")


# claim: DEP-64
# claim: CLI-14
def test_whole_directory_link(sandbox):
    import json
    from conftest import grip
    from homes import Dots

    whole_toml = (
        '[tools]\n\n'
        '[files]\n'
        '"~/.config/app/plugin" = { link = "plugins/sample/", whole = true, exclude = ["*.tmp"] }\n'
    )
    dots = Dots(sandbox, whole_toml)
    dots.write(
        "plugins/sample/run.sh",
        '#!/bin/sh\n'
        'here=$(dirname "$(readlink -f "$0")")\n'
        'printf "%s|%s\\n" "$(cat "$here/data.json")" "$(cat "$here/cur.json")"\n',
        0o755,
    )
    dots.write("plugins/sample/data.json", "v1")
    dots.write("plugins/sample/ignore.tmp", "excluded")
    (dots.root / "plugins/sample/empty").mkdir()
    os.symlink("data.json", dots.root / "plugins/sample/cur.json")

    # 1. `plan --json` emits mode="link", kind="tree", source="plugins/sample", tool=None.
    planned = grip("plan", "--json", cwd=dots.root)
    assert planned.returncode == 0, planned.stderr
    plan_obj = json.loads(planned.stdout)["plan"]
    assert plan_obj["format"] == 1
    assert plan_obj["destinations"] == [
        {
            "destination": "~/.config/app/plugin",
            "action": "install",
            "mode": "link",
            "kind": "tree",
            "source": "plugins/sample",
            "tool": None,
            "takes_over": False,
            "unprobed": False,
        }
    ]

    # 2. Apply installs one stable link and serves sibling + internal link + empty dir.
    applied = grip("apply", cwd=dots.root)
    assert applied.returncode == 0, applied.stderr
    dest = dots.home / ".config/app/plugin"
    assert dest.is_symlink()
    assert os.readlink(dest) == str(dots.state / "current/home/.config/app/plugin")
    inode_v1 = dest.lstat().st_ino
    assert (dest / "empty").is_dir()
    assert not (dest / "ignore.tmp").exists()
    assert os.readlink(dest / "cur.json") == "data.json"
    out = subprocess.run([str(dest / "run.sh")], capture_output=True, text=True, check=True)
    assert out.stdout == "v1|v1\n"

    # `status PATH` reports root as owned (link), not its children.
    st_root = grip("status", str(dest), cwd=dots.root)
    assert st_root.returncode == 0, st_root.stderr
    assert "link" in st_root.stdout
    st_child = grip("status", str(dest / "run.sh"), cwd=dots.root)
    assert st_child.returncode == 0, st_child.stderr
    assert "is not a destination of generation 1" in st_child.stdout

    # Repeated `plan --check` exits 0 and writes nothing.
    check1 = grip("plan", "--check", cwd=dots.root)
    assert check1.returncode == 0, check1.stderr

    # 3. Update sibling data: gen 2 switches tree without replacing the public link inode (T4).
    dots.write("plugins/sample/data.json", "v2")
    applied2 = grip("apply", cwd=dots.root)
    assert applied2.returncode == 0, applied2.stderr
    assert dots.current() == 2
    assert dest.lstat().st_ino == inode_v1
    out2 = subprocess.run([str(dest / "run.sh")], capture_output=True, text=True, check=True)
    assert out2.stdout == "v2|v2\n"

    # 4. Delete checkout completely and roll back to gen 1 offline.
    shutil.rmtree(dots.root / "plugins/sample")
    rb1 = grip("rollback", "1", cwd=dots.root)
    assert rb1.returncode == 0, rb1.stderr
    assert dots.current() == 1
    assert dest.lstat().st_ino == inode_v1
    out_rb = subprocess.run([str(dest / "run.sh")], capture_output=True, text=True, check=True)
    assert out_rb.stdout == "v1|v1\n"

    # 5. Manual retarget drift is flagged by `plan --check` and refused by `apply` (E0501).
    dots.write("plugins/sample/run.sh", "#!/bin/sh\necho v3\n", 0o755)
    dest.unlink()
    os.symlink("/tmp/other", dest)
    assert grip("plan", "--check", cwd=dots.root).returncode == 1
    drift_apply = grip("apply", cwd=dots.root)
    assert drift_apply.returncode == 2
    assert "[E0501]" in drift_apply.stderr
    dest.unlink()
    os.symlink(str(dots.state / "current/home/.config/app/plugin"), dest)

    # 6. One link becomes a destination inside it and back, in one `apply` or `rollback` (#946).
    dots.write("leaf.txt", "leaf\n")
    nested_toml = '[tools]\n\n[files]\n"~/.config/app/plugin/child" = { copy = "leaf.txt" }\n'
    dots.manifest(nested_toml)
    nested = grip("apply", cwd=dots.root)
    assert nested.returncode == 0, nested.stderr
    assert dots.current() == 3
    assert not dest.is_symlink() and [p.name for p in dest.iterdir()] == ["child"]
    whole_again = grip("rollback", "1", cwd=dots.root)
    assert whole_again.returncode == 0, whole_again.stderr
    assert dest.is_symlink() and (dest / "data.json").read_text() == "v1"
    assert grip("rollback", "3", cwd=dots.root).returncode == 0
    assert (dest / "child").read_text() == "leaf\n"

    # An edit stays where the link has to be only until the directory is taken over.
    (dest / "child").write_text("edited\n")
    dots.manifest(whole_toml)
    for command in (("plan",), ("apply",), ("rollback", "1")):
        refused = grip(*command, cwd=dots.root)
        assert refused.returncode == 2 and "[E0518]" in refused.stderr, refused.stderr
    assert dots.current() == 3 and (dest / "child").read_text() == "edited\n"
    (dest / "child").write_text("leaf\n")

    # A directory Gripsack made goes with the last file in it; the user's stays (#540).
    (dots.home / ".config/app/mine").mkdir()
    dots.manifest("[tools]\n")
    assert grip("apply", cwd=dots.root).returncode == 0
    assert not dest.exists() and (dots.home / ".config/app/mine").is_dir()
    assert grip("rollback", "1", cwd=dots.root).returncode == 0
    assert dest.is_symlink()

    # 7. Explicit `--take-over` of a real directory preserves visible original & archive through `gc`.
    dots.manifest(
        '[tools]\n\n'
        '[files]\n'
        '"~/.config/taken" = { link = "plugins/sample/", whole = true }\n'
    )
    taken_dir = dots.home / ".config/taken"
    taken_dir.mkdir(parents=True)
    (taken_dir / "precious.txt").write_text("keep-me\n")
    no_consent = grip("apply", cwd=dots.root)
    assert no_consent.returncode == 2 and "[E0506]" in no_consent.stderr
    consent = grip("apply", "--take-over", str(taken_dir), cwd=dots.root)
    assert consent.returncode == 0, consent.stderr
    assert taken_dir.is_symlink()
    asides = [
        p for p in (dots.home / ".config").iterdir()
        if p.name != "taken" and p.is_dir() and (p / "precious.txt").is_file()
    ]
    assert len(asides) == 1
    assert (asides[0] / "precious.txt").read_text() == "keep-me\n"
    displaced_records = list((dots.state / "roots/displaced").iterdir())
    assert len(displaced_records) >= 1

    # Run `gc --keep 1` and `doctor --store`: visible aside, displaced record, and whole store tree survive.
    assert grip("gc", "--keep", "1", cwd=dots.root).returncode == 0
    assert (asides[0] / "precious.txt").read_text() == "keep-me\n"
    assert list((dots.state / "roots/displaced").iterdir()) == displaced_records
    doc = grip("doctor", "--store", cwd=dots.root)
    assert doc.returncode == 0, doc.stderr

    # Final `plan --check` exits 0 and writes nothing.
    assert grip("plan", "--check", cwd=dots.root).returncode == 0
