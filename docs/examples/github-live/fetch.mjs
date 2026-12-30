import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { APPROVAL_FIELDS, adminReacted, approved, hasReaction } from "./approved.mjs";

const query = `
  query($endCursor: String) {
    repository(owner: "TimmyMC", name: "PlanBan") {
      issues(first: 50, after: $endCursor, states: OPEN) {
        pageInfo { hasNextPage endCursor }
        nodes {
          number title url
          labels(first: 100) { nodes { name color } pageInfo { hasNextPage } }
          blockedBy(first: 100) { nodes { state url } pageInfo { hasNextPage } }
          ${APPROVAL_FIELDS}
        }
      }
    }
  }`;

function fetchPages() {
  if (process.argv[2] === "--pages") {
    return JSON.parse(readFileSync(process.argv[3], "utf8"));
  }
  return JSON.parse(execFileSync("gh", [
    "api", "graphql", "--hostname", "github.com", "--paginate", "--slurp", "-f", `query=${query}`,
  ], { encoding: "utf8", maxBuffer: 32 * 1024 * 1024 }));
}

// Offline, any arguments after the pages file are the admins.
let admins;
function fetchAdmins() {
  if (process.argv[2] === "--pages") return process.argv.slice(4);
  return execFileSync("gh", [
    "api", "--hostname", "github.com", "--paginate",
    "repos/TimmyMC/PlanBan/collaborators?permission=admin", "--jq", ".[].login",
  ], { encoding: "utf8" }).split(/\s+/).filter(Boolean);
}

function normalize(issue) {
  const key = `GH-${issue.number}`;
  if (issue.labels.pageInfo.hasNextPage !== false) throw new Error(`${key} has incomplete labels`);
  const names = issue.labels.nodes.map(({ name }) => name);
  const labels = issue.labels.nodes.map(({ name, color }) => (color ? { name, color } : name));
  const statuses = names.filter(name => name.startsWith("status:"));
  // Nobody but the operator can say which of several statuses is right.
  const malformed = statuses.length > 1 || statuses[0] === "status:";
  const row = { key, title: issue.title, url: issue.url, labels };
  if (malformed || (names.includes("roadmap") && statuses.length === 0)) return row;
  if (issue.blockedBy.pageInfo.hasNextPage !== false) throw new Error(`${key} has incomplete blockers`);
  let status = statuses[0]?.slice("status:".length) ?? "unclassified";
  if (status === "refined" && hasReaction(issue)) {
    admins ??= fetchAdmins();
    if (approved(issue, admins)) status = "ready";
    else if (adminReacted(issue, admins)) status = "approve-again";
  }
  // The existing tracker map supports labels but has no dependency field.
  for (const blocker of issue.blockedBy.nodes) {
    if (blocker.state === "CLOSED") continue;
    if (blocker.state !== "OPEN" || !blocker.url) throw new Error(`Unknown blocker on ${key}`);
    const ref = blocker.url
      .replace("https://github.com/TimmyMC/PlanBan/issues/", "GH-")
      .replace(/^https:\/\/github\.com\/(.+)\/issues\//, "$1#");
    labels.push(`blocked by ${ref}`);
  }
  return { ...row, status };
}

try {
  const pages = fetchPages();
  if (!Array.isArray(pages) || !pages.length) throw new Error("Missing GitHub response");
  const rows = pages.flatMap((page, index) => {
    const issues = page.data?.repository?.issues;
    if (page.errors?.length || issues?.pageInfo?.hasNextPage !== (index < pages.length - 1)) {
      throw new Error(`Incomplete GitHub page ${index + 1}`);
    }
    return issues.nodes.map(normalize);
  });
  // Emit only after validating the entire response, before Clabby can upsert any rows.
  console.log(JSON.stringify({
    issues: rows.filter(({ status }) => status),
    // Open issues without a place on the board, newest first.
    others: rows.filter(({ status }) => !status).sort((a, b) => b.key.slice(3) - a.key.slice(3)),
  }));
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}
