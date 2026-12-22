// Exit 0 only when a merged pull request's final commit is exactly this one. A squash
// merge leaves no other trace of the branch, and a later local commit will not match.
import { execFileSync } from "node:child_process";

const [head = ""] = process.argv.slice(2);
try {
  if (!/^[0-9a-f]{40}$/.test(head)) throw new Error("expected a full commit ID");
  const pulls = JSON.parse(execFileSync("gh", ["api", `repos/{owner}/{repo}/commits/${head}/pulls`], { encoding: "utf8" }));
  process.exitCode = pulls.some((pull) => pull.merged_at && pull.head.sha === head) ? 0 : 1;
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}
