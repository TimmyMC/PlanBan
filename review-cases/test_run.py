"""Offline checks for the local reviewer. Run with python -B review-cases/test_run.py."""
import json
import unittest
from unittest.mock import patch

import run


class Replay(unittest.TestCase):
    def test_ordinary_review_uses_workflow_without_answers(self):
        model, instructions = run.reviewer()
        self.assertTrue(model)
        self.assertNotIn("${{", instructions)
        self.assertIn("Follow every section below.", instructions)
        self.assertIn("Otherwise it is APPROVE", instructions)
        for case in json.loads((run.HERE / "cases.json").read_text("utf8")):
            prompt = run.review_prompt(instructions, case)
            self.assertIn(case["issue"], prompt)
            self.assertIn("\n".join(case["diff"]), prompt)
            if case["defect"]:
                self.assertNotIn(case["defect"], prompt)

    @patch("run.claude")
    def test_only_a_matching_blocker_counts(self, grader):
        request = "REQUEST_CHANGES\nLoses the count."
        grader.return_value = "NONE"
        self.assertEqual(run.score("model", "wrong key", request), "missed")
        grader.return_value = "Loses the count."
        self.assertEqual(run.score("model", "count removed", request), "caught")
        grader.return_value = "Invented finding"
        with self.assertRaises(ValueError):
            run.score("model", "count removed", request)

    @patch("run.claude")
    def test_other_verdicts_need_no_grader(self, grader):
        self.assertEqual(run.score("model", None, "APPROVE\nFine"), "approved")
        self.assertEqual(run.score("model", None, "REQUEST_CHANGES\nNo"), "false alarm")
        self.assertEqual(run.score("model", "bug", "APPROVE\nFine"), "missed")
        with self.assertRaises(ValueError):
            run.score("model", "bug", "No verdict")
        grader.assert_not_called()


if __name__ == "__main__":
    unittest.main()
