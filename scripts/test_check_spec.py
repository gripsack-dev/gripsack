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

    def test_a_theorem_reaches_what_it_names_and_the_step_lemmas_it_may_use(self):
        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch)
            (root / "proofs" / "Kernel").mkdir(parents=True)
            (root / "proofs" / "Kernel" / "Base.lean").write_text(
                "namespace Gripsack.Kernel\n@[step]\ntheorem f_spec : True := trivial\n"
                "theorem unrelated : True := trivial\nend Gripsack.Kernel\n"
            )
            (root / "proofs" / "Kernel" / "Top.lean").write_text(
                "import Kernel.Base\nnamespace Gripsack.Kernel.Top\ntheorem g_loop : True := trivial\n"
                "theorem g_spec : True := by\n  step\n  exact g_loop\n"
                "theorem headline : True := g_spec\ntheorem alone : True := trivial\nend Gripsack.Kernel.Top\n"
            )
            reach = check_spec.reach_map(root)
            self.assertEqual(reach["Gripsack.Kernel.Top.headline"], {
                "Gripsack.Kernel.Top.headline", "Gripsack.Kernel.Top.g_spec",
                "Gripsack.Kernel.Top.g_loop", "Gripsack.Kernel.f_spec",
            })
            self.assertEqual(reach["Gripsack.Kernel.Top.alone"], {"Gripsack.Kernel.Top.alone"})

    def test_calibrations_are_read_from_audit_lean(self):
        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch)
            (root / "proofs").mkdir()
            (root / "proofs" / "Audit.lean").write_text(
                "def calibrationSpecs : List ClaimSpec := [\n"
                "  { fn := `gripsack_kernel.a.f,\n"
                "    theorems := [``T.one, ``T.two] },\n"
                "]\n"
                "def modelCalibrationSpecs : List ClaimSpec := [\n"
                "  { fn := `gripsack_kernel.a.g,\n"
                "    theorems := [``T.three] },\n"
                "]\n"
            )
            self.assertEqual(
                check_spec.read_calibrations(root),
                (
                    {
                        "calibrationSpecs:gripsack_kernel.a.f": ("T.one", "T.two"),
                        "modelCalibrationSpecs:gripsack_kernel.a.g": ("T.three",),
                    },
                    [],
                ),
            )

    def test_the_code_table_expands_ranges(self):
        text = "## Codes\n\n| `E05xx` | `E0501` to `E0503`, `W0510` · `E0513` |\n\n## Claims\n`E0999`\n"
        self.assertEqual(check_spec.code_table(text), {"E0501", "E0502", "E0503", "W0510", "E0513"})

    def test_closed_issues_are_read_as_gh_prints_them(self):
        with tempfile.NamedTemporaryFile("w", suffix=".txt") as listed:
            listed.write("12\n#13\n\nnot a number\n")
            listed.flush()
            self.assertEqual(check_spec.read_closed(Path(listed.name)), {"#12", "#13"})


class Rules(unittest.TestCase):
    def test_the_clean_scratch_tree_passes(self):
        with tempfile.TemporaryDirectory() as scratch:
            check_spec.scratch_tree(Path(scratch))
            self.assertEqual(check_spec.check(Path(scratch), check_spec.SCRATCH_CLOSED), [])

    def test_every_planted_violation_is_reported(self):
        for label, mutate, needle in check_spec.CASES:
            with self.subTest(label), tempfile.TemporaryDirectory() as scratch:
                root = Path(scratch)
                check_spec.scratch_tree(root)
                mutate(root)
                issues = check_spec.check(root, check_spec.SCRATCH_CLOSED)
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


class Model(unittest.TestCase):
    """The tables of docs/spec/model.md and the basis, on this repository: a
    hole is known and pending, and the planted ones above are reported."""

    def setUp(self):
        self.root = SCRIPTS.parent
        self.specs = {path.name: path.read_text() for path in (self.root / "docs/spec").glob("*.md")}
        self.claims = {claim.id for name, text in self.specs.items() for claim in check_spec.read_claims(text, name)[0]}
        self.pending, _ = check_spec.read_pending(self.root)

    def holes(self, kind):
        holes, issues = check_spec.model_holes(self.specs, self.claims)
        self.assertEqual(issues, [])
        return {key for key, (_, missing) in holes.items() if missing and key.startswith(kind)}

    def pends(self, kind):
        return {key for key in self.pending if key.startswith(kind)}

    # claim: MODEL-1
    def test_the_sort_graph_is_closed(self):
        self.assertEqual(self.holes("sort:"), self.pends("sort:"))

    # claim: MODEL-2
    def test_every_memory_has_its_commands(self):
        self.assertEqual(self.holes("memory:"), self.pends("memory:"))

    # claim: MODEL-3
    def test_no_remedy_edits_the_state_directory(self):
        found, issues = check_spec.remedies(self.root, self.specs["decisions.md"])
        self.assertEqual(issues, [])
        self.assertEqual({f"remedy:{code}" for code, reasons in found.items() if reasons}, self.pends("remedy:"))
        # What is said of the workspace, the home or a mode is no such remedy.
        for text in ("remove the `[[tool]]` block of `fd`, then run `grip lock`", "run `chmod 700 /state/private`",
                     "move the object aside or remove the workspace entry", "generations are numbered under `generations/`"):
            self.assertIsNone(check_spec.by_hand(f"error[E0001]: x\n |\n = help: {text}\n"))

    # claim: BASIS-3
    def test_the_basis_is_what_the_cli_has(self):
        self.assertEqual(check_spec.basis_drift(self.root, self.specs["cli.md"], self.claims, None), [])


class Repository(unittest.TestCase):
    def test_the_repository_passes(self):
        self.assertEqual(check_spec.check(SCRIPTS.parent), [])


if __name__ == "__main__":
    unittest.main()
