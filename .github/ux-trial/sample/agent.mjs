// A stand-in for a coding agent. It reports its state to Rex like a real one, and can finish.
import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { createInterface } from "node:readline";

const [name, mode, key] = process.argv.slice(2);
const git = (...args) => execFileSync("git", args, { encoding: "utf8" }).trim();

if (name === "delivered") {
  // Those of the given commits that are on the remote's trunk and were made for that issue.
  for (const [issue, head] of process.argv.slice(3).map((run) => run.split("="))) {
    try {
      git("merge-base", "--is-ancestor", head, "origin/trunk");
      if (git("log", "-1", "--format=%s", head) === `Work on ${issue}`) console.log(head);
    } catch {}
  }
  process.exit();
}

const issues = new URL("docs/examples/jira/issues.json", import.meta.url);
const report = (state) => process.stdout.write(`\x1b]7501;state=${state}:app=stand-in\x1b\\`);
const sleep = (seconds) => new Promise((done) => setTimeout(done, seconds * 1000));
const say = (text) => console.log(`\n${text}\n`);

const work = async (seconds = 4) => {
  report("working");
  say("Working ...");
  await sleep(seconds);
};
const stop = (text) => {
  say(text);
  report("done");
};

// Like a real agent, it only says that it is finished when nothing is left to do.
const complete = (text) => {
  if (process.env.CLABBY) execFileSync(process.env.CLABBY, ["done"]);
  stop(text);
};

let draft;
async function refine(line) {
  if (!draft || !/^y(es)?$/i.test(line)) {
    draft = line.replace("/refine-issue New idea:", "").trim() || "Untitled idea";
    await work();
    return stop(`Draft: ${draft}\nType yes to save it, or describe what to change.`);
  }
  await work(2);
  if (mode === "refine") return complete(`Saved ${key}. Nothing is left to do.`);
  const all = JSON.parse(readFileSync(issues, "utf8"));
  const like = all.find((i) => i.key === "PROJ-58");
  const added = `PROJ-${Math.max(...all.map((i) => Number(i.key.slice(5)))) + 1}`;
  const status = { ...like.fields.status, name: "To Do" };
  all.push({ ...like, key: added, fields: { ...like.fields, summary: draft, status } });
  writeFileSync(issues, JSON.stringify(all, null, 2));
  complete(`Saved as ${added}. Nothing is left to do.`);
}

let merged = false;
const checking = "Checking trunk. Type permission to request access or finish to end.";
async function build(line) {
  if (merged) {
    if (line === "finish") return stop(`Verified ${key}. Nothing is left to do.`);
    report("working");
    return say(checking);
  }
  await work();
  if (line !== "finish") return stop("Changed nothing. Type finish to deliver the work.");
  writeFileSync(`${key}.txt`, "work\n");
  git("add", "-A");
  git("commit", "-qm", `Work on ${key}`);
  git("fetch", "-q", "origin", "trunk");
  git("rebase", "-q", "origin/trunk");
  git("push", "-q", "origin", "HEAD", "HEAD:trunk");
  // Like on GitHub, a merged issue is closed and no longer listed.
  const all = JSON.parse(readFileSync(issues, "utf8"));
  writeFileSync(issues, JSON.stringify(all.filter((i) => i.key !== key), null, 2));
  merged = true;
  say(`Pushed and merged ${key}. ${checking}`);
}

console.log(`Stand-in agent ${name}: ${mode} ${key ?? ""}
It pretends to work on whatever you type. It also knows:
  ask         waits for an answer
  permission  waits for a permission
  exit        ends${mode === "start" ? "\n  finish      commits, pushes and merges the work" : ""}
`);
const input = createInterface({ input: process.stdin, output: process.stdout, prompt: "> " });
input.on("SIGINT", () => process.exit());
input.on("close", () => process.exit());

report("idle");
if (mode === "start") await build("");
if (mode === "refine") stop(`What should change about ${key}?`);
input.prompt();
if (mode === "idea") input.write("/refine-issue New idea: ");

for await (const line of input) {
  const text = line.trim();
  if (text === "exit") process.exit();
  if (text === "ask" || text === "permission") {
    if (merged && text === "permission") say("May I run the final checks? Type finish to allow and finish.");
    else say(text === "ask" ? "Which color do you prefer?" : "May I delete the folder build/? (yes/no)");
    report(`blocked:kind=${text === "ask" ? "question" : "permission"}`);
  } else if (text) await (mode === "start" ? build(text) : refine(text));
  input.prompt();
}
