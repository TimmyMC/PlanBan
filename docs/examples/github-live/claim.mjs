// Claim a ready issue: swap status:ready, or status:refined with an admin's rocket, for
// status:in-progress. It refuses every other change, so Clabby can never authorize work
// or alter an unclaimed issue.
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";

const [key = "", status] = process.argv.slice(2);
const number = key.match(/^GH-([1-9]\d*)$/)?.[1];
const picker = fileURLToPath(new URL("../../../scripts/pick-ready-issue.mjs", import.meta.url));
const gh = (...args) => execFileSync("gh", args, { encoding: "utf8" });
const statuses = () =>
  JSON.parse(gh("issue", "view", number, "--json", "labels"))
    .labels.map((label) => label.name)
    .filter((name) => name.startsWith("status:"))
    .join();

try {
  if (!number || status !== "in-progress") throw new Error(`refusing to set ${key} to ${status}`);
  const before = statuses();
  // The picker exits with its reason unless the rocket approval holds right now.
  if (before === "status:refined") execFileSync(process.execPath, [picker, number], { stdio: ["ignore", "ignore", "inherit"] });
  else if (before !== "status:ready") throw new Error(`${key} is ${before || "unclassified"}, not status:ready`);
  gh("issue", "edit", number, "--remove-label", before, "--add-label", "status:in-progress");
  const after = statuses();
  if (after !== "status:in-progress") throw new Error(`${key} is ${after || "unclassified"} after claiming it`);
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}
