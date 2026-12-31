"""`seed`, `absent` and private copies with the real binary (docs/spec/deploy.md,
"Seeds, absence and private copies"): a seeded file is its program's from the
first write on, a path is kept empty and given back exactly, and a private copy
is closed on a machine that never had it.
"""
import json
import os

from conftest import grip
from homes import Dots, apply, plan_check


def mode(path) -> int:
    return os.stat(path).st_mode & 0o7777


def decided(destination: str) -> dict:
    result = grip("plan", "--json")
    assert result.returncode == 0, result.stderr
    found = json.loads(result.stdout)["plan"]["destinations"]
    return next(item for item in found if item["destination"] == destination)


def settled() -> None:
    result = plan_check()
    assert result.returncode == 0, result.stdout + result.stderr


# claim: DEP-66
def test_a_seed_is_left_to_its_program(sandbox):
    dots = Dots(sandbox, '[files]\n"~/.app/state.json" = "seed"\n"~/.app/theirs" = { seed = "theirs" }\n')
    dots.write("home/.app/state.json", "{}\n")
    dots.write("theirs", "seed\n")
    state, theirs = sandbox / ".app/state.json", sandbox / ".app/theirs"
    theirs.parent.mkdir()
    theirs.write_text("seed\n")
    assert decided("~/.app/state.json")["mode"] == "seed"
    assert apply().returncode == 0
    assert state.read_text() == "{}\n"
    assert mode(state) == 0o644
    settled()

    # Its program writes it, by another file as most do.
    fresh = sandbox / ".app/state.json.new"
    fresh.write_text('{"window": 3}\n')
    fresh.chmod(0o600)
    os.replace(fresh, state)
    settled()
    assert "drift" not in grip("status").stdout
    # A new seed in the workspace changes no file that is there.
    dots.write("home/.app/state.json", '{"window": 0}\n')
    assert apply().returncode == 0
    assert state.read_text() == '{"window": 3}\n'
    settled()

    # Deleted, it is written once more; untouched, it goes with its entry.
    state.unlink()
    assert plan_check().returncode != 0
    assert apply().returncode == 0
    assert state.read_text() == '{"window": 0}\n'
    dots.manifest("[tools]\n")
    os.unlink(dots.root / "home/.app/state.json")
    assert apply().returncode == 0
    assert not state.exists()
    # The one that was there before is not Gripsack's, equal as it is.
    assert theirs.read_text() == "seed\n"


# claim: DEP-67
def test_a_path_is_kept_absent_and_given_back(sandbox):
    old = sandbox / ".old.conf"
    old.write_text("mine\n")
    old.chmod(0o640)
    dots = Dots(sandbox)
    assert apply().returncode == 0
    dots.manifest('[files]\n"~/.old.conf" = { absent = true }\n')
    refused = apply()
    assert refused.returncode == 2
    assert "error[E0501]" in refused.stderr
    assert old.read_text() == "mine\n"

    assert apply("--take-over").returncode == 0
    assert not old.exists()
    settled()
    assert decided("~/.old.conf") | {"mode": "absent", "kind": "absent", "source": None} \
        == decided("~/.old.conf")
    # It comes back: that is drift, and not removed without a word.
    old.write_text("again\n")
    assert plan_check().returncode != 0
    assert "remove ~/.old.conf" not in grip("plan").stdout
    old.unlink()

    assert grip("rollback").returncode == 0
    assert old.read_text() == "mine\n"
    assert mode(old) == 0o640
    assert grip("rollback", "2").returncode == 0
    assert not old.exists()
    dots.manifest("[tools]\n")
    assert apply().returncode == 0
    assert old.read_text() == "mine\n"
    assert mode(old) == 0o640


# claim: DEP-68
def test_a_private_copy_on_a_fresh_machine(sandbox):
    dots = Dots(sandbox, '[files]\n"~/.netrc" = { copy = "netrc", private = true }\n'
                         '"~/.run" = { seed = "run", private = true }\n')
    dots.write("netrc", "machine example login me\n")
    dots.write("run", "#!/bin/sh\n", 0o755)
    netrc, script = sandbox / ".netrc", sandbox / ".run"
    before = os.umask(0)
    try:
        assert apply().returncode == 0
    finally:
        os.umask(before)
    assert mode(netrc) == 0o600
    assert mode(script) == 0o700
    settled()

    # A new version stays closed, and a file that was opened is an edit.
    dots.write("netrc", "machine example login you\n")
    assert apply().returncode == 0
    assert (netrc.read_text(), mode(netrc)) == ("machine example login you\n", 0o600)
    netrc.chmod(0o644)
    assert plan_check().returncode != 0
    assert apply("--take-over").returncode == 0
    assert mode(netrc) == 0o600
    assert mode(dots.state / "private") & 0o077 == 0
