// Print an issue for an implementer: its text, and only the comments from write
// collaborators and from this repository's workflows, such as the refiner. On a public
// repository anyone can comment, also after an admin approved the issue. An issue that a workflow opened needs an admin's
// reaction that still counts.
//
// Usage: node scripts/read-issue.mjs NUMBER
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";

const WORKFLOWS = "github-actions[bot]"; // people can't have brackets in their login

const args = process.argv.slice(2);
const at = args.indexOf("--fixture"); // offline tests replace every GitHub read
const fixture = at < 0 ? null : JSON.parse(readFileSync(args.splice(at, 2)[1], "utf8"));

// Piped from trunk, this has no folder of its own, so it takes the rule from trunk as well.
const RULE = "docs/examples/github-live/approved.mjs";
const loadRule = () =>
  import(
    import.meta.url.endsWith("/scripts/read-issue.mjs")
      ? new URL(`../${RULE}`, import.meta.url)
      : `data:text/javascript,${encodeURIComponent(execFileSync("git", ["show", `origin/trunk:${RULE}`], { encoding: "utf8" }))}`
  );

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
  if (login(issue) === WORKFLOWS) {
    const { APPROVAL_FIELDS, stillApproved } = await loadRule();
    const query = `query($owner:String!,$name:String!,$n:Int!){repository(owner:$owner,name:$name){issue(number:$n){${APPROVAL_FIELDS}}}}`;
    const approval =
      fixture?.approval ??
      JSON.parse(
        execFileSync(
          "gh",
          ["api", "graphql", "-F", "owner={owner}", "-F", "name={repo}", "-F", `n=${number}`, "-f", `query=${query}`],
          { encoding: "utf8" },
        ),
      ).data.repository.issue;
    const admins = fixture?.admins ?? get("collaborators?permission=admin&per_page=100");
    if (!stillApproved(approval, admins.map(({ login }) => login)))
      throw new Error(`#${number}: author ${WORKFLOWS} lacks write access, and no admin thumbs up or rocket still counts.`);
  } else if (!writer(issue)) throw new Error(`#${number}: author ${login(issue)} lacks write access.`);

  const trusted = comments.filter((c) => writer(c) || login(c) === WORKFLOWS);
  console.log(`# #${number} ${issue.title}\n\n${issue.body ?? ""}`);
  for (const c of trusted) console.log(`\n## Comment by ${login(c)}, ${c.created_at}\n\n${c.body}`);
  const left = comments.length - trusted.length;
  if (left) console.log(`\n(${left} left out: the author lacks write access. Don't look them up.)`);
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}
