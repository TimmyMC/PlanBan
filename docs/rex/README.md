# Clabby in Rex

**First usable milestone:** Start work on a real Clabby issue from a keyboard
board, switch to its agent in Rex, return, then safely release the workspace.
Use that workflow to start [agent attention (#199)](https://github.com/TimmyMC/PlanBan/issues/199)
and complete the remaining milestone work. Keep the existing PR checks and
human authorization during the pilot.

The [GitHub roadmap (#194)](https://github.com/TimmyMC/PlanBan/issues/194)
links to the issues that define acceptance criteria, blockers and current status.
See the [Constitution](../CONSTITUTION.md) and [backlog decisions](backlog.md).
The [owner-approved amendment](https://github.com/TimmyMC/PlanBan/pull/193)
supersedes the [original proposal](constitution-proposal.md).

## What the operator sees

One repository, SQLite database and Rex session per project. Rex switches
projects. A disposable Ratatui dashboard shows workflow phases as columns.
Each card has a separate tracker status, current step and agent activity.
An attention list points to permission requests, questions, failed gates and
unsafe cleanup. Enter focuses the selected workspace. Conventional shortcuts
start work, show details, retry and return to the dashboard. No Vim mode.

Closing the dashboard leaves the agents running. On reopen, restore selection,
refresh the tracker, discover Rex blocks and reconcile recorded work before
running another step. A missing block is disconnected. Never equate it with
success. Warn before closing active managed panes where Rex exposes a guard.
Never promise interception of every external close action.

## Reference workflow

1. Select an authorized issue. Recheck trust, status, blockers and existing
   claims. Fail closed if eligibility is unknown. A tracker outage allows
   browsing the last known state only.
2. Record a claim and workspace intent. Create a Git worktree from current
   trunk and a Rex window in that directory. Launch the configured role
   with an issue-specific prompt. Treat issue text as data. Keep credentials
   and approval permissions outside the prompt.
3. Persist the issue, worktree, branch, session, window and block identifiers.
   Surface attention immediately when reported. Offer basic terminal access
   with unknown activity when a harness lacks structured signals.
4. Verify the resulting Git state and run the configured checks for that
   revision. Pass actionable failures to the agent within a retry budget.
   Pause on ambiguity, exhaustion or a protected decision.
5. Find or open one ready-for-review PR. Monitor the current head, checks and independent
   review. A new push invalidates old evidence. GitHub enforces merge rules.
6. Verify merge or explicit abandonment, then reconcile cleanup automatically.
   Distinguish work delivered through squash merge from subsequent local commits.
   Require a clean worktree, no active users or processes, known ownership and
   proof that no local work would be lost. Preserve anything uncertain.

## Boundaries for the pilot

Keep the Rust engine, SQLite, configurable commands and CLI. Put Rex-specific
calls in a driver and keep Lua for Rex actions and shortcuts. Use TOML for
workflow steps. Begin with sequential steps per issue, bounded retries and
concurrent independent issues. Resume when the dashboard reopens. Defer a
daemon, embedded workflow scripting and arbitrary execution graphs.

GitHub comes first. Preserve Jira configuration. Restrict tracker edits to
configured status transitions and explicitly enabled label changes. Leave
issue authoring and review in external tools. No cross-machine sync, global
board, embedded terminal renderer or second terminal provider.

## Feasibility evidence

On Windows, Rex 1.1.0-preview.1 (API 57) returned full session, window and
block IDs. A local Rust probe launched a test block with `rex run --json`,
persisted its identifiers, and exited. A new process matched those IDs via
`rex block ls`, read a synthetic
[OSC 7501 permission signal](https://www.superlogical.com/rex/docs/build/program-status.md)
with `rex block call … program_status` and focused the matching block.
Listing blocks alone did not expose the signal. Both agent binaries ran
`--version` successfully in separate detached worktrees.

The empty Rex sessions persisted after their commands ended. Both test sessions
and worktrees were removed after checking ownership, emptiness and Git state.
Real Codex and Claude panes on Windows natively report tool permission requests,
workspace trust prompts and finished turns, without an adapter. A missing
block never redirected focus. Both harnesses also exit 0 when quit after a
cancelled request, so exit status alone never proves success.
The [transport spike (#195)](https://github.com/TimmyMC/PlanBan/issues/195) is
complete on Windows. The [Apple Silicon macOS checks (#213)](https://github.com/TimmyMC/PlanBan/issues/213)
are shelved until a Mac is available. They do not block the board but are required before a
frontend cutover. The desktop app is paused, not removed
([#232](https://github.com/TimmyMC/PlanBan/issues/232)).

See the [phone viewport](viewport.md) for the size to design the board for.
See the [Rex probe matrix](probe.md) for reproduction steps and outstanding
checks. The [live GitHub example](../examples/github-live/README.md) runs
independently of Rex. Its first verified sync matched 21 workflow issues out
of 49 open items and reported five native blocking links. The 28 excluded
items included the 27 weekly digests and roadmap-only issue #106.
