"""Publishes the README's numbers to the `badges` branch, as files that shields.io reads."""

import json
import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path

BRANCH = "refs/heads/badges"


def mutation_score(folder, parts):
    """The share of mutants that the tests noticed, in percent. Raises if a part has no result."""
    results = [json.loads((Path(folder) / f"mutants-out-{n}/outcomes.json").read_text(encoding="utf-8"))
               for n in range(parts)]
    noticed = sum(r["caught"] + r["timeout"] for r in results)
    tested = noticed + sum(r["missed"] for r in results)
    if not tested:
        raise ValueError("no mutants were tested")
    return 100 * noticed / tested


def badge(label, percent):
    color = next(color for least, color in ((90, "brightgreen"), (80, "green"), (60, "yellow"), (0, "red"))
                 if percent >= least)
    return {"schemaVersion": 1, "label": label, "message": f"{round(percent)}%", "color": color}


def publish(label, percent, remote="origin", tries=5):
    """Replace one file and keep the others. If another job pushes first, start again from its commit."""
    content = json.dumps(badge(label, percent)) + "\n"
    with tempfile.TemporaryDirectory() as folder:
        who = {f"GIT_{role}_{key}": value for role in ("AUTHOR", "COMMITTER") for key, value in
               (("NAME", "github-actions[bot]"), ("EMAIL", "41898282+github-actions[bot]@users.noreply.github.com"))}
        env = {**os.environ, **who, "GIT_INDEX_FILE": str(Path(folder) / "index")}

        def git(*args, **options):
            return subprocess.run(["git", *args], env=env, check=True, text=True, stdout=subprocess.PIPE,
                                  **options).stdout.strip()
        blob = git("hash-object", "-w", "--stdin", input=content)
        for attempt in range(1, tries + 1):
            parent = git("ls-remote", remote, BRANCH).split("\t")[0]
            if parent:
                git("fetch", "--quiet", "--depth=1", remote, parent)
            git("read-tree", parent or "--empty")
            git("update-index", "--add", "--cacheinfo", f"100644,{blob},{label}.json")
            commit = git("commit-tree", git("write-tree"), *(["-p", parent] if parent else []),
                         "-m", f"{label}: {round(percent)}%")
            try:
                git("push", "--quiet", remote, f"{commit}:{BRANCH}")
                return
            except subprocess.CalledProcessError:
                if attempt == tries:
                    raise
                time.sleep(attempt)


if __name__ == "__main__":
    if sys.argv[1] == "mutation":
        publish("mutation", mutation_score(sys.argv[2], int(sys.argv[3])))
    else:
        publish("coverage", float(sys.argv[2]))
