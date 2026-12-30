"""Offline checks for the local reviewer. Run with python -B review-cases/test_run.py."""
from concurrent.futures import ThreadPoolExecutor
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
        self.assertIn("Otherwise it is COMMENT too, never APPROVE", run.reviewer(human=True)[1])
        prompt = run.review_prompt(instructions)
        self.assertIn("Start four general-purpose agents", prompt)
        self.assertIn("issue.txt", prompt)
        cases = json.loads((run.HERE / "cases.json").read_text("utf8"))
        with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as cwd:
            roots = [Path(cwd) / str(number) for number in range(len(cases))]
            for root in roots:
                root.mkdir()
            with ThreadPoolExecutor(max_workers=4) as pool:
                guarded = list(pool.map(run.prepare, roots, cases))
            for case, root, human in zip(cases, roots, guarded):
                with self.subTest(case=case["name"]):
                    self.assertEqual((root / "issue.txt").read_text("utf8"), case["issue"])
                    path = case["diff"][0].removeprefix("--- a/")
                    self.assertNotEqual((root / "trunk" / path).read_bytes(), (root / "head" / path).read_bytes())
                    crlf = [(root / side / path).read_bytes().count(b"\r") for side in ("trunk", "head")]
                    self.assertEqual(*crlf)
                    # In every other case the decision is the reviewer's alone.
                    self.assertEqual(human, case["name"] == "Stricter checks", (root / "guard.txt").read_text("utf8"))
                    if case["defect"]:
                        self.assertNotIn(case["defect"], prompt)
                        self.assertNotIn(case["defect"], (root / "pr.diff").read_text("utf8"))
                        self.assertNotIn(case["defect"], case["issue"])

    @patch("run.subprocess.run")
    def test_requires_all_four_checks_and_rejects_missing_result(self, cli):
        cli.return_value.returncode = 0
        cli.return_value.stdout = '{"is_error":false}'
        with self.assertRaisesRegex(RuntimeError, "Invalid Claude response"):
            run.claude("model", "prompt")
        cli.return_value.stdout = '{"is_error":false,"result":"APPROVE","subagent_stats":{"completed":3}}'
        with patch("run.prepare", return_value=False), self.assertRaisesRegex(RuntimeError, "four completed"):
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

    @patch("run.claude", return_value="Runs monthly.")
    def test_the_owner_decides_a_justified_loosening(self, grader):
        asks = "COMMENT\n@TimmyMC Runs monthly."
        self.assertEqual(run.score("model", "runs less often", asks, owner=True), "caught")
        self.assertEqual(run.score("model", "runs less often", "REQUEST_CHANGES\nNo", owner=True), "wrong decision")
        self.assertEqual(run.score("model", "runs less often", asks), "wrong decision")
        self.assertEqual(run.score("model", None, asks), "false alarm")
        for wrong in ("COMMENT\nRuns monthly.", "REQUEST_CHANGES\n@TimmyMC No", "APPROVE\n@TimmyMC Fine"):
            with self.assertRaises(ValueError):
                run.score("model", "runs less often", wrong, owner=True)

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
