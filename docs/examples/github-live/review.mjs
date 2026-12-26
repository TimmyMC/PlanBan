// Print how far the newest pull request of a branch has come, as Clabby's `[start] review`
// expects it, or nothing if there is none. Only reads from GitHub.
//
// Usage: node review.mjs BRANCH [--fixture FILE]
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";

const FIELDS = "number,state,isCrossRepository,mergeable,reviewDecision,reviews,statusCheckRollup,baseRefName,headRefOid";
// GitHub's own colors for each state of a pull request.
const COLORS = { OPEN: "3fb950", MERGED: "a371f7", CLOSED: "f85149" };
// The owner clears this check by approving the pull request.
const GATE = "Gate integrity";
// This check only repeats the result of the others.
const SUMMARY = "CI complete";
// How long GitHub may take to rerun the gate before that needs a look.
const RERUN_WAIT = 10 * 60_000;
const PASSED = ["SUCCESS", "NEUTRAL", "SKIPPED"];

const [branch, flag, file] = process.argv.slice(2);
const fixture = flag === "--fixture" ? JSON.parse(readFileSync(file, "utf8")) : null;
// Clabby gives up after 30 seconds.
const gh = (...args) => execFileSync("gh", args, { encoding: "utf8", timeout: 25_000, maxBuffer: 32 * 1024 * 1024 });

function fetchPulls() {
  if (fixture) return fixture.pulls;
  return JSON.parse(gh("pr", "list", "--head", branch, "--state", "all", "--limit", "20", "--json", FIELDS));
}

function commitsBehind(pull) {
  if (fixture) return fixture.behind;
  return Number(gh("api", `repos/{owner}/{repo}/compare/${pull.baseRefName}...${pull.headRefOid}`, "--jq", ".behind_by"));
}

// The local branch's commit, or nothing if there is no such branch.
function localCommit() {
  if (fixture) return fixture.local;
  try {
    return execFileSync("git", ["rev-parse", "--verify", "--quiet", `refs/heads/${branch}`], { encoding: "utf8" }).trim();
  } catch {
    return undefined;
  }
}

// GitHub also returns results that a later run of the same check has replaced.
function latestChecks(pull) {
  // A queued run has no start time yet, so it is the newest.
  const started = (check) => (check.startedAt > "0002" ? check.startedAt : "9999");
  const latest = new Map();
  for (const check of pull.statusCheckRollup ?? []) {
    const id = `${check.workflowName ?? ""}/${check.name ?? check.context}`;
    if (!latest.has(id) || started(check) >= started(latest.get(id))) latest.set(id, check);
  }
  // A check run has a status and a conclusion, a commit status only a state.
  return [...latest.values()].map((check) => {
    const done = check.context ? !["PENDING", "EXPECTED"].includes(check.state) : check.status === "COMPLETED";
    const passed = PASSED.includes(check.context ? check.state : check.conclusion);
    const { startedAt, completedAt } = check;
    return { name: check.name ?? check.context, running: !done, failed: done && !passed, startedAt, completedAt };
  });
}

// When the owner approved the current commit, or nothing if that is not their latest decision.
function ownerApproval(pull) {
  const decisions = (pull.reviews ?? []).filter(
    (review) =>
      review.authorAssociation === "OWNER" &&
      review.commit?.oid === pull.headRefOid &&
      ["APPROVED", "CHANGES_REQUESTED", "DISMISSED"].includes(review.state),
  );
  const last = decisions.at(-1);
  return last?.state === "APPROVED" ? last.submittedAt : undefined;
}

function progress(pull) {
  if (pull.state === "MERGED") {
    const local = localCommit();
    // Clabby keeps such a workspace, because the merge may lack some of its work.
    return local && local !== pull.headRefOid ? ["merged, but local commits differ", true] : ["merged", false];
  }
  if (pull.state === "CLOSED") return ["closed without merging", true];
  if (pull.reviewDecision === "CHANGES_REQUESTED") return ["changes requested", true];
  if (pull.mergeable === "CONFLICTING") return ["has conflicts", true];
  const checks = latestChecks(pull);
  const failed = checks.filter((check) => check.failed);
  const running = checks.some((check) => check.running);
  const real = failed.filter((check) => check.name !== SUMMARY);
  if (real.length === 1 && real[0].name === GATE) {
    const approved = Date.parse(ownerApproval(pull));
    if (!approved) return ["needs your approval", true];
    // GitHub reruns the gate by itself, but only once the other checks are done.
    const since = Math.max(approved, ...checks.map((check) => Date.parse(check.completedAt) || 0));
    const expected = running || Date.now() - since < RERUN_WAIT;
    if (approved > Date.parse(real[0].startedAt) && expected) return ["checks running", false];
  }
  // While the gate reruns, the summary still has its old result.
  const rerunning = !real.length && checks.some((check) => check.name === GATE && check.running);
  if (failed.length && !rerunning) return [`failed: ${failed.map((check) => check.name).join(", ")}`, true];
  if (running) return ["checks running", false];
  // GitHub's own decision: a review job can pass without giving a verdict.
  if (pull.reviewDecision !== "APPROVED") return ["waiting for review", false];
  if (commitsBehind(pull) > 0) return ["behind trunk", false];
  return ["approved", false];
}

try {
  if (!branch) throw new Error("expected a branch");
  // Anyone can open a pull request from a fork, with any branch name.
  const own = fetchPulls().filter((pull) => !pull.isCrossRepository);
  const newest = own.sort((a, b) => b.number - a.number)[0];
  if (newest) {
    const [text, attention] = progress(newest);
    console.log(JSON.stringify({ text: `#${newest.number} ${text}`, attention, color: COLORS[newest.state] }));
  }
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}
