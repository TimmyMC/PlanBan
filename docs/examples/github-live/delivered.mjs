// Print those of the given commits that are the final commit of a merged pull request. A
// squash merge leaves no other trace of the branch, and a later local commit will not match.
// Asks GitHub once for all of them.
//
// Usage: node delivered.mjs COMMIT...
import { graphql } from "./graphql.mjs";

const heads = process.argv.slice(2);
try {
  if (!heads.length || !heads.every((head) => /^[0-9a-f]{40}$/.test(head))) throw new Error("expected full commit IDs");
  // A commit that was never pushed is null.
  const fields = heads.map(
    (head, i) => `c${i}: object(oid: "${head}") {
      ... on Commit { associatedPullRequests(first: 20) { nodes { merged headRefOid } } }
    }`,
  );
  const { repository, errors } = graphql(fields.join("\n"));
  if (errors.length) throw new Error(errors[0].message);
  heads.forEach((head, i) => {
    const pulls = repository[`c${i}`]?.associatedPullRequests.nodes ?? [];
    if (pulls.some((pull) => pull.merged && pull.headRefOid === head)) console.log(head);
  });
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}
