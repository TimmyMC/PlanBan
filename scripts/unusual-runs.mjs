// List the agent runs that need a closer look, and why. A run is the implementer's work on
// one pull request, or on an issue that never got one. Only reads: GitHub, Clabby's
// database and Claude's session logs. Prints numbers and known program names, never text
// from a conversation or the arguments of a command.
//
// Usage: node scripts/unusual-runs.mjs [NUMBER | --days N] [--json]
// NUMBER is an issue or a pull request. The default is the last 7 days.
import { execFileSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { homedir } from "node:os";
import { basename, join } from "node:path";

const IMPLEMENTER = "Zlyzart";
const WIDTH = 57; // the operator's phone
const ENOUGH = 10; // earlier runs needed to call something unusual
const PEERS = 50; // earlier runs to compare with
const REPEATED = 3; // failures of one command in one run
const PROMPT_MS = 120_000; // a tool that takes longer to start waited for permission
// These jobs fail until the owner approves, or because another job failed.
const APPROVAL_JOBS = ["Gate integrity", "CI complete"];
const FAILED = ["FAILURE", "TIMED_OUT"];
const GENERATED = /(^|\/)(pnpm-lock\.yaml|package-lock\.json|[^/]+\.(lock|snap))$|(^|\/)(snapshots|gen)\/|\/tests\/cmd\//;

const git = (...args) => execFileSync("git", args, { encoding: "utf8", maxBuffer: 64 * 1024 * 1024, stdio: ["ignore", "pipe", "ignore"] });
const plural = (n, one) => `${n.toLocaleString("en")} ${one}${n === 1 ? "" : "s"}`;
const ms = (time) => new Date(time).getTime();
const duration = (time) => {
  const minutes = Math.round(time / 60_000);
  return minutes < 60 ? `${minutes}m` : `${Math.floor(minutes / 60)}h ${minutes % 60}m`;
};
const amount = (n) => (n >= 1e6 ? `${(n / 1e6).toFixed(1)}M` : n >= 1e3 ? `${Math.round(n / 1e3)}k` : `${n}`);
const count = (map, key, n = 1) => map.set(key, (map.get(key) ?? 0) + n);
const ranked = (map) => [...map].sort((a, b) => b[1] - a[1]);

// --- GitHub

const PULL = `id number title state headRefName createdAt updatedAt mergedAt closedAt mergeCommit { oid }
  files(first: 100) { nodes { path additions deletions } }
  closingIssuesReferences(first: 5) { nodes { number } }`;
const DETAILS = `id
  reviews(first: 100) { nodes { author { __typename } state submittedAt } }
  dismissed: timelineItems(first: 100, itemTypes: REVIEW_DISMISSED_EVENT) {
    nodes { ... on ReviewDismissedEvent { previousReviewState } }
  }
  closingIssuesReferences(first: 5) { nodes { number
    labeled: timelineItems(last: 100, itemTypes: LABELED_EVENT) {
      nodes { ... on LabeledEvent { createdAt label { name } } }
    } } }
  commits(last: 30) { nodes { commit { checkSuites(first: 20) { nodes {
    checkRuns(first: 40, filterBy: { checkType: ALL }) { nodes { name conclusion startedAt } }
  } } } } }`;

function github() {
  const gh = (...args) => execFileSync("gh", args, { encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
  const query = (text, ...vars) => JSON.parse(gh("api", "graphql", "-f", `query=${text}`, ...vars)).data;
  const repo = JSON.parse(gh("repo", "view", "--json", "nameWithOwner")).nameWithOwner;
  return {
    /** Pull requests, newest first, until `done` says there are enough. */
    pulls(done) {
      const pulls = [];
      for (let after = ""; ; ) {
        const { search } = query(
          `query($q:String!){search(type:ISSUE,first:50${after},query:$q){pageInfo{hasNextPage endCursor} nodes{... on PullRequest{${PULL}}}}}`,
          "-f",
          `q=repo:${repo} is:pr author:${IMPLEMENTER} sort:created-desc`,
        );
        pulls.push(...search.nodes);
        if (!search.pageInfo.hasNextPage || done(pulls)) return pulls;
        after = `,after:"${search.pageInfo.endCursor}"`;
      }
    },
    details(pulls) {
      for (let i = 0; i < pulls.length; i += 10) {
        const ids = pulls.slice(i, i + 10).flatMap((pull) => ["-f", `ids[]=${pull.id}`]);
        const { nodes } = query(`query($ids:[ID!]!){nodes(ids:$ids){... on PullRequest{${DETAILS}}}}`, ...ids);
        nodes.forEach((node, at) => Object.assign(pulls[i + at], node));
      }
    },
  };
}

// --- Clabby's database

function clabbyRuns(sqlite, folders, notes) {
  const files = folders.map((dir) => join(dir, "docs/examples/github-live/.clabby/github.db")).filter(existsSync);
  const rows = [];
  let read = 0;
  for (const file of files) {
    try {
      const db = new sqlite.DatabaseSync(file, { readOnly: true });
      // A checkout with an old Clabby has a database from before it started agents.
      const started = db.prepare("SELECT 1 FROM sqlite_master WHERE name = 'runs'").get();
      if (started) rows.push(...db.prepare("SELECT issue_key, agent, state, branch, created_at, updated_at FROM runs ORDER BY id").all());
      db.close();
      read++;
    } catch {} // reported below
  }
  if (!files.length || read < files.length)
    notes.push("Clabby's database is missing or unreadable: runs without a PR and some retries are unknown.");
  return rows.map((row) => ({ ...row, issue: Number(row.issue_key.match(/^GH-(\d+)$/)?.[1]) })).filter((row) => row.issue);
}

// --- Claude's session logs

const PROGRAMS = ["cargo", "git", "gh", "just", "pnpm", "npm", "node", "python", "rex", "clabby", "diesel"];
const NESTED = ["gh", "rex"]; // programs whose commands have two words

/** A name for a command that can't contain a secret, or null for an unknown program. */
function commandName(text) {
  const plain = text
    .replace(/<<-?\s*(['"]?)(\w+)\1([^\n]*)\n[\s\S]*?\n\s*\2(?=\s|$)/g, "$3")
    .replace(/'[^']*'|"(?:\\.|[^"\\])*"/g, "_");
  // The exit code comes from the last statement. ponytail: `set -e` can stop earlier.
  const last = plain.split(/\n|;/).filter((s) => s.trim()).at(-1) ?? "";
  const names = last.split(/&&|\|\|/).map((part) => {
    const words = part.split("|")[0].trim().split(/\s+/);
    while (/^\w+=/.test(words[0])) words.shift();
    const script = words.map((w) => w.match(/^(?:\.\/)?(scripts\/[\w.-]+)$/)?.[1]).find((w) => w && existsSync(w));
    if (script) return basename(script);
    if (!PROGRAMS.includes(words[0])) return null;
    const rest = ["node", "python"].includes(words[0]) ? [] : words.slice(1, NESTED.includes(words[0]) ? 3 : 2);
    const end = rest.findIndex((w) => !/^[a-z][a-z-]{1,15}$/.test(w));
    return [words[0], ...rest.slice(0, end < 0 ? undefined : end)].join(" ");
  });
  return names.filter(Boolean).join(" && ") || null;
}

/** Everything the logs say, as events sorted by time. Each event knows its git branch. */
function sessionEvents(main, notes) {
  const root = join(process.env.CLAUDE_CONFIG_DIR ?? join(homedir(), ".claude"), "projects");
  const prefix = main.replace(/[^a-zA-Z0-9]/g, "-").toLowerCase();
  const events = [];
  const damaged = new Set();
  const seen = new Set(); // a resumed session can repeat earlier entries
  let unreadable = 0;
  let files = [];
  try {
    files = readdirSync(root)
      .filter((dir) => dir.toLowerCase() === prefix || dir.toLowerCase().startsWith(`${prefix}-`))
      .flatMap((dir) => readdirSync(join(root, dir), { recursive: true }).map((file) => join(root, dir, file)))
      .filter((file) => file.endsWith(".jsonl"));
  } catch {} // no logs: every run says so
  for (const file of files) {
    let lines;
    try {
      lines = readFileSync(file, "utf8").split("\n");
    } catch {
      unreadable++;
      continue;
    }
    const tools = new Map();
    let branch;
    lines.forEach((line, at) => {
      if (!line.trim()) return;
      let row;
      try {
        row = JSON.parse(line);
      } catch {
        if (at < lines.length - 1) damaged.add(file); // the last line may still be written
        return;
      }
      if (row === null || typeof row !== "object") return damaged.add(file);
      branch = row.gitBranch ?? branch;
      const id = row.uuid ?? (row.type === "call-started" ? row.toolUseId : null);
      if (id && seen.has(id)) return;
      seen.add(id);
      const event = { branch, file, session: row.sessionId, side: Boolean(row.isSidechain), at: ms(row.timestamp) };
      const content = Array.isArray(row.message?.content) ? row.message.content : [];
      if (row.type === "pr-link") events.push({ ...event, kind: "link", pull: row.prNumber });
      else if (row.type === "call-started") events.push({ ...event, kind: "tool" });
      else if (row.type === "assistant") {
        for (const part of content) if (part.type === "tool_use") tools.set(part.id, part);
        const use = row.message?.usage;
        // Re-reading the cache is cheap and would hide everything else.
        const tokens = use && (use.input_tokens ?? 0) + (use.cache_creation_input_tokens ?? 0) + (use.output_tokens ?? 0);
        events.push({ ...event, kind: "reply", message: row.message?.id, tokens });
      } else if (row.type === "user" && row.origin) {
        events.push({ ...event, kind: row.origin.kind === "human" ? "human" : "wake" });
      } else if (row.type === "user") {
        const results = content.filter((part) => part.type === "tool_result");
        if (!results.length) events.push({ ...event, kind: "other" });
        for (const result of results) {
          const tool = tools.get(result.tool_use_id);
          const refused = result.is_error && JSON.stringify(result.content ?? "").includes("The user doesn't want to");
          const asked = refused || ["AskUserQuestion", "ExitPlanMode"].includes(tool?.name);
          const text = tool?.input?.command;
          const failed = result.is_error && !refused && typeof text === "string";
          events.push({ ...event, kind: asked ? "asked" : "result", failed: failed ? { text, name: commandName(text) } : null });
        }
      }
    });
  }
  if (unreadable) notes.push(`${plural(unreadable, "session log")} could not be read.`);
  return { events: events.sort((a, b) => a.at - b.at), damaged };
}

/** What the logs say about the work on some branches, up to a moment. */
function work(logs, branches, end) {
  const mine = logs.events.filter((e) => branches.includes(e.branch) && !(e.at > end));
  const files = [...new Set(mine.filter((e) => e.kind === "reply").map((e) => e.file))];
  const sessions = [...new Set(mine.filter((e) => e.kind === "reply").map((e) => e.session))];
  const tokens = new Map();
  for (const e of mine) if (e.tokens) tokens.set(e.message, e.tokens);
  const result = { working: 0, waiting: 0, steps: 0, own: true, failures: new Map(), files, sessions };
  result.tokens = [...tokens.values()].reduce((a, b) => a + b, 0);
  for (const { failed } of mine) if (failed) count(result.failures, failed.name ?? failed.text);
  for (const file of files) {
    // Walk the whole session, so that a gap spent on another branch isn't counted here.
    const all = logs.events.filter((e) => e.file === file && !e.side && e.kind !== "link");
    const firstHuman = all.find((e) => e.kind === "human");
    if (firstHuman && !branches.includes(firstHuman.branch)) result.own = false;
    let stepped = false; // refusing a tool and then explaining why is one interruption
    all.forEach((e, i) => {
      if (e.kind === "reply") stepped = false;
      if (!branches.includes(e.branch) || e.at > end) return;
      const gap = i ? e.at - all[i - 1].at : 0;
      const prompted = e.kind === "asked" || (e.kind === "tool" && gap > PROMPT_MS);
      if (prompted) result.waiting += gap;
      else if (e.kind !== "human" && e.kind !== "wake") result.working += gap;
      if ((prompted || e.kind === "human") && e !== firstHuman && !stepped) {
        result.steps++;
        stepped = true;
      }
    });
  }
  return result;
}

// --- One run

/** The earlier pull request that wrote most of the code a fix replaced. */
function fixes(pull, earlier) {
  if (!/^fix\b/.test(pull.title) || !pull.mergeCommit) return null;
  const merge = pull.mergeCommit.oid;
  const blamed = new Map();
  let file;
  for (const line of git("diff", "-U0", "--no-ext-diff", "--no-color", `${merge}^`, merge).split("\n")) {
    if (line.startsWith("--- ")) file = line.startsWith("--- a/") ? line.slice(6).trim() : null;
    const [, from, length = "1"] = line.match(/^@@ -(\d+)(?:,(\d+))? /) ?? [];
    if (!file || !from || from === "0" || GENERATED.test(file) || /(\.md$|(^|\/)tests?\/)/.test(file)) continue;
    // For added lines, look at the line above them.
    const range = `${from},+${Math.max(1, Number(length))}`;
    for (const row of git("blame", "-l", "-s", "-L", range, `${merge}^`, "--", file).split("\n"))
      if (row) count(blamed, row.replace(/^\^/, "").split(" ")[0]);
  }
  const [commit, lines] = ranked(blamed)[0] ?? [];
  const total = [...blamed.values()].reduce((a, b) => a + b, 0);
  if (lines * 2 <= total) return null; // several changes at once: nothing to point at
  const number = commit && Number(git("log", "-1", "--format=%s", commit).match(/\(#(\d+)\)\s*$/)?.[1]);
  return earlier.some((other) => other.pull?.number === number) ? number : null;
}

function size(pull) {
  const files = pull.files.nodes.filter(({ path }) => !GENERATED.test(path));
  const code = files.map(({ path }) => path).filter((path) => !path.endsWith(".md"));
  const parts = new Set(code.map((path) => path.match(/^(crates\/[^/]+|[^/]+(?=\/))/)?.[0] ?? "."));
  return {
    // ponytail: GitHub gives 100 files at once; a larger pull request stands out anyway.
    lines: files.reduce((sum, file) => sum + file.additions + file.deletions, 0),
    files: code.length,
    parts: parts.size,
  };
}

/** Tukey's rule for values that are far out, and at least twice the median. */
function usual(values) {
  if (values.length < ENOUGH) return null;
  const sorted = values.toSorted((a, b) => a - b);
  const at = (q) => {
    const i = q * (sorted.length - 1);
    return sorted[Math.floor(i)] + (sorted[Math.ceil(i)] - sorted[Math.floor(i)]) * (i % 1);
  };
  const [low, median, high] = [0.25, 0.5, 0.75].map(at);
  return { median, limit: Math.max(high + 3 * (high - low), 2 * median) };
}

function fromGithub(pull, run, reasons) {
  const checks = pull.commits.nodes.map(({ commit }) => commit.checkSuites.nodes.flatMap((suite) => suite.checkRuns.nodes));
  run.jobs = new Map();
  for (const { name, conclusion } of checks.flat())
    if (FAILED.includes(conclusion) && !APPROVAL_JOBS.includes(name)) count(run.jobs, name);
  if (run.jobs.size) reasons.push(`CI failed: ${ranked(run.jobs).map(([job, n]) => `${job} ×${n}`).join(", ")}`);

  const states = [...pull.reviews.nodes.map((r) => r.state), ...pull.dismissed.nodes.map((d) => d.previousReviewState)];
  const rounds = states.filter((state) => state === "CHANGES_REQUESTED").length;
  if (rounds) reasons.push(`changes requested ${plural(rounds, "time")}`);

  // The operator's turn lasts from a push until they approve it or it is replaced, unless
  // something else needed fixing first. It includes the time CI takes.
  const pushes = checks
    .map((runs) => ({ runs, at: Math.min(...runs.map((r) => ms(r.startedAt)).filter((t) => t > 0)) }))
    .filter(({ at }) => Number.isFinite(at))
    .sort((a, b) => a.at - b.at);
  const reviews = pull.reviews.nodes.map((r) => ({ state: r.state, person: r.author?.__typename === "User", at: ms(r.submittedAt) }));
  pushes.forEach(({ runs, at }, i) => {
    const next = pushes[i + 1]?.at ?? run.end;
    const during = reviews.filter((r) => r.at >= at && r.at < next);
    const approval = during.find((r) => r.person && ["APPROVED", "DISMISSED"].includes(r.state));
    const failed = runs.filter((r) => FAILED.includes(r.conclusion)).map((r) => r.name);
    const broken =
      failed.some((job) => !APPROVAL_JOBS.includes(job)) ||
      during.some((r) => r.state === "CHANGES_REQUESTED" || (r.state === "DISMISSED" && !r.person));
    if (approval || (failed.includes("Gate integrity") && !broken)) run.waiting += (approval?.at ?? next) - at;
  });
}

function examine(run, earlier, logs) {
  const { pull, log, clabby } = run;
  const reasons = [];
  const compare = (key, show, extra = () => true) => {
    if (run[key] == null) return;
    const normal = usual(earlier.slice(0, PEERS).map((other) => other[key]).filter((value) => value != null));
    if (!normal) run.notCompared.push(key);
    else if (run[key] > normal.limit && extra()) reasons.push(`${show(run[key])}, usually ${show(normal.median, true)}`);
  };
  run.waiting = log.waiting;
  if (pull) {
    fromGithub(pull, run, reasons);
    compare("lines", (n, short) => (short ? Math.round(n).toLocaleString("en") : `${plural(n, "line")} changed`));
    compare("files", (n, short) => (short ? Math.round(n) : `${plural(n, "file")} in ${run.parts} parts of the program`), () => run.parts > 2);
    try {
      const broken = fixes(pull, earlier);
      if (broken) reasons.push(`fixes code from #${broken}`);
    } catch {
      run.unknown.push("which PR it fixes: run git fetch");
    }
  }
  for (const [command, n] of ranked(log.failures))
    if (n >= REPEATED) reasons.push(`${logs.names.get(command) ?? "the same other command"} failed ${n} times`);
  // In a conversation every message is the operator's, so only an unusual number counts.
  if (log.own && log.steps) reasons.push(`the operator stepped in ${plural(log.steps, "time")}`);
  else compare("steps", (n, short) => (short ? Math.round(n) : `the operator stepped in ${plural(n, "time")}`));
  compare("working", (n, short) => (short ? duration(n) : `worked ${duration(n)}`));
  compare("tokens", (n, short) => (short ? amount(n) : `${amount(n)} tokens`));

  const labels = (pull?.closingIssuesReferences.nodes ?? [])
    .filter((issue) => issue.number === run.issue)
    .flatMap((issue) => issue.labeled?.nodes ?? [])
    .filter((e) => ms(e.createdAt) <= run.end);
  const claims = labels.filter((e) => e.label?.name === "status:in-progress");
  const starts = Math.max(claims.length, clabby.length);
  if (starts > 1) reasons.push(`started ${starts} times`);
  const dropped = labels.find(
    (e) => ["status:deferred", "status:needs-decision"].includes(e.label?.name) && claims.length && e.createdAt > claims[0].createdAt,
  );
  if (dropped) reasons.push(`put back as ${dropped.label.name.slice(7)}`);
  if (pull?.state === "CLOSED") reasons.push("given up: PR closed without merging");
  if (!pull && clabby.at(-1).state === "released") reasons.push("given up: released without a PR");
  run.reasons = reasons;
}

/** Combine what is known about one run, before comparing it with others. */
function describe(pull, clabby, logs, now) {
  const issue = pull
    ? (pull.closingIssuesReferences.nodes[0]?.number ?? (Number(pull.headRefName.match(/^clabby\/GH-(\d+)/)?.[1]) || null))
    : clabby[0].issue;
  const last = clabby.at(-1);
  const start = ms(pull?.createdAt ?? clabby[0].created_at);
  const end = pull ? ms(pull.mergedAt ?? pull.closedAt ?? now) : last.state === "released" ? ms(last.updated_at) : now;
  const branches = [...new Set([...(pull ? [pull.headRefName] : []), ...clabby.map((row) => row.branch)])];
  const log = work(logs, branches, end);
  const unknown = [];
  const others = [...new Set(clabby.map((row) => row.agent).filter((agent) => agent !== "claude"))];
  if (others.length) unknown.push(`built by ${others.join(", ")}, whose log isn't read`);
  else if (!log.files.length) {
    const linked = pull ? logs.events.filter((e) => e.kind === "link" && e.pull === pull.number) : [];
    log.files = [...new Set(linked.map((e) => e.file))];
    log.sessions = [...new Set(linked.map((e) => e.session))];
    unknown.push(log.files.length ? "its session didn't record this branch" : "no Claude log found");
  }
  if (log.files.some((file) => logs.damaged.has(file))) unknown.push("part of its log is unreadable");
  const known = !unknown.length;
  return {
    issue, pull, clabby, start, end, log, unknown, notCompared: [],
    ...(pull ? size(pull) : {}),
    working: known ? log.working : null,
    tokens: known && log.tokens ? log.tokens : null,
    steps: known && !log.own ? log.steps : null,
  };
}

// --- Output

function wrap(text, indent) {
  const lines = [];
  let line = "";
  // A word can be longer than the screen, such as the name of a job.
  for (const word of text.split(" ").flatMap((w) => w.match(new RegExp(`.{1,${WIDTH - indent.length}}`, "gu")) ?? [])) {
    if (line && indent.length + line.length + 1 + word.length > WIDTH) {
      lines.push(indent + line);
      line = word;
    } else line += (line ? " " : "") + word;
  }
  return [...lines, indent + line].join("\n");
}

function print({ period, runs, normal, commands, jobs, notes }) {
  const flagged = runs.filter((run) => run.reasons.length);
  const unknown = runs.filter((run) => !run.reasons.length);
  const name = (run) => [run.pr && `#${run.pr}`, run.issue && `issue #${run.issue}`].filter(Boolean).join(", ");
  const total = runs.length + normal;
  console.log(wrap(`${plural(total, "run")}${period}: ${flagged.length} flagged, ${normal} normal, ${unknown.length} unknown`, ""));
  for (const run of flagged) {
    console.log(`\n${wrap(`${name(run)}${run.title ? `: ${run.title}` : ""}`, "")}`);
    for (const reason of run.reasons) console.log(wrap(reason, "  "));
    for (const reason of run.unknown) console.log(wrap(`unknown: ${reason}`, "  "));
    const worked = run.workingMinutes == null || run.reasons.some((r) => r.startsWith("worked ")) ? "" : `worked ${duration(run.workingMinutes * 60_000)}, `;
    console.log(wrap(`${worked}waited ${duration(run.approvalMinutes * 60_000)} for approval`, "  "));
    for (const session of run.sessions) console.log(wrap(`session ${session}`, "  "));
  }
  if (unknown.length) console.log("\nUnknown, nothing unusual on GitHub:");
  for (const run of unknown) {
    console.log(wrap(`${name(run)}: ${run.unknown.join("; ")}`, "  "));
    for (const session of run.sessions) console.log(wrap(`session ${session}`, "    "));
  }
  for (const [title, list] of [["Commands that failed most", commands], ["CI jobs that failed most", jobs]]) {
    if (!list) continue;
    console.log(`\n${title}:${list.length ? "" : " none"}`);
    for (const { name, failures } of list) console.log(wrap(`${failures} ${name}`, "  "));
  }
  if (notes.length) console.log("");
  for (const note of notes) console.log(wrap(note, ""));
  if (runs.some((run) => run.sessions.length)) console.log(`\n${wrap("A session is a file of that name under ~/.claude/projects.", "")}`);
}

// --- Main

const args = process.argv.slice(2);
const take = (flag) => {
  const at = args.indexOf(flag);
  return at < 0 ? undefined : (args.splice(at, 2)[1] ?? "");
};

try {
  const file = take("--fixture"); // offline tests replace every GitHub read
  const fixture = file && JSON.parse(readFileSync(file, "utf8"));
  const days = take("--days");
  const json = args.includes("--json") && Boolean(args.splice(args.indexOf("--json"), 1));
  const [target, ...rest] = args;
  if (rest.length || (target && (days !== undefined || !/^[1-9]\d*$/.test(target))) || (days !== undefined && !(Number(days) > 0)))
    throw new Error("usage: unusual-runs.mjs [NUMBER | --days N] [--json]");
  const number = Number(target);
  const sqlite = await sqliteModule();

  const now = fixture ? ms(fixture.now) : Date.now();
  const since = now - Number(days ?? 7) * 86_400_000;
  const about = (pull) =>
    [pull.number, ...pull.closingIssuesReferences.nodes.map((issue) => issue.number)].includes(number) ||
    new RegExp(`^clabby/GH-${number}(-|$)`).test(pull.headRefName);
  const wanted = (pull) => (target ? about(pull) : ms(pull.closedAt ?? pull.updatedAt) >= since);
  const source = fixture ? { pulls: () => fixture.pulls, details() {} } : github();
  const pulls = source.pulls((so_far) => {
    const last = so_far.findLastIndex(wanted);
    return (last >= 0 || !target) && so_far.length - last > PEERS;
  });
  source.details(pulls.filter(wanted));

  const notes = [];
  const folders = [...git("worktree", "list", "--porcelain").matchAll(/^worktree (.*)$/gm)].map((match) => match[1].trim());
  const rows = clabbyRuns(sqlite, folders, notes);
  const logs = sessionEvents(folders[0], notes);
  logs.names = new Map(logs.events.filter((e) => e.failed?.name).map((e) => [e.failed.name, e.failed.name]));

  const byIssue = Map.groupBy(rows, (row) => row.issue);
  const branches = new Set(pulls.map((pull) => pull.headRefName));
  const covered = new Set();
  const all = pulls.map((pull) => {
    const run = describe(pull, [], logs, now);
    // A start whose branch belongs to another pull request is that pull request's run.
    const clabby = (byIssue.get(run.issue) ?? []).filter((row) => row.branch === pull.headRefName || !branches.has(row.branch));
    if (run.issue) covered.add(run.issue);
    return clabby.length ? describe(pull, clabby, logs, now) : run;
  });
  for (const [issue, clabby] of byIssue) if (!covered.has(issue)) all.push(describe(null, clabby, logs, now));

  const chosen = all.filter((run) => (run.pull ? wanted(run.pull) : target ? run.issue === number : run.end >= since));
  if (target && !chosen.length) throw new Error(`no run found for #${number}`);
  chosen.sort((a, b) => b.start - a.start);
  for (const run of chosen) {
    const earlier = all.filter((other) => other.start < run.start).sort((a, b) => b.start - a.start);
    examine(run, earlier, logs);
  }

  const labels = { lines: "size", files: "size", working: "time", tokens: "tokens", steps: "messages" };
  const missing = new Map();
  for (const run of chosen) for (const label of new Set(run.notCompared.map((key) => labels[key]))) count(missing, label);
  for (const [label, n] of missing)
    notes.push(`Too few earlier runs to compare the ${label} of ${plural(n, "run")}: it takes ${ENOUGH}.`);

  const printable = (text) => text.replace(/[\p{Cc}\p{Cf}]/gu, "");
  const top = (map) => ranked(map).slice(0, 5).map(([name, failures]) => ({ name: printable(name), failures }));
  const failures = new Map();
  const jobs = new Map();
  if (!target) {
    // Every session counts here, also when its branch is unknown.
    for (const e of logs.events) if (e.failed?.name && e.at >= since && e.at <= now) count(failures, e.failed.name);
    for (const run of chosen) for (const [job, n] of run.jobs ?? []) count(jobs, job, n);
  }
  const shown = chosen.filter((run) => run.reasons.length || run.unknown.length);
  const report = {
    period: target ? ` for #${number}` : ` in ${plural(Number(days ?? 7), "day")}`,
    runs: shown.map((run) => ({
      issue: run.issue,
      pr: run.pull?.number ?? null,
      title: run.pull ? printable(run.pull.title) : null,
      reasons: run.reasons.map(printable),
      unknown: run.unknown.map(printable),
      notCompared: run.notCompared,
      workingMinutes: run.working == null ? null : Math.round(run.working / 60_000),
      approvalMinutes: Math.round(run.waiting / 60_000),
      tokens: run.tokens,
      sessions: run.log.sessions,
      logs: run.log.files,
    })),
    normal: chosen.length - shown.length,
    commands: target ? null : top(failures),
    jobs: target ? null : top(jobs),
    notes,
  };
  if (json) console.log(JSON.stringify({ ...report, period: report.period.trim() }, null, 2));
  else print(report);
} catch (error) {
  console.error(error.message.split("\n")[0]);
  process.exitCode = 1;
}

/** Node's own SQLite, without its warning that it is experimental. */
async function sqliteModule() {
  const warn = process.emitWarning;
  process.emitWarning = () => {};
  try {
    return await import("node:sqlite");
  } catch {
    return null; // an old Node: reading the database then fails and is reported
  } finally {
    process.emitWarning = warn;
  }
}
