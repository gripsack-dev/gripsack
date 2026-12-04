"""Unit tests for scripts/check_spec.py: the parsers, every planted violation
of its self-check, the pending list, and the repository itself."""
from pathlib import Path
import tempfile
import unittest

import check_spec

SCRIPTS = Path(__file__).resolve().parent


class Parsers(unittest.TestCase):
    def test_cells_keep_pipes_in_code_spans_and_escapes(self):
        self.assertEqual(check_spec.cells("| `a | b` | c \\| d | e |"), ["`a | b`", "c \\| d", "e"])
        self.assertIsNone(check_spec.cells("not a row"))

    def test_claims_come_only_from_claims_tables(self):
        text = (
            "| Path | Holds |\n|---|---|\n| `XY-1` | not a claim |\n\n"
            "| ID | Statement | Kind | Evidence |\n|---|---|---|---|\n"
            "| `XY-1` | holds | type | `T` |\n| `T5` | holds | lean | `Gripsack.A.b`; `weaker` |\n"
        )
        claims, issues = check_spec.read_claims(text, "x.md")
        self.assertEqual(issues, [])
        self.assertEqual([(c.id, c.kind) for c in claims], [("XY-1", "type"), ("T5", "lean")])
        self.assertEqual(check_spec.primary(claims[1].evidence), ["Gripsack.A.b"])

    def test_code_paths_resolve_against_the_named_crate(self):
        text = (
            "## Code\n\n`gripsack-kernel`: `a.rs` (`decide`), `b/`. `gripsack-engine`: `c/d.rs`. "
            "Model: `models/M.tla`. Driver: `gripsack-engine::lock::infer`.\n\n`gripsack-host`: `ignored.rs`.\n\n## Next\n"
        )
        self.assertEqual(check_spec.code_paths(text), [
            "crates/gripsack-kernel/src/a.rs", "crates/gripsack-kernel/src/b/",
            "crates/gripsack-engine/src/c/d.rs", "models/M.tla",
        ])

    def test_lean_names_follow_namespaces(self):
        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch)
            (root / "proofs" / "Kernel").mkdir(parents=True)
            (root / "proofs" / "Kernel" / "A.lean").write_text(
                "namespace Gripsack.Kernel\ntheorem Id.same_spec (a : Nat) : True := trivial\n"
                "@[simp] theorem top : True := trivial\nend Gripsack.Kernel\ntheorem outside : True := trivial\n"
            )
            (root / "proofs" / "Extracted").mkdir()
            (root / "proofs" / "Extracted" / "B.lean").write_text("theorem generated : True := trivial\n")
            self.assertEqual(check_spec.lean_theorems(root),
                             {"Gripsack.Kernel.Id.same_spec", "Gripsack.Kernel.top", "outside"})


class Rules(unittest.TestCase):
    def test_the_clean_scratch_tree_passes(self):
        with tempfile.TemporaryDirectory() as scratch:
            check_spec.scratch_tree(Path(scratch))
            self.assertEqual(check_spec.check(Path(scratch)), [])

    def test_every_planted_violation_is_reported(self):
        for label, mutate, needle in check_spec.CASES:
            with self.subTest(label), tempfile.TemporaryDirectory() as scratch:
                root = Path(scratch)
                check_spec.scratch_tree(root)
                mutate(root)
                issues = check_spec.check(root)
                self.assertTrue(any(needle in issue for issue in issues), issues)

    def test_a_report_names_the_file_and_the_claim(self):
        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch)
            check_spec.scratch_tree(root)
            (root / "proofs" / "Audit.lean").write_text("def claims : List Name := [\n]\n")
            issues = check_spec.check(root)
            self.assertEqual(len(issues), 1, issues)
            self.assertIn("docs/spec/toy.md:11", issues[0])
            self.assertIn("claim TOY-1", issues[0])

    def test_pending_evidence_is_not_a_failure_and_weaker_evidence_is_not_checked(self):
        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch)
            check_spec.scratch_tree(root)
            # TOY-5 names a theorem that does not exist and is pending; TOY-6's
            # weaker evidence follows a semicolon and may name anything.
            spec = root / "docs/spec/toy.md"
            spec.write_text(spec.read_text().replace("; `crates/gripsack-kernel/tests/toy.rs::runs`", "; `nowhere.rs::none`"))
            self.assertEqual(check_spec.check(root), [])

    def test_no_specs_is_a_failure(self):
        with tempfile.TemporaryDirectory() as scratch:
            self.assertEqual(len(check_spec.check(Path(scratch))), 1)


class Repository(unittest.TestCase):
    def test_the_repository_passes(self):
        self.assertEqual(check_spec.check(SCRIPTS.parent), [])


if __name__ == "__main__":
    unittest.main()
