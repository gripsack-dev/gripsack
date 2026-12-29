"""`grip plan` reasons (`#793`) and `grip plan --rollback [N]` (`#794`, `CLI-16`)."""
import json
import os
import shutil

from conftest import grip
from homes import Dots, apply


def test_plan_reasons_explain_every_change(sandbox):
    dots = Dots(
        sandbox,
        """[tools]

[env]
EDITOR = "vim"

[files]
"~/.config/app.toml" = "copy"

[hooks]
setup = "hooks/setup.sh"

[environments.work]
""",
    )
    dots.write("home/.config/nvim/init.lua", "vim.o.number = true\n")
    dots.write("home/.config/app.toml", "v = 1\n")
    dots.write("hooks/setup.sh", "#!/bin/sh\ntrue\n")
    assert apply().returncode == 0

    # 1. Link-only edit: action is `nothing`, reason is `content`, JSON marks `content: "changed"`.
    dots.write("home/.config/nvim/init.lua", "vim.o.number = false\n")
    res = grip("plan")
    assert res.returncode == 0, res.stderr
    assert "Would create a generation for `default`" in res.stderr
    assert "content ~/.config/nvim/init.lua (link, from home/.config/nvim/init.lua)" in res.stderr

    doc = json.loads(grip("plan", "--json").stdout)["plan"]
    assert doc["new_generation"] is True
    assert doc["reasons"] == [{"kind": "content", "name": "~/.config/nvim/init.lua"}]
    by = {d["destination"]: d for d in doc["destinations"]}
    assert by["~/.config/nvim/init.lua"]["action"] == "nothing"
    assert by["~/.config/nvim/init.lua"]["content"] == "changed"
    assert "content" not in by["~/.config/app.toml"]
    assert apply().returncode == 0

    # 2. Copy edit: action is `install`, no duplicate `content` reason.
    dots.write("home/.config/app.toml", "v = 2\n")
    res = grip("plan")
    assert res.returncode == 0, res.stderr
    assert "install ~/.config/app.toml (copy)" in res.stderr
    assert "content ~/.config/app.toml" not in res.stderr
    doc = json.loads(grip("plan", "--json").stdout)["plan"]
    assert doc["reasons"] == []
    assert apply().returncode == 0

    # 3. Variable edit: names variable, NEVER prints value.
    dots.manifest(
        """[tools]

[env]
EDITOR = "super-secret-editor-value"

[files]
"~/.config/app.toml" = "copy"

[hooks]
setup = "hooks/setup.sh"

[environments.work]
"""
    )
    res = grip("plan")
    assert res.returncode == 0, res.stderr
    assert "env     EDITOR" in res.stderr
    assert "super-secret-editor-value" not in res.stderr
    doc = json.loads(grip("plan", "--json").stdout)["plan"]
    assert doc["reasons"] == [{"kind": "env", "name": "EDITOR"}]
    assert "super-secret-editor-value" not in json.dumps(doc)
    assert apply().returncode == 0

    # 4. Hook edit: names hook.
    dots.write("hooks/setup.sh", "#!/bin/sh\necho changed >/dev/null\n")
    res = grip("plan")
    assert res.returncode == 0, res.stderr
    assert "hook    setup" in res.stderr
    doc = json.loads(grip("plan", "--json").stdout)["plan"]
    assert {"kind": "hook", "name": "setup"} in doc["reasons"]
    assert apply().returncode == 0

    # 5. Environment switch: `default` -> `work`.
    res = grip("plan", "work")
    assert res.returncode == 0, res.stderr
    assert "environment default → work" in res.stderr
    doc = json.loads(grip("plan", "work", "--json").stdout)["plan"]
    assert {"kind": "environment", "from": "default", "to": "work"} in doc["reasons"]

    # 6. Mirrors edit.
    dots.manifest(
        """[tools]

[env]
EDITOR = "super-secret-editor-value"

[files]
"~/.config/app.toml" = "copy"

[hooks]
setup = "hooks/setup.sh"

[mirrors]
"https://example.org/" = "https://mirror.example.org/"

[environments.work]
"""
    )
    res = grip("plan")
    assert res.returncode == 0, res.stderr
    assert "  mirrors\n" in res.stderr
    doc = json.loads(grip("plan", "--json").stdout)["plan"]
    assert {"kind": "mirrors"} in doc["reasons"]


# claim: CLI-16
def test_plan_rollback_matches_rollback(sandbox):
    # Usage errors: --rollback cannot be combined with --check, --locked, or ENV.
    assert grip("plan", "--rollback", "--check").returncode == 2
    assert grip("plan", "default", "--rollback").returncode == 2
    assert grip("--locked", "plan", "--rollback").returncode == 2

    # Pre-existing file displaced in generation 2, then restored on rollback to 1.
    original = sandbox / ".displaced"
    original.write_text("before-gripsack\n")

    dots = Dots(
        sandbox,
        """[tools]

[files]
"~/.config/app.toml" = "copy"
"~/.extlink" = { symlink = "/opt/target-v1" }

[hooks]
notify = "hooks/notify.sh"
""",
    )
    dots.write("home/.bashrc", "v1\n")
    dots.write("home/.config/app.toml", "cfg1\n")
    dots.write("hooks/notify.sh", "#!/bin/sh\ntrue\n")
    assert apply().returncode == 0

    # Generation 2: edits link, takes over ~/.displaced, updates external link & hook.
    dots.manifest(
        """[tools]

[files]
"~/.config/app.toml" = "copy"
"~/.displaced" = "copy"
"~/.extlink" = { symlink = "/opt/target-v2" }

[hooks]
notify = "hooks/notify.sh"
"""
    )
    dots.write("home/.bashrc", "v2\n")
    dots.write("home/.displaced", "managed-v2\n")
    dots.write("hooks/notify.sh", "#!/bin/sh\necho v2 >/dev/null\n")
    assert apply("--take-over").returncode == 0
    assert original.read_text() == "managed-v2\n"

    # Edit managed copy outside gripsack (drift) AND remove the workspace checkout completely!
    (sandbox / ".config/app.toml").write_text("local-edit\n")
    shutil.rmtree(dots.root)
    (sandbox / ".config/gripsack").unlink()

    # `plan --rollback` works WITHOUT a workspace checkout and writes NOTHING.
    before_files = sorted(str(p) for p in dots.state.rglob("*") if "/locks" not in str(p))
    rb_text = grip("plan", "--rollback", "1")
    assert rb_text.returncode == 0, rb_text.stderr
    assert "Would roll back `default` from generation 2 to generation 1" in rb_text.stderr
    assert "content ~/.bashrc (link)" in rb_text.stderr
    assert "put back ~/.displaced (copy)" in rb_text.stderr
    assert "drift   ~/.config/app.toml (copy; edited outside gripsack, would be left as it is)" in rb_text.stderr
    assert "hook    notify (would run; a hook's earlier effects are not undone)" in rb_text.stderr

    rb_json = json.loads(grip("plan", "--rollback", "--json").stdout)["plan"]
    assert rb_json["rollback"] == 1
    assert rb_json["new_generation"] is True
    by = {d["destination"]: d for d in rb_json["destinations"]}
    assert by["~/.bashrc"]["action"] == "nothing"
    assert by["~/.bashrc"]["content"] == "changed"
    assert by["~/.displaced"]["action"] == "restore"
    assert by["~/.config/app.toml"]["action"] == "drift"
    assert rb_json["hooks"] == ["notify"]

    after_files = sorted(str(p) for p in dots.state.rglob("*") if "/locks" not in str(p))
    assert after_files == before_files, "plan --rollback wrote to state"

    # Unfinished convergence: reported as pending and predicts nothing past it.
    (dots.state / "pending").write_text("1\n")
    pend = grip("plan", "--rollback", "1")
    assert pend.returncode == 0, pend.stderr
    assert "Would finish the apply that was interrupted" in pend.stderr
    assert "Would roll back" not in pend.stderr
    pend_json = json.loads(grip("plan", "--rollback", "1", "--json").stdout)["plan"]
    assert pend_json["pending"] is True
    assert pend_json["destinations"] == []
    (dots.state / "pending").unlink()

    # Actual rollback matches what `plan --rollback 1` predicted.
    real_rb = grip("rollback", "1")
    assert real_rb.returncode == 0, real_rb.stderr
    assert (sandbox / ".bashrc").read_text() == "v1\n"
    assert original.read_text() == "before-gripsack\n"
    assert (sandbox / ".config/app.toml").read_text() == "local-edit\n"

    # Missing store object in target generation -> refused with E0508 just like `rollback`.
    store_dir = dots.state / "store"
    for entry in os.listdir(store_dir):
        obj = store_dir / entry
        if (obj / ".bashrc").exists() and (obj / ".bashrc").read_text() == "v2\n":
            os.chmod(obj, 0o755)
            os.unlink(obj / ".bashrc")
            os.rmdir(obj)
            break
    missing_plan = grip("plan", "--rollback", "2")
    assert missing_plan.returncode == 2
    assert "E0508" in missing_plan.stderr
    missing_rb = grip("rollback", "2")
    assert missing_rb.returncode == 2
    assert "E0508" in missing_rb.stderr
