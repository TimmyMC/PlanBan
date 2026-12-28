// Posts the report of a trial on its pull request. The report comes from a model that read an
// untrusted screen, so it may only show its own pictures and mention nobody.
//
//   node post.mjs PR HEAD FOLDER RUN_URL
import { execFileSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

export const marker = (head) => `<!-- ux-trial ${head} -->`;

/** `pictures` holds the address of each one by its file name. */
export function comment({ head, report, session, pictures, run }) {
  if (!report) {
    // Without the marker, so that a repeated review tries again.
    return `## Trial of the program\n\nThe trial could not run on ${head}, so nobody used the program. This does not count as passed. [Why](${run})`;
  }
  const safe = report
    // An invisible space keeps mentions, HTML and pictures from working, also inside code.
    .replace(/@(?=\w)|<(?=[a-z/!?])|!(?=\[)/gi, "$&\u200b")
    .replace(/!\u200b(\[[^\]]*\])\((screen-\d+\.png)\)/g, (all, text, name) =>
      pictures[name] ? `!${text}(${pictures[name]})` : all,
    )
    .slice(0, 60_000); // GitHub takes 65,536
  const { usage = {}, duration_ms = 0 } = session;
  const read = (usage.input_tokens ?? 0) + (usage.cache_creation_input_tokens ?? 0);
  const cost = [
    `${Math.round(duration_ms / 6000) / 10} minutes`,
    `${read} tokens read, ${usage.cache_read_input_tokens ?? 0} from cache`,
    `${usage.output_tokens ?? 0} written`,
  ].join(", ");
  return `${marker(head)}\n## Trial of the program\n\n${safe}\n\n<sub>A fresh agent used ${head} in a box, without seeing the diff. ${cost}. [Run](${run})</sub>`;
}

function api(path, body) {
  const args = ["api", `repos/{owner}/{repo}/${path}`, "--input", "-"];
  return JSON.parse(
    execFileSync("gh", args, { input: JSON.stringify(body), encoding: "utf8", maxBuffer: 32 * 1024 * 1024 }),
  );
}

/** Pictures need an address to show up in a comment. Outside refs/heads they are no branch. */
function upload(folder, head, report) {
  const names = readdirSync(folder).filter(
    (name) => /^screen-\d+\.png$/.test(name) && report.includes(`(${name})`),
  );
  if (!names.length) return {};
  const tree = names.map((path) => {
    const content = readFileSync(`${folder}/${path}`).toString("base64");
    return { path, mode: "100644", type: "blob", sha: api("git/blobs", { content, encoding: "base64" }).sha };
  });
  const commit = api("git/commits", {
    message: `Pictures of the trial of ${head}`,
    tree: api("git/trees", { tree }).sha,
    parents: [],
  }).sha;
  api("git/refs", { ref: `refs/ux-trials/${commit}`, sha: commit });
  const at = `https://raw.githubusercontent.com/${process.env.GH_REPO}/${commit}`;
  return Object.fromEntries(names.map((name) => [name, `${at}/${name}`]));
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [pr, head, folder, run] = process.argv.slice(2);
  const read = (name) => (existsSync(`${folder}/${name}`) ? readFileSync(`${folder}/${name}`, "utf8") : "");
  const report = read("report.md");
  const pictures = report ? upload(folder, head, report) : {};
  const session = report ? JSON.parse(read("session.json")) : {};
  api(`issues/${pr}/comments`, { body: comment({ head, report, session, pictures, run }) });
}
