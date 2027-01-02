// A stand-in for a coding agent. It reports its state to Rex like a real one, and can finish.
import { execFileSync, spawn } from "node:child_process";
import { existsSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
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
if (name === "next") {
  const running = process.argv.slice(3);
  const waiting = {};
  const rows = JSON.parse(readFileSync(issues));
  const status = (key) => rows.find((row) => row.key === key)?.fields.status?.name ?? "Done";
  for (const issue of rows) {
    if (issue.fields.status?.name !== "To Do") continue;
    if (issue.key === "PROJ-61" && status("PROJ-12") !== "Done") {
      waiting[issue.key] = { summary: "Waiting for PROJ-12 · overlapping files", detail: "src/sync.rs" };
    } else if (issue.key === "PROJ-67" && status("PROJ-31") !== "Done") {
      waiting[issue.key] = { summary: "Waiting for dependencies", detail: `PROJ-31 (${status("PROJ-31")})` };
    }
    if (running.length) {
      const keys = running.join(", ");
      if (waiting[issue.key]) waiting[issue.key].detail += `\nFull capacity · ${keys}`;
      else waiting[issue.key] = { summary: "Waiting · full capacity", detail: `Running: ${keys}` };
    }
  }
  console.log(JSON.stringify({ waiting }));
  process.exit();
}

const offline = new URL("offline", import.meta.url);
if (name === "fetch") {
  if (existsSync(offline)) {
    console.error("the issue tracker is offline");
    process.exit(1);
  }
  const all = JSON.parse(readFileSync(issues, "utf8"));
  // Like on GitHub, an issue has no place on the board without one clear status.
  const others = all.filter((i) => !i.fields.status).reverse();
  console.log(JSON.stringify({ issues: all.filter((i) => i.fields.status), others }));
  process.exit();
}

const report = (state) => process.stdout.write(`\x1b]7501;state=${state}:app=stand-in\x1b\\`);
const sleep = (seconds) => new Promise((done) => setTimeout(done, seconds * 1000));
const say = (text) => console.log(`\n${text}\n`);

const work = async (seconds = 4) => {
  report("working");
  say("Working ...");
  await sleep(seconds);
};
// The step that the board shows. Without one, withdraw the last, like a real agent's hook.
const step = (name) => {
  const { CLABBY } = process.env;
  if (CLABBY) execFileSync(CLABBY, name ? ["report", name] : ["done", "--undo"]);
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

// What keeps an issue off the board: `roadmap`, or statuses that contradict each other.
const wrongLabels = () => {
  const issue = JSON.parse(readFileSync(issues, "utf8")).find((i) => i.key === key);
  if (!issue || issue.fields.status) return [];
  return issue.fields.labels.map((l) => l.name).filter((l) => /^(roadmap$|status:)/.test(l));
};

let draft;
async function refine(line) {
  if (!draft || !/^y(es)?$/i.test(line)) {
    step("drafting");
    draft = line.replace("/refine-issue New idea:", "").trim() || "Untitled idea";
    await work();
    step("needs-answer");
    const wrong = wrongLabels();
    if (wrong.length) say(`Saving removes these labels: ${wrong.join(", ")}`);
    return stop(`Draft: ${draft}\nType yes to save it, or describe what to change.`);
  }
  step("saving");
  await work(2);
  const all = JSON.parse(readFileSync(issues, "utf8"));
  if (mode === "refine") {
    const wrong = wrongLabels();
    const issue = all.find((i) => i.key === key);
    if (wrong.length) {
      issue.fields.labels = issue.fields.labels.filter((l) => !wrong.includes(l.name));
      issue.fields.status = { name: "Refined" };
      writeFileSync(issues, JSON.stringify(all, null, 2));
    }
    return complete(`Saved ${key}. Nothing is left to do.`);
  }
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
    if (line === "finish") step("cleaning-up");
    if (line === "finish") return stop(`Verified ${key}. Nothing is left to do.`);
    step("verifying");
    report("working");
    return say(checking);
  }
  step("building");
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
  step("verifying");
  say(`Pushed and merged ${key}. ${checking}`);
}

// What an operator could do after closing the agent: use the workspace's folder for their own worktree.
function replace() {
  // Otherwise an open board may close this pane before the new worktree exists.
  report("working");
  const folder = process.cwd();
  process.chdir(git("worktree", "list", "--porcelain").split("\n")[0].slice("worktree ".length));
  git("worktree", "remove", "--force", folder);
  git("worktree", "add", "-q", "-b", `own-${key}`, folder, "origin/trunk");
  process.exit();
}

// Once a board runs the next version, put a folder where it reports its start, for 20 seconds.
function blockReport() {
  const script = `old=$(stat -Lc %i "$0")
    while sleep 1; do
      [ "$(stat -Lc %i "$0")" != "$old" ] || continue
      for p in /proc/[0-9]*; do
        [ "$p/exe" -ef "$0" ] || continue
        id=$(tr '\\0' '\\n' < "$p/environ" | sed -n 's/^CLABBY_BOARD=updated //p')
        [ -n "$id" ] || continue
        mkdir "$0.$id.started"; sleep 20; rmdir "$0.$id.started"
        exit
      done
    done`;
  spawn("sh", ["-c", script, "/trial/clabby-program"], { detached: true, stdio: "ignore" }).unref();
}

// Boards open in the folder `below`, so this project is closer to them than their own.
const config = new URL("docs/examples/jira/clabby.toml", import.meta.url);
const gone = new URL("clabby.toml.gone", import.meta.url);
const nearer = new URL("docs/examples/jira/below/clabby.toml", import.meta.url);
function project(text) {
  if (text === "nearer") {
    writeFileSync(nearer, readFileSync(config, "utf8").replace("Acme / Jira", "Nearer"));
    return stop("A board that opens now shows the project Nearer.");
  }
  if (text === "no project" && existsSync(config)) renameSync(config, gone);
  if (text === "project") {
    rmSync(nearer, { force: true });
    if (existsSync(gone)) renameSync(gone, config);
  }
  stop(text === "project" ? "Only the sample project is there." : "The sample project's clabby.toml is gone.");
}

// Put a new version in place, like another board of the same install does.
function update(works) {
  const [program, next] = ["/trial/clabby-program", "/trial/clabby-new"];
  // Newer than the installed one, but as long, so that the patched program still works.
  const [, minor, patch] = /\.(\d)\.(\d)/.exec(execFileSync(program, ["--version"], { encoding: "utf8" }));
  const version = `0.9.${minor === "9" ? Number(patch) + 1 : 0} (trial1)`;
  const broken = `#!/bin/sh\n[ "$1" = --version ] && echo "clabby ${version}"\nexit 1 # ${Date.now()}\n`; // another build each time
  const working = () => readFileSync("/trial/clabby-next", "latin1").replaceAll("0.9.0 (trial1)", version);
  writeFileSync(next, works ? working() : broken, { encoding: "latin1", mode: 0o755 });
  renameSync(next, program);
  stop("Installed now. The board uses it once nobody has touched it for a minute.\nA real update is installed only then, right before the board restarts.");
}

console.log(`Stand-in agent ${name}: ${mode} ${key ?? ""}
It pretends to work on whatever you type. It also knows:
  ask         waits for an answer
  permission  waits for a permission
  report STEP reports a step, such as fixing-checks, waiting-checks or needs-approval
  offline     makes the issue tracker fail until you type online
  update      installs a newer version of Clabby
  bad update  installs one that does not start
  late update installs one that can't report its start for 20 seconds
  nearer      adds another project, closer to the folder in which boards open
  no project  removes the sample project's clabby.toml
  project     undoes both
  backups     shows the two backups beside Clabby
  exit        ends${mode === "start" ? "\n  requeue     returns the issue to To Do and ends, keeping work\n  finish      commits, pushes and merges the work\n  replace     puts the operator's own worktree in the workspace's place, then ends" : ""}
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
  if (text === "requeue" && mode === "start" && !merged) {
    const all = JSON.parse(readFileSync(issues, "utf8"));
    all.find((issue) => issue.key === key).fields.status.name = "To Do";
    writeFileSync(issues, JSON.stringify(all, null, 2));
    process.exit();
  }
  if (text === "replace" && mode === "start") replace();
  if (text) step();
  if (text === "offline" || text === "online") {
    if (text === "offline") writeFileSync(offline, "");
    else rmSync(offline, { force: true });
    stop(`The issue tracker is ${text}.`);
  } else if (["update", "bad update", "late update"].includes(text)) {
    if (text === "late update") blockReport();
    update(text !== "bad update");
  } else if (["nearer", "no project", "project"].includes(text)) {
    project(text);
  } else if (text === "backups") {
    stop([0, 99].map((n) => {
      const name = `clabby-program.${n}.old`;
      const file = new URL(name, import.meta.url);
      return `${name} = ${existsSync(file) ? readFileSync(file, "utf8") : "missing"}`;
    }).join("\n"));
  } else if (text === "ask" || text === "permission") {
    if (merged && text === "permission") say("May I run the final checks? Type finish to allow and finish.");
    else say(text === "ask" ? "Which color do you prefer?" : "May I delete the folder build/? (yes/no)");
    report(`blocked:kind=${text === "ask" ? "question" : "permission"}`);
  } else if (text.startsWith("report ")) {
    const name = text.slice(7).trim();
    try {
      step(name);
      // Those that wait end the turn, and the others go on.
      if (/^(waiting|needs)-/.test(name)) stop(`Reported ${name}.`);
      else report("working");
    } catch {} // Clabby has said what is wrong
  } else if (text) await (mode === "start" ? build(text) : refine(text));
  input.prompt();
}
