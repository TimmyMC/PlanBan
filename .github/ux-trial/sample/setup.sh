#!/bin/sh
# Runs in the box: turns the sample project into a Git repository with a local remote.
set -eu
cp /trial/.github/ux-trial/sample/agent.mjs /trial/agent.mjs
cd /trial/docs/examples/jira
cat /trial/.github/ux-trial/sample/start.toml >> clabby.toml
# The sample has a single issue to do.
node -e '
  const fs = require("fs");
  const issues = JSON.parse(fs.readFileSync("issues.json"));
  const todo = issues.find((i) => i.fields.status.name === "To Do");
  for (const [n, summary] of [[61, "Show the last sync time"], [67, "Explain a failed login"]])
    issues.push({ ...todo, key: `PROJ-${n}`, self: todo.self.replace(/\d+$/, 10000 + n), fields: { ...todo.fields, summary } });
  fs.writeFileSync("issues.json", JSON.stringify(issues, null, 2));'
git config --global user.name trial
git config --global user.email trial@example.test
printf '.clabby/\n' > .gitignore
git init -q -b trunk
git add -A
git commit -qm sample
git init -q --bare -b trunk /trial/origin.git
git remote add origin /trial/origin.git
git push -q origin trunk
