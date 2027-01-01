// node --test .github/ux-trial/trial.test.mjs
//
// Needs Docker and a Linux build of clabby: target/debug/clabby, or the path in CLABBY_PROGRAM.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { mkdtempSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";
import { after, before, test } from "node:test";
import { fileURLToPath } from "node:url";
import { comment, marker } from "./post.mjs";
import { request } from "./request.mjs";
import "./agent.test.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const box = `ux-trial-test-${process.pid}`;
const secret = "canary-5f1c";
const inBox = (...args) => execFileSync("docker", ["exec", box, ...args], { encoding: "utf8" });
const pictures = mkdtempSync(join(tmpdir(), "trial-"));
let server;
let answers;

async function use(name, args = {}) {
  const params = { name, arguments: args };
  server.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/call", params })}\n`);
  const { result } = JSON.parse((await answers.next()).value);
  return { text: result.content[0].text, picture: result.content[1]?.data, failed: result.isError };
}

async function until(what, done) {
  for (let i = 0; i < 30; i++) {
    const { text } = await use("panes");
    if (done(text)) return text;
    await new Promise((next) => setTimeout(next, 500));
  }
  assert.fail(`${what}, but these panes are open:\n${(await use("panes")).text}`);
}

before(() => {
  const program = process.env.CLABBY_PROGRAM ?? "target/debug/clabby";
  const env = { ...process.env, CLAUDE_CODE_OAUTH_TOKEN: secret, GH_TOKEN: secret };
  const tar = execFileSync("bash", [`${here}/pack.sh`, program], { maxBuffer: 1024 ** 3 });
  execFileSync("bash", [`${here}/start.sh`, box], { input: tar, env, stdio: ["pipe", "inherit", "inherit"] });
  server = spawn("node", [`${here}/tools.mjs`, box, pictures], { env, stdio: ["pipe", "pipe", "inherit"] });
  answers = createInterface({ input: server.stdout })[Symbol.asyncIterator]();
});

after(() => {
  server?.kill();
  execFileSync("docker", ["rm", "-f", box], { stdio: "ignore" });
});

test("the box reaches no network", () => {
  // By address too, so that it isn't only the name lookup that fails.
  const reach = `Promise.allSettled(["https://github.com", "https://1.1.1.1"].map((url) =>
    fetch(url, { signal: AbortSignal.timeout(8000) }))).then((all) => console.log(all.map((r) => r.status).join()))`;
  assert.equal(inBox("node", "-e", reach).trim(), "rejected,rejected");
  const interfaces = inBox("sh", "-c", "ls /sys/class/net").trim();
  assert.equal(interfaces, "lo");
  // The same check notices a network.
  const open = execFileSync("docker", ["run", "--rm", "ux-trial", "node", "-e", reach], { encoding: "utf8" });
  assert.match(open, /fulfilled/);
});

// First, because an open board would release the issue by itself.
test("a worktree of the operator's own in a workspace's place gets no agent and is kept", async () => {
  const run = async (command, done) => {
    await use("open", { columns: 160, rows: 45, command });
    let shown = "";
    for (let i = 0; i < 30 && !shown.includes(done); i++) {
      await new Promise((next) => setTimeout(next, 500));
      shown = (await use("look")).text.replaceAll("\n", "");
    }
    assert.ok(shown.includes(done), shown);
  };
  const git = (...args) => inBox("git", "-C", "/trial/docs/examples/jira", ...args);
  await run("start PROJ-58", "Started helper on PROJ-58");
  const open = await until("the agent rests", (panes) => /PROJ-58 #\d+ \(.*done\)/.test(panes));
  const [pane] = open.split("\n").find((line) => line.includes("PROJ-58 #")).split(":");
  const tell = async (text) => {
    await use("type", { text, pane });
    await use("press", { key: "enter", pane });
    await new Promise((next) => setTimeout(next, 1000));
  };
  const worktrees = () => git("worktree", "list", "--porcelain");
  await tell("fail start");
  await run("start PROJ-68", "updating the base failed");
  await run("start PROJ-68", "worktrees/PROJ-68-2");
  assert.match(worktrees(), /worktrees\/PROJ-68\n.*\nbranch refs\/heads\/work\/PROJ-68\n/);

  await tell("kill start");
  await use("open", { columns: 160, rows: 45, command: "start PROJ-69" });
  for (let i = 0; i < 30 && !worktrees().includes("locked PROJ-69 #"); i++) {
    await new Promise((next) => setTimeout(next, 500));
  }
  assert.match(worktrees(), /locked PROJ-69 #/);
  await run("start PROJ-69", "Reopened helper on PROJ-69");
  assert.doesNotMatch(worktrees(), /locked|PROJ-69-2/);
  for (const key of ["PROJ-68", "PROJ-69"]) {
    const agents = await until(`${key} rests`, (panes) => new RegExp(`${key} #\\d+ \\(.*done\\)`).test(panes));
    await use("close_pane", { pane: agents.split("\n").find((line) => line.includes(`${key} #`)).split(":")[0] });
  }

  await tell("replace");
  await until("the agent ended", (panes) => !panes.includes("PROJ-58 #"));
  await run("start PROJ-58", "another worktree is in its folder");
  await run("release PROJ-58", "may not be Clabby's, so it was left alone");
  assert.match(git("worktree", "list"), /\[own-PROJ-58\]/);
  // The tests below expect the sample as new, also what Clabby remembers of it.
  git("checkout", "-q", "issues.json");
  inBox("rm", "-r", "/trial/docs/examples/jira/.clabby");
  for (const key of ["PROJ-58", "PROJ-68", "PROJ-68-2", "PROJ-69"]) git("worktree", "remove", "--force", `../worktrees/${key}`);
  git("branch", "-D", "work/PROJ-68", "work/PROJ-68-2", "work/PROJ-69");
});

test("the box sees no secret, Docker or file of this computer", async () => {
  await use("open", { columns: 57, rows: 30 }); // the program's own process counts too
  const seen = inBox("sh", "-c", "env; cat /proc/[0-9]*/environ 2>/dev/null | tr '\\0' '\\n'");
  assert.match(seen, /CLABBY_REX=/);
  assert.ok(!seen.includes(secret));
  const { Mounts, HostConfig } = JSON.parse(execFileSync("docker", ["inspect", box], { encoding: "utf8" }))[0];
  assert.deepEqual(Mounts, []);
  assert.equal(HostConfig.Privileged, false);
  assert.deepEqual(HostConfig.CapDrop, ["ALL"]);
  assert.equal(inBox("sh", "-c", "ls /var/run/docker.sock 2>/dev/null || true"), "");
  assert.equal(inBox("id", "-un").trim(), "node");
});

test("selecting a waiting issue shows the shared path", async () => {
  await use("open", { columns: 57, rows: 30 });
  for (let i = 0; i < 30; i++) {
    if ((await use("look")).text.includes("overlapping files")) {
      assert.match((await use("tap", { text: "PROJ-61" })).text, /src\/sync\.rs/);
      await use("press", { key: "q" });
      return;
    }
    await new Promise((resolve) => setTimeout(resolve, 500));
  }
  assert.fail("missing overlap on the phone board");
});

test("an idea is followed from the tap to its end", async () => {
  const board = await use("open", { columns: 57, rows: 30 });
  assert.match(board.text, /\+ Idea/);
  assert.equal(Buffer.from((await use("look")).picture, "base64").subarray(1, 4).toString(), "PNG");
  await use("tap", { text: "+ Idea" });
  const open = await until("a tap opens a pane", (panes) => panes.includes("Refine a new idea"));
  const [pane] = open.split("\n").find((line) => line.includes("Refine a new idea")).split(":");
  assert.equal((await use("phone")).text, `show ${pane}`);

  await use("type", { text: "dark mode", pane });
  await use("press", { key: "enter", pane });
  await until("the agent has a draft", (panes) => panes.includes("Refine a new idea (Needs your answer) (done)"));
  await use("type", { text: "yes", pane });
  await use("press", { key: "enter", pane });
  await until("the finished idea's pane closes", (panes) => !panes.includes("Refine a new idea"));
});

test("issues without a card can be refined onto the board", async () => {
  const board = await use("open", { columns: 57, rows: 30 });
  assert.match(board.text, /Other issues/);
  await use("tap", { text: "Other issues" });
  let view = "";
  for (let i = 0; i < 20 && !view.includes("Other issues (7)"); i++) {
    await new Promise((next) => setTimeout(next, 500));
    view = (await use("look")).text;
  }
  assert.match(view, /Other issues \(7\)/);
  assert.match(view, /PROJ-76[^]*PROJ-75[^]*status:ready[^]*GitHub ↗/);
  await use("tap", { text: "Refine with" });
  const open = await until("a tap opens a pane", (panes) => panes.includes("Refine PROJ-76"));
  const [pane] = open.split("\n").find((line) => line.includes("Refine PROJ-76")).split(":");
  for (const text of ["shorter", "yes"]) {
    await use("type", { text, pane });
    await use("press", { key: "enter", pane });
    if (text === "shorter") await until("the agent asks", (panes) => panes.includes("(Needs your answer) (done)"));
  }
  await until("the finished pane closes", (panes) => !panes.includes("Refine PROJ-76"));
  for (let i = 0; i < 30 && !view.includes("Other issues (6)"); i++) {
    await new Promise((next) => setTimeout(next, 500));
    view = (await use("look")).text;
  }
  assert.match(view, /Other issues \(6\)/);
});

test("a stand-in can wait, end and be closed", async () => {
  await use("open", { columns: 160, rows: 45 });
  await use("press", { key: "n" });
  const open = await until("n opens a pane", (panes) => panes.includes("Refine a new idea"));
  const [pane] = open.split("\n").find((line) => line.includes("Refine a new idea")).split(":");
  await use("press", { key: "ctrl+u", pane });
  await use("type", { text: "permission", pane });
  await use("press", { key: "enter", pane });
  await until("it waits", (panes) => panes.includes("(blocked permission)"));
  await use("end_agent", { pane });
  await until("it ended", (panes) => !panes.includes("(blocked permission)"));
  await use("close_pane", { pane });
  assert.ok((await use("look", { pane })).failed);
});

test("an untouched board updates itself", async () => {
  await use("open", { columns: 57, rows: 30 });
  await use("tap", { text: "+ Idea" });
  const open = await until("a tap opens a pane", (panes) => panes.includes("Refine a new idea"));
  const [pane] = open.split("\n").find((line) => line.includes("Refine a new idea")).split(":");
  await use("press", { key: "ctrl+u", pane });
  await use("type", { text: "update", pane });
  await use("press", { key: "enter", pane });
  let shown = "";
  for (let i = 0; i < 90 && !shown.includes("Updated to"); i++) {
    await new Promise((next) => setTimeout(next, 1000));
    shown = (await use("look")).text;
  }
  assert.match(shown, /Updated to 0\.9\.0/);

  await use("type", { text: "bad update", pane });
  await use("press", { key: "enter", pane });
  // The first board that nobody touches tries it, puts the working one back and notes the bad one.
  let noted = "";
  for (let i = 0; i < 90 && !noted; i++) {
    await new Promise((next) => setTimeout(next, 1000));
    noted = inBox("cat", "/trial/clabby-program.update");
  }
  assert.match(noted, /^[0-9a-f]{64}$/);
  assert.match(inBox("/trial/clabby-program", "--version"), /0\.9\.0/);
  await use("close_pane", { pane });
});

test("the request is the closing issue, the operator's words or another issue", () => {
  const of = (body, ...closes) => request({ body, closingIssuesReferences: closes.map((number) => ({ number })) });
  assert.deepEqual(of("Closes #357", 357).closes, [357]);
  const chat = 'Panes pile up.\r\n\r\nAsked for in chat: "pressing idea opens a new pane every time".\r\n\r\nSee #12 and other/repo#9.';
  assert.deepEqual(of(chat), { closes: [], quotes: ["pressing idea opens a new pane every time"], linked: [12] });
  assert.deepEqual(of('The label said "waiting for review" before.').quotes, []);
});

test("a report shows only its own pictures and mentions nobody", () => {
  const evil = "![x](https://evil.test/x.png) ![x][y] <img src=https://evil.test/x.png> @TimmyMC <!<!---- hidden -->";
  const report = `![Phone](screen-1.png) ${evil} a < b`;
  const session = { duration_ms: 90_000, usage: { input_tokens: 5, cache_read_input_tokens: 7, output_tokens: 3 } };
  const body = comment({ head: "abc", report, session, pictures: { "screen-1.png": "https://ours/1.png" }, run: "R" });
  assert.ok(body.startsWith(marker("abc")));
  assert.ok(body.includes("![Phone](https://ours/1.png)"));
  assert.equal(body.match(/!\[/g).length, 1);
  assert.deepEqual(body.match(/<[a-z!]+/gi), ["<!", "<sub"]);
  assert.ok(!body.includes("@TimmyMC") && body.includes("a < b"));
  assert.match(body, /1\.5 minutes, 5 tokens read, 7 from cache, 3 written/);
  assert.ok(comment({ head: "abc", report: "<a>".repeat(30_000), session, pictures: {}, run: "R" }).length < 65_536);

  const failed = comment({ head: "abc", report: "", run: "R" });
  assert.match(failed, /could not run.*not count as passed/s);
  assert.ok(!failed.includes(marker("abc")));
});

test("the agent's instructions name every tool", () => {
  const guide = readFileSync(`${here}/../../docs/agents/ux-review.md`, "utf8");
  const names = readFileSync(`${here}/tools.mjs`, "utf8").matchAll(/^ {2}(\w+): \{\n {4}description/gm);
  const missing = [...names].map(([, name]) => name).filter((name) => !guide.includes(`\`${name}\``));
  assert.deepEqual(missing, []);
});
