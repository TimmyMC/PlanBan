import re
import unittest
from datetime import datetime, timedelta, timezone
from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
from pathlib import Path
from unittest.mock import patch

from check_tokens import problems
from ci_policy import jobs_pass, next_unreviewed, review, review_ready, verdict, wants_review


class RequiredJobs(unittest.TestCase):
    def test_only_unaffected_jobs_can_skip(self):
        flags = dict(rust="true", desktop="true", any_code="true", frontend="false")
        jobs = {name: {"result": "success"} for name in
                ("changes", "secret-scan", "markdown-links", "gate-integrity", "check", "coverage", "desktop")}
        jobs["changes"]["outputs"] = flags
        jobs["frontend"] = {"result": "skipped"}
        self.assertTrue(jobs_pass(jobs))
        for job in jobs:
            for result in ("failure", "cancelled", "skipped"):
                if job == "frontend" and result == "skipped":
                    continue
                with self.subTest(job=job, result=result):
                    self.assertFalse(jobs_pass({**jobs, job: {"result": result}}))
        flags["frontend"] = "true"
        self.assertFalse(jobs_pass(jobs))
        del flags["frontend"]
        self.assertFalse(jobs_pass(jobs))


class Reviewer(unittest.TestCase):
    GREEN = [dict(name=name, workflowName=workflow, conclusion="SUCCESS", status="COMPLETED")
             for name, workflow in (("CI complete", "CI complete"), ("Analyze (rust)", "CodeQL"))]
    PR = dict(number=5, state="OPEN", baseRefName="trunk", isDraft=False, reviewDecision="REVIEW_REQUIRED",
              headRefOid="abc", labels=[], author={"login": "Zlyzart"}, isCrossRepository=False, reviews=[],
              statusCheckRollup=GREEN)

    def test_only_forks_need_the_label(self):
        self.assertTrue(wants_review(self.PR))
        self.assertTrue(wants_review({**self.PR, "author": {"login": "app/dependabot"}}))
        fork = dict(self.PR, isCrossRepository=True)
        self.assertFalse(wants_review(fork))
        self.assertTrue(wants_review({**fork, "labels": [{"name": "agent-review"}]}))
        for no in (dict(isDraft=True), dict(state="MERGED"), dict(baseRefName="other"),
                   dict(reviewDecision="APPROVED"), dict(author={"login": "app/claude"})):
            self.assertFalse(wants_review({**self.PR, **no, "labels": [{"name": "agent-review"}]}))

    def test_a_reviewed_pr_does_not_hold_up_the_next_until_it_changes(self):
        def by(login, commit):
            return [dict(author={"login": login}, commit={"oid": commit})]
        newer = dict(self.PR, number=9)
        self.assertEqual(next_unreviewed([newer, self.PR]), 5)
        self.assertEqual(next_unreviewed([newer, dict(self.PR, reviews=by("claude", "abc"))]), 9)
        for reviews in (by("claude", "old"), by("someone", "abc")):
            self.assertEqual(next_unreviewed([newer, dict(self.PR, reviews=reviews)]), 5)
        self.assertIsNone(next_unreviewed([]))

    def test_each_waiting_pr_is_requested_once(self):
        prs = [dict(self.PR, number=n, headRefOid=f"head{n}") for n in (3, 1, 2)]
        tried, order = [], []
        while (number := next_unreviewed(prs, tried)) is not None:
            order.append(number)
            tried.append(f"head{number}")
        self.assertEqual(order, [1, 2, 3])
        # A new commit is worth another try.
        self.assertEqual(next_unreviewed([*prs, dict(self.PR, number=1, headRefOid="new")], tried), 1)

    def test_a_pr_that_is_not_green_does_not_hold_up_the_next(self):
        newer = dict(self.PR, number=9)
        for checks in ([], self.GREEN[:1], [dict(c, conclusion="FAILURE") for c in self.GREEN],
                       [dict(c, status="IN_PROGRESS") for c in self.GREEN]):
            self.assertEqual(next_unreviewed([dict(self.PR, statusCheckRollup=checks), newer]), 9)

    def test_a_commit_pushed_during_the_review_counts_if_claude_reviewed_it(self):
        def run(command, reviewed):
            answers = [dict(headRefOid="new", statusCheckRollup=self.GREEN),
                       [[dict(user={"login": "claude[bot]"}, commit_id=reviewed, state="APPROVED")]]]
            with patch("ci_policy.gh", side_effect=answers), redirect_stdout(StringIO()) as out:
                review(command, "5", "old", "false")
            return out.getvalue().strip()
        self.assertEqual(run("verify", "new"), "APPROVED")
        for command, reviewed in (("verify", "old"), ("prepare", "new")):
            with self.subTest(command=command), self.assertRaises(SystemExit):
                run(command, reviewed)

    def test_wait_for_ci_and_codeql_on_the_selected_head(self):
        ci = dict(name="CI complete", workflowName="CI complete", conclusion="SUCCESS", status="COMPLETED")
        scan = dict(ci, name="Analyze (rust)", workflowName="CodeQL")
        pr = dict(self.PR, statusCheckRollup=[ci, scan])
        self.assertTrue(review_ready(pr, "abc"))
        self.assertFalse(review_ready(pr, "old"))
        for checks in ([], [ci], [scan], [ci, dict(scan, status="IN_PROGRESS")],
                       [ci, dict(scan, conclusion="FAILURE")], [dict(ci, conclusion="SKIPPED"), scan]):
            self.assertFalse(review_ready(dict(pr, statusCheckRollup=checks), "abc"))

    def test_dependabot_does_not_wait_for_a_scan_that_never_runs(self):
        ci, scan = self.GREEN
        pr = dict(self.PR, author={"login": "app/dependabot"})
        self.assertEqual(next_unreviewed([dict(pr, statusCheckRollup=[ci])]), 5)
        # A scan that does run, after someone else pushes, still counts.
        for checks in ([], [scan], [dict(ci, conclusion="FAILURE")], [ci, dict(scan, status="IN_PROGRESS")],
                       [ci, dict(scan, conclusion="FAILURE")]):
            self.assertFalse(review_ready(dict(pr, statusCheckRollup=checks), "abc"))

    def test_only_advisory_review_can_run_while_waiting_for_owner(self):
        def check(name, result, workflow="CI complete"):
            return dict(name=name, workflowName=workflow, conclusion=result, status="COMPLETED")
        checks = [check("CI complete", "FAILURE"), check("Gate integrity", "FAILURE"),
                  check("Lint & test", "SUCCESS"), check("Analyze (rust)", "SUCCESS", "CodeQL")]
        pr = dict(headRefOid="abc", statusCheckRollup=checks)
        self.assertFalse(review_ready(pr, "abc"))
        self.assertTrue(review_ready(pr, "abc", advisory=True))
        checks.append(check("Coverage", "FAILURE"))
        self.assertFalse(review_ready(pr, "abc", advisory=True))

    def test_only_a_verdict_from_the_reviewer_on_this_commit_counts(self):
        review = dict(user={"login": "claude[bot]"}, commit_id="abc", state="APPROVED")
        self.assertEqual(verdict([review], "abc", False), "APPROVED")
        self.assertEqual(verdict([review, dict(review, state="CHANGES_REQUESTED")],
                                 "abc", False), "CHANGES_REQUESTED")
        for reviews in ([], [dict(review, user={"login": "someone"})],
                        [dict(review, commit_id="old")], [dict(review, state="COMMENTED")],
                        [review, dict(review, state="DISMISSED")]):
            self.assertIsNone(verdict(reviews, "abc", False))
        self.assertIsNone(verdict([review], "abc", True))
        self.assertEqual(verdict([dict(review, state="COMMENTED")], "abc", True), "COMMENTED")


class Tokens(unittest.TestCase):
    NOW = datetime(2026, 1, 1, tzinfo=timezone.utc)

    def report(self, secrets, github=(200, None), claude=(200, None)):
        with redirect_stderr(StringIO()) as log:
            found = list(problems(secrets, self.NOW, lambda _: github, lambda _: claude))
        for value in secrets.values():
            self.assertNotIn(value, "".join(found) + log.getvalue())
        return found, log.getvalue()

    def test_each_kind_of_token_is_reported_when_it_stops_working(self):
        for value in ("ghp_x", "github_pat_x", "gho_x"):
            self.assertEqual(self.report({"A": value}, github=(401, None))[0], ["- **A** no longer works."])
            self.assertEqual(self.report({"A": value}, claude=(401, None))[0], [])
        self.assertEqual(self.report({"C": "sk-ant-oat01-x"}, claude=(401, None))[0], ["- **C** no longer works."])

    def test_an_expiry_date_is_reported_two_weeks_ahead(self):
        for days, expected in ((13, ["- **A** expires on 2026-01-14."]), (15, [])):
            self.assertEqual(self.report({"A": "ghp_x"}, github=(200, self.NOW + timedelta(days=days)))[0], expected)

    def test_an_outage_or_usage_limit_is_not_an_expired_token(self):
        for status in (429, 500, 529):
            self.assertEqual(self.report({"A": "ghp_x", "C": "sk-ant-oat01-x"}, (status, None), (status, None))[0], [])

    def test_a_secret_of_another_kind_is_named_in_the_log_only(self):
        found, log = self.report({"CODECOV": "zzzz"})
        self.assertEqual(found, [])
        self.assertIn("CODECOV", log)

    def test_every_token_that_a_workflow_uses_is_checked(self):
        # GITHUB_TOKEN is made for each run, and Codecov's upload token has no expiry date.
        exempt = {"GITHUB_TOKEN", "CODECOV_TOKEN"}
        files = {path.name: path.read_text(encoding="utf-8")
                 for path in Path(__file__).parent.glob("workflows/*.yml")}
        used = set(re.findall(r"\$\{\{[^}]*secrets\.(\w+)", "".join(files.values()))) - exempt
        command = re.search(r"check_tokens\.py ([A-Z_ ]+) >", files["token-health.yml"])
        self.assertEqual(used, set(command[1].split()))
