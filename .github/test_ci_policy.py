import os
import re
import shutil
import subprocess
import sys
import textwrap
import unittest
from datetime import datetime, timedelta, timezone
from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
from pathlib import Path
from unittest.mock import patch

from check_tokens import problems
from ci_policy import (jobs_pass, next_unreviewed, no_mac, only_pins, request_next, requeue, review, review_ready, verdict, wants_review,
                       wants_trial)


class RequiredJobs(unittest.TestCase):
    def test_only_unaffected_jobs_can_skip(self):
        flags = dict(rust="true", desktop="true", frontend="false")
        jobs = {name: {"result": "success"} for name in
                ("changes", "secret-scan", "markdown-links", "check", "test-macos", "coverage",
                 "board-linux", "desktop")}
        jobs["changes"]["outputs"] = flags
        jobs["frontend"] = {"result": "skipped"}
        self.assertTrue(jobs_pass(jobs))
        for job in jobs:
            for result in ("failure", "cancelled", "skipped", "abandoned"):
                if job == "frontend" and result == "skipped":
                    continue
                with self.subTest(job=job, result=result):
                    self.assertFalse(jobs_pass({**jobs, job: {"result": result}}))
        flags["frontend"] = "true"
        self.assertFalse(jobs_pass(jobs))
        del flags["frontend"]
        self.assertFalse(jobs_pass(jobs))

    def test_only_a_mac_that_github_never_provided_is_forgiven(self):
        def forgiven(result, *steps, name="Test (macOS)"):
            pages = [{"jobs": [{"name": "Lint & test", "steps": []}]}, {"jobs": [{"name": name, "steps": s} for s in steps]}]
            with patch("ci_policy.gh", return_value=pages), patch.dict(os.environ, GITHUB_RUN_ID="1"):
                return no_mac({"test-macos": {"result": result}})
        self.assertTrue(forgiven("abandoned", []))
        self.assertTrue(forgiven("abandoned", [], []))
        for result in ("failure", "cancelled", "skipped", "success"):
            self.assertFalse(forgiven(result, []))
        # A machine that stopped responding during the tests, and a job that can't be found.
        self.assertFalse(forgiven("abandoned", [{"name": "Test"}]))
        # A rerun without a Mac doesn't undo an earlier failure.
        self.assertFalse(forgiven("abandoned", [{"name": "Test"}], []))
        self.assertFalse(forgiven("abandoned"))
        self.assertFalse(forgiven("abandoned", [], name="Renamed"))
        self.assertFalse(no_mac({}))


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

    def test_only_changes_that_a_person_can_see_are_tried(self):
        def wants(title, *paths):
            return wants_trial({"title": title, "files": [{"path": path} for path in paths]})
        self.assertTrue(wants("fix(board): go to the pane", "docs/taste.md", "crates/cli/src/board.rs"))
        self.assertTrue(wants("feat(core)!: keep hidden edits", "crates/core/src/start.rs"))
        self.assertTrue(wants("fixes the documentation of a key", "crates/cli/src/lib.rs"))
        for quiet in ("refactor(cli): split the board", "test(core): cover a crash", "chore(deps): bump tokio"):
            self.assertFalse(wants(quiet, "crates/cli/src/board.rs"))
        self.assertFalse(wants("fix(ci): report tokens", ".github/check_tokens.py"))
        self.assertFalse(wants("fix(cli): wait longer", "crates/cli/tests/cli_blackbox.rs", "ui/src/App.tsx"))

    def test_a_reviewed_pr_does_not_hold_up_the_next_until_it_changes(self):
        def by(login, commit):
            return [dict(author={"login": login}, commit={"oid": commit}, state="CHANGES_REQUESTED", body="")]
        newer = dict(self.PR, number=9)
        self.assertEqual(next_unreviewed([newer, self.PR]), 5)
        self.assertEqual(next_unreviewed([newer, dict(self.PR, reviews=by("claude", "abc"))]), 9)
        for reviews in (by("claude", "old"), by("someone", "abc")):
            self.assertEqual(next_unreviewed([newer, dict(self.PR, reviews=reviews)]), 5)
        self.assertIsNone(next_unreviewed([]))
        fork = dict(self.PR, isCrossRepository=True, labels=[{"name": "agent-review"}])
        self.assertEqual(next_unreviewed([fork, newer]), 9)

    def test_only_a_verdict_stops_requests_for_a_review(self):
        def requested(*reviews, guard="SUCCESS"):
            reviews = [dict(author={"login": "claude"}, commit={"oid": "abc"}, state=state, body=body) for state, body in reviews]
            # Without a name, like a commit status.
            checks = [*self.GREEN, dict(context="other", state="SUCCESS"), dict(name="Gate integrity", conclusion=guard)]
            return next_unreviewed([dict(self.PR, reviews=reviews, statusCheckRollup=checks)]) == 5
        stray, asks, approved = ("COMMENTED", "Fine."), ("COMMENTED", "@TimmyMC Runs fewer sessions."), ("APPROVED", "")
        for reviews in ([stray], [approved, ("DISMISSED", "")]):
            self.assertTrue(requested(*reviews), reviews)
        for reviews in ([asks], [("CHANGES_REQUESTED", "")], [approved], [asks, stray]):
            self.assertFalse(requested(*reviews), reviews)
        # The owner decides what the guard found, or may have found.
        for guard in ("FAILURE", "CANCELLED", ""):
            self.assertTrue(requested(approved, guard=guard), guard)
            self.assertFalse(requested(asks, guard=guard), guard)

    def test_each_waiting_pr_is_requested_once(self):
        prs = [dict(self.PR, number=n, headRefOid=f"head{n}") for n in (3, 1, 2)]
        tried, order = [], []
        while (number := next_unreviewed(prs, tried)) is not None:
            order.append(number)
            tried.append(f"head{number}")
        self.assertEqual(order, [1, 2, 3])
        # A new commit is worth another try.
        self.assertEqual(next_unreviewed([*prs, dict(self.PR, number=1, headRefOid="new")], tried), 1)

    def test_a_commit_whose_reviews_keep_failing_goes_to_the_owner_once(self):
        def run(failures, comments=(), head="abc", event="workflow_run", free="failure"):
            runs = [dict(databaseId=n, displayTitle=f"Agent · review {sha}", url=f"run{n}", event=event)
                    for n, sha in enumerate(failures)]
            prs = [dict(self.PR, headRefOid=head), dict(self.PR, number=9, headRefOid="other")]
            def gh(*args):
                if args[0] != "api":
                    return dict(pr=prs, run=runs)[args[0]]
                if "/jobs" in args[-1]:
                    return {"jobs": [{"steps": []}, {"steps": [dict(name="Used no tokens", conclusion=free)]}]}
                return [[], list(comments)]
            with patch("ci_policy.gh", side_effect=gh), patch("ci_policy.subprocess.run") as post:
                return request_next([]), [call.args[0] for call in post.call_args_list]
        self.assertEqual(run(["abc", "other", "abc", "5"]), ((5, "abc"), []))
        # At the usage limit, or in a fork's own copy of the workflow.
        self.assertEqual(run(["abc"] * 9, free="success"), ((5, "abc"), []))
        self.assertEqual(run(["abc"] * 9, event="pull_request"), ((5, "abc"), []))
        found, [comment] = run(["abc"] * 3)
        self.assertEqual(found, (9, "other"))
        self.assertEqual(comment[:4], ["gh", "pr", "comment", "5"])
        self.assertIn("@TimmyMC", comment[-1])
        self.assertIn("(run0)", comment[-1])
        def said(login, body=comment[-1]):
            return dict(user={"login": login}, body=body)
        self.assertEqual(run(["abc"] * 4, [said("github-actions[bot]")]), ((9, "other"), []))
        # Someone else can't silence it, and an older commit's comment doesn't count.
        for other in (said("someone"), said("github-actions[bot]", comment[-1].replace("abc", "old"))):
            self.assertEqual(len(run(["abc"] * 3, [other])[1]), 1)
        self.assertEqual(run(["abc"] * 3, head="new"), ((5, "new"), []))

    def test_each_review_run_is_named_after_its_commit(self):
        review, following = ((Path(__file__).parent / f"workflows/agent-{name}.yml").read_text(encoding="utf-8")
                             for name in ("review", "next"))
        self.assertIn("\nrun-name: Agent · review ${{ inputs.head || github.event.workflow_run.head_sha || inputs.pr }}\n", review)
        self.assertIn('-f head="$head"', following)
        self.assertIn("- name: Used no tokens\n        if: failure()\n", review)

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

    def test_only_new_version_numbers_get_the_light_review(self):
        def diff(path, old, new, header="index 1234567..89abcde 100644\n"):
            return (f"diff --git a/{path} b/{path}\n{header}--- a/{path}\n+++ b/{path}\n@@ -1,2 +1,2 @@ x\n"
                    f" same\n-{old}\n+{new}\n")
        workflow, pin = ".github/workflows/ci.yml", "      - uses: actions/checkout@v6"
        cargo = diff("Cargo.toml", 'serde = "1.0.0"', 'serde = "1.0.1-rc.2"')
        lock = diff("ui/pnpm-lock.yaml", "one", "another")
        for good in (cargo, cargo + lock, diff(workflow, pin, pin.replace("v6", "v7.0.1")),
                     diff(workflow, f"{pin[:-2]}{'a1' * 20} # v6", f"{pin[:-2]}{'b2' * 20} # v7")):
            self.assertTrue(only_pins(good), good)
        for bad in ("", diff("crates/core/src/template.rs", "a1", "a2"), cargo + diff("scripts/ci.sh", "a 1", "a 2"),
                    diff(workflow, pin, pin.replace("actions/", "evil/")), diff(workflow, "timeout: 10", "timeout: 20"),
                    diff("ui/package.json", '"test": "vitest"', '"test": "true"'),
                    diff("Cargo.toml", "-- a", "-- b"),
                    diff("Cargo.lock", "a", "b", "old mode 100644\nnew mode 100755\nindex 1234567..89abcde\n"),
                    cargo + "diff --git a/x b/x\nnew file mode 100644\nindex 0000000..1234567\n"):
            self.assertFalse(only_pins(bad), bad)

    def test_a_red_job_is_never_ready_for_review(self):
        red = [dict(self.GREEN[0], conclusion="FAILURE"), self.GREEN[1]]
        self.assertFalse(review_ready(dict(self.PR, statusCheckRollup=red), "abc"))

    def test_only_a_verdict_from_the_reviewer_on_this_commit_counts(self):
        review = dict(user={"login": "claude[bot]"}, commit_id="abc", state="APPROVED", body="Fine.")
        asks = dict(review, state="COMMENTED", body="@TimmyMC Runs 10 sessions instead of 20.")
        blocks = dict(review, state="CHANGES_REQUESTED")
        self.assertEqual(verdict([review], "abc", False), "APPROVED")
        for human in (False, True):
            self.assertEqual(verdict([review, blocks], "abc", human), "CHANGES_REQUESTED")
            self.assertEqual(verdict([asks], "abc", human), "COMMENTED")
            for reviews in ([], [dict(review, user={"login": "someone"})], [dict(review, commit_id="old")],
                            # A comment that doesn't ask the owner leaves nobody to decide.
                            [dict(asks, body="Fine.")], [review, dict(review, state="DISMISSED")]):
                self.assertIsNone(verdict(reviews, "abc", human))
        # What the gate guard found is the owner's to approve, whatever Claude says.
        self.assertIsNone(verdict([review], "abc", True))


class InvalidApproval(unittest.TestCase):
    """Runs the reviewer's real verification step, with stand-ins for gh and the policy."""
    FAKES = """
        python3() { [ -n "$RESULT" ] && echo "$RESULT"; }
        gh() {
          case "$*" in
            *dismissals*) echo "DISMISSED $*" ;;
            *'.user.login == "claude[bot]" and .state == "APPROVED"'*) echo 7 ;;
            *'.user.login == "claude[bot]" and .state == "CHANGES_REQUESTED"'*) echo 8 ;;
          esac
        }
    """

    def verify(self, result, human):
        """Its exit code and the reviews it withdrew."""
        workflow = (Path(__file__).parent / "workflows/agent-review.yml").read_text(encoding="utf-8")
        step = re.search(r"- name: Verify the installed App submitted.*?\n +run: \|\n(.*?)\n\n", workflow, re.S)[1]
        env = dict(os.environ, GH_REPO="o/r", PR="5", HEAD_SHA="abc", OWNER="o", HUMAN=human, RESULT=result)
        ran = subprocess.run([shutil.which("bash"), "-c", textwrap.dedent(self.FAKES) + textwrap.dedent(step)], env=env,
                             stdout=subprocess.PIPE, stderr=subprocess.STDOUT, encoding="utf-8")
        return ran.returncode, re.findall("^DISMISSED .*/reviews/(.)/dismissals", ran.stdout, re.M)

    def test_an_approval_that_only_the_owner_may_give_is_withdrawn(self):
        # GitHub would count it, and an approved PR gets no other review.
        self.assertEqual(self.verify("", "true"), (1, ["7"]))
        self.assertEqual(self.verify("", "false"), (1, []))
        self.assertEqual(self.verify("APPROVED", "false"), (0, []))
        # Also when another review on the commit is valid.
        self.assertEqual(self.verify("CHANGES_REQUESTED", "true"), (0, ["7"]))
        self.assertEqual(self.verify("COMMENTED", "true"), (0, ["7", "8"]))


class Requeue(unittest.TestCase):
    BOT = "github-actions[bot]"

    @staticmethod
    def event(at, label, actor="Zlyzart", event="labeled"):
        kind = "Bot" if actor.endswith("[bot]") else "User"
        return dict(event=event, label={"name": label}, actor=dict(login=actor, type=kind), created_at=f"2026-01-{at:02}T00:00:00Z")

    def deferred(self, *days):
        return [self.event(day, "status:deferred") for day in days]

    def reclaimed(self, *days):
        return [e for day in days for e in (self.event(day, "status:in-progress", self.BOT, "unlabeled"),
                                            self.event(day, "status:ready", self.BOT))]

    def run_requeue(self, events, old="status:deferred", reactions=(), broken=None):
        """The new status, and the comments made."""
        def gh(*args):
            if broken and broken in args[-1]:
                raise subprocess.CalledProcessError(1, "gh")
            if args[-1].endswith("/permission"):
                return {"user": {"permissions": {"admin": "/TimmyMC/" in args[-1]}}}
            # Two pages, so that a count can't stop at the first.
            return [events[:1], events[1:]] if args[-1].endswith("/events?per_page=100") else [list(reactions)]
        with patch("ci_policy.gh", side_effect=gh), patch("ci_policy.subprocess.run") as run, redirect_stdout(StringIO()):
            try:
                requeue("5", old)
            except subprocess.CalledProcessError:
                run.assert_not_called()
                raise
        edit, *comments = [call.args[0] for call in run.call_args_list]
        self.assertEqual(edit[:-1], ["gh", "issue", "edit", "5", "--remove-label", old, "--add-label"])
        return edit[-1], [comment[-1] for comment in comments]

    def test_the_third_failure_goes_to_the_operator(self):
        ready = self.event(1, "status:ready", "TimmyMC")
        for days in ((2,), (2, 3)):
            self.assertEqual(self.run_requeue([ready, *self.deferred(*days)]), ("status:ready", []))
            self.assertEqual(self.run_requeue([ready, *self.reclaimed(*days[1:])], "status:in-progress"), ("status:ready", []))
        for events, old in ((self.deferred(2, 3, 4), "status:deferred"), (self.reclaimed(2, 3), "status:in-progress"),
                            (self.deferred(2) + self.reclaimed(3), "status:in-progress"),
                            (self.reclaimed(2, 3) + self.deferred(4), "status:deferred")):
            with self.subTest(events=events):
                status, comments = self.run_requeue([ready, *events], old)
                self.assertEqual(status, "status:needs-decision")
                self.assertEqual(len(comments), 1)
                self.assertIn("status:ready", comments[0])

    def test_a_new_approval_by_an_admin_starts_the_count_again(self):
        failed = self.deferred(1, 2, 4)
        def reaction(content, login="TimmyMC"):
            return dict(content=content, user=dict(login=login, type="User"), created_at="2026-01-03T00:00:00Z")
        self.assertEqual(self.run_requeue([*failed, self.event(3, "status:ready", "TimmyMC")])[0], "status:ready")
        for content in ("+1", "rocket"):
            self.assertEqual(self.run_requeue(failed, reactions=[reaction(content)])[0], "status:ready")
        # Neither the reconciler, an agent nor another reaction approves anything.
        for actor in (self.BOT, "Zlyzart"):
            self.assertEqual(self.run_requeue([*failed, self.event(3, "status:ready", actor)])[0], "status:needs-decision")
        for other in (reaction("heart"), reaction("rocket", "Zlyzart")):
            self.assertEqual(self.run_requeue(failed, reactions=[other])[0], "status:needs-decision")

    def test_an_issue_with_unreadable_history_is_left_alone(self):
        events = [self.event(1, "status:ready", "TimmyMC"), *self.deferred(2)]
        for broken in ("/events", "/reactions", "/permission"):
            with self.subTest(broken=broken), self.assertRaises(subprocess.CalledProcessError):
                self.run_requeue(events, broken=broken)

    def test_the_reconciler_requeues_only_through_the_limit(self):
        workflow = (Path(__file__).parent / "workflows/reconciler.yml").read_text(encoding="utf-8")
        self.assertNotIn("--add-label status:ready", workflow)
        for old in ("status:deferred", "status:in-progress"):
            self.assertIn(f'ci_policy.py requeue "$n" {old} ||', workflow)


class StaleClaims(unittest.TestCase):
    """Runs the reconciler's real step on two old claims, #5 and #6, with a stand-in for gh."""
    FAKES = """
        python3() { echo "CHANGED $*"; }
        gh() {
          case "$1 $2" in
            "issue list") printf '%s 2026-01-01T00:00:00Z\\n' 5 6 ;;
            "issue view") echo Zlyzart ;;
            "issue edit") echo "CHANGED $*" ;;
            "pr list") echo "LOOKUP $*" >&2
                       case "$*" in *"#5"*) eval "$LOOKUP_5" ;; *) echo 0 ;; esac ;;
            "api "*) echo "$WRITE" ;;
          esac
        }
    """

    def reclaim(self, lookup, write="true"):
        """What the step changed, and all it printed."""
        workflow = (Path(__file__).parent / "workflows/reconciler.yml").read_text(encoding="utf-8")
        step = re.search(r"- name: Reclaim stale in-progress claims\n +run: \|\n(.*?)\n\n", workflow, re.S)[1]
        env = dict(os.environ, GH_REPO="o/r", STALE_HOURS="6", LOOKUP_5=lookup, WRITE=write)
        # On Windows, plain "bash" could start WSL.
        ran = subprocess.run([shutil.which("bash"), "-c", textwrap.dedent(self.FAKES) + textwrap.dedent(step)], env=env,
                             stdout=subprocess.PIPE, stderr=subprocess.STDOUT, encoding="utf-8")
        self.assertEqual(ran.returncode, 0, ran.stdout)
        return re.findall("^CHANGED (.*)", ran.stdout, re.M), ran.stdout

    def test_a_failed_pr_lookup_keeps_only_that_claim(self):
        for write in ("true", "false"):
            with self.subTest(write=write):
                changed, output = self.reclaim("echo HTTP 502 >&2; return 1", write)
                self.assertEqual(len(changed), 1, output)
                self.assertRegex(changed[0], r"\b6\b")
                self.assertRegex(output, "(?m)^::warning::.*#5")

    def test_a_claim_without_an_open_pr_is_taken_back(self):
        requeued = [f".github/ci_policy.py requeue {n} status:in-progress" for n in (5, 6)]
        self.assertEqual(self.reclaim("echo 0")[0], requeued)
        routed = [f"issue edit {n} --remove-label status:in-progress --add-label status:needs-decision" for n in (5, 6)]
        self.assertEqual(self.reclaim("echo 0", write="false")[0], routed)

    def test_a_claim_with_an_open_pr_is_kept(self):
        changed, output = self.reclaim("echo 1")
        self.assertEqual(changed, [".github/ci_policy.py requeue 6 status:in-progress"])
        # gh returns only 30 PRs unless told otherwise.
        self.assertIn(" --limit 1000 ", output)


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

    def test_an_empty_or_unset_token_is_missing(self):
        env = {**os.environ, "EMPTY": ""}
        run = subprocess.run([sys.executable, Path(__file__).parent / "check_tokens.py", "EMPTY", "UNSET"],
                             env=env, capture_output=True, text=True, check=True)
        self.assertEqual(run.stdout.splitlines(), ["- **EMPTY** is missing.", "- **UNSET** is missing."])

    def test_workflows_can_find_their_own_open_issue(self):
        # `gh issue list` finds nothing for "app/github-actions", without an error.
        for path in Path(__file__).parent.glob("workflows/*.yml"):
            self.assertNotIn('--author "app/', path.read_text(encoding="utf-8"), path.name)

    def test_an_expiry_date_is_reported_two_weeks_ahead(self):
        for days, expected in ((13, ["- **A** expires on 2026-01-14."]), (15, [])):
            self.assertEqual(self.report({"A": "ghp_x"}, github=(200, self.NOW + timedelta(days=days)))[0], expected)

    def test_an_outage_or_usage_limit_is_not_an_expired_token(self):
        for status in (429, 500, 529):
            self.assertEqual(self.report({"A": "ghp_x", "C": "sk-ant-oat01-x"}, (status, None), (status, None))[0], [])

    def test_a_secret_of_another_kind_is_named_in_the_log_only(self):
        found, log = self.report({"OTHER": "zzzz"})
        self.assertEqual(found, [])
        self.assertIn("OTHER", log)

    def test_every_token_that_a_workflow_uses_is_checked(self):
        exempt = {"GITHUB_TOKEN"}  # made for each run
        files = {path.name: path.read_text(encoding="utf-8")
                 for path in Path(__file__).parent.glob("workflows/*.yml")}
        used = set(re.findall(r"\$\{\{[^}]*secrets\.(\w+)", "".join(files.values()))) - exempt
        command = re.search(r"check_tokens\.py ([A-Z_ ]+) >", files["token-health.yml"])
        self.assertEqual(used, set(command[1].split()))
