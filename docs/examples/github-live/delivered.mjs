// Print those of the given commits that are in a merged pull request. A squash merge leaves no
// other trace of the branch. A later local commit is not in it, and neither is the squash
// commit itself, where new work may start. Batches the first page for all heads.
//
// Usage: node delivered.mjs COMMIT... [--fixture FILE]
import { readFileSync } from "node:fs";
import { commitPage, containsCommit, graphql } from "./graphql.mjs";

const heads = process.argv.slice(2);
const at = heads.indexOf("--fixture"); // offline tests replace the read
const fixture = at < 0 ? null : JSON.parse(readFileSync(heads.splice(at, 2)[1], "utf8"));
try {
  if (!heads.length || !heads.every((head) => /^[0-9a-f]{40}$/.test(head))) throw new Error("expected full commit IDs");
  // A commit that was never pushed is null.
  const fields = heads.map(
    (head, i) => `c${i}: object(oid: "${head}") {
      ... on Commit { associatedPullRequests(first: 20) { nodes { number merged commits(last: 100) ${commitPage} } } }
    }`,
  );
  const { repository, errors } = fixture ? { errors: [], ...fixture } : graphql(fields.join("\n"));
  if (errors.length) throw new Error(errors[0].message);
  const delivered = heads.filter((head, i) => {
    const pulls = repository[`c${i}`]?.associatedPullRequests.nodes ?? [];
    return pulls.some((pull) => pull.merged && containsCommit(pull.number, pull.commits, head, fixture));
  });
  for (const head of delivered) console.log(head);
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}
