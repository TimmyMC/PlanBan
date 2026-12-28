"""Decisions shared by GitHub Actions and offline workflow tests."""

import json
import re
import subprocess
import sys

ATTEMPT_CAP = 3


def jobs_pass(jobs):
    flags = jobs.get("changes", {}).get("outputs", {})
    filters = {"gate-integrity": "any_code", "check": "rust", "coverage": "rust",
               "board-linux": "rust", "frontend": "frontend", "desktop": "desktop"}
    if any(flags.get(key) not in ("true", "false") for key in filters.values()):
        return False
    expected = {"changes": "success", "secret-scan": "success", "markdown-links": "success"}
    for job, key in filters.items():
        expected[job] = "success" if flags[key] == "true" else "skipped"
    return {name: job["result"] for name, job in jobs.items()} == expected


def wants_review(pr):
    """Only collaborators can push a branch here, so those PRs need no label.
    Forks do. Claude can't approve its own PR."""
    author = pr["author"]["login"].lower()
    own = not pr["isCrossRepository"]
    labeled = any(label["name"] == "agent-review" for label in pr["labels"])
    return (pr["state"] == "OPEN" and pr["baseRefName"] == "trunk" and not pr["isDraft"] and author != "app/claude"
            and pr["reviewDecision"] != "APPROVED" and (own or labeled))


def wants_trial(pr):
    """Whether it changes what a person sees or types in the program. Its title names the kind of change."""
    unseen = re.match(r"(build|chore|ci|docs|refactor|style|test)\b", pr["title"])
    return not unseen and any(re.match(r"crates/(cli|core)/(src|migrations)/", f["path"]) for f in pr["files"])


def next_unreviewed(prs, tried=()):
    """The oldest green PR that wants a review and has none from Claude on its last commit.
    Commits in `tried` are left out, so a review that keeps failing isn't requested in a loop."""
    def reviewed(pr):
        return any(r["author"]["login"] == "claude" and r["commit"]["oid"] == pr["headRefOid"]
                   for r in pr["reviews"])
    return min((pr["number"] for pr in prs if wants_review(pr) and not reviewed(pr)
                and pr["headRefOid"] not in tried and review_ready(pr, pr["headRefOid"], advisory=True)), default=None)


def review_ready(pr, head, advisory=False):
    if pr["headRefOid"] != head:
        return False
    checks = pr["statusCheckRollup"]
    ci = [c for c in checks if c.get("workflowName") == "CI complete"]
    scans = [c for c in checks if c.get("workflowName") == "CodeQL"]
    # CodeQL doesn't scan what Dependabot pushes, so waiting for it would never end.
    if not scans and pr["author"]["login"] != "app/dependabot":
        return False
    if any(c["status"] != "COMPLETED" for c in ci + scans):
        return False
    if any(c["conclusion"] != "SUCCESS" for c in scans):
        return False
    results = {c["name"]: c["conclusion"] for c in ci}
    if len(results) != len(ci):
        return False
    if results.get("CI complete") == "SUCCESS":
        return True
    # Owner approval may be the only thing holding up the aggregate.
    return (advisory and results.get("CI complete") == results.get("Gate integrity") == "FAILURE"
            and all(result in ("SUCCESS", "SKIPPED") for name, result in results.items()
                    if name not in ("CI complete", "Gate integrity")))


def verdict(reviews, head, advisory):
    for review in reversed(reviews):
        if review["user"]["login"] != "claude[bot]" or review["commit_id"] != head:
            continue
        state = review["state"]
        if state == "DISMISSED":
            return None
        if state == "CHANGES_REQUESTED" or state == ("COMMENTED" if advisory else "APPROVED"):
            return state
    return None


def gh(*args):
    return json.loads(subprocess.check_output(["gh", *args]))


def review(command, number, head, mode):
    pr = gh("pr", "view", number, "--json", "headRefOid,author,statusCheckRollup")
    if pr["headRefOid"] != head:
        if command == "prepare":
            sys.exit("PR head changed before the review")
        # Claude may have reviewed a commit pushed meanwhile. Only the newest one counts.
        head = pr["headRefOid"]
    pages = gh("api", "--paginate", "--slurp", "repos/{owner}/{repo}/pulls/" + number + "/reviews")
    result = verdict([r for page in pages for r in page], head, mode == "true")
    if command == "prepare":
        if result:
            print("Already reviewed:", result)
        elif review_ready(pr, head, advisory=mode == "true"):
            print("ready")
        else:
            print("Waiting for successful CI and CodeQL")
    elif not result:
        sys.exit("No matching Claude review on " + head + ". Check the App permissions and OAuth token.")
    else:
        print(result)


def is_admin(login):
    return gh("api", "repos/{owner}/{repo}/collaborators/" + login + "/permission")["user"]["permissions"]["admin"]


def failed_attempts(events, reactions):
    """How often an issue was deferred, or the reconciler took back its claim, since an admin last approved it."""
    approvals = [(e["created_at"], e["actor"]) for e in events
                 if e["event"] == "labeled" and e["label"]["name"] == "status:ready"]
    approvals += [(r["created_at"], r["user"]) for r in reactions if r["content"] in ("+1", "rocket")]
    # The actor is missing once an account is deleted.
    approved = max((at for at, who in approvals if who and who["type"] == "User" and is_admin(who["login"])), default="")

    def failed(e):
        if e["event"] == "unlabeled":
            return e["label"]["name"] == "status:in-progress" and (e["actor"] or {}).get("login") == "github-actions[bot]"
        return e["event"] == "labeled" and e["label"]["name"] == "status:deferred"
    return sum(failed(e) and e["created_at"] > approved for e in events)


def requeue(number, old):
    """Put a failed issue back to status:ready, or hand it to the operator at the limit.
    If its history can't be read this raises before changing anything, so the next run tries again."""
    def pages(path):
        found = gh("api", "--paginate", "--slurp", "repos/{owner}/{repo}/issues/" + number + path + "?per_page=100")
        return [item for page in found for item in page]

    # A stale claim is only taken back below, so it isn't in the history yet.
    failures = failed_attempts(pages("/events"), pages("/reactions")) + (old == "status:in-progress")
    new = "status:needs-decision" if failures >= ATTEMPT_CAP else "status:ready"
    print(f"#{number}: {failures} failed attempts since its approval, moving it to {new}")
    subprocess.run(["gh", "issue", "edit", number, "--remove-label", old, "--add-label", new], check=True)
    if failures >= ATTEMPT_CAP:
        subprocess.run(["gh", "issue", "comment", number, "--body",
                        f"Stopped after {failures} failed attempts since the last approval. An admin can add "
                        "`status:ready` to try again, improve the issue first, or close it."], check=True)


if __name__ == "__main__":
    if sys.argv[1:] == ["wanted"]:
        sys.exit(not wants_review(json.load(sys.stdin)))
    elif sys.argv[1:] == ["trial"]:
        sys.exit(not wants_trial(json.load(sys.stdin)))
    elif sys.argv[1:2] == ["next"]:
        fields = ("number,state,isDraft,baseRefName,headRefOid,reviewDecision,labels,author,isCrossRepository,"
                  "reviews,statusCheckRollup")
        prs = {pr["number"]: pr for pr in gh("pr", "list", "--state", "open", "--limit", "100", "--json", fields)}
        number = next_unreviewed(prs.values(), " ".join(sys.argv[2:]).split())
        if number:
            print(number, prs[number]["headRefOid"])
    elif sys.argv[1:2] == ["requeue"]:
        requeue(*sys.argv[2:])
    elif len(sys.argv) > 1:
        review(*sys.argv[1:])
    elif not jobs_pass(json.load(sys.stdin)):
        sys.exit("Required CI job missing, skipped or unsuccessful. Check Detect changes and job results.")
