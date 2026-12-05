"""The verdict of scripts/tauten_planted.py on runs it must refuse."""
import json
import unittest

import tauten_planted as planted


def lines(found):
    return "\n".join(json.dumps({"id": rule, "crate": crate, "file": file, "severity": "error"})
                     for rule, crate, file in found) + '\n{"not_run":[],"reason":"none"}\n'


class Verdict(unittest.TestCase):
    def test_the_planted_run_passes(self):
        self.assertEqual(planted.verdict(1, planted.findings(lines(planted.EXPECTED))), [])

    def test_a_rule_not_reported_fails(self):
        found = planted.findings(lines(planted.EXPECTED - {next(iter(sorted(planted.EXPECTED)))}))
        self.assertEqual(len(planted.verdict(1, found)), 1)

    def test_a_finding_not_planted_fails(self):
        extra = planted.EXPECTED | {("TAU-D001", "planted-model", "model/src/lib.rs")}
        self.assertTrue(planted.verdict(1, planted.findings(lines(extra))))

    def test_a_clean_or_broken_exit_fails(self):
        for status in (0, 2):
            self.assertTrue(planted.verdict(status, planted.findings(lines(planted.EXPECTED))))


if __name__ == "__main__":
    unittest.main()
