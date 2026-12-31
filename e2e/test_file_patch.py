"""`patch` with the real binary (docs/spec/patch.md): some keys of a settings
file are the workspace's and the others stay its program's, whatever it writes
and whenever.
"""
import json
import os

from conftest import grip
from homes import Dots, apply, plan_check


def settled() -> None:
    result = plan_check()
    assert result.returncode == 0, result.stdout + result.stderr


BEFORE = """{
  // the program's
  "window": {"x": 1},
  "theme": "light"
}
"""

PATCH = """[files]
"~/.app/settings.json" = { patch = { theme = "dark", editor = { size = 14 } } }
"~/.toolrc" = { patch = "patches/tool", format = "ini" }
"""


# claim: DEP-71
def test_some_keys_of_a_settings_file(sandbox):
    dots = Dots(sandbox)
    assert apply().returncode == 0
    dots.manifest(PATCH)
    dots.write("patches/tool", "[user]\nname = A B\n")
    settings, tool = sandbox / ".app/settings.json", sandbox / ".toolrc"
    settings.parent.mkdir()
    settings.write_text(BEFORE)
    settings.chmod(0o600)

    refused = apply()
    assert refused.returncode == 2
    assert "error[E0501]" in refused.stderr and "`theme`" in refused.stderr
    assert settings.read_text() == BEFORE and not tool.exists()

    assert apply("--take-over").returncode == 0
    dark = BEFORE.replace('"light"\n', '"dark",\n  "editor": {"size": 14}\n')
    assert settings.read_text() == dark
    assert os.stat(settings).st_mode & 0o7777 == 0o600
    assert tool.read_text() == "[user]\nname = A B\n"
    settled()
    plan = json.loads(grip("plan", "--json").stdout)["plan"]["destinations"]
    found = {item["destination"]: item for item in plan}
    assert found["~/.app/settings.json"]["mode"] == "patch"
    assert (found["~/.toolrc"]["kind"], found["~/.toolrc"]["source"]) == ("keys", "patches/tool")

    # The program writes its own keys, by another file and in its own way.
    def writes(**keys) -> None:
        fresh = settings.with_suffix(".new")
        fresh.write_text(json.dumps(keys))
        os.replace(fresh, settings)

    writes(last="now", theme="dark", editor={"size": 14, "wrap": True})
    settled()
    assert "drift" not in grip("status").stdout
    dots.manifest(PATCH.replace("14", "15"))
    assert apply().returncode == 0
    assert json.loads(settings.read_text()) == {
        "last": "now", "theme": "dark", "editor": {"size": 15, "wrap": True}}
    assert grip("rollback").returncode == 0
    assert json.loads(settings.read_text())["editor"] == {"size": 14, "wrap": True}

    # An owned key it changes is drift; the entry gone, that value stays, and
    # the untouched ones have what they had.
    writes(theme="dark", editor={"size": 9})
    assert plan_check().returncode != 0
    dots.manifest("[tools]\n")
    gone = apply()
    assert gone.returncode == 0, gone.stderr
    assert json.loads(settings.read_text()) == {"theme": "light", "editor": {"size": 9}}
    assert "A B" not in tool.read_text()
    settled()


# claim: DEP-72
def test_a_malformed_file_is_refused(sandbox):
    Dots(sandbox, PATCH.splitlines()[0] + "\n" + PATCH.splitlines()[1] + "\n")
    settings = sandbox / ".app/settings.json"
    settings.parent.mkdir()
    settings.write_text('{"theme": ')
    for command in (apply, lambda: apply("--take-over")):
        refused = command()
        assert refused.returncode == 2
        assert "error[E0519]" in refused.stderr and "settings.json" in refused.stderr
        assert settings.read_text() == '{"theme": '
