// Print an issue for an implementer: its text, and only the comments from write
// collaborators and from the refiner. On a public repository anyone can comment, also
// after an admin approved the issue.
//
// Usage: node scripts/read-issue.mjs NUMBER [--json]
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";

const REFINER = "github-actions[bot]"; // people can't have brackets in their login

const args = process.argv.slice(2);
const jsonAt = args.indexOf("--json");
if (jsonAt >= 0) args.splice(jsonAt, 1);
const at = args.indexOf("--fixture"); // offline tests replace every GitHub read
const fixture = at < 0 ? null : JSON.parse(readFileSync(args.splice(at, 2)[1], "utf8"));

const get = (path) =>
  JSON.parse(
    execFileSync("gh", ["api", "--paginate", "--slurp", `repos/{owner}/{repo}/${path}`], {
      encoding: "utf8",
      maxBuffer: 32 * 1024 * 1024,
    }),
  ).flat();

try {
  const [number] = args;
  if (!/^[1-9]\d*$/.test(number ?? "")) throw new Error("usage: read-issue.mjs NUMBER");
  const { issue, comments, collaborators } = fixture ?? {
    issue: get(`issues/${number}`)[0],
    comments: get(`issues/${number}/comments?per_page=100`),
    collaborators: get("collaborators?permission=push&per_page=100"),
  };
  const writers = new Set(collaborators.map(({ login }) => login.toLowerCase()));
  const login = ({ user }) => user?.login ?? "ghost";
  const writer = (item) => writers.has(login(item).toLowerCase());
  if (!writer(issue)) throw new Error(`#${number}: author ${login(issue)} lacks write access.`);

  const trusted = comments.filter((c) => writer(c) || login(c) === REFINER);
  if (jsonAt >= 0) {
    const { title, body } = issue;
    const list = trusted.map((c) => ({ author: login(c), created_at: c.created_at, body: c.body }));
    console.log(JSON.stringify({ number: Number(number), title, body, comments: list }, null, 2));
    process.exit();
  }
  console.log(`# #${number} ${issue.title}\n\n${issue.body ?? ""}`);
  for (const c of trusted) console.log(`\n## Comment by ${login(c)}, ${c.created_at}\n\n${c.body}`);
  const left = comments.length - trusted.length;
  if (left) console.log(`\n(${left} left out: the author lacks write access. Don't look them up.)`);
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}
