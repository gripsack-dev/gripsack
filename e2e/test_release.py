"""`grip release` and the modes of `grip adopt` with the real binary
(docs/spec/authoring.md, docs/spec/deploy.md, #949).
"""
import os

import pytest

from conftest import grip
from homes import Dots, apply, plan_check, replace

MANIFEST = """[tools]

[files]
"~/.copy" = "copy"
"~/.seed" = "seed"
"~/.bashrc" = { block = "files/rc" }
"~/.app.toml" = { patch = "files/app.toml" }
"~/tree" = { link = "files/tree" }
"~/share" = { symlink = "/usr/share" }
"""


def ok(result):
    assert result.returncode == 0, result.stdout + result.stderr
    return result


@pytest.fixture
def dots(sandbox):
    dots = Dots(sandbox, MANIFEST)
    dots.write("home/.link", "linked\n")
    dots.write("home/.run", "#!/bin/sh\necho ran\n", 0o755)
    dots.write("home/.copy", "copied\n")
    dots.write("home/.seed", "seeded\n")
    dots.write("files/rc", "alias a=b\n")
    dots.write("files/app.toml", "size = 4\n")
    dots.write("files/tree/one", "1\n")
    dots.write("files/tree/sub/two", "2\n")
    (sandbox / ".bashrc").write_text("mine\n")
    (sandbox / ".app.toml").write_text("size = 1\ntheme = \"dark\"\n")
    (sandbox / ".copy").write_text("first\n")
    ok(apply("--take-over"))
    return dots


def shown(path):
    """What a path shows, through Gripsack's link or without it."""
    if os.path.realpath(path) == os.path.realpath("/usr/share"):
        return "/usr/share"
    if path.is_dir():
        return {name: shown(path / name) for name in sorted(os.listdir(path))}
    return path.read_bytes(), os.stat(path).st_mode & 0o111 != 0


# claim: DEP-73
# claim: EDIT-5
@pytest.mark.parametrize(
    "path", [".link", ".run", ".copy", ".seed", ".app.toml", "tree", "share", ".bashrc"]
)
@pytest.mark.parametrize("word", ["release", "detach"])
def test_a_released_path_is_as_it_was_and_nobody_elses(sandbox, dots, path, word):
    target = sandbox / path
    before = shown(target)
    result = ok(grip(word, str(target)))
    assert f"Released ~/{path}" in result.stderr
    if path == ".bashrc":
        assert target.read_text() == "mine\nalias a=b\n"
    else:
        assert shown(target) == before
    for found in [target, *target.rglob("*")] if path == "tree" else [target]:
        assert not (found.is_symlink() and "gripsack" in os.readlink(found))
    assert f"~/{path}" not in (dots.root / "gripsack.toml").read_text()

    after = shown(target)
    ok(plan_check())
    generations = dots.generations()
    ok(apply())
    assert dots.generations() == generations
    assert shown(target) == after
    status = grip("status", str(target))
    assert f"~/{path} is not a destination of generation 2" in status.stdout, status.stderr
    # Another time there is nothing to release.
    again = grip("release", str(target))
    assert again.returncode == 2 and "error[E0709]" in again.stderr


# claim: DEP-73
def test_what_stood_there_first_is_kept(sandbox, dots):
    result = ok(grip("release", "~/.copy"))
    assert "warning[W0512]" in result.stderr
    kept = [p for p in (dots.state / "private").rglob(".copy") if p.read_text() == "first\n"]
    assert kept and str(kept[0]) in grip("status").stdout


# claim: EDIT-5
def test_a_release_says_nothing_of_other_paths_and_loses_no_source(sandbox, dots):
    (sandbox / ".seed").write_text("the program's\n")
    refused = grip("release", "~/.seed")
    assert refused.returncode == 2 and "error[E0709]" in refused.stderr
    assert "grip adopt ~/.seed" in refused.stderr
    assert (dots.root / "home/.seed").read_text() == "seeded\n"
    assert dots.generations() == [1]
    # As the help says.
    ok(grip("adopt", "~/.seed"))
    (sandbox / ".app.toml").write_text("size = 9\n")
    result = ok(grip("release", "~/.seed"))
    assert "app.toml" not in result.stderr
    assert (sandbox / ".seed").read_text() == "the program's\n"
    assert not (dots.root / "home/.seed").exists()


def settles_without_a_write(dots, target):
    """The next apply records what is there and writes nothing in the home."""
    before = (target.read_bytes(), os.lstat(target).st_ino)
    ok(apply())
    assert (target.read_bytes(), os.lstat(target).st_ino) == before
    ok(plan_check())


# claim: ADOPT-6
def test_an_edited_block_goes_back_into_its_source(sandbox, dots):
    bashrc = sandbox / ".bashrc"
    replace(bashrc, bashrc.read_text().replace("a=b", "a=c") + "after\n")
    drifted = apply()
    assert "~/.bashrc" in drifted.stderr
    ok(grip("adopt", "~/.bashrc"))
    assert (dots.root / "files/rc").read_text() == "alias a=c\n"
    settles_without_a_write(dots, bashrc)
    assert bashrc.read_text().startswith("mine\n") and bashrc.read_text().endswith("after\n")


# claim: ADOPT-6
def test_edited_keys_go_back_into_their_file(sandbox, dots):
    app = sandbox / ".app.toml"
    app.write_text("size = 7\ntheme = \"light\"\n")
    ok(grip("adopt", "~/.app.toml"))
    assert (dots.root / "files/app.toml").read_text() == "size = 7\n"
    settles_without_a_write(dots, app)
    # Another key joins them.
    ok(grip("adopt", "--patch", "theme", "~/.app.toml"))
    assert (dots.root / "files/app.toml").read_text() == "size = 7\ntheme = \"light\"\n"
    settles_without_a_write(dots, app)


# claim: ADOPT-6
def test_a_file_is_adopted_in_the_mode_asked_for(sandbox, dots):
    settings, cache = sandbox / ".settings.json", sandbox / ".cache.db"
    settings.write_text('{"editor": {"size": 14, "font": "x"}, "last": 3}\n')
    cache.write_text("state\n")
    ok(grip("adopt", "--patch", "editor.size", "~/.settings.json"))
    ok(grip("adopt", "--seed", "~/.cache.db"))
    text = (dots.root / "gripsack.toml").read_text()
    assert '{ patch = "files/.settings.json" }' in text and '"~/.cache.db" = "seed"' in text
    settles_without_a_write(dots, settings)
    settles_without_a_write(dots, cache)
    settings.write_text('{"editor": {"size": 14, "font": "y"}, "last": 4}\n')
    cache.write_text("other state\n")
    ok(plan_check())

    for flags, path, says in [
        (["--block"], "~/.cache.db", "managed as `seed`"),
        (["--patch", "nope"], "~/.settings.json", "has no key `nope`"),
        (["--patch", "a b"], "~/.settings.json", "is not a key"),
        (["--patch", "a"], "~/tree", "is not one file"),
    ]:
        refused = grip("adopt", *flags, path)
        assert refused.returncode == 2, refused.stderr
        assert "error[E0707]" in refused.stderr and says in refused.stderr, refused.stderr
    assert (dots.root / "gripsack.toml").read_text() == text
