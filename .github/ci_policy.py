"""Decisions shared by GitHub Actions and offline workflow tests."""

import json
import os
import re
import subprocess
import sys

ATTEMPT_CAP = 3
OWNER = "@TimmyMC"


def jobs_pass(jobs):
    flags = jobs.get("changes", {}).get("outputs", {})
    filters = {"check": "rust", "test-macos": "rust", "coverage": "rust",
               "board-linux": "rust", "frontend": "frontend", "desktop": "desktop"}
    if any(flags.get(key) not in ("true", "false") for key in filters.values()):
        return False
    expected = {"changes": "success", "secret-scan": "success", "markdown-links": "success"}
    for job, key in filters.items():
        expected[job] = "success" if flags[key] == "true" else "skipped"
    return {name: job["result"] for name, job in jobs.items()} == expected


def no_mac(jobs):
    """Whether GitHub never found a Mac for the tests. It also abandons a job whose machine stops responding,
    which our tests can cause, so the job must not have started in any attempt of this run."""
    if jobs.get("test-macos", {}).get("result") != "abandoned":
        return False
    pages = gh("api", "--paginate", "--slurp",
               "repos/{owner}/{repo}/actions/runs/" + os.environ["GITHUB_RUN_ID"] + "/jobs?filter=all&per_page=100")
    tries = [job["steps"] for page in pages for job in page["jobs"] if job["name"] == "Test (macOS)"]
    return bool(tries) and not any(tries)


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
    """The oldest green PR that wants a review and has no verdict from Claude on its last commit.
    Commits in `tried` are left out, so a review that keeps failing isn't requested in a loop.
    Forks are left out, because a requested run doesn't check who pushed the commit."""
    def reviewed(pr):
        # Unless the guard is known to have passed, an approval may still need the owner.
        guard = {c["conclusion"] for c in pr["statusCheckRollup"] if c.get("name") == "Gate integrity"}
        # `gh pr list` leaves the "[bot]" out of Claude's login.
        reviews = [dict(user={"login": r["author"]["login"] + "[bot]"}, commit_id=r["commit"]["oid"],
                        state=r["state"], body=r["body"]) for r in pr["reviews"]]
        return verdict(reviews, pr["headRefOid"], human=guard != {"SUCCESS"})
    return min((pr["number"] for pr in prs if wants_review(pr) and not pr["isCrossRepository"] and not reviewed(pr)
                and pr["headRefOid"] not in tried and review_ready(pr, pr["headRefOid"])), default=None)


def request_next(tried):
    """The PR and commit to request a review for, if any. A commit whose reviews failed ATTEMPT_CAP times
    goes to the owner instead. agent-review.yml ends the name of each run with the commit.
    A fork could run its own copy of that workflow, but not for these events."""
    fields = ("number,state,isDraft,baseRefName,headRefOid,reviewDecision,labels,author,isCrossRepository,"
              "reviews,statusCheckRollup")
    prs = {pr["number"]: pr for pr in gh("pr", "list", "--state", "open", "--limit", "100", "--json", fields)}
    failed = gh("run", "list", "--workflow", "agent-review.yml", "--status", "failure", "--limit", "300",
                "--json", "databaseId,displayTitle,event,url")
    while number := next_unreviewed(prs.values(), tried):
        head = prs[number]["headRefOid"]
        runs = [run["url"] for run in failed if run["displayTitle"].endswith(head)
                and run["event"] in ("workflow_run", "workflow_dispatch") and not free(run["databaseId"])]
        if len(runs) < ATTEMPT_CAP:
            return number, head
        stop_reviews(str(number), head, runs)
        tried = [*tried, head]
    return None


def free(run):
    """Whether a failed review proved that it used no tokens, as at the usage limit. Trying again costs nothing."""
    jobs = gh("api", f"repos/{{owner}}/{{repo}}/actions/runs/{run}/jobs?per_page=100")["jobs"]
    return any(step["name"] == "Used no tokens" and step["conclusion"] == "success" for job in jobs for step in job["steps"])


def pages(number, path):
    """Everything in a list that belongs to an issue or PR."""
    found = gh("api", "--paginate", "--slurp", "repos/{owner}/{repo}/issues/" + number + path + "?per_page=100")
    return [item for page in found for item in page]


def stop_reviews(number, head, runs):
    """Ask the owner once for each commit."""
    marker = f"<!-- review-stopped {head} -->"
    if any(c["user"]["login"] == "github-actions[bot]" and c["body"].startswith(marker) for c in pages(number, "/comments")):
        return
    # Its output would be taken for the PR to request.
    subprocess.run(["gh", "pr", "comment", number, "--body",
                    f"{marker}\n{OWNER} The review of this version failed {len(runs)} times, so it is no longer "
                    f"requested. To try once more, re-run [the last one]({runs[0]}). A new commit starts the count again."],
                   check=True, stdout=sys.stderr)


def review_ready(pr, head):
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
    return results.get("CI complete") == "SUCCESS"


def only_pins(diff):
    """Whether a diff changes nothing but version numbers, as Dependabot does. Someone else may
    have pushed to its branch."""
    def numbers_aside(lines):
        return sorted(re.sub(r"\b[0-9a-f]{40}\b|\d[\w.+-]*", "0", line) for line in lines)
    files = re.split(r"^diff --git ", diff, flags=re.M)[1:]
    for file in files:
        header, *hunks = re.split(r"^@@ .*\n", file, flags=re.M)
        path = re.match(r"a/(\S+) b/\1\nindex \S+ \d+\n--- .*\n\+\+\+ .*\n$", header)
        if not path or not hunks:  # new, deleted, moved or binary
            return False
        path = path[1]
        if path.endswith(("Cargo.lock", "pnpm-lock.yaml")):
            continue
        lines = [line for hunk in hunks for line in hunk.splitlines()]
        removed, added = ([line[1:] for line in lines if line.startswith(side)] for side in "-+")
        workflow = path.startswith(".github/workflows/")
        if not workflow and not path.endswith(("Cargo.toml", "package.json", "rust-toolchain.toml")):
            return False
        if workflow and not all(re.match(r"\s*(- )?uses: \S+@", line) for line in removed + added):
            return False
        if numbers_aside(removed) != numbers_aside(added):
            return False
    return bool(files)


def verdict(reviews, head, human):
    """Claude's decision on this commit. A comment only counts when it asks the owner to decide.
    `human` means that the gate guard leaves the approval to the owner."""
    for review in reversed(reviews):
        if review["user"]["login"] != "claude[bot]" or review["commit_id"] != head:
            continue
        state = review["state"]
        if state == "DISMISSED":
            return None
        if (state == "CHANGES_REQUESTED" or state == "APPROVED" and not human
                or state == "COMMENTED" and OWNER in review["body"]):
            return state
    return None


def gh(*args):
    return json.loads(subprocess.check_output(["gh", *args]))


def review(command, number, head, human):
    pr = gh("pr", "view", number, "--json", "headRefOid,author,statusCheckRollup")
    if pr["headRefOid"] != head:
        if command == "prepare":
            sys.exit("PR head changed before the review")
        # Claude may have reviewed a commit pushed meanwhile. Only the newest one counts.
        head = pr["headRefOid"]
    pages = gh("api", "--paginate", "--slurp", "repos/{owner}/{repo}/pulls/" + number + "/reviews")
    result = verdict([r for page in pages for r in page], head, human == "true")
    if command == "prepare":
        if result:
            print("Already reviewed:", result)
        elif review_ready(pr, head):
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
    # A stale claim is only taken back below, so it isn't in the history yet.
    failures = failed_attempts(pages(number, "/events"), pages(number, "/reactions")) + (old == "status:in-progress")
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
    elif sys.argv[1:] == ["pins"]:
        sys.exit(not only_pins(sys.stdin.read()))
    elif sys.argv[1:2] == ["next"]:
        found = request_next(" ".join(sys.argv[2:]).split())
        if found:
            print(*found)
    elif sys.argv[1:2] == ["requeue"]:
        requeue(*sys.argv[2:])
    elif len(sys.argv) > 1:
        review(*sys.argv[1:])
    else:
        jobs = json.load(sys.stdin)
        if no_mac(jobs):
            print("::warning::GitHub had no Mac available, so the tests did not run on macOS.")
            jobs["test-macos"]["result"] = "success"
        if not jobs_pass(jobs):
            sys.exit("Required CI job missing, skipped or unsuccessful. Check Detect changes and job results.")
