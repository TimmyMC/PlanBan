# Read-only Clabby board for TimmyMC/PlanBan

Run from the repository root with Node.js, Rust and an authenticated GitHub
CLI. The profile uses only GitHub reads and has no push command, agents,
cron jobs or transitions. For the offline fixture see [github](../github/).

```sh
cargo run -p clabby -- --config docs/examples/github-live/clabby.toml sync
cargo run -p clabby -- --config docs/examples/github-live/clabby.toml status
cargo run -p clabby -- --config docs/examples/github-live/clabby.toml board
```

`board` is the keyboard view. It syncs when opened and on `r`, and [by itself](#how-often-it-refreshes)
while it is open.

The helper pages through open issues on GitHub.com. It keeps issues that have
a `status:*` label, strips the prefix for display, and uses `unclassified`
when a work item has no status. Issues with an empty `status:` label or several
statuses, and `roadmap` items without one, are [other issues](#other-issues).

Run `node docs/examples/github-live/fetch.mjs` to see the full JSON, including
titles, URLs and labels. The helper adds `blocked by GH-<number>` to the
local label list for each open native blocker, or `blocked by owner/repo#<number>`
for one in another repository. That metadata is informational.
It does not change GitHub or decide whether a task is eligible for execution.
The `status` table shows only keys and status from this data. Open an issue's
details in `board` to see its title, URL and labels.

### Other issues

Below the issues, the board shows `Other issues (N)`: how many open issues have no card, whatever
their labels. Press `o`, or tap it on a phone, for the whole list, newest first.

- **Refine**, or `f`, opens an agent [as for any other issue](#refine-an-issue). It asks before it
  changes a wrong label. Once you approve the result, the issue moves to `refined` on the board.
  Only `work.toml` can refine, and only its board: `clabby refine` knows no issues without a card.
- **GitHub ↗** opens the issue's page.
- `← →` choose a button and Enter presses it. Esc, or `‹ Back`, returns to the issue you came from.

A refining session there that needs you counts toward the total, and opening the list starts at that
issue. A phone lists it under `Needs you`, and a wide board shows `!` before `Other issues`.
Pressing `a` goes through everything that needs you, on the board and here.

A failed sync keeps the last list and says `out of date`. `incomplete` means that some issues could
not be read, and `unknown` that no list was loaded yet.

### How often it refreshes

| Situation | Pull requests | Issues |
| --- | --- | --- |
| You use the board | 10 seconds | 10 seconds |
| You don't, but an agent it started is `working` | 10 seconds | 5 minutes |
| Neither | 1 minute | 5 minutes |

You use the board until 2 minutes after you opened it, returned to it, or last pressed a key,
tapped, scrolled or swiped. Returning refreshes everything at once. If your terminal doesn't
report focus, your first input after a break does that instead.

After a failure, the board waits at least a minute before it tries again by itself. `r` always
tries at once. Each refresh batches sessions together. For merged pull requests with more
than 100 commits, the board fetches older pages until it finds the local commit or runs out.
Only `work.toml` shows pull requests and agents.

## Start work from the board

`work.toml` adds managed starts to the same board. Open it in a Rex pane:

```sh
cargo run -p clabby -- --config docs/examples/github-live/work.toml board
```

| Key | Command | Effect |
| --- | --- | --- |
| `s` | `start KEY` | Waits for a refresh under way, then claims a `ready` issue, creates a worktree from trunk and opens the agent in a split pane: right of the board, or below the previous agent. If the pane was closed, reopens the same agent in its workspace |
| `t` | `start KEY --agent NAME` | Switches the agent that `s`, `f` and `n` open, such as Claude or Codex. The header shows it and the board remembers it |
| `f` | `refine KEY` | Opens an agent that [refines the issue](#refine-an-issue) with you, or returns to it. `--agent NAME` chooses the agent |
| `n` | | Opens an agent that [refines a new idea](#refine-an-issue) with you |
| | `report STEP` | For agents: reports [what they are doing](#what-agents-report) or why they wait |
| | `done` | For agents: reports that a [refining session](#refine-an-issue) is complete, so that its pane closes. `--undo` withdraws it |
| `g` | `focus KEY` | Goes to that agent's pane. From the board, [on the device you use](#go-to-an-agent) |
| `a` | | Selects the next issue needing attention |
| `o` | | Lists the [open issues that are not on the board](#other-issues) |
| | `focus` | Returns to the board from any pane |
| | `release [KEY]` | Removes a finished workspace |

An admin must approve the issue first, in either way:

- React to a `status:refined` issue with 👍. The board shows it as `ready` after the next sync.
  With 🚀 instead, an open board also [starts it by itself](#automatic-starts). GitHub keeps the `status:refined` label until work starts.
  Your own edits keep your approval. If anyone else edits the issue, or it is refined
  again, the board moves it to `approve again`: read it, then remove the reaction and add it again.
- Apply `status:ready`.

A start also needs a trusted author, meaning someone with write access or one of this repository's
workflows, and no open blockers. Approve a workflow's issue with a reaction, because `status:ready`
doesn't count there. The only change it makes on GitHub is
replacing that status with `status:in-progress`. Answer the agent's permission
prompts in its pane. Starting needs Git 2.33 or newer.

A reopened agent starts a new conversation and first checks what is already done. Nothing
reopens by itself while the issue is still claimed. If GitHub returns the issue to
`ready` and Rex confirms the pane is gone, the next full board sync frees the slot.
**Reopen** checks eligibility and claims the issue again before continuing in the
same workspace. Automatic starts still require 🚀.

While the board is open, it reads every two seconds what each agent's harness
reports to Rex. This changes nothing in the tracker.

| State | Meaning |
| --- | --- |
| `working` | The agent is busy |
| `needs permission` | A permission request is waiting in the pane |
| `needs attention` | The agent is blocked for another or an unstated reason, or stopped on an error |
| `turn finished` | The agent stopped after a turn. It may be done or asking you something |
| `idle` | The agent is waiting for input |
| `disconnected` | The pane closed or could not open. Press `s` to reopen. If the issue returned to ready, wait for a full sync first. |
| `unknown` | The harness reports nothing, or Rex cannot be read |

`turn finished`, `disconnected` and the two `needs` states, like some [pull requests](#pull-requests), mark the card with `!` and count toward the total in the
header. Press `a` to select the next one, then `g` to go to its pane.

### What agents report

An agent also reports its step in fixed words, such as `Fixing failed checks` or
`Merged · Verifying trunk`. The board shows that instead of `working`. [The reference](../../cli/reference.md#clabby-report)
lists every step. Writing to Claude withdraws the
report. For any agent that stopped and then goes on, the board ignores the old one.

- **Waiting for checks or a review** needs nobody, even though the agent's turn has ended.
- **Needs your answer, approval or help** marks the card at once, even while the agent works.
- **Any other step** marks the card once the agent stops, because nothing explains why it did.
  After `Cleaning up` the board first tries to remove the workspace.

### Go to an agent

`g`, or `Go to` on a phone, shows the agent's pane on the device last used in the board's pane.
Returning to an open [refining session](#refine-an-issue) works the same way. Other devices get no
command. This needs Remote Control, which is off by default in the settings of the Rex app.

If the board cannot tell which device that is, or it does not answer within 3 seconds, the board
says so. Swipe to the pane instead. The `focus` and `refine` commands only move the focus on the
Rex server, which Rex on an iPhone does not follow.

### Refine an issue

Press `f`, or `Refine` on a phone, on an issue that is not ready yet. The agent shown in the header,
Claude or Codex, opens in a pane beside the board and follows
[the refining instructions](../../../.claude/skills/refine-issue/SKILL.md): it asks what you want,
and saves that in the issue once you approve the text. It never authorizes work, so approve the
issue afterwards as described above.

While the pane is open, the board shows `refining` with the agent's state, or [what it reports](#what-agents-report), and marks the issue when
the agent waits for your answer. `f` and `g` both return to it, whichever agent it uses. Closing the
pane ends it, and nothing you did not approve is saved.

For a new idea, press `n`, or `+ Idea` at the top right on a phone. Claude opens with
`/refine-issue New idea:` typed, so describe the idea behind it and press Enter. Codex asks for the
idea, so answer it. Approve the final text to save it as a new issue. If a pane is still waiting
for an idea, `+ Idea` returns to it with its original agent, even after you switch agents.
Once you describe that idea, the next `+ Idea` opens a new pane with the selected agent.

A new idea has a card named `New idea` until its pane closes. `g` goes to it.

An agent without a command under `[refine.launch]` or `[refine.idea]` in `work.toml` opens nothing,
and the board says so.

Both kinds of pane close by themselves. When everything is done, the agent reports it with
`clabby done`, and an open board closes the pane once the agent's turn ends. If that session went on
to build something, this is after its pull request merged. A finished turn alone closes nothing,
because the agent may be waiting for you. If you write to the agent after the report, the pane stays
open until it reports again. For Claude a hook sees to that, while Codex withdraws its report itself.

On a phone, `+ Idea` also takes you to the pane. This needs Remote Control too. Without it, the board
says so, and you swipe there.

### Automatic starts

A board open in Rex starts the most urgent issue that an admin gave a 🚀, with the agent shown in
its header. It must pass the same checks as with `s`. Nothing starts while the board is closed.

The board looks for one when you open it or come back after a break, and when a sync finds that
issues or the work under way changed. Otherwise it looks every five minutes.

At most two started issues have undelivered work at once, set by `max_parallel` in `work.toml`
(1 if left out). Work you started yourself counts, but `s` always works. An issue's work is
usually delivered when its pull request merges.

A second issue starts only if it is unlikely to change the same files. Otherwise it waits, and
the next one gets its chance:

- Its files are the paths in backticks under `## Likely files`, or `## Files in scope` in older
  issues. A path ending in `/` covers everything below it. Without paths, an issue runs alone.
- For a running issue, the files its worktree has really changed count too. Once its pull request
  is open, only those count. If they can't be read, nothing starts beside it.

The list only decides what starts by itself. An agent may edit any file.

If one issue is running, a slot is free and every 🚀 issue waits, the board checks
whether a predicted overlap still matters. It skips dependencies, missing lists
and paths already changed. A temporary Claude Opus process gets the eligible
briefs, the running brief and its changed paths. It has no tools and exits
before the next poll checks approval, dependencies and files again. The
highest-priority safe issue can then start.

If none is safe or the check fails, select “Wait for #390?” to see why.
Leave it waiting or correct the likely files. The board remembers the attempt
in `.clabby/conflicts/` and checks again only when the briefs, eligible candidates,
changed paths or reviewer command change. Edit the command and prompt in
`reassess.json` or remove `--reassess reassess.json` from `work.toml` to disable it.

The board shows why a 🚀 issue waits, for example “Waiting for #390 · overlapping files”.
Select it to see the shared path, open dependencies or issues using the available slots.
When all slots are full, the card still shows a dependency or overlap. Select it to see both.
The reason updates each time the board checks for work and disappears when the wait ends.

### Pull requests

Below the agent state, the board shows how far the issue's newest pull request has come. It
looks [as often as you need it](#how-often-it-refreshes), and only reads from GitHub.

| Text | Meaning | `!` |
| --- | --- | --- |
| `#231 merged` | The local branch may be behind it, if it was updated on GitHub | |
| `#231 merged, but local commits differ` | The merge may lack work from this machine, so the workspace is kept | yes |
| `#231 closed without merging` | | yes |
| `#231 changes requested` | A reviewer wants changes | yes |
| `#231 has conflicts` | It conflicts with trunk | yes |
| `#231 needs your approval` | Claude asks the owner to decide, because a test or gate gets looser or only the owner may approve the change. If `Gate integrity` failed, approving clears it. After that, the board shows `checks running` while GitHub gets to the rerun, or the failure if none starts within 10 minutes | yes |
| `#231 failed: Lint & test` | These checks failed | yes |
| `#231 checks running` | | |
| `#231 waiting for review` | GitHub does not count the current commit as approved, even if a review job passed | |
| `#231 behind trunk` | Approved, but trunk has newer commits | |
| `#231 approved` | Approved and up to date | |
| `PR state unknown` | GitHub could not report on this one, or on any if `review.mjs` failed or took longer than 30 seconds | |

A dot before the text shows the state in GitHub's colors: green for open, purple for merged
and red for closed without merging.

`changes requested`, `has conflicts` and failed checks get no `!` while the issue's agent is
working, because it fixes them by itself. If only `Gate integrity` failed, it can't.

The first line that applies is shown. Pull requests from forks are ignored. An issue without a
pull request has no such line.

### On a phone

In a pane narrower than 80 columns, the board is one list: issues that need you, work in
progress, issues ready to start, then the statuses before `ready`, closest first, and the rest.
The selected issue's git status, labels and buttons stay at the bottom. Everything works
without the on-screen keyboard:

- Tap an issue or a button, and swipe up or down to move through the list.
- With arrow keys, up and down choose an issue, left and right choose a button, and Enter presses it.
- Starting an agent takes two presses in a row, also with `s`.
- Tap the agent at the top (`codex ▾`) to choose from the agents in `[start.launch]`.
  A check marks the current agent. Tap a name or use ↑ and ↓ then Enter. Tap outside
  or press Esc to cancel. Like `t`, this saves the choice for new sessions opened by
  Start, Refine, + Idea and automatic starts. Existing sessions keep their agent.
  A single agent appears without a menu.
- `Issue ↗` opens the issue's page, in the GitHub app if the phone has it.

There is no details view at this width. Labels have the color GitHub gives them.

Repeating an interrupted start continues it. If you created a worktree in its place
meanwhile, Clabby leaves yours alone and uses the next free folder and branch. If GitHub
shows a claim that Clabby cannot confirm as its own, the start stops and says how to
discard it.

A workspace is removed only when its pane is closed, it has no changed, untracked
or unexpected ignored files, and its latest commit is on GitHub. `disposable`
lists ignored directories that may go with it. The local branch is kept. After
each sync the board does this by itself for commits GitHub reports as merged. If the
agent has finished its turn and nothing would be lost, the board closes its pane first.
It stays open while the agent works or waits for an answer to its question tool.
Closing an agent's pane never means its work succeeded.

If a merged issue's workspace cannot be removed yet, the board marks the issue with `!`
and shows `cleanup blocked:` with the reason, such as an open agent pane. It shows
nothing while the agent is still working. Closing that pane, or the agent finishing its
turn, starts a sync at once, and each sync tries again. A workspace is first renamed to
`<name>~releasing` and then deleted, so an interrupted removal is finished later. Links
in it are removed, never followed. While another program uses the folder, such as a
shell you left open in it, the issue is released and the whole folder stays. The first
sync after that program ends removes it.

Clabby marks each workspace in its Git data, so it still knows it after the agent switched
branches. If you remove a workspace and put your own worktree in its place, no agent opens
there, and `release KEY` releases the issue and leaves your worktree alone.

To abandon work, push or discard it, close the pane and run `release KEY`. Clabby
leaves the issue `in-progress`, because only a person can make it ready again.
Starting it again uses a fresh branch, such as `clabby/GH-1-2`. The old one is kept.

## Cache behavior

The local database lives in the ignored `.clabby/github.db` beside this file.
If GitHub fails or a page is incomplete, the helper exits before emitting
rows. A single issue with more than 100 labels or blockers also stops the
fetch. Run `status` without `sync` to inspect the last known board offline.

Clabby updates returned rows but retains previously seen issues that disappear
from later results, including closed issues. Even a successful empty fetch
leaves the cache intact. After a successful sync the board hides those issues,
except any with a workspace, an open run or a live agent. `status` still lists
them. Use the helper's fresh output to confirm membership
and recheck blockers on GitHub before starting work.

## Offline verification

`cargo test -p clabby --test github_live` runs the compiled CLI against
temporary cached GraphQL pages. It requires Node.js and no GitHub credentials.
