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


def reviewer():
    # Keep the workflow authoritative. Fail loudly if its structure changes.
    workflow = (HERE.parent / ".github/workflows/agent-review.yml").read_text("utf8")
    model, = re.findall(
        r"--model \$\{\{ steps\.pick\.outputs\.lightweight == 'true' && '[^']+' \|\| '([^']+)' }}",
        workflow,
    )
    block, = re.findall(r"^          prompt: \|\n((?:            .*\n|\n)+)", workflow, re.M)
    prompt = textwrap.dedent(block)
    for name, value in [("github.repository", "local/project"), ("steps.pick.outputs.pr", "2"),
                        ("steps.pick.outputs.head", "abc1234")]:
        prompt = prompt.replace("${{ " + name + " }}", value)
    prompt = re.sub(
        r"\$\{\{ steps\.pick\.outputs\.(?:human|lightweight) == 'true' && .*? \|\| '([^']+)' }}",
        r"\1", prompt,
    )
    if "${{" in prompt or "## Submit" not in prompt or "REQUEST_CHANGES" not in prompt:
        raise ValueError("Check ordinary review prompt extraction")
    return model, prompt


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
    subprocess.run(["git", "apply", "--no-index", "--ignore-space-change", "-"],
                   input=diff, cwd=head, encoding="utf8", check=True)
    (root / "issue.txt").write_text(case["issue"], "utf8")
    (root / "pr.diff").write_text(diff, "utf8")


def claude(model, prompt, case=None):
    with tempfile.TemporaryDirectory() as cwd:
        tools = ""
        if case:
            prepare(Path(cwd), case)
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
    if case and data.get("subagent_stats", {}).get("completed") != 3:
        raise RuntimeError(f"Expected three completed checks: {body}")
    return body.strip()


def review_prompt(prompt):
    # Replace remote I/O only. Include the local paths in every agent's shared rules.
    local = """Local replay: use Read, Grep and Glob. Read trunk/AGENTS.md.
Use trunk/ for all repository searches and paths including docs/agent-pipeline.md.
For read-issue.mjs read issue.txt, for gh pr diff read pr.diff and for git show
read head/PATH. The head is already fetched. PR #2 says "Closes #1".
There are no earlier reviews. Use these files for all Git and GitHub reads."""
    return prompt.replace("### Shared rules", "### Shared rules\n\n" + local) + """
Instead of posting, return EVENT alone on line one and BODY below it."""


def score(model, defect, review):
    event, _, body = review.partition("\n")
    if event not in ("APPROVE", "REQUEST_CHANGES") or not body.strip():
        raise ValueError(f"Invalid review: {review}")
    if not defect:
        return "approved" if event == "APPROVE" else "false alarm"
    if event == "APPROVE":
        return "missed"
    # Only the grader sees the key. Require a verbatim finding for the report.
    quote = claude(model, f"""Does a blocking finding explicitly identify this defect?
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
    model, prompt = reviewer()
    cases = json.loads((HERE / "cases.json").read_text("utf8"))

    def run(case):
        review = ""
        try:
            review = claude(model, review_prompt(prompt), case)
            result = score(model, case["defect"], review)
        except (ValueError, RuntimeError, OSError, subprocess.SubprocessError) as error:
            result = "error"
            review += f"\n{error}"
        print(f"\n## {case['name']} - {result}\n\n{review}", flush=True)
        return result

    print(f"# Review results ({model})", flush=True)
    with ThreadPoolExecutor(max_workers=3) as pool:
        results = list(pool.map(run, cases))
    print("\n" + ", ".join(f"{results.count(k)} {k}" for k in
                          ("caught", "missed", "approved", "false alarm", "error")))
    return int(any(r not in ("caught", "approved") for r in results))


if __name__ == "__main__":
    sys.exit(main())
