import { execFileSync } from "node:child_process";

export const commitPage = "{ nodes { commit { oid } } pageInfo { hasPreviousPage startCursor } }";

// Only a PR's own commits count, even when GitHub associates its squash commit with it.
export function containsCommit(number, page, head, fixture) {
  const seen = new Set();
  while (!page.nodes.some(({ commit }) => commit.oid === head)) {
    if (!page.pageInfo?.hasPreviousPage) return false;
    const cursor = page.pageInfo.startCursor;
    if (!cursor || seen.has(cursor)) throw new Error(`Invalid commit cursor for #${number}`);
    seen.add(cursor);
    const { repository, errors = [] } = fixture
      ? fixture.pages[number][cursor]
      : graphql(`pullRequest(number: ${number}) { commits(last: 100, before: ${JSON.stringify(cursor)}) ${commitPage} }`);
    if (errors.length) throw new Error(errors[0].message);
    page = repository.pullRequest.commits;
  }
  return true;
}

/** Ask for these fields of the repository in one request. Returns what could be read, and the errors of the rest. */
export function graphql(fields) {
  const query = `query($owner: String!, $name: String!) { repository(owner: $owner, name: $name) { ${fields} } }`;
  const args = ["api", "graphql", "-F", "owner={owner}", "-F", "name={repo}", "-F", "query=@-"];
  // Clabby gives up after 30 seconds.
  const options = { input: query, encoding: "utf8", timeout: 25_000, maxBuffer: 32 * 1024 * 1024, stdio: "pipe" };
  let text;
  try {
    text = execFileSync("gh", args, options);
  } catch (error) {
    // One unreadable field also fails the command, but the others are still printed.
    text = error.stdout;
    if (!text?.includes('"repository":{')) throw new Error(error.stderr?.trim() || error.message);
  }
  const { data, errors = [] } = JSON.parse(text);
  return { repository: data.repository, errors };
}
