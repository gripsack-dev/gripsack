"""`grip check`: the real binary reads `gripsack.toml` and `gripsack.lock`, offline
(docs/spec/cli.md, manifest.md, lock.md).

Exit status 0 when the file and the lock are valid, 2 when they are not. Text goes to
stderr in the fixed shape; `--json` writes one object to stdout.
"""
import json

from conftest import grip

# The RFC's first two examples, as written there.
PROJECT = """\
[tools]
python = { conda = "python", version = "3.13", with = ["pytest", "numpy"], bin = ["python", "pytest"] }
ruff   = "github:astral-sh/ruff"
just   = "github:casey/just"

[env]
PYTHONDONTWRITEBYTECODE = "1"
"""
HOME = """\
[tools]
ripgrep = "github:BurntSushi/ripgrep"
nvim    = "github:neovim/neovim"
python  = "conda:python@3.13"

[env]
EDITOR = "nvim"

[files]                              # home/ is linked into ~ file by file; these are the exceptions
"~/.config/git/config" = "copy"      # a real file; your edits are kept
"~/.bashrc"            = "block"     # only the lines between two markers
"""
# docs/spec/machines.md: layers, mirrors and `extends`.
MACHINES = """\
[environments.work.env]
HTTPS_PROXY = "http://proxy.corp.example:3128"

[environments.work.mirrors]
"https://github.com/" = "https://mirror.corp.example/github/"

[environments.wsl.files]
"/mnt/c/Users/me/.poshthemes/amber.omp.json" = { copy = "windows/amber.omp.json" }

[environments.laptop]
extends = ["work", "wsl"]
"""
BROKEN = """\
[tools]
fish = "npm:fish"
bat  = { github = "sharkdp/bat", host = "github.com" }

[home]
keep = 20
"""
BROKEN_TEXT = """\
error[E0104]: unknown source `npm:`
 --> gripsack.toml:2:8
  |
2 | fish = "npm:fish"
  |        ^^^^^^^^^^
  |
  = help: write "KIND:LOCATION" or "KIND:LOCATION@VERSION"; the sources are `github:`, `conda:`, `git:`, `url:`, `path:` and `editable:`

error[E0111]: `github.com` is not a valid `host`: `github.com` is what no `host` means
 --> gripsack.toml:3:41
  |
3 | bat  = { github = "sharkdp/bat", host = "github.com" }
  |                                         ^^^^^^^^^^^^
  |
  = help: remove the line: a tool without `host` comes from github.com

error[E0102]: unknown key `keep` in `[home]`
 --> gripsack.toml:6:1
  |
6 | keep = 20
  | ^^^^
  |
  = help: `[home]` takes `keep_generations`, `exclude` and `bin`
"""


def workspace(sandbox, text, name="work"):
    directory = sandbox / name
    directory.mkdir()
    (directory / "gripsack.toml").write_text(text)
    return directory


def home_workspace(sandbox, text):
    """The home workspace of the sandbox: `~/.config/gripsack`."""
    directory = sandbox / ".config/gripsack"
    directory.mkdir(parents=True, exist_ok=True)
    (directory / "gripsack.toml").write_text(text)
    return directory


def test_a_valid_file_passes_silently(sandbox):
    for index, text in enumerate([PROJECT, ""]):
        result = grip("check", cwd=workspace(sandbox, text, f"w{index}"))
        assert (result.returncode, result.stdout, result.stderr) == (0, "", ""), text
    # The files that say what a home is are checked where they are deployed from.
    # Their sources are there: check plans the home of every environment.
    for text in [HOME, MACHINES]:
        directory = home_workspace(sandbox, text)
        (directory / "home/.config/git").mkdir(parents=True, exist_ok=True)
        (directory / "home/.config/git/config").touch()
        (directory / "home/.bashrc").touch()
        (directory / "windows").mkdir(exist_ok=True)
        (directory / "windows/amber.omp.json").write_text("{}\n")
        result = grip("check", cwd=directory)
        assert (result.returncode, result.stdout, result.stderr) == (0, "", ""), text


def test_every_mistake_is_reported_with_its_line_and_what_to_write(sandbox):
    result = grip("check", cwd=workspace(sandbox, BROKEN))
    assert result.returncode == 2
    assert result.stdout == ""
    assert result.stderr == BROKEN_TEXT


def test_dash_c_names_the_directory(sandbox):
    good, bad = workspace(sandbox, PROJECT, "good"), workspace(sandbox, BROKEN, "bad")
    assert grip("-C", str(good), "check", cwd=bad).returncode == 0
    assert grip("check", "-C", str(bad), cwd=good).returncode == 2


def test_json_is_one_object_on_stdout(sandbox):
    result = grip("check", "--json", cwd=workspace(sandbox, BROKEN))
    assert result.returncode == 2
    assert result.stderr == ""
    diagnostics = json.loads(result.stdout)["diagnostics"]
    assert [d["code"] for d in diagnostics] == ["E0104", "E0111", "E0102"]
    first = diagnostics[0]
    assert set(first) == {"code", "severity", "message", "file", "start", "end", "line", "column", "notes", "help"}
    assert (first["severity"], first["file"], first["line"], first["column"]) == ("error", "gripsack.toml", 2, 8)
    assert BROKEN.encode()[first["start"]:first["end"]] == b'"npm:fish"'
    assert first["notes"] == [] and first["help"].startswith('write "KIND:LOCATION"')

    clean = grip("check", "--json", cwd=workspace(sandbox, PROJECT, "clean"))
    assert (clean.returncode, clean.stderr) == (0, "")
    assert json.loads(clean.stdout) == {"diagnostics": []}


def test_a_duplicate_key_is_a_syntax_error_at_the_second_key(sandbox):
    result = grip("check", cwd=workspace(sandbox, '[tools]\nrg = "conda:ripgrep"\nrg = "github:BurntSushi/ripgrep"\n'))
    assert result.returncode == 2
    assert result.stderr.startswith("error[E0101]: duplicate key\n --> gripsack.toml:3:1\n")


def test_no_file_is_no_workspace(sandbox):
    empty = sandbox / "empty"
    empty.mkdir()
    result = grip("check", cwd=empty)
    assert result.returncode == 2
    assert result.stdout == ""
    assert result.stderr.startswith("error[E0404]: no workspace found")
    assert "= help: " in result.stderr


def test_check_reads_and_writes_nothing_else(sandbox):
    directory = workspace(sandbox, HOME)
    before = sorted(path.relative_to(sandbox) for path in sandbox.rglob("*"))
    assert grip("check", cwd=directory).returncode == 0
    assert sorted(path.relative_to(sandbox) for path in sandbox.rglob("*")) == before


# The spec digests of these two declarations (docs/spec/manifest.md, "The spec digest").
TOOLS = """\
[tools]
ripgrep = "github:BurntSushi/ripgrep"
fd      = "github:sharkdp/fd@10"
"""
SHA = "4cf9" + "0" * 56 + "4d8e"
LOCK = f"""\
# gripsack.lock. Written by grip; do not edit.
version = 2

[[pin]]
name = "fd"
source = "github:sharkdp/fd@10"
spec = "dc703b99f78ced32"

[pin.linux-x86_64]
version = "v10.2.0"
inferred = ["asset", "strip", "bin", "abi"]
trust_grade = "mirror_tofu"
url = "https://github.com/sharkdp/fd/releases/download/v10.2.0/fd-v10.2.0-x86_64-unknown-linux-musl.tar.gz"
sha256 = "{SHA}"
tree = "{SHA}"
strip = 1
bin = {{ fd = "fd" }}

[[pin]]
name = "ripgrep"
source = "github:BurntSushi/ripgrep"
spec = "8a6000952a4fa675"
attested = true                      # a key of a later grip

[pin.linux-x86_64]
version = "14.1.1"
inferred = ["asset", "strip", "bin", "abi"]
trust_grade = "mirror_tofu"
url = "https://github.com/BurntSushi/ripgrep/releases/download/14.1.1/ripgrep-14.1.1-x86_64-unknown-linux-musl.tar.gz"
sha256 = "{SHA}"
tree = "{SHA}"
strip = 1
bin = {{ rg = "rg" }}

[provenance]
policy = "a table of a later grip"
"""


def locked_workspace(sandbox, text=TOOLS, lock=LOCK, name="locked"):
    directory = workspace(sandbox, text, name)
    (directory / "gripsack.lock").write_text(lock)
    return directory


def test_a_lock_that_answers_the_file_passes_also_under_locked(sandbox):
    directory = locked_workspace(sandbox)
    for args in (["check"], ["check", "--locked"], ["--locked", "check", "--json"]):
        result = grip(*args, cwd=directory)
        assert (result.returncode, result.stderr) == (0, ""), args
    assert (directory / "gripsack.lock").read_text() == LOCK, "check writes nothing"


# claim: MACH-10
def test_sources_without_a_lock(sandbox):
    directory = home_workspace(sandbox, '[tools]\nbat = "github:sharkdp/bat"\n'
                               + MACHINES + '\n[environments.laptop.files]\n"~/.rc" = "link"\n')
    # The default does not include wsl; laptop inherits it. Report the entry once.
    result = grip("check", cwd=directory)
    assert result.returncode == 2
    assert result.stderr.count("error[E0126]") == 2
    assert '"~/.rc" = "link"' in result.stderr
    assert 'copy = "windows/amber.omp.json"' in result.stderr
    locked = grip("check", "--locked", cwd=directory)
    assert locked.returncode == 2
    assert "error[E0220]" in locked.stderr and "error[E0126]" in locked.stderr

    (directory / "windows").mkdir()
    (directory / "windows/amber.omp.json").touch()
    (directory / "home.wsl").mkdir()
    (directory / "home.wsl/.rc").touch()
    fixed = grip("check", cwd=directory)
    assert (fixed.returncode, fixed.stdout, fixed.stderr) == (0, "", "")
    assert not (directory / "gripsack.lock").exists()
    assert not (sandbox / ".local/share/gripsack").exists()


def test_a_stale_lock_is_refused_only_under_locked(sandbox):
    # One line changed, one tool added, one removed.
    changed = TOOLS.replace("fd@10", "fd@9").replace("ripgrep = ", "bat = \"github:sharkdp/bat\"\nrg = ")
    directory = locked_workspace(sandbox, changed)
    assert (grip("check", cwd=directory).returncode, grip("check", cwd=directory).stderr) == (0, "")
    result = grip("check", "--locked", cwd=directory)
    assert result.returncode == 2
    assert result.stderr == """\
error[E0220]: the lock is not settled and `--locked` forbids completing it: `bat`, `fd`, `rg`, `ripgrep`
 --> gripsack.toml:2:7
  |
2 | bat = "github:sharkdp/bat"
  |       ^^^^^^^^^^^^^^^^^^^^
3 | rg = "github:BurntSushi/ripgrep"
  |      --------------------------- not in the lock
4 | fd      = "github:sharkdp/fd@9"
  |           --------------------- changed since it was locked
  |
  = note: `bat` is not in the lock
  = note: `ripgrep` is in the lock and no longer in the file
  = help: run `grip lock` and commit `gripsack.lock`, or drop `--locked`
"""
    # No lock at all is a lock with nothing in it.
    bare = workspace(sandbox, TOOLS, "bare")
    assert grip("check", cwd=bare).returncode == 0
    result = grip("check", "--locked", "--json", cwd=bare)
    assert result.returncode == 2
    (diagnostic,) = json.loads(result.stdout)["diagnostics"]
    assert diagnostic["code"] == "E0220"
    assert diagnostic["message"].endswith(": `fd`, `ripgrep`")
    assert not (bare / "gripsack.lock").exists()


def test_a_lock_of_another_version_is_one_error(sandbox):
    directory = locked_workspace(sandbox, lock=LOCK.replace("version = 2", "version = 3"))
    result = grip("check", cwd=directory)
    assert result.returncode == 2
    assert result.stderr == """\
error[E0201]: this lock needs a newer grip: it states a `version` above 2
 --> gripsack.lock:2:11
  |
2 | version = 3
  |           ^
  |
  = help: update with `grip self-update`
"""


def test_a_broken_lock_and_a_broken_file_are_both_reported(sandbox):
    lock = LOCK.replace('strip = 1\nbin = { fd = "fd" }\n', "").replace(f'sha256 = "{SHA}"', 'sha256 = "4cf9"', 1)
    directory = locked_workspace(sandbox, BROKEN, lock)
    result = grip("check", "--json", cwd=directory)
    assert result.returncode == 2
    found = [(d["code"], d["file"]) for d in json.loads(result.stdout)["diagnostics"]]
    assert found == [("E0104", "gripsack.toml"), ("E0111", "gripsack.toml"), ("E0102", "gripsack.toml"),
                     ("E0202", "gripsack.lock"), ("E0202", "gripsack.lock"), ("E0202", "gripsack.lock")]
    text = grip("check", cwd=directory).stderr
    assert "error[E0202]: the lock entry of `fd` has no `strip`\n --> gripsack.lock:4:1\n" in text
    assert "error[E0202]: `4cf9` is not a valid SHA-256: a SHA-256 is 64 lower-case hexadecimal digits\n" in text
    assert "= help: remove the `[[pin]]` block of `fd`, then run `grip lock`\n" in text

    not_toml = locked_workspace(sandbox, lock="version = 2\n[[pin]\n", name="not-toml")
    result = grip("check", cwd=not_toml)
    assert result.returncode == 2
    assert result.stderr.startswith("error[E0101]: ")
    assert " --> gripsack.lock:2:" in result.stderr


def test_a_project_is_told_what_is_only_deployed_from_the_home_workspace(sandbox):
    directory = workspace(sandbox, HOME + '\n[home]\nkeep_generations = 3\n', "dotfiles")
    (directory / "home").mkdir()
    result = grip("check", cwd=directory)
    assert result.returncode == 0, "a note is not an error"
    assert result.stdout == ""
    assert result.stderr == """\
warning[W0130]: `[files]` is not deployed from a project
  --> gripsack.toml:10:26
   |
10 | "~/.config/git/config" = "copy"      # a real file; your edits are kept
   |                          ^^^^^^
   |
   = help: it takes effect in the home workspace; `grip init --home` makes this directory the home workspace

warning[W0130]: `[home]` is not deployed from a project
  --> gripsack.toml:14:20
   |
14 | keep_generations = 3
   |                    ^
   |
   = help: it takes effect in the home workspace; `grip init --home` makes this directory the home workspace

warning[W0130]: `home/` is not deployed from a project
 |
 = help: it takes effect in the home workspace; `grip init --home` makes this directory the home workspace
"""
    codes = [d["code"] for d in json.loads(grip("check", "--json", cwd=directory).stdout)["diagnostics"]]
    assert codes == ["W0130", "W0130", "W0130"]
    # Once selected as the home workspace, those sources must actually exist.
    assert grip("init", "--home", cwd=directory).returncode == 0
    result = grip("check", "--json", cwd=directory)
    assert result.returncode == 2
    assert [(d["code"], d["line"]) for d in json.loads(result.stdout)["diagnostics"]] == [
        ("E0126", 10), ("E0126", 11)
    ]


def test_project_warns_about_home_layer_directories_and_suggests_typos(sandbox):
    # W0130 also names home.NAME/ directories in a project (#488).
    directory = workspace(sandbox, PROJECT, "proj-layers")
    (directory / "home.work").mkdir()
    (directory / "home.laptop").mkdir()
    result = grip("check", cwd=directory)
    assert result.returncode == 0
    assert "warning[W0130]: `home.laptop/` is not deployed from a project" in result.stderr
    assert "warning[W0130]: `home.work/` is not deployed from a project" in result.stderr

    # Did-you-mean help lines on typos in E0102, E0104, E0121, E0122 (#488).
    typo = workspace(
        sandbox,
        '[tools]\n'
        'rg = "githb:BurntSushi/ripgrep"\n'
        'bat = { github = "sharkdp/bat", verson = "0.24" }\n'
        '\n'
        '[environments.work.env]\n'
        'A = "1"\n'
        '\n'
        '[environments.laptop]\n'
        'extends = ["wrok"]\n',
        "typos",
    )
    res = grip("check", cwd=typo)
    assert res.returncode == 2
    assert "did you mean `github:`?" in res.stderr
    assert "did you mean `version`?" in res.stderr
    assert "did you mean `work`?" in res.stderr

