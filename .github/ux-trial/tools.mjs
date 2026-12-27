// The only tools of the trial agent, as an MCP server on stdin and stdout. Each one uses the box
// and nothing else: the agent can't run a command, read a file or reach the network.
//
//   node tools.mjs BOX PICTURES
//
// BOX is the container that start.sh started. PICTURES is a folder for the screenshots.
import { execFile } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { createInterface } from "node:readline";

const [box, pictures] = process.argv.slice(2);
mkdirSync(pictures, { recursive: true });
// After this many seconds the agent may only write its report.
const deadline = Date.now() + Number(process.env.TRIAL_SECONDS || 720) * 1000;

// Rex leaves out the background of inverted text, and a terminal shows links as plain text.
const STYLE = `<style>[style*="invert"] { background: #fff; color: #000 } a { color: inherit; text-decoration: none }</style>`;
const PROJECT = "/trial/docs/examples/jira";
const sleep = (ms) => new Promise((done) => setTimeout(done, ms));

function run(...args) {
  return new Promise((done, fail) => {
    const options = { encoding: "utf8", maxBuffer: 32 * 1024 * 1024, timeout: 30_000 };
    execFile("docker", ["exec", box, ...args], options, (error, stdout, stderr) =>
      error ? fail(new Error(stderr.trim() || error.message)) : done(stdout),
    );
  });
}
const rex = async (...args) => run("rex", ...args);
const call = async ({ block }, method, args = {}) =>
  JSON.parse(await rex("block", "call", "-s", session, "-b", block, method, JSON.stringify(args)));

// Panes get short names in the order in which they are first seen. All are in one Rex session,
// like the operator's.
const panes = [];
let session;
let current;

async function open() {
  if (!session) return [];
  // The session is gone once its last pane closes.
  const list = await rex("block", "ls", "-s", session, "--json").catch(() => '{"blocks":[]}');
  return JSON.parse(list).blocks.map(({ block_id: block, label }) => {
    let pane = panes.find((p) => p.block === block);
    if (!pane) panes.push((pane = { name: `pane${panes.length + 1}`, block }));
    return Object.assign(pane, { label });
  });
}

async function find(name = current) {
  const list = await open();
  const pane = list.find((p) => p.name === name);
  if (pane) return pane;
  const names = list.map((p) => p.name).join(", ") || "none, so open one";
  throw new Error(`${name ?? "No pane"} is not open. Open panes: ${names}`);
}

// Only what is on the screen, not what scrolled away.
async function lines(pane) {
  const { rows } = await call(pane, "size");
  const text = await rex("capture", "-s", session, "-b", pane.block);
  return text.replace(/\n$/, "").split("\n").slice(-rows);
}

async function screen(pane) {
  let last;
  for (let i = 0; i < 12; i++) {
    await sleep(400);
    const now = (await lines(pane)).join("\n");
    if (now === last) break;
    last = now;
  }
  return `${pane.name}:\n${last.trimEnd()}`;
}

async function resize(pane, columns, rows) {
  await call(pane, "resize", { columns, rows });
}

const target = { pane: { type: "string", description: "Such as pane2. The last opened if left out" } };
const number = { type: "integer", minimum: 1, maximum: 400 };
const size = { columns: number, rows: number };
const text = { type: "string" };

const tools = {
  open: {
    description:
      "Open the board in a terminal of this size, or run another clabby command. A phone is 57x30, a desktop 160x45. To go on with the same board on another device, use resize.",
    properties: { ...size, command: { type: "string", description: "Such as: start PROJ-58. Default: board" } },
    required: ["columns", "rows"],
    async run({ columns, rows, command = "board" }) {
      const env = ["PATH", "CLABBY_REX", "TERM", "LANG"].flatMap((name) => ["--env", name]);
      const words = command.trim().split(/\s+/);
      const program = ["-c", PROJECT, "--keep-open", ...env, "--shell=none", "--json", "--", "clabby", ...words];
      const known = (await open()).length;
      const created = JSON.parse(await rex(...(known ? ["window", "new", "-s", session] : ["new"]), ...program));
      if (!known) session = created.session_id;
      const [block] = (known ? created : created.initial_windows[0]).block_ids;
      const pane = { command: `clabby ${command}`, block };
      pane.name = `pane${panes.push(pane)}`;
      current = pane.name;
      await resize(pane, columns, rows);
      return screen(pane);
    },
  },
  press: {
    description: "Press a key, such as down, enter, esc, ctrl+c or s.",
    properties: { key: text, ...target },
    required: ["key"],
    async run({ key, pane }) {
      const to = await find(pane);
      await rex("send-key", "-s", session, "-b", to.block, "--", key);
      return screen(to);
    },
  },
  tap: {
    description: "Tap a text on the screen, or a position counted from 1.",
    properties: { text, column: number, row: number, ...target },
    async run({ text, column, row, pane }) {
      const to = await find(pane);
      if (text) {
        const found = (await lines(to)).flatMap((line, i) => {
          const at = line.indexOf(text);
          return at < 0 ? [] : [[[...line.slice(0, at)].length + Math.ceil([...text].length / 2), i + 1]];
        });
        if (!found.length) throw new Error(`"${text}" is not on the screen`);
        if (found.length > 1) {
          const places = found.map(([c, r]) => `column ${c} row ${r}`).join(", ");
          throw new Error(`"${text}" is there ${found.length} times: ${places}. Tap one of these positions`);
        }
        [[column, row]] = found;
      }
      if (!column || !row) throw new Error("Give a text, or a column and a row");
      const mouse = `\x1b[<0;${column};${row}`;
      await rex("send", "-s", session, "-b", to.block, `${mouse}M${mouse}m`);
      return screen(to);
    },
  },
  type: {
    description: "Type text without pressing Enter.",
    properties: { text, ...target },
    required: ["text"],
    async run({ text, pane }) {
      const to = await find(pane);
      await rex("send", "-s", session, "-b", to.block, "--", text);
      return screen(to);
    },
  },
  resize: {
    description: "Change the size of a pane.",
    properties: { ...size, ...target },
    required: ["columns", "rows"],
    async run({ columns, rows, pane }) {
      const to = await find(pane);
      await resize(to, columns, rows);
      return screen(to);
    },
  },
  look: {
    description:
      "See the screen of a pane as text and as a picture. Name a picture in the report to show it there. Its font and colors differ from a real phone.",
    properties: target,
    async run({ pane }) {
      const to = await find(pane);
      const seen = await screen(to);
      const { columns, rows } = await call(to, "size");
      const page = "/tmp/screen.html";
      const picture = "/tmp/screen.png";
      const save = `{ echo '${STYLE}'; rex capture -s "$1" -b "$2" --format=html; } > ${page}`;
      await run("sh", "-c", save, "sh", session, to.block);
      await run(
        ...["chromium", "--headless", "--no-sandbox", "--disable-gpu", "--hide-scrollbars"],
        ...[`--window-size=${columns * 8 + 20},${rows * 16 + 20}`, `--screenshot=${picture}`, `file://${page}`],
      );
      const data = Buffer.from(await run("base64", "-w0", picture), "base64");
      // The program in the box could have replaced it.
      const png = data.subarray(0, 8).equals(Buffer.from("89504e470d0a1a0a", "hex"));
      if (!png || data.length > 3_000_000) throw new Error("The box returned no usable picture");
      const name = `screen-${++shots}.png`;
      writeFileSync(`${pictures}/${name}`, data);
      return [
        { type: "text", text: `${seen}\n\nPicture: ${name}` },
        { type: "image", data: data.toString("base64"), mimeType: "image/png" },
      ];
    },
  },
  panes: {
    description: "List the open panes, with what the program in each one reports.",
    properties: {},
    async run() {
      const list = await open();
      const rows = list.map(async (pane) => {
        const { records } = await call(pane, "program_status");
        const states = records?.map((r) => [r.state, r.kind].filter(Boolean).join(" ")).join(", ");
        return `${pane.name}: ${pane.command ?? pane.label} (${states || "reports nothing"})`;
      });
      return (await Promise.all(rows)).join("\n") || "No pane is open.";
    },
  },
  close_pane: {
    description: "Close a pane, as the operator can at any time.",
    properties: target,
    required: ["pane"],
    async run({ pane }) {
      const to = await find(pane);
      await rex("block", "close", "-s", session, to.block);
      return `Closed ${to.name}.`;
    },
  },
  end_agent: {
    description: "End the stand-in agent in a pane, as if it had quit by itself.",
    properties: target,
    required: ["pane"],
    async run({ pane }) {
      const to = await find(pane);
      await rex("send-key", "-s", session, "-b", to.block, "ctrl+c");
      await sleep(1000);
      return tools.panes.run();
    },
  },
  phone: {
    description: "See what the pretend phone was told so far, such as to show another pane or open a page.",
    properties: {},
    async run() {
      await open();
      const told = await run("sh", "-c", "cat /tmp/phone.log 2>/dev/null || true");
      const named = told.replace(/block:\S+/g, (id) => panes.find((p) => p.block === id)?.name ?? "a closed pane");
      return named.trim() || "Nothing yet.";
    },
  },
};
let shots = 0;

async function use({ name, arguments: args = {} }) {
  try {
    const left = Math.round((deadline - Date.now()) / 1000);
    if (left <= 0) throw new Error("The time is up. Write your report now, from what you have seen");
    const out = await tools[name].run(args);
    const content = typeof out === "string" ? [{ type: "text", text: out }] : out;
    if (left < 180) content.push({ type: "text", text: `${left} seconds left before you must write the report.` });
    return { content };
  } catch (error) {
    return { content: [{ type: "text", text: error.message }], isError: true };
  }
}

const answers = {
  initialize: ({ protocolVersion }) => ({
    protocolVersion,
    capabilities: { tools: {} },
    serverInfo: { name: "box", version: "1" },
  }),
  ping: () => ({}),
  "tools/list": () => ({
    tools: Object.entries(tools).map(([name, { description, properties, required = [] }]) => ({
      name,
      description,
      inputSchema: { type: "object", properties, required, additionalProperties: false },
    })),
  }),
  "tools/call": use,
};

// One at a time, because each step depends on what the last one left on the screen.
for await (const line of createInterface({ input: process.stdin })) {
  if (!line.trim()) continue;
  const { id, method, params } = JSON.parse(line);
  if (id === undefined) continue; // a notification
  const answer = answers[method]
    ? { result: await answers[method](params ?? {}) }
    : { error: { code: -32601, message: `unknown method ${method}` } };
  process.stdout.write(`${JSON.stringify({ jsonrpc: "2.0", id, ...answer })}\n`);
}
