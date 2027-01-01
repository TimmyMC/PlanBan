// The same layout as sample/setup.sh, without Docker or a terminal.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

test("requeue returns the issue to To Do and ends the stand-in", async (t) => {
  const root = mkdtempSync(join(tmpdir(), "trial-requeue-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const cwd = join(root, "docs/examples/jira");
  mkdirSync(cwd, { recursive: true });
  const issues = join(cwd, "issues.json");
  writeFileSync(issues, JSON.stringify([{ key: "PROJ-58", fields: { status: { name: "In Progress" } } }]));
  const agent = join(root, "agent.mjs");
  copyFileSync(new URL("sample/agent.mjs", import.meta.url), agent);
  const child = spawn(process.execPath, [agent, "helper", "start", "PROJ-58"], {
    cwd, timeout: 15_000, env: { ...process.env, CLABBY: "" },
  });
  const closed = once(child, "close");
  for await (const chunk of child.stdout) {
    if (chunk.toString().endsWith("> ")) child.stdin.write("requeue\n");
  }
  assert.equal((await closed)[0], 0);
  assert.equal(JSON.parse(readFileSync(issues))[0].fields.status.name, "To Do");
});

test("the trial clears waits as each blocker finishes", (t) => {
  const root = mkdtempSync(join(tmpdir(), "trial-waits-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const cwd = join(root, "docs/examples/jira");
  mkdirSync(cwd, { recursive: true });
  const agent = join(root, "agent.mjs");
  copyFileSync(new URL("sample/agent.mjs", import.meta.url), agent);
  const check = (overlap, dependency) => {
    const rows = [[12, overlap], [31, dependency], [61, "To Do"], [67, "To Do"], [76]];
    writeFileSync(join(cwd, "issues.json"), JSON.stringify(rows.map(([n, name]) =>
      ({ key: `PROJ-${n}`, fields: { status: name && { name } } }))));
    return Object.keys(JSON.parse(execFileSync(process.execPath, [agent, "next"])).waiting);
  };
  assert.deepEqual(check("In Progress", "In Review"), ["PROJ-61", "PROJ-67"]);
  const full = () => JSON.parse(execFileSync(process.execPath, [agent, "next", "PROJ-58"])).waiting;
  assert.equal(full()["PROJ-61"].detail, "src/sync.rs\nFull capacity · PROJ-58");
  assert.equal(full()["PROJ-67"].detail, "PROJ-31 (In Review)\nFull capacity · PROJ-58");
  assert.deepEqual(check("In Progress", "Done"), ["PROJ-61"]);
  assert.equal(full()["PROJ-67"].summary, "Waiting · full capacity");
  assert.deepEqual(check("Done", "Done"), []);
});

test("refining an issue off the board names its wrong labels, then moves it to Refined", async (t) => {
  const root = mkdtempSync(join(tmpdir(), "trial-refine-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  mkdirSync(join(root, "docs/examples/jira"), { recursive: true });
  const labels = ["status:ready", "status:blocked", "type:bug"].map((name) => ({ name }));
  const issues = [
    { key: "PROJ-1", fields: { status: { name: "To Do" }, labels: [] } },
    { key: "PROJ-2", fields: { labels: [{ name: "roadmap" }] } },
    { key: "PROJ-3", fields: { labels } },
  ];
  writeFileSync(join(root, "docs/examples/jira/issues.json"), JSON.stringify(issues));
  const agent = join(root, "agent.mjs");
  copyFileSync(new URL("sample/agent.mjs", import.meta.url), agent);
  const env = { ...process.env, CLABBY: "" };
  const fetch = () => execFileSync(process.execPath, [agent, "fetch"], { env, encoding: "utf8", stdio: "pipe" });
  // Types each line once the agent is ready for it.
  const refine = async (...lines) => {
    const child = spawn(process.execPath, [agent, "helper", "refine", "PROJ-3"], { env, timeout: 30_000 });
    let output = "";
    let seen = 0;
    for await (const chunk of child.stdout) {
      output += chunk;
      if (!output.slice(seen).endsWith("> ")) continue;
      seen = output.length;
      child.stdin.write(`${lines.shift() ?? "exit"}\n`);
    }
    return output;
  };
  const keys = () => {
    const { issues, others } = JSON.parse(fetch());
    return [issues, others].map((list) => list.map((i) => i.key).join());
  };
  assert.deepEqual(keys(), ["PROJ-1", "PROJ-3,PROJ-2"]);
  assert.match(await refine("shorter"), /removes these labels: status:ready, status:blocked\n/);
  assert.deepEqual(keys(), ["PROJ-1", "PROJ-3,PROJ-2"], "nothing changes before a yes");
  await refine("shorter", "yes");
  assert.deepEqual(keys(), ["PROJ-1,PROJ-3", "PROJ-2"]);
  const { fields } = JSON.parse(fetch()).issues[1];
  assert.deepEqual(fields, { labels: [{ name: "type:bug" }], status: { name: "Refined" } });

  await refine("offline");
  assert.throws(() => fetch(), /tracker is offline/);
  await refine("online");
  assert.deepEqual(keys(), ["PROJ-1,PROJ-3", "PROJ-2"]);
});

test("the merged agent keeps working until permission and completion", async (t) => {
  const root = mkdtempSync(join(tmpdir(), "trial-agent-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const cwd = join(root, "docs/examples/jira");
  mkdirSync(cwd, { recursive: true });
  const issues = join(cwd, "issues.json");
  writeFileSync(issues, JSON.stringify([{ key: "PROJ-58" }, { key: "PROJ-61" }]));
  const agent = join(root, "agent.mjs");
  copyFileSync(new URL("sample/agent.mjs", import.meta.url), agent);
  const git = (...args) => execFileSync("git", args, { cwd, encoding: "utf8" }).trim();
  git("init", "-q", "--bare", join(root, "origin.git"));
  git("init", "-q", "-b", "trunk");
  git("config", "user.name", "trial");
  git("config", "user.email", "trial@example.test");
  git("config", "commit.gpgsign", "false");
  git("remote", "add", "origin", join(root, "origin.git"));
  git("add", "issues.json");
  git("commit", "-qm", "sample");
  git("push", "-q", "origin", "trunk");
  git("switch", "-qc", "work/PROJ-58");

  const child = spawn(process.execPath, [agent, "helper", "start", "PROJ-58"], {
    cwd,
    timeout: 30_000,
    stdio: ["pipe", "pipe", "inherit"],
  });
  const closed = once(child, "close");
  const states = [];
  const commands = ["finish", "permission", "finish", "exit"];
  let output = "";
  for await (const chunk of child.stdout) {
    output += chunk;
    if (!output.endsWith("> ")) continue;
    states.push([...output.matchAll(/7501;state=(.*?):app=/g)].map((m) => m[1]));
    output = "";
    child.stdin.write(commands.shift() + "\n");
  }
  assert.deepEqual(await closed, [0, null]);
  assert.deepEqual(states, [
    ["idle", "working", "done"],
    ["working"],
    ["blocked:kind=permission"],
    ["done"],
  ]);
  assert.equal(git("rev-list", "--count", "origin/trunk"), "2");
  assert.deepEqual(JSON.parse(readFileSync(issues)), [{ key: "PROJ-61" }]);
});

test("an agent can make the next start fail or be killed", async (t) => {
  const root = mkdtempSync(join(tmpdir(), "trial-next-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const agent = join(root, "agent.mjs");
  copyFileSync(new URL("sample/agent.mjs", import.meta.url), agent);
  const cwd = join(root, "repo");
  const git = (...args) => execFileSync("git", args, { cwd, encoding: "utf8" }).trim();
  mkdirSync(cwd);
  git("init", "-q", "-b", "trunk");
  git("-c", "user.name=t", "-c", "user.email=t@example.test", "-c", "commit.gpgsign=false", "commit", "-q", "--allow-empty", "-m", "sample");
  git("remote", "add", "origin", cwd);
  git("fetch", "-q");
  const child = spawn(process.execPath, [agent, "helper", "start", "PROJ-58"], { cwd, timeout: 30_000, env: { ...process.env, CLABBY: "" } });
  const closed = once(child, "close");
  const told = ["fail start", "kill start", "exit"];
  for await (const chunk of child.stdout) if (`${chunk}`.endsWith("> ")) child.stdin.write(`${told.shift()}\n`);
  assert.deepEqual(await closed, [0, null]);
  assert.match(readFileSync(join(cwd, ".git/hooks/post-checkout"), "utf8"), /kill -9/);
  rmSync(join(cwd, ".git/hooks/post-checkout"));
  const refresh = () => execFileSync(process.execPath, [agent, "refresh", "work/PROJ-1", join(root, "wt")], { cwd, stdio: "pipe" });
  assert.throws(refresh, /told to fail/);
  assert.match(git("worktree", "list"), /\[work\/PROJ-1\]/);
  refresh(); // only the next one fails
});

test("an agent can leave the operator's own worktree in its place", async (t) => {
  const root = mkdtempSync(join(tmpdir(), "trial-replace-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const agent = join(root, "agent.mjs");
  copyFileSync(new URL("sample/agent.mjs", import.meta.url), agent);
  const git = (...args) => execFileSync("git", args, { cwd: root, encoding: "utf8" }).trim();
  git("init", "-q", "-b", "trunk", "repo");
  const user = ["-c", "user.name=t", "-c", "user.email=t@example.test", "-c", "commit.gpgsign=false"];
  git("-C", "repo", ...user, "commit", "-q", "--allow-empty", "-m", "sample");
  git("-C", "repo", "update-ref", "refs/remotes/origin/trunk", "HEAD");
  git("-C", "repo", "worktree", "add", "-q", "-b", "work/PROJ-58", "../wt");
  writeFileSync(join(root, "wt", "draft.txt"), "");
  const env = { ...process.env, CLABBY: "" };
  const options = { cwd: join(root, "wt"), env, timeout: 30_000 };
  const child = spawn(process.execPath, [agent, "helper", "start", "PROJ-58"], options);
  const closed = once(child, "close");
  for await (const chunk of child.stdout) if (`${chunk}`.endsWith("> ")) child.stdin.write("replace\n");
  assert.deepEqual(await closed, [0, null]);
  assert.equal(git("-C", "wt", "branch", "--show-current"), "own-PROJ-58");
  assert.equal(git("-C", "wt", "status", "--porcelain"), "");
});
