// The real Rex with a pretend phone attached. Only what a device would answer is faked, and
// everything the phone was told is noted.
import { spawnSync } from "node:child_process";
import { appendFileSync } from "node:fs";

const PHONE = "client:phone";
const args = process.argv.slice(2);
const rex = (words) => {
  const out = spawnSync("rex", words, { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] });
  if (out.error) throw out.error;
  return out;
};
const told = (what) => appendFileSync("/tmp/phone.log", `${what}\n`);

if (args[0] === "-C") {
  if (args[1] !== PHONE) {
    console.error(`Error: no client ${args[1]}`);
    process.exit(3);
  }
  // The phone would show the pane that has the focus in that window.
  const [, session, window] = args.slice(2).join(" ").match(/^do session\.select session_id=(\S+) window_id=(\S+)$/) ?? [];
  const view = session && JSON.parse(rex(["session", "inspect", session, "--json"]).stdout);
  const front = view?.windows.find((w) => w.window_id === window)?.focused_block_id;
  told(front ? `show ${front}` : args.slice(2).join(" "));
} else if (args[0] === "open") {
  told(args.join(" "));
} else if (args[0] === "client" && args[1] === "ls") {
  const { sessions } = JSON.parse(rex(["ls", "--json"]).stdout);
  const phone = {
    client_id: PHONE,
    info: { kind: "app" },
    connection_state: "connected",
    session_ids: sessions.map((s) => s.session_id),
  };
  console.log(JSON.stringify({ clients: [phone] }));
} else {
  const out = rex(args);
  if (args[0] === "block" && args[1] === "ls" && out.status === 0) {
    const list = JSON.parse(out.stdout);
    for (const block of list.blocks) block.owner = PHONE;
    out.stdout = JSON.stringify(list);
  }
  process.stdout.write(out.stdout);
  process.stderr.write(out.stderr);
  process.exitCode = out.status ?? 1;
}
