"""What gripsack keeps of a user's file, and the commands that show the state
directory (docs/spec/deploy.md, docs/spec/cli.md): a converge that cannot put
a displaced file back warns and keeps it with a record, `grip status` lists
the record with the path to copy it from, `grip generations` lists every
generation and whether a rollback reaches it, and `grip doctor` finds an
object that was changed, removes it with `--repair`, and changes nothing
without it.
"""
import os
import re

from conftest import grip
from homes import Dots, apply

COPY = '[tools]\n\n[files]\n"~/.config/app.toml" = "copy"\n'


def snapshot(root):
    """Every path below `root` with its mode and, for a file, its bytes; the
    lock files, which a command may create to take a lock, aside."""
    seen = {}
    for directory, dirs, files in os.walk(root):
        if os.path.samefile(directory, root):
            dirs[:] = [name for name in dirs if name != "locks"]
        for name in dirs + files:
            path = os.path.join(directory, name)
            stat = os.lstat(path)
            body = None
            if os.path.isfile(path) and not os.path.islink(path) and stat.st_mode & 0o444:
                try:
                    with open(path, "rb") as file:
                        body = file.read()
                except PermissionError:
                    body = "unreadable"
            seen[path] = (stat.st_mode, stat.st_mtime_ns, body)
    return seen


def displaced_home(sandbox):
    """A copy taken over from the user, edited, then no longer managed: what
    it displaced cannot go back over the edit."""
    app = sandbox / ".config/app.toml"
    app.parent.mkdir(parents=True)
    app.write_text("mine\n")
    dots = Dots(sandbox, COPY)
    dots.write("home/.config/app.toml", "a = 1\n")
    dots.write("home/.bashrc", "one\n")
    result = apply("--take-over")
    assert result.returncode == 0, result.stderr
    app.write_text("edited\n")
    dots.manifest("[tools]\n")
    os.unlink(dots.root / "home/.config/app.toml")
    return dots, app


# claim: DEP-22
def test_warned_and_listed(sandbox):
    dots, app = displaced_home(sandbox)
    result = apply()
    assert result.returncode == 0, result.stderr
    assert "warning[W0512]" in result.stderr
    assert app.read_text() == "edited\n", "the edit is left where it is"
    copy = re.search(r"kept at `([^`]+)`", result.stderr).group(1)
    assert open(copy).read() == "mine\n"

    before = snapshot(dots.state)
    status = grip("status")
    assert status.returncode == 0, status.stderr
    assert status.stderr == ""
    lines = status.stdout.splitlines()
    assert lines[0].startswith("Generation 2 of `default`, made ")
    assert "Lock: it answers gripsack.toml" in lines
    assert "Home: `grip apply` would change nothing" in lines
    assert "Kept by gripsack: 1 file of yours" in lines
    assert f"  ~/.config/app.toml: copy it from {copy} (it could not be put back, generation 2)" in lines

    # The path, as the user names it.
    owner = grip("status", str(app))
    assert owner.returncode == 0, owner.stderr
    assert owner.stdout.splitlines() == [
        "~/.config/app.toml is not a destination of generation 2",
        f"  gripsack kept what stood there: copy it from {copy} (it could not be put back, generation 2)",
    ]
    owner = grip("status", "../.bashrc", cwd=dots.root)
    assert owner.stdout.splitlines() == [
        "~/.bashrc is a destination of generation 2: link",
        "  supplied by the layer `default`",
    ]
    assert snapshot(dots.state) == before, "status wrote"


def test_generations_say_which_a_rollback_reaches(sandbox):
    dots, _ = displaced_home(sandbox)
    assert apply().returncode == 0
    before = snapshot(dots.state)
    result = grip("generations")
    assert result.returncode == 0, result.stderr
    lines = result.stdout.splitlines()
    assert [line.split()[0] for line in lines] == ["2", "1"]
    assert lines[0].endswith("default  (current)")
    assert re.match(r"^\s+1  \d{4}-\d\d-\d\d \d\d:\d\d UTC  default$", lines[1]), lines[1]
    assert snapshot(dots.state) == before, "generations wrote"

    # Generation 1's copy goes from the store: it cannot be reached, and a
    # rollback to it is refused for that reason.
    private = dots.state / "private"
    for digest in os.listdir(private):
        object_dir = private / digest
        if (object_dir / "app.toml").exists() and (object_dir / "app.toml").read_text() == "a = 1\n":
            os.chmod(object_dir, 0o700)
            os.unlink(object_dir / "app.toml")
            os.rmdir(object_dir)
            short = digest[:12]
    lines = grip("generations").stdout.splitlines()
    assert lines[1].endswith(f"(cannot be rolled back to: the store lacks {short})"), lines
    refused = grip("rollback", "1")
    assert refused.returncode == 2 and "E0508" in refused.stderr


def test_doctor_finds_a_changed_object_and_repair_removes_it(sandbox):
    dots = Dots(sandbox)
    dots.write("home/.bashrc", "one\n")
    assert apply().returncode == 0
    dots.write("home/.bashrc", "two\n")
    assert apply().returncode == 0

    before = snapshot(dots.state)
    clean = grip("doctor", "--store")
    assert clean.returncode == 0, clean.stderr
    assert clean.stdout == ""
    assert re.match(r"Checked .*: 2 generations, 0 records, \d+ objects hashed\n$", clean.stderr), clean.stderr
    assert snapshot(dots.state) == before, "doctor wrote"

    # Generation 1's `.bashrc` is changed in the store.
    store = dots.state / "store"
    changed = next(
        digest for digest in os.listdir(store)
        if (store / digest / ".bashrc").exists() and (store / digest / ".bashrc").read_text() == "one\n"
    )
    os.chmod(store / changed, 0o755)
    os.chmod(store / changed / ".bashrc", 0o644)
    (store / changed / ".bashrc").write_text("tampered\n")
    os.chmod(store / changed / ".bashrc", 0o444)
    os.chmod(store / changed, 0o555)
    assert grip("doctor").returncode == 0, "only --store hashes"
    found = grip("doctor", "--store")
    assert found.returncode == 2
    assert f"error[E0601]: the object `store/{changed}` does not match its digest" in found.stderr
    # A directory others may write is found too.
    os.chmod(dots.state / "generations", 0o777)
    modes = grip("doctor")
    assert modes.returncode == 2 and "error[E0509]" in modes.stderr and "chmod go-w" in modes.stderr
    os.chmod(dots.state / "generations", 0o711)

    repaired = grip("doctor", "--repair")
    assert repaired.returncode == 0, repaired.stderr
    assert f"Removed store/{changed} (corrupt)" in repaired.stderr
    assert not (store / changed).exists()
    after = grip("doctor", "--store")
    assert after.returncode == 2 and "error[E0508]: generation 1 names the object" in after.stderr
    assert (sandbox / ".bashrc").read_text() == "two\n", "the current generation is untouched"
