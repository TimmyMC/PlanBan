"""Decisions shared by GitHub Actions and offline workflow tests."""

import json
import subprocess
import sys


def jobs_pass(jobs):
    flags = jobs.get("changes", {}).get("outputs", {})
    filters = {"gate-integrity": "any_code", "check": "rust", "coverage": "rust",
               "frontend": "frontend", "desktop": "desktop"}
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


if __name__ == "__main__":
    if sys.argv[1:] == ["wanted"]:
        sys.exit(not wants_review(json.load(sys.stdin)))
    elif sys.argv[1:2] == ["next"]:
        fields = ("number,state,isDraft,baseRefName,headRefOid,reviewDecision,labels,author,isCrossRepository,"
                  "reviews,statusCheckRollup")
        prs = {pr["number"]: pr for pr in gh("pr", "list", "--state", "open", "--limit", "100", "--json", fields)}
        number = next_unreviewed(prs.values(), " ".join(sys.argv[2:]).split())
        if number:
            print(number, prs[number]["headRefOid"])
    elif len(sys.argv) > 1:
        review(*sys.argv[1:])
    elif not jobs_pass(json.load(sys.stdin)):
        sys.exit("Required CI job missing, skipped or unsuccessful. Check Detect changes and job results.")
