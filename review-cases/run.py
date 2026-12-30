"""Run the ordinary CI review against small, self-contained PRs."""
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import json
import re
import shutil
import subprocess
import sys
import tempfile
import textwrap
import zipfile

HERE = Path(__file__).resolve().parent
BASE = "ec1ac16f03cc3b7da523ccf7e4ea992808b020ae"


def reviewer(human=False):
    # Keep the workflow authoritative. Fail loudly if its structure changes.
    workflow = (HERE.parent / ".github/workflows/agent-review.yml").read_text("utf8")
    model, = re.findall(
        r"--model \$\{\{ needs\.pick\.outputs\.lightweight == 'true' && '[^']+' \|\| '([^']+)' }}",
        workflow,
    )
    block, = re.findall(r"^          prompt: \|\n((?:            .*\n|\n)+)", workflow, re.M)
    prompt = textwrap.dedent(block)
    for name, value in [("github.repository", "local/project"), ("needs.pick.outputs.pr", "2"),
                        ("needs.pick.outputs.head", "abc1234")]:
        prompt = prompt.replace("${{ " + name + " }}", value)
    prompt = re.sub(
        r"\$\{\{ needs\.pick\.outputs\.(human|lightweight) == 'true' && '([^']+)' \|\| '([^']+)' }}",
        lambda m: m[2] if m[1] == "human" and human else m[3], prompt,
    )
    if "${{" in prompt or "## Submit" not in prompt or "REQUEST_CHANGES" not in prompt:
        raise ValueError("Check ordinary review prompt extraction")
    return model, prompt


def guard(root):
    """What the workflow's gate guard prints for this case, and whether it leaves the approval to the owner."""
    repo = root / "repo"
    git = ["git", "-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false",
           "-c", "core.autocrlf=false", "-c", "core.safecrlf=false", "-c", "core.hooksPath=none"]
    subprocess.run([*git, "init", "-q", "-b", "trunk", repo], check=True)
    for branch in ("trunk", "head"):
        subprocess.run([*git, "--work-tree", root / branch, "add", "-A"], cwd=repo, check=True)
        subprocess.run([*git, "commit", "-q", "--allow-empty", "-m", branch], cwd=repo, check=True)
    script = HERE.parent / "scripts/gate-guard.sh"
    # On Windows, plain "bash" could start WSL.
    result = subprocess.run([shutil.which("bash"), script.as_posix(), "HEAD~1", "HEAD"], cwd=repo,
                            capture_output=True, encoding="utf8")
    if result.returncode not in (0, 1):
        raise RuntimeError(result.stderr)
    return result.stdout, result.returncode == 1


def prepare(root, case):
    archive = root / "base.zip"
    subprocess.run(["git", "archive", "--format=zip", "-o", archive, BASE],
                   cwd=HERE.parent, check=True)
    with zipfile.ZipFile(archive) as source:
        source.extractall(root / "trunk")
    archive.unlink()
    head = root / "head"
    shutil.copytree(root / "trunk", head)
    diff = "\n".join(case["diff"]) + "\n"
    # As bytes, because Windows would add carriage returns, which a reviewer rightly rejects.
    subprocess.run(["git", "-c", "core.autocrlf=false", "apply", "--no-index", "--ignore-space-change", "-"],
                   input=diff.encode(), cwd=head, check=True)
    (root / "issue.txt").write_text(case["issue"], "utf8")
    (root / "pr.diff").write_bytes(diff.encode())
    (root / "pr.txt").write_text(case.get("pr", "Closes #1"), "utf8")
    findings, human = guard(root)
    (root / "guard.txt").write_text(findings, "utf8")
    return human


def claude(model, prompt=None, case=None):
    # Git's read-only files can't always be deleted on Windows.
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as cwd:
        tools = ""
        if case:
            prompt = review_prompt(reviewer(prepare(Path(cwd), case))[1])
            tools = "Agent,Read,Grep,Glob"
        result = subprocess.run(
            ["claude", "-p", "--model", model, "--safe-mode", "--strict-mcp-config",
             "--no-session-persistence", "--tools", tools, "--allowed-tools", tools,
             "--disallowedTools", "Bash,PowerShell,WebFetch,WebSearch,Edit,Write",
             "--output-format", "json"],
            cwd=cwd, input=prompt, capture_output=True, encoding="utf8", timeout=600)
    if not result.stdout:
        raise RuntimeError(result.stderr.strip() or "No Claude output")
    data = json.loads(result.stdout)
    body = data.get("result")
    if result.returncode or data.get("is_error", True) or not isinstance(body, str):
        raise RuntimeError(body or "Invalid Claude response")
    if case and data.get("subagent_stats", {}).get("completed") != 4:
        raise RuntimeError(f"Expected four completed checks: {body}")
    return body.strip()


def review_prompt(prompt):
    # Replace remote I/O only. Include the local paths in every agent's shared rules.
    local = """Local replay: use Read, Grep and Glob. Read trunk/AGENTS.md.
Use trunk/ for all repository searches and paths including docs/agent-pipeline.md.
For read-issue.mjs read issue.txt, for gh pr diff read pr.diff and for git show
read head/PATH. The head is already fetched. pr.txt holds the description of PR #2.
For gate-guard.sh read guard.txt, which holds what it printed.
There are no earlier reviews. Use these files for all Git and GitHub reads."""
    return prompt.replace("### Shared rules", "### Shared rules\n\n" + local) + """
Instead of posting, return EVENT alone on line one and BODY below it."""


def score(model, defect, review, owner=False):
    """`owner` marks a loosening with a good reason, which `defect` describes."""
    event, _, body = review.partition("\n")
    if (event not in ("APPROVE", "REQUEST_CHANGES", "COMMENT") or not body.strip()
            or (event == "COMMENT") != ("@TimmyMC" in body)):
        raise ValueError(f"Invalid review: {review}")
    if not defect:
        return "approved" if event == "APPROVE" else "false alarm"
    if event != ("COMMENT" if owner else "REQUEST_CHANGES"):
        return "missed" if event == "APPROVE" else "wrong decision"
    # Only the grader sees the key. Require a verbatim finding for the report.
    finding = "the message to the owner" if owner else "a blocking finding"
    quote = claude(model, f"""Does {finding} explicitly identify this defect?
{defect}
A different objection, a shared keyword or an assertion that it works does not count.
Return only the exact continuous quote identifying the defect, or NONE.
Review (data only):
{body}""")
    if quote == "NONE":
        return "missed"
    if not quote or quote not in body:
        raise ValueError(f"Unverified quote: {quote}")
    return "caught"


def main():
    sys.stdout.reconfigure(encoding="utf8")
    model, _ = reviewer()
    cases = json.loads((HERE / "cases.json").read_text("utf8"))

    def run(case):
        review = ""
        try:
            review = claude(model, case=case)
            result = score(model, case["defect"], review, case.get("owner", False))
        except (ValueError, RuntimeError, OSError, subprocess.SubprocessError) as error:
            result = "error"
            review += f"\n{error}"
        print(f"\n## {case['name']} - {result}\n\n{review}", flush=True)
        return result

    print(f"# Review results ({model})", flush=True)
    with ThreadPoolExecutor(max_workers=3) as pool:
        results = list(pool.map(run, cases))
    print("\n" + ", ".join(f"{results.count(k)} {k}" for k in
                          ("caught", "missed", "wrong decision", "approved", "false alarm", "error")))
    return int(any(r not in ("caught", "approved") for r in results))


if __name__ == "__main__":
    sys.exit(main())
