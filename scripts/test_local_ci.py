#!/usr/bin/env python3
"""Unit tests for scripts/local_ci.py."""
from __future__ import annotations

import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import local_ci  # noqa: E402


class ProofRecordToolVersionTest(unittest.TestCase):
    def test_matching_version_passes(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            dockerfile = root / "Dockerfile"
            record = root / "claims.json"
            dockerfile.write_text("FROM scratch\nARG TAUTEN_VERSION=0.10.1\n")
            record.write_text(json.dumps({"tool": {"name": "cargo-tauten", "version": "0.10.1"}}))
            self.assertIsNone(local_ci.check_proof_record_tool_version(dockerfile, record))

    def test_mismatched_version_fails(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            dockerfile = root / "Dockerfile"
            record = root / "claims.json"
            dockerfile.write_text("ARG TAUTEN_VERSION=0.10.1\n")
            record.write_text(json.dumps({"tool": {"name": "cargo-tauten", "version": "0.10.0"}}))
            error = local_ci.check_proof_record_tool_version(dockerfile, record)
            self.assertIsNotNone(error)
            self.assertIn("0.10.0", error)
            self.assertIn("0.10.1", error)

    def test_missing_arg_fails(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            dockerfile = root / "Dockerfile"
            record = root / "claims.json"
            dockerfile.write_text("FROM scratch\n")
            record.write_text(json.dumps({"tool": {"version": "0.10.1"}}))
            error = local_ci.check_proof_record_tool_version(dockerfile, record)
            self.assertIsNotNone(error)
            self.assertIn("TAUTEN_VERSION", error)


if __name__ == "__main__":
    unittest.main()
