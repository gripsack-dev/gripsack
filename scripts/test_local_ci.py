#!/usr/bin/env python3
"""Unit tests for scripts/local_ci.py."""
from __future__ import annotations

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import local_ci  # noqa: E402


class LocalCiGatesTest(unittest.TestCase):
    def test_required_gates_exist(self):
        for gate in ("test", "e2e", "audit", "package", "smoke", "proofs", "model"):
            self.assertIn(gate, local_ci.GATES)

    def test_proofs_gate_uses_compose_profile(self):
        self.assertEqual(
            local_ci.GATES["proofs"],
            [["docker", "compose", "--profile", "proofs", "run", "--build", "--rm", "proofs"]],
        )


if __name__ == "__main__":
    unittest.main()
