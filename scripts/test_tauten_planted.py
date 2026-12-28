"""The verdict of scripts/tauten_planted.py on runs it must refuse (tauten 2.0)."""
import json
import unittest

import tauten_planted as planted


def payload(found):
    return json.dumps({
        "ok": not found,
        "error_count": len(found),
        "warning_count": 0,
        "diagnostics": [
            {
                "rule": rule,
                "severity": "error",
                "item": item,
                "span": {"file": file, "line": 1, "col": 1},
                "message": "planted",
            }
            for rule, item, file in found
        ],
    })


class Verdict(unittest.TestCase):
    def test_the_planted_run_passes(self):
        self.assertEqual(planted.verdict(1, planted.findings(payload(planted.EXPECTED))), [])

    def test_a_rule_not_reported_fails(self):
        found = planted.findings(payload(planted.EXPECTED - {next(iter(sorted(planted.EXPECTED)))}))
        self.assertEqual(len(planted.verdict(1, found)), 1)

    def test_a_finding_not_planted_fails(self):
        extra = planted.EXPECTED | {("TAU-S050", "planted_model::ambient", "model/src/lib.rs")}
        self.assertTrue(planted.verdict(1, planted.findings(payload(extra))))

    def test_a_clean_or_broken_exit_fails(self):
        for status in (0, 2):
            self.assertTrue(planted.verdict(status, planted.findings(payload(planted.EXPECTED))))


if __name__ == "__main__":
    unittest.main()
