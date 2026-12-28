// Print how far the newest pull request of each branch has come, as Clabby's `[start] review`
// expects it. An issue without one is left out. Asks GitHub once for all of them, and only reads.
//
// Usage: node review.mjs [KEY BRANCH]... [--fixture FILE]
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { graphql } from "./graphql.mjs";

// GitHub's own colors for each state of a pull request.
const COLORS = { OPEN: "3fb950", MERGED: "a371f7", CLOSED: "f85149" };
// The owner clears this check by approving the pull request, once Claude's review asks for it.
const GATE = "Gate integrity";
// This check only repeats the result of the others.
const SUMMARY = "CI complete";
// How long GitHub may take to rerun the gate before that needs a look.
const RERUN_WAIT = 10 * 60_000;
const PASSED = ["SUCCESS", "NEUTRAL", "SKIPPED"];

const args = process.argv.slice(2);
const at = args.indexOf("--fixture"); // offline tests replace every read
const fixture = at < 0 ? null : JSON.parse(readFileSync(args.splice(at, 2)[1], "utf8"));

const runs = [];
while (args.length) {
  const [key, branch] = args.splice(0, 2);
  runs.push({ key, branch, alias: `r${runs.length}` });
}

// `compare` fails once the branch is deleted, which only matters while the pull request is open.
const pulls = ({ alias, branch }) => `
  ${alias}: pullRequests(headRefName: ${JSON.stringify(branch)}, first: 20, orderBy: {field: CREATED_AT, direction: DESC}) {
    nodes {
      number state isCrossRepository mergeable reviewDecision headRefOid
      baseRef { compare(headRef: ${JSON.stringify(branch)}) { behindBy } }
      reviews(last: 100, states: [APPROVED, CHANGES_REQUESTED, COMMENTED, DISMISSED]) {
        nodes { author { login } authorAssociation state submittedAt commit { oid } }
      }
      own: commits(last: 100) { nodes { commit { oid } } }
      commits(last: 1) { nodes { commit { statusCheckRollup { contexts(first: 100) {
        pageInfo { hasNextPage }
        nodes {
          ... on CheckRun { name status conclusion startedAt completedAt checkSuite { workflowRun { workflow { name } } } }
          ... on StatusContext { context state createdAt }
        }
      } } } } }
    }
  }`;

// The local branch's commit, or nothing if there is no such branch.
function localCommit(branch) {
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
  const started = (check) => {
    const at = check.startedAt ?? check.createdAt;
    return at > "0002" ? at : "9999";
  };
  const contexts = pull.commits.nodes[0]?.commit.statusCheckRollup?.contexts;
  // One of the others may have failed.
  if (contexts?.pageInfo.hasNextPage) throw new Error("more than 100 checks");
  const latest = new Map();
  for (const check of contexts?.nodes ?? []) {
    const id = `${check.checkSuite?.workflowRun?.workflow.name ?? ""}/${check.name ?? check.context}`;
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
  const decisions = (pull.reviews?.nodes ?? []).filter(
    (review) => review.authorAssociation === "OWNER" && review.state !== "COMMENTED" && review.commit?.oid === pull.headRefOid,
  );
  const last = decisions.at(-1);
  return last?.state === "APPROVED" ? last.submittedAt : undefined;
}

// Claude only comments on the current commit when the owner must decide.
function asksOwner(pull) {
  const own = (review) => review.author?.login === "claude" && review.commit?.oid === pull.headRefOid;
  return (pull.reviews?.nodes ?? []).findLast(own)?.state === "COMMENTED";
}

function progress(pull, branch) {
  if (pull.state === "MERGED") {
    const local = localCommit(branch);
    // Being behind is fine: GitHub can update the branch by itself. Otherwise Clabby keeps the
    // workspace, because the merge may lack some of its work.
    const delivered = !local || pull.own.nodes.some(({ commit }) => commit.oid === local);
    return delivered ? ["merged", false] : ["merged, but local commits differ", true];
  }
  if (pull.state === "CLOSED") return ["closed without merging", true];
  if (pull.reviewDecision === "CHANGES_REQUESTED") return ["changes requested", true];
  if (pull.mergeable === "CONFLICTING") return ["has conflicts", true];
  const checks = latestChecks(pull);
  const failed = checks.filter((check) => check.failed);
  const running = checks.some((check) => check.running);
  const real = failed.filter((check) => check.name !== SUMMARY);
  const approved = Date.parse(ownerApproval(pull));
  if (!approved && asksOwner(pull) && real.every((check) => check.name === GATE)) return ["needs your approval", true];
  if (real.length === 1 && real[0].name === GATE) {
    // Claude may still ask for changes instead.
    if (!approved) return [running ? "checks running" : "waiting for review", false];
    // GitHub reruns the gate by itself.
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
  const behind = pull.baseRef?.compare?.behindBy;
  if (behind === undefined) throw new Error("cannot compare it with its base");
  if (behind > 0) return ["behind trunk", false];
  return ["approved", false];
}

function review({ alias, branch }, { repository, errors }) {
  const error = errors.find(({ path }) => path?.[1] === alias && path.at(-1) !== "compare");
  if (error) throw new Error(error.message);
  // Anyone can open a pull request from a fork, with any branch name.
  const own = repository[alias].nodes.filter((pull) => !pull.isCrossRepository);
  const newest = own.sort((a, b) => b.number - a.number)[0];
  if (!newest) return undefined;
  const [text, attention] = progress(newest, branch);
  return { text: `#${newest.number} ${text}`, attention, color: COLORS[newest.state] };
}

try {
  if (!runs.length || !runs.at(-1).branch) throw new Error("expected pairs of an issue key and a branch");
  const answer = fixture ? { errors: [], ...fixture } : graphql(runs.map(pulls).join(""));
  const read = (run) => {
    try {
      return review(run, answer);
    } catch (error) {
      return { error: error.message };
    }
  };
  // JSON leaves out the undefined ones.
  console.log(JSON.stringify(Object.fromEntries(runs.map((run) => [run.key, read(run)]))));
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}
