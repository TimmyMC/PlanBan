// Prints what asked for a pull request, for someone who must not see how it was built: the issue,
// or the operator's words quoted in the description. Fails if there is neither.
//
//   node request.mjs PR
import { execFileSync } from "node:child_process";
import { pathToFileURL } from "node:url";

/** The issue numbers to try, best first, and the quotes to use if there is no closing issue. */
export function request({ body, closingIssuesReferences: closes }) {
  const linked = [...body.matchAll(/(?<![\w/&])#([1-9]\d*)\b/g)].map((match) => Number(match[1]));
  const quotes = body
    .split(/\r?\n\s*\r?\n/)
    .filter((paragraph) => /\b(asked|chat|operator|request)/i.test(paragraph))
    .flatMap((paragraph) => [...paragraph.matchAll(/["“]([^"“”]{15,})["”]/g)].map((match) => match[1]));
  return { closes: closes.map((issue) => issue.number), quotes, linked: [...new Set(linked)] };
}

/** The text of an issue. A pull request would say how something was built. */
function issue(number) {
  const quiet = { encoding: "utf8", stdio: "pipe" };
  try {
    const found = execFileSync("gh", ["api", `repos/{owner}/{repo}/issues/${number}`], quiet);
    if (JSON.parse(found).pull_request) return "";
    return execFileSync("node", ["scripts/read-issue.mjs", String(number)], quiet);
  } catch (error) {
    // Anything else, such as a lost connection, must not lead to the wrong request.
    if (!/HTTP 4(04|10)|lacks write access/.test(error.stderr)) throw error;
    return "";
  }
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  const args = ["pr", "view", process.argv[2], "--json", "body,closingIssuesReferences"];
  const { closes, quotes, linked } = request(JSON.parse(execFileSync("gh", args, { encoding: "utf8" })));
  let text = closes.map(issue).filter(Boolean).join("\n");
  if (!text && quotes.length) text = `The operator asked in chat:\n\n${quotes.map((q) => `> ${q}`).join("\n\n")}`;
  for (const number of linked) text ||= issue(number);
  if (!text) throw new Error("The pull request names no issue and quotes no request");
  console.log(text);
}
