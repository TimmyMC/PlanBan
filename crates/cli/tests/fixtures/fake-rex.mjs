// A stand-in for the Rex CLI. State lives in rex.json beside this script:
// { blocks: [{ block_id, window_id, label, cwd, argv, split, beside, env, records }], focused, fail }
// `clients` replaces the one connected device, and `owner` is the device last used on the board.
// `refuse` is the error a device answers a client action with, and `silent` leaves it unanswered.
// `fail` is "before-run", "after-run" or "all", to interrupt a start, or "hang".
// With "vanish" a new pane closes at once.
// Every call is appended to rex-calls.log. Only `run`, `focus`, `block close` and `block rename` change the state.
import { appendFileSync, readFileSync, writeFileSync } from "node:fs";

const file = new URL("rex.json", import.meta.url);
const state = JSON.parse(readFileSync(file, "utf8"));
const args = process.argv.slice(2);
const option = (name) => args[args.indexOf(name) + 1];
const print = (value) => console.log(JSON.stringify(value));
const stop = (code, message) => {
  if (["run", "focus"].includes(args[0]) || ["close", "rename"].includes(args[1])) writeFileSync(file, JSON.stringify(state));
  if (message) console.error(message);
  process.exit(code);
};

appendFileSync(new URL("rex-calls.log", import.meta.url), `${args.join(" ")}\n`);
if (state.fail === "hang") await new Promise((resolve) => setTimeout(resolve, 60_000));
if (state.fail === "all") stop(1, "server unavailable");
if (args[0] === "-C") {
  if (state.silent) await new Promise((resolve) => setTimeout(resolve, 60_000));
  if (state.refuse) stop(1, state.refuse);
} else if (args[0] === "client" && args[1] === "ls") {
  const phone = { client_id: "client:phone", info: { kind: "app" }, connection_state: "connected" };
  print({ clients: state.clients ?? [{ ...phone, session_ids: ["session:1"] }] });
} else if (args[0] === "whoami") {
  print({ session_id: "session:1", block_id: process.env.REX_BLOCK });
} else if (args[0] === "run") {
  if (state.fail === "before-run") stop(1, "launch refused");
  state.opened = Math.max(state.opened ?? 0, state.blocks.length + 99) + 1; // never reused, as in Rex
  const block_id = `block:${state.opened}`;
  const argv = args.slice(args.indexOf("--") + 1);
  const split = args.find((a) => a.startsWith("--split="))?.slice(8);
  const placed = { block_id, window_id: "window:1", split, beside: option("-b") };
  if (args.includes("--env")) placed.env = option("--env");
  if (state.fail !== "vanish") state.blocks.push({ ...placed, label: option("--label"), cwd: option("-c"), argv });
  if (state.fail === "after-run") stop(1, "connection lost");
  print({ window_id: "window:1", block_ids: [block_id] });
} else if (args[0] === "block" && args[1] === "ls") {
  const { owner = "client:phone" } = state;
  print({ blocks: [{ block_id: "block:board", window_id: "window:1", owner }, ...state.blocks] });
} else if (args[0] === "block" && args[1] === "call") {
  const block = state.blocks.find((b) => b.block_id === option("-b"));
  if (!block) stop(3, "not found");
  if (args.includes("program_status")) print({ records: block.records ?? [] });
  else if (args.at(-1) === "size") print({ cell_width_px: 20, cell_height_px: 36 });
  else stop(2, `unexpected: ${args.join(" ")}`);
} else if (args[0] === "block" && args[1] === "close") {
  const open = state.blocks.filter((b) => b.block_id !== args.at(-1));
  if (open.length === state.blocks.length) stop(3, "not found");
  state.blocks = open;
} else if (args[0] === "block" && args[1] === "rename") {
  const block = state.blocks.find((b) => b.block_id === args.at(-2));
  if (!block) stop(3, "not found");
  block.label = args.at(-1);
} else if (args[0] === "focus") {
  const target = args.at(-1);
  if (target !== "block:board" && !state.blocks.some((b) => b.block_id === target)) stop(3, "not found");
  state.focused = target;
} else {
  stop(2, `unexpected: ${args.join(" ")}`);
}
stop(0);
