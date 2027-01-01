import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";

const brief = ({ number, title, body }) => ({ number, title, body });

// Reserve this exact check before launching, even across boards and interrupted polls.
// Only consume the answer on a later poll, after all live checks have run again.
function review(config, input) {
  const command = JSON.parse(readFileSync(config, "utf8"));
  const id = createHash("sha256").update(JSON.stringify([command, input])).digest("hex");
  const dir = join(dirname(config), ".clabby", "conflicts");
  mkdirSync(dir, { recursive: true });
  const file = join(dir, id);
  try {
    writeFileSync(file, JSON.stringify({ safe: [], reason: "The review has not finished." }), { flag: "wx" });
  } catch (error) {
    if (error.code !== "EEXIST") throw error;
    return { answer: JSON.parse(readFileSync(file, "utf8")), fresh: false };
  }
  let parsed;
  try {
    const [program, ...args] = command;
    parsed = JSON.parse(execFileSync(program, args, {
      input, encoding: "utf8", timeout: 18000, killSignal: "SIGKILL",
      windowsHide: true, stdio: ["pipe", "pipe", "ignore"],
    }));
  } catch (error) {
    const reason = error.code === "ETIMEDOUT" ? "The review timed out." :
      error instanceof SyntaxError ? "The reviewer returned invalid JSON." : "The reviewer failed to run.";
    parsed = { safe: [], reason };
  }
  writeFileSync(file, JSON.stringify(parsed));
  return { answer: parsed, fresh: true };
}

export function reassess(config, active, candidates, result) {
  const input = JSON.stringify({
    running: brief(active.issue), changed: [...new Set(active.changed)].sort(),
    candidates: candidates.map(brief).sort((a, b) => a.number - b.number),
  });
  let reason = "Could not verify the overlap.";
  try {
    const { answer, fresh } = review(config, input);
    if (!Array.isArray(answer.safe) || !answer.safe.every(n => candidates.some(c => c.number === n)))
      throw new Error("Invalid candidate list");
    const pick = candidates.find(({ number }) => answer.safe.includes(number));
    if (pick) {
      if (fresh) return;
      result.key = `GH-${pick.number}`;
      delete result.waiting[result.key];
      return;
    }
    if (typeof answer.reason === "string" && answer.reason.trim())
      reason = answer.reason.replace(/\p{C}/gu, " ").trim().slice(0, 180);
  } catch {
    // No answer leaves the normal overlap in force.
  }
  for (const { number } of candidates) {
    const wait = result.waiting[`GH-${number}`];
    wait.summary = `Wait for #${active.issue.number}?`;
    wait.detail += `\n${reason}`;
  }
}
