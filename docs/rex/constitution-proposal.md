# Proposed amendments for Rex

This is the original [Rex proposal](https://github.com/TimmyMC/PlanBan/pull/192).
The [Constitution](../CONSTITUTION.md) on protected trunk is authoritative.
Only an owner-reviewed amendment can change it. The proposal leaves §§4, 6,
8, 10–12 and the remaining guarantees intact.

## Replace §1 with Human-directed execution

The operator chooses intent, allowed actions and escalation boundaries. Clabby
may run explicitly authorized steps without asking again, including low-risk
transitions selected by project policy. Unspecified authority defaults to a
human decision. Show permission requests to the operator. Never answer them
on the operator's behalf. Agents cannot expand their permissions, approve
their own work or waive mandatory checks.

## Add to §2 — Completion and cleanup

Persist step attempts, evidence, and outcomes. Verify completion independently
where an objective check exists. An agent's message or silence cannot satisfy
a mandatory gate. Reconcile uncertain effects before retrying. Bound retries
and surface exhaustion. A recorded local override cannot waive GitHub rules.

Always reconcile cleanup of managed resources at completion or abandonment
and on restart. Automatically release only verified safe resources. Keep unsafe
workspaces intact with a visible reason and retry when safe. Never discard work
or terminate an unverified process to complete cleanup.

## Add to §3 — Workflow and attention

Show workflow progress and requests for attention together. Tracker status,
workflow position and agent activity are separate facts. Cached data is
read-only when the tracker is unavailable.

## Replace §5 with Explicit integrations, configurable agents

Rex is the interactive terminal. Target Apple Silicon macOS first and Windows 11
second. Support Git, GitHub hosting and GitHub Issues or Jira. Keep agent
harnesses, roles, prompt templates and external commands configurable. The
headless CLI remains usable without a running Rex server for independent tasks.

## Add to §7 — Interface boundary

Ratatui renders the board. Rex owns interactive processes, windows and panes.
Lua handles Rex integration. Keep these dependencies outside the Rust engine.
The CLI and TUI must invoke the same workflow rules.

## Amend the frontend paragraph of §9 at cutover

Require headless interaction tests for every supported TUI flow, including
attention, keyboard focus, recovery and failed gates. Maintain a machine-checked
flow registry and platform smoke tests. Keep current frontend gates while
React/Tauri ships. Before removing that stack, map each supported behavior to
a passing replacement test or an explicitly approved retirement. Owner review
is mandatory for changes to gates and protected files.
