// Claim a ready issue: swap status:ready for status:in-progress. It refuses every
// other change, so Clabby can never authorize work or alter an unclaimed issue.
import { execFileSync } from "node:child_process";

const [key = "", status] = process.argv.slice(2);
const number = key.match(/^GH-([1-9]\d*)$/)?.[1];
const gh = (...args) => execFileSync("gh", args, { encoding: "utf8" });
const statuses = () =>
  JSON.parse(gh("issue", "view", number, "--json", "labels"))
    .labels.map((label) => label.name)
    .filter((name) => name.startsWith("status:"))
    .join();

try {
  if (!number || status !== "in-progress") throw new Error(`refusing to set ${key} to ${status}`);
  const before = statuses();
  if (before !== "status:ready") throw new Error(`${key} is ${before || "unclassified"}, not status:ready`);
  gh("issue", "edit", number, "--remove-label", "status:ready", "--add-label", "status:in-progress");
  const after = statuses();
  if (after !== "status:in-progress") throw new Error(`${key} is ${after || "unclassified"} after claiming it`);
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}
