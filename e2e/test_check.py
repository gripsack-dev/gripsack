"""`grip check`: the real binary reads `gripsack.toml`, offline (docs/spec/cli.md, manifest.md).

Exit status 0 when the file is valid, 2 when it is not. Text goes to stderr in
the fixed shape; `--json` writes one object to stdout.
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
  = help: write "KIND:LOCATION" or "KIND:LOCATION@VERSION"; the sources are `github:`, `conda:`, `git:`, `url:` and `path:`

error[E0111]: `github.com` is not a valid `host`: `github.com` is what no `host` means
 --> gripsack.toml:3:41
  |
3 | bat  = { github = "sharkdp/bat", host = "github.com" }
  |                                         ^^^^^^^^^^^^
  = help: remove the line: a tool without `host` comes from github.com

error[E0102]: unknown key `keep` in `[home]`
 --> gripsack.toml:6:1
  |
6 | keep = 20
  | ^^^^
  = help: `[home]` takes `keep_generations` and `exclude`
"""


def workspace(sandbox, text, name="work"):
    directory = sandbox / name
    directory.mkdir()
    (directory / "gripsack.toml").write_text(text)
    return directory


def test_a_valid_file_passes_silently(sandbox):
    for index, text in enumerate([PROJECT, HOME, MACHINES, ""]):
        result = grip("check", cwd=workspace(sandbox, text, f"w{index}"))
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

    clean = grip("check", "--json", cwd=workspace(sandbox, HOME, "clean"))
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
