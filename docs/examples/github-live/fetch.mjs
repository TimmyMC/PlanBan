import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";

const query = `
  query($endCursor: String) {
    repository(owner: "TimmyMC", name: "PlanBan") {
      issues(first: 50, after: $endCursor, states: OPEN) {
        pageInfo { hasNextPage endCursor }
        nodes {
          number title url
          labels(first: 100) { nodes { name } pageInfo { hasNextPage } }
          blockedBy(first: 100) { nodes { state url } pageInfo { hasNextPage } }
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

function normalize(issue) {
  const key = `GH-${issue.number}`;
  if (issue.labels.pageInfo.hasNextPage !== false || issue.blockedBy.pageInfo.hasNextPage !== false) {
    throw new Error(`${key} has incomplete labels or blockers`);
  }
  const labels = issue.labels.nodes.map(({ name }) => name);
  const statuses = labels.filter(name => name.startsWith("status:"));
  if (statuses.length > 1 || statuses[0] === "status:") {
    throw new Error(`${key} has invalid status labels: ${statuses.join(", ")}`);
  }
  if (labels.includes("roadmap") && statuses.length === 0) return [];
  // The existing tracker map supports labels but has no dependency field.
  for (const blocker of issue.blockedBy.nodes) {
    if (blocker.state === "CLOSED") continue;
    if (blocker.state !== "OPEN" || !blocker.url) throw new Error(`Unknown blocker on ${key}`);
    labels.push(`clabby:blocked-by:${blocker.url}`);
  }
  return [{
    key,
    title: issue.title,
    url: issue.url,
    status: statuses[0]?.slice("status:".length) ?? "unclassified",
    labels,
  }];
}

try {
  const pages = fetchPages();
  if (!Array.isArray(pages) || !pages.length) throw new Error("Missing GitHub response");
  const rows = pages.flatMap((page, index) => {
    const issues = page.data?.repository?.issues;
    if (page.errors?.length || issues?.pageInfo?.hasNextPage !== (index < pages.length - 1)) {
      throw new Error(`Incomplete GitHub page ${index + 1}`);
    }
    return issues.nodes.flatMap(normalize);
  });
  // Emit only after validating the entire response, before Clabby can upsert any rows.
  console.log(JSON.stringify(rows));
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}
