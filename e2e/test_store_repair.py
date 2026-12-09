"""A deployed digest keeps its name while doctor verifies a fresh source (#708)."""
import os

from conftest import grip
from envs import ReleaseHost, Tool, run
from homes import Dots, apply


def test_repair_deployed_tool_and_workspace_file(sandbox):
    tool = Tool("fonts")
    host = ReleaseHost(sandbox / "release-host")
    try:
        url = host.serve(tool)
        dots = Dots(sandbox, f'[tools]\nfonts = "url:{url}"\n[files]\n'
                    '"~/font" = { tool = "fonts", path = "README" }\n')
        dots.write("gripsack.lock", "version = 1\n" + tool.block(url))
        dots.write("home/.config-file", "config\n")
        result = run("apply", "--locked", cwd=dots.root, host=host)
        assert result.returncode == 0, result.stderr
        assert result.stderr.count("warning[W0515]") == int(os.geteuid() == 0)
        link = sandbox / "font"
        binding = link.lstat().st_ino
        tree = dots.state / "store" / tool.tree
        original = tree.stat().st_ino
        tree.chmod(0o755)
        (tree / ".uuid").write_text("font cache\n")
        tree.chmod(0o555)
        host.served["/fonts.tar"] = b"not the locked archive"
        refused = run("doctor", "--repair", cwd=dots.root, host=host)
        assert refused.returncode == 2 and "E0301" in refused.stderr, refused.stderr
        assert tree.stat().st_ino == original and (tree / ".uuid").exists()
        assert link.read_text() == "fonts\n"

        config = sandbox / ".config-file"
        config.resolve().chmod(0o644)
        config.write_text("changed\n")
        host.serve(tool)
        fixed = run("doctor", "--repair", cwd=dots.root, host=host)
        assert fixed.returncode == 0, fixed.stderr
        assert fixed.stderr.count("(verified replacement)") == 2
        assert tree.stat().st_ino != original and not (tree / ".uuid").exists()
        assert link.lstat().st_ino == binding and link.read_text() == "fonts\n"
        assert config.read_text() == "config\n"
        assert dots.generations() == [1] and dots.current() == 1
        assert grip("doctor", "--store").returncode == 0
    finally:
        host.stop()


def test_repair_reports_the_missing_path_tool_source(sandbox):
    dots = Dots(sandbox, '[tools]\nscripts = { path = "tools", bin = ["hi"] }\n')
    source = dots.write("tools/bin/hi", "#!/bin/sh\n", 0o755)
    result = apply()
    assert result.returncode == 0, result.stderr
    source.unlink()
    result = grip("doctor", "--repair")
    assert result.returncode == 2 and "E0508" in result.stderr, result.stderr
    assert "`path:` tool whose source is missing" in result.stderr and str(source) in result.stderr
    assert dots.current() == 1 and (sandbox / ".local/bin/hi").is_symlink()
