// The same layout as sample/setup.sh, without Docker or a terminal.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

test("the trial clears waits as each blocker finishes", (t) => {
  const root = mkdtempSync(join(tmpdir(), "trial-waits-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const cwd = join(root, "docs/examples/jira");
  mkdirSync(cwd, { recursive: true });
  const agent = join(root, "agent.mjs");
  copyFileSync(new URL("sample/agent.mjs", import.meta.url), agent);
  const check = (overlap, dependency) => {
    const rows = [[12, overlap], [31, dependency], [61, "To Do"], [67, "To Do"]];
    writeFileSync(join(cwd, "issues.json"), JSON.stringify(rows.map(([n, name]) =>
      ({ key: `PROJ-${n}`, fields: { status: { name } } }))));
    return Object.keys(JSON.parse(execFileSync(process.execPath, [agent, "next"])).waiting);
  };
  assert.deepEqual(check("In Progress", "In Review"), ["PROJ-61", "PROJ-67"]);
  assert.deepEqual(check("In Progress", "Done"), ["PROJ-61"]);
  assert.deepEqual(check("Done", "Done"), []);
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
