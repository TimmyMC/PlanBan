// Select the next trusted, ready and unblocked issue. Ready means status:ready, or
// status:refined with an admin's thumbs up or rocket reaction.
//
// Usage: node scripts/pick-ready-issue.mjs [NUMBER | --auto]
// Prints "<number>", or nothing when no issue is eligible.
// With a number, checks only that issue and exits 1 with the reason if it fails.
// With --auto, considers only issues with an admin's rocket and prints "GH-<number>", the
// key Clabby uses.
//
// Convenience, NOT a security gate: see docs/agent-pipeline.md for what contains an
// agent. Trusted authors are write collaborators, read live from GitHub.
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { APPROVAL_FIELDS, approved, autoStart } from "../docs/examples/github-live/approved.mjs";

const FIELDS = `number state body createdAt author { login }
  labels(first: 100) { nodes { name } pageInfo { hasNextPage } }
  blockedBy(first: 100) { nodes { state number url } pageInfo { hasNextPage } }
  ${APPROVAL_FIELDS}`;
const PRIORITIES = ["priority:critical", "priority:high", "priority:medium", "priority:low"];

const args = process.argv.slice(2);
const at = args.indexOf("--fixture"); // offline tests replace every GitHub read
const fixture = at < 0 ? null : JSON.parse(readFileSync(args.splice(at, 2)[1], "utf8"));

const autoAt = args.indexOf("--auto");
const auto = autoAt >= 0 && Boolean(args.splice(autoAt, 1));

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
  if (!trusted.has(author.toLowerCase())) return `author ${author} lacks write access.`;
  if (labels.includes("status:in-progress")) return "already in progress.";
  if (!labels.includes("status:ready") && !approved(issue, admins))
    return "not status:ready, and no admin thumbs up or rocket since it was last refined or edited.";
  if (auto && !autoStart(issue, admins)) return "no admin rocket.";
  if (issue.blockedBy.pageInfo.hasNextPage) return "incomplete blockers.";
  const blockers = openBlockers(source, issue);
  return blockers.length ? `blocked by ${blockers.join(", ")}.` : null;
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
  for (const issue of candidates) {
    if (!issue) throw new Error(`cannot read #${target}`);
    const reason = rejection(source, trusted, admins, issue);
    if (!reason) {
      console.log(auto ? `GH-${issue.number}` : issue.number);
      break;
    }
    console.error(`${target ? "REJECTED" : "skipped"} #${issue.number}: ${reason}`);
    if (target) process.exitCode = 1;
  }
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}
