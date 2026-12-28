#!/usr/bin/env python3
"""Unit tests for scripts/touch_changed.sh (#865)."""
from __future__ import annotations

import os
from pathlib import Path
import subprocess
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parent / "touch_changed.sh"


def set_old_mtime(path: Path, ts: int = 1_600_000_000) -> None:
    os.utime(path, (ts, ts))


class TouchChangedTests(unittest.TestCase):
    def run_helper(self, cwd: Path, *args: str) -> None:
        subprocess.run(
            ["sh", str(SCRIPT), *args],
            cwd=cwd,
            check=True,
        )

    def test_first_run_touches_all_then_noop_when_unchanged(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "crates/a/src").mkdir(parents=True)
            a = root / "crates/a/src/lib.rs"
            b = root / "crates/a/Cargo.toml"
            a.write_text("pub fn a() {}\n")
            b.write_text("[package]\nname = 'a'\n")
            set_old_mtime(a)
            set_old_mtime(b)
            stamp = root / "cache/stamp"

            self.run_helper(root, "--prepare", str(stamp), "--", "crates")
            self.assertGreater(a.stat().st_mtime, 1_600_000_000)
            self.assertGreater(b.stat().st_mtime, 1_600_000_000)
            self.run_helper(root, "--commit", str(stamp))

            set_old_mtime(a)
            set_old_mtime(b)
            self.run_helper(root, "--prepare", str(stamp), "--", "crates")
            self.assertEqual(int(a.stat().st_mtime), 1_600_000_000)
            self.assertEqual(int(b.stat().st_mtime), 1_600_000_000)

    def test_single_file_edit_touches_only_changed_file(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "crates/a/src").mkdir(parents=True)
            (root / "crates/b/src").mkdir(parents=True)
            a = root / "crates/a/src/lib.rs"
            b = root / "crates/b/src/lib.rs"
            a.write_text("pub fn a() {}\n")
            b.write_text("pub fn b() {}\n")
            stamp = root / "cache/stamp"

            self.run_helper(root, "--prepare", str(stamp), "--", "crates")
            self.run_helper(root, "--commit", str(stamp))

            b.write_text("pub fn b() -> u32 { 1 }\n")
            set_old_mtime(a)
            set_old_mtime(b)
            self.run_helper(root, "--prepare", str(stamp), "--", "crates")
            self.assertEqual(int(a.stat().st_mtime), 1_600_000_000)
            self.assertGreater(b.stat().st_mtime, 1_600_000_000)

    def test_trigger_change_touches_all_targets_without_touching_trigger(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "tools/helper/src").mkdir(parents=True)
            (root / "crates/eng").mkdir(parents=True)
            trig = root / "crates/eng/protocol.rs"
            helper = root / "tools/helper/src/lib.rs"
            trig.write_text("const V: u32 = 1;\n")
            helper.write_text("fn main() {}\n")
            stamp = root / "cache/stamp"

            self.run_helper(
                root, "--prepare", str(stamp), "--trigger", "crates/eng/protocol.rs",
                "--", "tools/helper",
            )
            self.run_helper(root, "--commit", str(stamp))

            trig.write_text("const V: u32 = 2;\n")
            set_old_mtime(trig)
            set_old_mtime(helper)
            self.run_helper(
                root, "--prepare", str(stamp), "--trigger", "crates/eng/protocol.rs",
                "--", "tools/helper",
            )
            self.assertEqual(int(trig.stat().st_mtime), 1_600_000_000)
            self.assertGreater(helper.stat().st_mtime, 1_600_000_000)

    def test_deleted_file_touches_enclosing_cargo_toml(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "crates/a/src").mkdir(parents=True)
            manifest = root / "crates/a/Cargo.toml"
            extra = root / "crates/a/src/extra.rs"
            lib = root / "crates/a/src/lib.rs"
            manifest.write_text("[package]\nname = 'a'\n")
            extra.write_text("pub fn x() {}\n")
            lib.write_text("pub fn a() {}\n")
            stamp = root / "cache/stamp"

            self.run_helper(root, "--prepare", str(stamp), "--", "crates")
            self.run_helper(root, "--commit", str(stamp))

            extra.unlink()
            set_old_mtime(manifest)
            set_old_mtime(lib)
            self.run_helper(root, "--prepare", str(stamp), "--", "crates")
            self.assertGreater(manifest.stat().st_mtime, 1_600_000_000)
            self.assertEqual(int(lib.stat().st_mtime), 1_600_000_000)


if __name__ == "__main__":
    unittest.main()
