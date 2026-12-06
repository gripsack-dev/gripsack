"""`grip init [DIR] [--home]` (docs/spec/cli.md): a starter file that is never written over
another, and with `--home` the directory becomes the home workspace.
"""
import os

from conftest import grip


def tree(root):
    return sorted(str(path.relative_to(root)) for path in root.rglob("*"))


def test_init_writes_a_starter_file_that_checks(sandbox):
    project = sandbox / "project"
    project.mkdir()
    result = grip("init", cwd=project)
    assert (result.returncode, result.stdout) == (0, "")
    assert result.stderr == f"Created {project}/gripsack.toml\n"
    assert tree(sandbox) == ["project", "project/gripsack.toml"], "one file, and nothing in $HOME"
    text = (project / "gripsack.toml").read_text()
    assert "\n[tools]\n# ripgrep = " in text
    # It is a workspace at once, from any depth.
    (project / "src").mkdir()
    for cwd in (project, project / "src"):
        result = grip("check", cwd=cwd)
        assert (result.returncode, result.stdout, result.stderr) == (0, "", "")


def test_init_never_writes_over_a_file(sandbox):
    project = sandbox / "project"
    project.mkdir()
    mine = '[tools]\nfd = "github:sharkdp/fd"\n'
    (project / "gripsack.toml").write_text(mine)
    for args in (["init"], ["init", str(project)], ["-C", str(project), "init"]):
        result = grip(*args, cwd=project)
        assert result.returncode == 2
        assert result.stdout == ""
        assert result.stderr == (
            f"error[E0405]: `{project}/gripsack.toml` exists already\n"
            " |\n"
            " = help: edit that file; `grip check` validates it\n"
        )
        assert (project / "gripsack.toml").read_text() == mine
    # Twice in a row: the second refuses.
    fresh = sandbox / "fresh"
    fresh.mkdir()
    assert grip("init", cwd=fresh).returncode == 0
    before = (fresh / "gripsack.toml").read_text()
    assert grip("init", cwd=fresh).returncode == 2
    assert (fresh / "gripsack.toml").read_text() == before
    assert tree(fresh) == ["gripsack.toml"]


def test_init_takes_a_directory(sandbox):
    (sandbox / "a/b").mkdir(parents=True)
    assert grip("init", "a/b", cwd=sandbox).returncode == 0
    assert grip("init", "b", "-C", str(sandbox / "a"), cwd=sandbox).returncode == 2, "it is there now"
    assert grip("-C", "a", "init", cwd=sandbox).returncode == 0
    assert tree(sandbox) == ["a", "a/b", "a/b/gripsack.toml", "a/gripsack.toml"]
    # A directory that does not exist is not created.
    result = grip("init", "absent", cwd=sandbox)
    assert result.returncode == 2
    assert result.stderr.startswith(f"error[E0405]: cannot initialise `{sandbox}/absent`: ")
    assert not (sandbox / "absent").exists()


def test_a_fresh_clone_becomes_the_home_workspace(sandbox):
    # A dotfiles repository as it is cloned: the file is there already.
    dotfiles = sandbox / "dotfiles"
    dotfiles.mkdir()
    mine = '[tools]\nfd = "github:sharkdp/fd"\n\n[files]\n"~/.bashrc" = "block"\n'
    (dotfiles / "gripsack.toml").write_text(mine)
    result = grip("init", "--home", cwd=dotfiles)
    assert (result.returncode, result.stdout) == (0, "")
    link = sandbox / ".config/gripsack"
    assert result.stderr == f"Created {dotfiles}/home/\nCreated {link} -> {dotfiles}\n"
    assert (dotfiles / "gripsack.toml").read_text() == mine, "the clone's file is kept"
    assert (dotfiles / "home").is_dir()
    assert link.is_symlink() and os.readlink(link) == str(dotfiles)
    # The clone carries the file its `block` entry takes (`check` reports a
    # missing source even without a lock, #629).
    (dotfiles / "home/.bashrc").write_text("# mine\n")

    # Every command now finds it, from anywhere, and it is the home workspace.
    outside = sandbox / "elsewhere"
    outside.mkdir()
    for cwd in (outside, dotfiles, link):
        result = grip("check", cwd=cwd)
        assert (result.returncode, result.stderr) == (0, ""), cwd
    (dotfiles / "gripsack.toml").write_text("oops = 1\n")
    assert grip("check", "--home", cwd=outside).returncode == 2

    # Again is no error and changes nothing.
    before = tree(sandbox)
    result = grip("init", "--home", cwd=dotfiles)
    assert (result.returncode, result.stderr) == (0, "")
    assert tree(sandbox) == before


def test_there_is_one_home_workspace(sandbox):
    first, second = sandbox / "first", sandbox / "second"
    first.mkdir()
    second.mkdir()
    result = grip("init", "--home", str(first), cwd=sandbox)
    assert result.returncode == 0
    assert result.stderr.splitlines() == [
        f"Created {first}/gripsack.toml",
        f"Created {first}/home/",
        f"Created {sandbox}/.config/gripsack -> {first}",
    ]
    result = grip("init", "--home", cwd=second)
    assert result.returncode == 2
    assert result.stderr.startswith(
        f"error[E0405]: a home workspace exists already: `{sandbox}/.config/gripsack` is `{first}`\n"
    )
    assert "= help: " in result.stderr
    assert tree(second) == [], "nothing is written before the refusal"
    assert os.readlink(sandbox / ".config/gripsack") == str(first)


def test_xdg_config_home_is_where_the_link_goes(sandbox, monkeypatch):
    dotfiles = sandbox / "dotfiles"
    dotfiles.mkdir()
    (sandbox / "xdg").mkdir()
    monkeypatch.setenv("XDG_CONFIG_HOME", str(sandbox / "xdg"))
    assert grip("init", "--home", cwd=dotfiles).returncode == 0
    assert os.readlink(sandbox / "xdg/gripsack") == str(dotfiles)
    assert not (sandbox / ".config").exists()
