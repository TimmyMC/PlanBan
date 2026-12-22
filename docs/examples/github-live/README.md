# Read-only Clabby board for TimmyMC/PlanBan

Run from the repository root with Node.js, Rust and an authenticated GitHub
CLI. The profile uses only GitHub reads and has no push command, agents,
cron jobs or transitions. For the offline fixture see [github](../github/).

```sh
cargo run -p clabby -- --config docs/examples/github-live/clabby.toml sync
cargo run -p clabby -- --config docs/examples/github-live/clabby.toml status
cargo run -p clabby -- --config docs/examples/github-live/clabby.toml board
```

`board` is the keyboard view. It syncs when opened and on `r`, and never
changes an issue.

The helper pages through open issues on GitHub.com. It skips `roadmap`
items without a workflow status. It keeps issues that also have a
`status:*` label, strips the prefix for display, and uses `unclassified`
when a work item has no status. Multiple status labels fail the fetch.

Run `node docs/examples/github-live/fetch.mjs` to see the full JSON, including
titles, URLs and labels. The helper adds `clabby:blocked-by:<URL>` to the
local label list for each open native blocker. That metadata is informational.
It does not change GitHub or decide whether a task is eligible for execution.
The `status` table shows only keys and status from this data. Open an issue's
details in `board` to see its title, URL and labels.

## Cache behavior

The local database lives in the ignored `.clabby/github.db` beside this file.
If GitHub fails or a page is incomplete, the helper exits before emitting
rows. A single issue with more than 100 labels or blockers also stops the
fetch. Run `status` without `sync` to inspect the last known board offline.

Clabby updates returned rows but retains previously seen issues that disappear
from later results, including closed issues. Even a successful empty fetch
leaves the cache intact. Use the helper's fresh output to confirm membership
and recheck blockers on GitHub before starting work.

## Offline verification

`cargo test -p clabby --test github_live` runs the compiled CLI against
temporary cached GraphQL pages. It requires Node.js and no GitHub credentials.
