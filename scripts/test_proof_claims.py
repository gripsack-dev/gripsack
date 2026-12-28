"""Unit tests for scripts/proof_claims.py: Rust names from the translation's
paths, the audit lines it reads, and the result lines it prints."""
import importlib.util
from pathlib import Path
import tempfile
import unittest
from unittest import mock

import proof_claims

AUDIT = """\
AXIOMS Gripsack.Kernel.Glob.matches_total: [propext]
AXIOMS Gripsack.Kernel.Glob.step_spec: [propext]
info: Audit.lean:200:0: SUBJECT Gripsack.Kernel.Glob.matches_total gripsack_kernel.glob.matches
TOTAL Gripsack.Kernel.Glob.matches_total gripsack_kernel.glob.matches
SUBJECT Gripsack.Kernel.Glob.step_spec gripsack_kernel.glob.step
AXIOM_AUDIT ok: 2 theorems
"""


class Names(unittest.TestCase):
    def test_paths_split_outside_impl_braces(self):
        self.assertEqual(proof_claims.split_path("a::{a::b::T}::f"), ["a", "{a::b::T}", "f"])

    def test_rust_names_drop_the_crate_and_the_file_module(self):
        file = "crates/gripsack-kernel/src/block.rs"
        self.assertEqual(proof_claims.rust_name("gripsack_kernel::block::trimmed", file), "trimmed")
        self.assertEqual(proof_claims.rust_name(
            "gripsack_kernel::block::{gripsack_kernel::block::Newline}::same", file), "Newline::same")


class Audit(unittest.TestCase):
    def test_reads_subjects_totals_and_audited_theorems(self):
        audit = proof_claims.read_audit(AUDIT)
        self.assertEqual(audit.total, {"Gripsack.Kernel.Glob.matches_total": "gripsack_kernel.glob.matches"})
        self.assertEqual(audit.subject["Gripsack.Kernel.Glob.step_spec"], "gripsack_kernel.glob.step")
        self.assertIn("Gripsack.Kernel.Glob.step_spec", audit.audited)

    def test_an_audit_that_did_not_pass_is_refused(self):
        with self.assertRaises(SystemExit):
            proof_claims.read_audit(AUDIT.replace("AXIOM_AUDIT ok", "AXIOM_AUDIT failed"))

    def test_lines_report_only_audited_theorems_and_the_claims_own_total(self):
        claims = """version = 2
[gate]
command = ["sh", "proofs/run.sh"]
[[claim]]
crate = "gripsack-kernel"
file = "crates/gripsack-kernel/src/glob.rs"
function = "matches"
lean = "gripsack_kernel.glob.matches"
theorems = ["Gripsack.Kernel.Glob.matches_total", "Gripsack.Kernel.Glob.missing"]
total = "Gripsack.Kernel.Glob.matches_total"
mutants = ["m"]
"""
        with mock.patch.object(proof_claims, "CLAIMS") as path:
            path.read_text.return_value = claims
            lines = proof_claims.result_lines(proof_claims.read_audit(AUDIT))
        self.assertEqual(lines, [
            'TAUTEN-PROOFS {"theorem": "Gripsack.Kernel.Glob.matches_total", "status": "ok", "axioms": ["propext"]}',
            'TAUTEN-PROOFS {"total": "Gripsack.Kernel.Glob.matches_total", "function": "gripsack_kernel.glob.matches"}',
        ])


class SplitTranslation(unittest.TestCase):
    def test_functions_scans_nested_split_modules(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            nested = root / "GripsackKernel"
            nested.mkdir()
            (root / "GripsackKernel.lean").write_text("module\npublic import Extracted.GripsackKernel.Glob\n")
            (nested / "Glob.lean").write_text(
                "/-- [gripsack_kernel::glob::matches]\n"
                "    Source: 'crates/gripsack-kernel/src/glob.rs', lines 10:0-20:1\n"
                "    Visibility: public -/\n"
                "def glob.matches : Result Bool := ok true\n"
            )
            with mock.patch.object(proof_claims, "EXTRACTED", root):
                found = proof_claims.functions()
        self.assertIn("gripsack_kernel::glob::matches", found)
        self.assertEqual(found["gripsack_kernel::glob::matches"].function, "matches")

    def test_split_self_test_passes(self):
        spec = importlib.util.spec_from_file_location("gripsack_proof_split", proof_claims.PROOFS / "split.py")
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        module.self_test()


if __name__ == "__main__":
    unittest.main()
