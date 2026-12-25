"""Offline checks for the local reviewer. Run with python -B review-cases/test_run.py."""
import json
from pathlib import Path
import tempfile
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
        prompt = run.review_prompt(instructions)
        self.assertIn("Start three general-purpose agents", prompt)
        self.assertIn("issue.txt", prompt)
        for case in json.loads((run.HERE / "cases.json").read_text("utf8")):
            with self.subTest(case=case["name"]), tempfile.TemporaryDirectory() as cwd:
                root = Path(cwd)
                run.prepare(root, case)
                self.assertEqual((root / "issue.txt").read_text("utf8"), case["issue"])
                path = case["diff"][0].removeprefix("--- a/")
                self.assertNotEqual((root / path).read_bytes(), (root / "head" / path).read_bytes())
                if case["defect"]:
                    self.assertNotIn(case["defect"], prompt)
                    for file in root.rglob("*"):
                        if file.is_file():
                            self.assertNotIn(case["defect"], file.read_text("utf8"))

    @patch("run.subprocess.run")
    def test_requires_all_three_checks_and_rejects_missing_result(self, cli):
        cli.return_value.returncode = 0
        cli.return_value.stdout = '{"is_error":false}'
        with self.assertRaisesRegex(RuntimeError, "Invalid Claude response"):
            run.claude("model", "prompt")
        cli.return_value.stdout = '{"is_error":false,"result":"APPROVE","subagent_stats":{"completed":2}}'
        with patch("run.prepare"), self.assertRaisesRegex(RuntimeError, "three completed"):
            run.claude("model", "prompt", {"issue": "example"})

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
