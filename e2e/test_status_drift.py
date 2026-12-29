"""`grip status` drift, foreign files, pending convergence, and remedies (`#325`)."""
import json

from conftest import grip
from homes import Dots, apply


def test_status_clean_drifted_foreign_and_pending(sandbox):
    dots = Dots(
        sandbox,
        '[tools]\n\n[files]\n"~/.config/app.toml" = "copy"\n',
    )
    dots.write("home/.bashrc", "export A=1\n")
    dots.write("home/.config/app.toml", "v = 1\n")

    # Foreign file before first apply -> classified under Foreign with remedies.
    (sandbox / ".bashrc").write_text("# pre-existing\n")
    st = grip("status")
    assert st.returncode == 0, st.stderr
    assert "Foreign:" in st.stdout
    assert "~/.bashrc (link; leave it; grip adopt ~/.bashrc; grip apply --take-over ~/.bashrc)" in st.stdout
    assert "Drifted:" not in st.stdout

    st_json = json.loads(grip("status", "--json").stdout)["status"]
    assert [f["destination"] for f in st_json["foreign"]] == ["~/.bashrc"]
    assert st_json["drifted"] == []
    assert st_json["best_effort"] == []

    # `plan` also classifies the unmanaged occupant as foreign.
    plan_text = grip("plan")
    assert plan_text.returncode == 0, plan_text.stderr
    assert "foreign object stands there" in plan_text.stderr

    # Clean apply -> status prints ONLY the summary (no Drifted/Foreign/Best effort).
    assert apply("--take-over").returncode == 0
    clean = grip("status")
    assert clean.returncode == 0, clean.stderr
    assert "Drifted:" not in clean.stdout
    assert "Foreign:" not in clean.stdout
    assert "Best effort:" not in clean.stdout
    clean_json = json.loads(grip("status", "--json").stdout)["status"]
    assert clean_json["drifted"] == []
    assert clean_json["foreign"] == []
    assert clean_json["best_effort"] == []

    # 1) Edited copy -> Drifted with leave it, adopt --copy, cp LIVE SOURCE, and --take-over.
    (sandbox / ".config/app.toml").write_text("v = 2\n")
    # 2) Link replaced by a regular file -> Drifted suggesting `"copy"`.
    (sandbox / ".bashrc").unlink()
    (sandbox / ".bashrc").write_text("# replaced link with file\n")

    drifted = grip("status")
    assert drifted.returncode == 0, drifted.stderr
    assert "Drifted:" in drifted.stdout
    assert 'set "~/.bashrc" = "copy" in [files]' in drifted.stdout
    assert "grip adopt --copy ~/.config/app.toml" in drifted.stdout
    assert f"cp {sandbox / '.config/app.toml'} {dots.root / 'home/.config/app.toml'}" in drifted.stdout
    assert "grip apply --take-over ~/.config/app.toml" in drifted.stdout

    drifted_json = json.loads(grip("status", "--json").stdout)["status"]
    by_dest = {d["destination"]: d for d in drifted_json["drifted"]}
    assert set(by_dest) == {"~/.bashrc", "~/.config/app.toml"}
    assert by_dest["~/.bashrc"]["link_replaced_by_file"] is True
    assert by_dest["~/.config/app.toml"]["link_replaced_by_file"] is False
    assert by_dest["~/.config/app.toml"]["source"] == str(dots.root / "home/.config/app.toml")

    # `plan` reports the link replacement clearly too.
    plan_drift = grip("plan")
    assert "link replaced by a file" in plan_drift.stderr

    # 3) Pending convergence -> reported in text and JSON.
    (dots.state / "pending").write_text("0\n")
    pending = grip("status")
    assert pending.returncode == 0, pending.stderr
    assert "Converging from no generation to generation 1" in pending.stdout
    pending_json = json.loads(grip("status", "--json").stdout)["status"]
    assert pending_json["pending"] == {"from": 0, "to": 1}
