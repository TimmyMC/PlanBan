# Rex dogfooding milestone

[Roadmap #194](https://github.com/TimmyMC/PlanBan/issues/194) tracks this milestone.
The numbers in the dependency descriptions refer to the sections below.
Use GitHub for current status and blockers. Priority and complexity below
are proposals for human confirmation. None grants authorization.

| Section | GitHub issue |
| --- | --- |
| 1 | [#195 Rex transport](https://github.com/TimmyMC/PlanBan/issues/195) |
| 2 | [#196 Read-only GitHub board](https://github.com/TimmyMC/PlanBan/issues/196) |
| 3 | [#197 Ratatui board](https://github.com/TimmyMC/PlanBan/issues/197) |
| 4 | [#198 Managed worktree](https://github.com/TimmyMC/PlanBan/issues/198) |
| 5 | [#199 Agent attention](https://github.com/TimmyMC/PlanBan/issues/199) |
| 6 | [#200 Workflow recovery](https://github.com/TimmyMC/PlanBan/issues/200) |
| 7 | [#201 PR verification](https://github.com/TimmyMC/PlanBan/issues/201) |
| 8 | [#202 Mandatory cleanup](https://github.com/TimmyMC/PlanBan/issues/202) |

The [product spec](README.md) defines the common boundaries. Start with a
disposable spike. Require owner acceptance of the [policy changes](constitution-proposal.md)
before changing product behavior. Preserve all existing quality gates.

## 1. Prove Rex can reconnect to the right issue

No blockers. Proposed labels `priority:high`, `complexity:sonnet`, `area:research`, `type:feature`.

- [ ] From Rust, create isolated Rex windows for Codex and Claude in separate
  worktrees. Save full identifiers. Restart the observer and focus the correct
  pane even if two windows have the same title.
- [ ] Exercise real permission requests and exits per harness. Record which
  signals are native, require an adapter or remain unavailable. Missing signals
  must yield unknown activity. Do not send answers.
- [ ] Run on macOS and Windows. Verify that a missing block never redirects
  focus to another pane. Leave only intentionally preserved unsafe resources.

Evidence: a per-platform matrix with commands and results. No production UI or
frontend deletion. See [initial Windows evidence](README.md#feasibility-evidence).

## 2. Show the real project through the existing CLI

No ticket blockers. Proposed labels `priority:high`, `complexity:sonnet`, `area:engine`, `type:feature`.

- [ ] Provide a reusable configuration and GitHub helper under `docs/examples/`.
  Map issue numbers, URLs, labels and native blockers. Exclude tracking-only
  issues without relying on title text. Never overwrite conflicting statuses.
- [ ] Run the compiled CLI against fixtures for mixed labels, pagination,
  empty results and tracker failure. Keep the last known board on failure.
- [ ] Compare a read-only live sync with GitHub. No tracker writes or Jira changes.

## 3. Navigate the workflow board from Rex

Blocked by 1 and 2. Proposed labels `priority:high`, `complexity:sonnet`, `area:frontend`, `type:feature`.

- [ ] Render the existing overview in Ratatui. Distinguish workflow columns,
  tracker labels, agent state and attention. Show cached or diverged state.
- [ ] Support keyboard selection, details, refresh and quit. Preserve selection
  on refresh and restore it after reopening when the issue still exists.
- [ ] Test keyboard flows, empty state, narrow terminals and stale data with
  a headless backend. Keep terminal rendering in Rex and existing UI tests intact.

## 4. Start one real issue in a managed worktree

Blocked by 3. Proposed labels `priority:high`, `complexity:opus`, `area:engine`, `type:feature`.

- [ ] Start an authorized, trusted, unblocked issue from the board. Prevent
  duplicate claims. Persist ownership before creating resources. Recover
  partial creation without launching a second agent.
- [ ] Create a worktree from current trunk and launch the selected harness in
  its Rex window with a configurable prompt. Switch between agent and board.
- [ ] Test duplicate starts, stale data and failures using temporary Git repos
  and fake commands. On completion or abandonment, automatically clean up
  verified safe resources. Preserve dirty, busy, unmerged or uncertain work.

**Dogfooding checkpoint:** use this flow to start ticket 5. Manually supervise
the remaining steps through GitHub until tickets 6–8 are complete.

## 5. Surface agent attention without guessing

Blocked by 4. Proposed labels `priority:high`, `complexity:sonnet`, `area:frontend`, `type:feature`.

- [ ] Show working, waiting for permission, waiting for clarification, finished,
  failed, disconnected and unknown when supported by evidence.
- [ ] Jump from an attention item to its exact block. Restore it after restart.
  Never auto-answer prompts or infer completion from silence.
- [ ] Replay out-of-order events, two simultaneous requests, a missing pane
  and a harness without status support. Verify no tracker transition occurs.

## 6. Resume a verified workflow after interruption

Blocked by 4. Proposed labels `priority:high`, `complexity:opus`, `area:engine`, `type:feature`.

- [ ] Persist attempts, revision, evidence, retry budget and next step in SQLite.
  Keep migrations and schema aligned. Configure role, condition, command,
  failure destination and allowed automatic transitions per project.
- [ ] Run `just ci` in the reference workflow. A failed gate blocks downstream
  effects. Exhausted retries request attention. Preserve audited local overrides.
- [ ] Interrupt before and after each external effect and resume through the
  compiled CLI. Verify no duplicate effects, no stale evidence after a new
  commit and no automatic retry of an ambiguous write. No daemon required.

## 7. Follow one draft PR through independent review

Blocked by 5 and 6. Proposed labels `priority:medium`, `complexity:sonnet`, `area:engine`, `type:feature`.

- [ ] Reconcile by repository, branch and head SHA before opening a draft.
  Display required checks, review requests, findings and merge status.
- [ ] Send actionable failures back within the configured budget. A successful
  reviewer job without a verdict must remain visibly blocked.
- [ ] Test an interrupted create, stale approval, force-updated head and merge
  using fake GitHub responses. Never approve or merge through the implementer.

## 8. Reconcile mandatory cleanup on every exit path

Blocked by 7. Proposed labels `priority:high`, `complexity:opus`, `area:engine`, `type:feature`.

- [ ] Persist cleanup obligations on completion and abandonment. Reconcile
  them after interruption and revisit blocked cleanup when conditions change.
- [ ] Verify ownership, inactive processes, clean files, local branch tip and
  integration evidence, including squash merges. Keep untracked or ignored
  user files, unpushed changes and ambiguous cases safe. Never force removal.
- [ ] Test clean, dirty, busy, foreign, partially removed and post-merge
  modified workspaces. Repeated cleanup must leave unrelated resources alone.

**Exit test:** complete one real Clabby change through the board, observe its
independent approval and merge, then reopen the board and verify the managed
workspace has been released with a recorded outcome.
