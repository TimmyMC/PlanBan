// Select the next trusted, ready and unblocked issue. Ready means status:ready, or
// status:refined with an admin's thumbs up or rocket reaction.
//
// Usage: node scripts/pick-ready-issue.mjs [NUMBER | --auto [--running KEY BRANCH WORKTREE]...]
// Prints "<number>", or nothing when no issue is eligible.
// With a number, checks only that issue and exits 1 with the reason if it fails.
// With --auto, considers only issues with an admin's rocket and prints "GH-<number>", the
// key Clabby uses. Each --running names an issue under way: one that is likely to change
// the same files is skipped. This plans what starts, and never limits what an agent edits.
//
// Convenience, NOT a security gate: see docs/agent-pipeline.md for what contains an
// agent. Trusted authors are write collaborators, read live from GitHub, and this
// repository's own workflows, but only with an admin's reaction.
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { reassess } from "./reassess.mjs";
import { APPROVAL_FIELDS, approved, autoStart } from "../docs/examples/github-live/approved.mjs";

const FIELDS = `number state title body createdAt author { __typename login }
  labels(first: 100) { nodes { name } pageInfo { hasNextPage } }
  blockedBy(first: 100) { nodes { state number url } pageInfo { hasNextPage } }
  ${APPROVAL_FIELDS}`;
const PRIORITIES = ["priority:critical", "priority:high", "priority:medium", "priority:low"];

const args = process.argv.slice(2);
const at = args.indexOf("--fixture"); // offline tests replace every GitHub read
const fixture = at < 0 ? null : JSON.parse(readFileSync(args.splice(at, 2)[1], "utf8"));
const reviewAt = args.indexOf("--reassess");
const reviewer = reviewAt < 0 ? null : args.splice(reviewAt, 2)[1];

const autoAt = args.indexOf("--auto");
const auto = autoAt >= 0 && Boolean(args.splice(autoAt, 1));
// Board reports carry the same first pick, plus explanations for skipped starts.
const report = auto && ["--report", "--full"].includes(args[0]) && args.shift();
const short = (key) => key.replace(/^GH-/, "#");

const running = [];
for (let i; (i = args.indexOf("--running")) >= 0; ) {
  const [, key, branch, worktree] = args.splice(i, 4);
  running.push({ key, branch, worktree });
}

const gh = (...a) => execFileSync("gh", a, { encoding: "utf8", maxBuffer: 32 * 1024 * 1024 });
const github = () => {
  const repo = JSON.parse(gh("repo", "view", "--json", "nameWithOwner")).nameWithOwner;
  const [owner, name] = repo.split("/");
  const query = (q, ...vars) =>
    JSON.parse(gh("api", "graphql", "-f", `query=${q}`, "-f", `owner=${owner}`, "-f", `name=${name}`, ...vars)).data
      .repository;
  const logins = (permission) =>
    gh("api", "--paginate", `repos/${repo}/collaborators?permission=${permission}`, "--jq", ".[].login")
      .split(/\s+/)
      .filter(Boolean);
  return {
    repo,
    collaborators: () => logins("push"),
    admins: () => logins("admin"),
    issue: (n) =>
      query(
        `query($owner:String!,$name:String!,$n:Int!){repository(owner:$owner,name:$name){issue(number:$n){${FIELDS}}}}`,
        "-F",
        `n=${n}`,
      ).issue,
    ready: () => {
      const { issues } = query(
        `query($owner:String!,$name:String!){repository(owner:$owner,name:$name){
          issues(first:100,states:OPEN,labels:["status:ready","status:refined"]){nodes{${FIELDS}} pageInfo{hasNextPage}}}}`,
      );
      if (issues.pageInfo.hasNextPage) throw new Error("more than 100 ready or refined issues");
      return issues.nodes;
    },
    // Anyone can open a pull request from a fork, with any branch name.
    hasOpenPull: (branch) =>
      JSON.parse(gh("pr", "list", "--head", branch, "--state", "open", "--json", "isCrossRepository")).some(
        (pull) => !pull.isCrossRepository,
      ),
  };
};
const offline = () => ({
  repo: fixture.repo,
  collaborators: () => fixture.collaborators,
  admins: () => fixture.admins ?? [],
  issue: (n) => {
    const issue = fixture.issues.find((i) => i.number === n);
    if (!issue) throw new Error(`cannot read #${n}`);
    return issue;
  },
  ready: () => fixture.issues.filter((i) => names(i).some((n) => ["status:ready", "status:refined"].includes(n))),
  hasOpenPull: (branch) => (fixture.openPulls ?? []).includes(branch),
});

const names = (issue) => issue.labels.nodes.map((l) => l.name);
const priority = (issue) => {
  const rank = PRIORITIES.findIndex((p) => names(issue).includes(p));
  return rank < 0 ? 2 : rank; // unlabelled counts as medium
};

/** Text after each "Blocked by", or the section below it when it is a bare heading. */
function blockerText(body) {
  const lines = (body ?? "").split(/\r?\n/);
  return lines.flatMap((line, i) => {
    const [, rest] = line.match(/\bblocked by\b(.*)/i) ?? [];
    if (rest === undefined) return [];
    if (/[\w#]/.test(rest)) return [rest];
    const below = lines.slice(i + 1);
    const end = below.findIndex((l) => /^\s*#{1,6}\s/.test(l));
    return below.slice(0, end < 0 ? undefined : end);
  });
}

function openBlockers(source, issue) {
  const open = issue.blockedBy.nodes.filter((b) => b.state !== "CLOSED").map((b) => b.url ?? `#${b.number}`);
  const refs = blockerText(issue.body).join("\n").matchAll(/(?:https:\/\/github\.com\/)?([\w.-]+\/[\w.-]+)?(?:#|\/(?:issues|pull)\/)(\d+)/g);
  for (const [text, repo, number] of refs) {
    let state = "unknown"; // other repositories and failed lookups stay blocked
    if (!repo || repo.toLowerCase() === source.repo.toLowerCase()) {
      try {
        state = source.issue(Number(number))?.state ?? state;
      } catch {}
    }
    if (state !== "CLOSED") open.push(`${text} (${state.toLowerCase()})`);
  }
  return open;
}

/** Why an issue may not be started, or null when it is eligible. */
function rejection(source, trusted, admins, issue) {
  const labels = names(issue);
  const author = issue.author?.login ?? "ghost";
  if (issue.state !== "OPEN") return "not open.";
  if (issue.labels.pageInfo.hasNextPage) return "incomplete labels.";
  // The type matters: a person could be called github-actions.
  const workflow = issue.author?.__typename === "Bot" && author === "github-actions";
  if (!workflow && !trusted.has(author.toLowerCase())) return `author ${author} lacks write access.`;
  if (labels.includes("status:in-progress")) return "already in progress.";
  if (labels.filter((name) => name.startsWith("status:")).length > 1) return "conflicting statuses.";
  // No guard sees a label that a workflow adds, so status:ready proves nothing on its issue.
  if ((workflow || !labels.includes("status:ready")) && !approved(issue, admins))
    return `${workflow ? "opened by a workflow" : "not status:ready"}, and no admin thumbs up or rocket that still counts. Refining it, or an edit by someone else, cancels one.`;
  if (auto && !autoStart(issue, admins)) return "no admin rocket.";
  if (issue.blockedBy.pageInfo.hasNextPage) return "incomplete blockers.";
  const blockers = openBlockers(source, issue);
  if (report && blockers.length) return { summary: "Waiting for dependencies", detail: blockers.join(", ") };
  return blockers.length ? `blocked by ${blockers.join(", ")}.` : null;
}

/** The paths in backticks under "Likely files", or "Files in scope" in older issues. */
function likelyFiles(issue) {
  const files = [];
  let inside = false;
  for (const line of (issue.body ?? "").split(/\r?\n/)) {
    if (/^#{1,2}\s/.test(line)) inside = /^##\s+(likely files|files in scope)\s*$/i.test(line);
    else if (inside) files.push(...[...line.matchAll(/`([^`\s]+)`/g)].map(([, path]) => path));
  }
  return files;
}

/** Every file that differs from where the branch left trunk, committed or not. */
function changedFiles(worktree) {
  // Without its own .git, git would silently answer for a repository around the folder.
  if (!existsSync(join(worktree, ".git"))) throw new Error("its worktree is missing");
  const git = (...a) =>
    execFileSync("git", ["-C", worktree, ...a, "-z"], { encoding: "utf8", maxBuffer: 32 * 1024 * 1024 })
      .split("\0")
      .filter(Boolean);
  return [
    ...git("diff", "--name-only", "--no-renames", "--merge-base", "origin/trunk"),
    ...git("ls-files", "--others", "--exclude-standard"),
  ];
}

/** The files a running issue occupies, or why another issue can't start beside it. */
function occupied(source, { key, branch, worktree }) {
  try {
    const files = changedFiles(worktree);
    if (source.hasOpenPull(branch)) return { key, files };
    const issue = source.issue(Number(key.replace("GH-", "")));
    const listed = likelyFiles(issue);
    if (!listed.length) return { key, problem: `running ${key} lists no likely files.` };
    return { key, issue, changed: files, files: [...listed, ...files] };
  } catch (error) {
    return { key, problem: `cannot read the files of running ${key}: ${error.message.trim()}` };
  }
}

/** The path two paths have in common, or undefined. A folder covers everything below it. */
function shared(a, b) {
  const [short, long] = a.length < b.length ? [a, b] : [b, a];
  return short === long || long.startsWith(short.replace(/\/?$/, "/")) ? long : undefined;
}

/** Why an eligible issue can't start beside the work under way, or null when it can. */
function conflict(issue, active) {
  if (!active.length) return null;
  const files = likelyFiles(issue);
  if (!files.length) return report
    ? { summary: `Waiting for ${short(active[0].key)}`, detail: "No likely files listed" }
    : `lists no likely files, so it can't start beside running ${active[0].key}.`;
  for (const { key, files: taken, problem } of active) {
    if (problem) return report ? { summary: `Waiting for ${short(key)}`, detail: "Cannot determine files in use" } : problem;
    for (const file of files) {
      const path = taken.map((other) => shared(file, other)).find(Boolean);
      if (path) return report
        ? { summary: `Waiting for ${short(key)} · overlapping files`, detail: path }
        : `shares ${path} with running ${key}.`;
    }
  }
  return null;
}

try {
  const [target] = args;
  if (target && !/^[1-9]\d*$/.test(target)) throw new Error(`not an issue number: ${target}`);
  const source = fixture ? offline() : github();
  const trusted = new Set(source.collaborators().map((l) => l.toLowerCase()));
  const admins = source.admins();
  const candidates = target
    ? [source.issue(Number(target))]
    : source.ready().sort((a, b) => priority(a) - priority(b) || a.createdAt.localeCompare(b.createdAt));
  let active; // read only once an issue could start
  const result = { key: null, waiting: {} };
  const predictions = [];
  const keys = running.map(({ key }) => short(key)).join(", ");
  const capacity = keys ? `Full capacity · ${keys}` : "Automatic starts disabled";
  for (const issue of candidates) {
    if (!issue) throw new Error(`cannot read #${target}`);
    let reason = rejection(source, trusted, admins, issue);
    if (!reason) {
      active ??= running.map((run) => occupied(source, run));
      reason = conflict(issue, active);
      // Only a prediction can be reconsidered. Check every path against actual edits.
      if (reason && reviewer && report === "--report" && active.length === 1 && active[0].issue &&
          !conflict(issue, [{ key: active[0].key, files: active[0].changed }])) {
        predictions.push(issue);
      }
    }
    // A free slot won't clear a dependency or a conflict.
    if (report === "--full") {
      if (!reason) {
        reason = keys
          ? { summary: "Waiting · full capacity", detail: `Running: ${keys}` }
          : { summary: capacity, detail: "No slots configured" };
      } else if (typeof reason === "object") {
        reason.detail += `\n${capacity}`;
      }
    }
    if (!reason) {
      result.key = `GH-${issue.number}`;
      if (!report) console.log(auto ? result.key : issue.number);
      break; // Later blocker lookups must never delay this start.
    }
    if (typeof reason === "object") {
      result.waiting[`GH-${issue.number}`] = reason;
      continue;
    }
    console.error(`${target ? "REJECTED" : "skipped"} #${issue.number}: ${reason}`);
    if (target) process.exitCode = 1;
  }
  if (!result.key && predictions.length) reassess(reviewer, active[0], predictions, result);
  if (report) console.log(JSON.stringify(result));
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}
