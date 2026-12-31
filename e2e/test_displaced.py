"""What gripsack keeps of a user's file, and the commands that show the state
directory (docs/spec/deploy.md, docs/spec/cli.md): a converge that cannot put
a displaced file back warns and keeps it with a record, `grip status` lists
the record with the path to copy it from, `grip generations` lists every
generation and whether a rollback reaches it, and `grip doctor` finds an
object that was changed, removes it with `--repair`, and changes nothing
without it.
"""
import hashlib
import json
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
            if os.path.islink(path):
                body = os.readlink(path)
            elif os.path.isfile(path) and stat.st_mode & 0o444:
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


# claim: DEP-62
def test_a_second_take_over_gives_back_the_first_file(sandbox):
    app = sandbox / ".config/app.toml"
    app.parent.mkdir(parents=True)
    app.write_text("mine\n")
    app.chmod(0o640)
    dots = Dots(sandbox, COPY)
    dots.write("home/.config/app.toml", "a = 1\n")
    assert apply("--take-over").returncode == 0
    app.write_text("edited\n")
    assert apply().returncode == 0, "an edit alone changes nothing"
    dots.write("home/.config/app.toml", "a = 2\n")
    refused = apply()
    assert refused.returncode == 2 and "error[E0501]" in refused.stderr, refused.stderr
    assert app.read_text() == "edited\n"

    taken = apply("--take-over")
    assert taken.returncode == 0, taken.stderr
    assert "W0510" not in taken.stderr and "W0512" not in taken.stderr
    copy = re.search(r"Took over ~/.config/app.toml; your version is kept at (\S+)", taken.stderr).group(1)
    assert open(copy).read() == "edited\n"
    assert app.read_text() == "a = 2\n"
    owner = grip("status", str(app)).stdout
    assert "it displaced what stood there, kept at " in owner
    assert f"copy it from {copy} (`--take-over` replaced it, generation 2)" in owner

    # No longer managed: the first file, with its mode.
    dots.manifest("[tools]\n")
    os.unlink(dots.root / "home/.config/app.toml")
    gone = apply()
    assert gone.returncode == 0, gone.stderr
    assert "W0510" not in gone.stderr and "W0512" not in gone.stderr
    assert app.read_text() == "mine\n"
    assert app.stat().st_mode & 0o777 == 0o640
    assert open(copy).read() == "edited\n"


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


# claim: DEP-46
def test_status_does_not_probe_an_old_generations_store(sandbox):
    dots = Dots(sandbox)
    dots.write("home/.bashrc", "one\n")
    assert apply().returncode == 0
    (old,) = (dots.state / "store").iterdir()
    dots.write("home/.bashrc", "two\n")
    assert apply().returncode == 0
    # A loop in the old generation's source still stops a rollback scan,
    # but it is not part of either question about the current generation.
    saved = old.rename(old.with_name("saved"))
    old.symlink_to(old.name)
    try:
        before = snapshot(dots.state)
        assert grip("generations").returncode == 2
        status = grip("status")
        assert status.returncode == 0, status.stderr
        assert "Home: `grip apply` would change nothing" in status.stdout
        owner = grip("status", "~/.bashrc")
        assert owner.returncode == 0, owner.stderr
        assert "~/.bashrc is a destination of generation 2: link" in owner.stdout
        assert snapshot(dots.state) == before
    finally:
        old.unlink()
        saved.rename(old)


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


def user_tree(path):
    path.mkdir()
    path.chmod(0o751)
    nested = path / "notes"
    nested.mkdir()
    nested.chmod(0o750)
    marker = nested / "mine"
    marker.write_bytes(b"\0user bytes\n")
    marker.chmod(0o640)
    (path / "relative").symlink_to("notes/mine")


def exact_path(text, path):
    # A diagnostic for PATH.suffix does not report PATH.
    assert re.search(re.escape(str(path)) + r"(?=$|[\s`',:;.)])", text), text


def test_unjournaled_siblings_stay_in_place_and_are_reported(sandbox):
    dots = Dots(sandbox)
    dots.write("home/entry", "active\n")
    siblings = [
        sandbox / (".gripsack." + hashlib.sha256(key).hexdigest()[:16])
        for key in (b"entry", b"gone\0entry")
    ]
    for sibling in siblings:
        user_tree(sibling)
    before = [(p.stat(), snapshot(p)) for p in siblings]
    result = apply()
    assert result.returncode == 0, result.stderr
    assert (sandbox / "entry").read_text() == "active\n"
    for command in ("status", "doctor"):
        result = grip(command)
        assert result.returncode == 0, result.stderr
        for path, (stat, contents) in zip(siblings, before, strict=True):
            exact_path(result.stdout + result.stderr, path)
            assert (path.stat().st_ino, path.stat().st_mode) == (stat.st_ino, stat.st_mode)
            assert snapshot(path) == contents


def directory_takeover_flow(sandbox, mount):
    """The archive is durable; the visible original is the owner's to edit."""
    dots = Dots(sandbox)
    dots.write("home/static", "generation one\n")
    assert apply().returncode == 0
    target = mount / "entry"
    user_tree(target)
    original = target.stat()
    dots.manifest(f'[tools]\n\n[files]\n"{target}" = {{ copy = "app.conf" }}\n')
    dots.write("app.conf", "deployed\n")
    assert apply().returncode == 2, "a directory takeover needs consent"
    assert dots.current() == 1 and target.stat().st_ino == original.st_ino

    result = apply("--take-over", str(target))
    assert result.returncode == 0, result.stderr
    assert dots.current() == 2 and target.read_text() == "deployed\n"
    assert not (dots.state / "pending").exists()
    [aside] = mount.glob("*gripsack-kept-*")
    assert not aside.name.startswith(".")
    assert (aside.stat().st_dev, aside.stat().st_ino, aside.stat().st_mode) == (
        original.st_dev, original.st_ino, original.st_mode
    )
    assert (aside / "notes").stat().st_mode & 0o7777 == 0o750
    assert (aside / "notes/mine").stat().st_mode & 0o7777 == 0o640
    assert (aside / "notes/mine").read_bytes() == b"\0user bytes\n"
    assert os.readlink(aside / "relative") == "notes/mine"
    [record] = [json.loads(p.read_text()) for p in (dots.state / "roots/displaced").iterdir()]
    archive = dots.state / "private" / record["object"] / target.name
    assert record["perm"] == 0o751
    assert dict(record["inside"]) == {"notes": 0o750, "notes/mine": 0o640}
    assert (archive / "notes/mine").read_bytes() == b"\0user bytes\n"
    assert os.readlink(archive / "relative") == "notes/mine"

    def reported():
        plain = grip("status")
        assert plain.returncode == 0, plain.stderr
        for path in (target, aside):
            exact_path(plain.stdout, path)
        assert "taken over" in plain.stdout, plain.stdout
        assert "unexpectedly" not in plain.stdout, plain.stdout
        assert str(archive) not in plain.stdout, plain.stdout

        for command in (("status", "--verbose"), ("doctor",)):
            result = grip(*command)
            assert result.returncode == 0, result.stderr
            report = result.stdout + result.stderr
            for path in (target, archive, aside):
                exact_path(report, path)
            assert "may differ" in report.lower(), report
            assert "inspect" in report.lower(), report

    reported()
    (aside / "notes/mine").write_text("changed at the retained path\n")
    (aside / "notes/mine").chmod(0o600)
    (aside / "relative").unlink()
    (aside / "relative").symlink_to("later-target")
    edited = snapshot(aside)
    dots.write("app.conf", "next\n")
    assert apply().returncode == 0 and target.read_text() == "next\n"
    assert grip("rollback", "2").returncode == 0 and target.read_text() == "deployed\n"
    result = grip("gc", "--keep", "1")
    assert result.returncode == 0, result.stderr
    assert snapshot(aside) == edited
    assert (aside.stat().st_ino, aside.stat().st_mode) == (original.st_ino, original.st_mode)
    assert list(mount.glob("*gripsack-kept-*")) == [aside], "no repeated capture"
    assert (archive / "notes/mine").read_bytes() == b"\0user bytes\n"
    reported()


def test_directory_takeover_keeps_visible_original(sandbox):
    directory_takeover_flow(sandbox, sandbox)


def test_directory_takeover_on_another_filesystem(sandbox, second_mount):
    assert second_mount.stat().st_dev != sandbox.stat().st_dev
    directory_takeover_flow(sandbox, second_mount)


def test_status_prints_one_line_per_taken_over_directory(sandbox):
    """#660: after taking over two directories, `status` prints one line per
    kept directory with 'taken over' (never 'unexpectedly') and hides the
    private archive path and caveat behind `--verbose`."""
    dots = Dots(sandbox)
    first = sandbox / "alpha"
    second = sandbox / "beta"
    user_tree(first)
    user_tree(second)
    dots.manifest(
        '[tools]\n\n[files]\n'
        '"~/alpha" = { copy = "alpha.conf" }\n'
        '"~/beta" = { copy = "beta.conf" }\n'
    )
    dots.write("alpha.conf", "a\n")
    dots.write("beta.conf", "b\n")
    result = apply("--take-over")
    assert result.returncode == 0, result.stderr

    status = grip("status")
    assert status.returncode == 0, status.stderr
    lines = status.stdout.splitlines()
    kept_index = lines.index("Kept by gripsack: 2 items of yours")
    kept_lines = lines[kept_index + 1:]
    assert len(kept_lines) == 2, status.stdout
    assert all("→" in line and "taken over" in line for line in kept_lines), kept_lines
    assert "~/alpha" in kept_lines[0] and "~/beta" in kept_lines[1], kept_lines
    assert "unexpectedly" not in status.stdout, status.stdout
    assert "Visible backup path" not in status.stdout, status.stdout
    assert "private/" not in status.stdout, status.stdout

    verbose = grip("status", "--verbose")
    assert verbose.returncode == 0, verbose.stderr
    assert verbose.stdout.count("private archive") == 2, verbose.stdout
    assert verbose.stdout.count("may differ") == 2, verbose.stdout
