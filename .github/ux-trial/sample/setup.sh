#!/bin/sh
# Runs in the box: turns the sample project into a Git repository with a local remote.
set -eu
cp /trial/.github/ux-trial/sample/agent.mjs /trial/agent.mjs
# Screenshots of the box lack pictures. Without the size of a cell, Clabby shows labels as text.
mv /trial/clabby /trial/clabby-program
printf 'first copy' > /trial/clabby-program.0.old
printf 'last copy' > /trial/clabby-program.99.old
# The program as an installed release, which updates itself, and a newer one that a stand-in can
# publish. Every text keeps its length, so the program still works.
node -e '
  const fs = require("fs");
  const program = "/trial/clabby-program";
  const said = require("child_process").execFileSync(program, ["--version"], { encoding: "utf8" });
  const source = said.trim().replace("clabby ", "");
  const bytes = fs.readFileSync(program, "latin1");
  const release = (path, version) =>
    fs.writeFileSync(path, bytes.replaceAll(source, version), { encoding: "latin1", mode: 0o755 });
  const installed = source.replace("(source)", "(trial1)");
  release("/trial/clabby-next", installed.replace(/^\d\.\d\.\d/, "0.9.0"));
  fs.rmSync(program);
  release(program, installed);'
cat > /trial/clabby <<'END'
#!/bin/sh
# Opened below the project, so that a stand-in can add another one that is closer.
[ "$PWD" != /trial/docs/examples/jira ] || cd below
CLABBY_REX="sh /trial/rex.sh $CLABBY_REX" exec /trial/clabby-program "$@"
END
cat > /trial/rex.sh <<'END'
# Gets the real command, then its arguments: block call -s SESSION -b BLOCK size
for last; do :; done
case "$*" in *" block call "*) [ "$last" != size ] || exit 1 ;; esac
exec "$@"
END
chmod +x /trial/clabby
cd /trial/docs/examples/jira
mkdir below
cat /trial/.github/ux-trial/sample/start.toml >> clabby.toml
# The tracker also reports issues without a place on the board.
sed -i 's|^fetch = .*|fetch = "node /trial/agent.mjs fetch"|; s|^items .*|items = "issues"\nothers = "others"|' clabby.toml
# issues.json has a single issue to do, and a trial starts several. Two of these wait for others.
node -e '
  const fs = require("fs");
  const issues = JSON.parse(fs.readFileSync("issues.json"));
  const todo = issues.find((i) => i.fields.status.name === "To Do");
  for (const [n, summary] of [[61, "Show the last sync time"], [67, "Explain a failed login"],
      [68, "Remember the last search"], [69, "Round prices to whole cents"]])
    issues.push({ ...todo, key: `PROJ-${n}`, self: todo.self.replace(/\d+$/, 10000 + n), fields: { ...todo.fields, summary } });
  const label = (name, color) => ({ name, color });
  const others = [
    ["Search orders by date", [label("roadmap", "d4c5f9")]],
    ["Export invoices", [label("roadmap", "d4c5f9"), label("area:billing", "90caf9")]],
    ["Dark mode", [label("roadmap", "d4c5f9")]],
    ["Translate the emails", [label("roadmap", "d4c5f9"), label("priority:low", "c2e0c6")]],
    ["Gift cards", [label("roadmap", "d4c5f9")]],
    ["Show similar products", [label("roadmap", "d4c5f9")]],
    ["The cart forgets everything after a customer signs in on a second device, but only sometimes",
      [label("status:ready", "0e8a16"), label("status:blocked", "b60205"), label("type:bug", "d73a4a"),
        label("priority:high", "e53935"), label("area:cart", "90caf9")]],
  ];
  for (const [n, [summary, labels]] of others.entries())
    issues.push({ key: `PROJ-${70 + n}`, self: `https://github.com/example/shop/issues/${70 + n}`, fields: { summary, labels } });
  fs.writeFileSync("issues.json", JSON.stringify(issues, null, 2));'
git config --global user.name trial
git config --global user.email trial@example.test
printf '.clabby/\nbelow/\n' > .gitignore
git init -q -b trunk
git add -A
git commit -qm sample
git init -q --bare -b trunk /trial/origin.git
git remote add origin /trial/origin.git
git push -q origin trunk
