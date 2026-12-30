# Clabby

[Suggestions awaiting a decision (#274)](https://github.com/TimmyMC/PlanBan/issues/274)

[![CI](https://github.com/TimmyMC/PlanBan/actions/workflows/ci-complete.yml/badge.svg?branch=trunk)](https://github.com/TimmyMC/PlanBan/actions/workflows/ci-complete.yml)
[![Rust line coverage](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2FTimmyMC%2FPlanBan%2Fbadges%2Fcoverage.json)](https://github.com/TimmyMC/PlanBan/actions/workflows/ci-complete.yml)
[![Mutation score](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2FTimmyMC%2FPlanBan%2Fbadges%2Fmutation.json)](https://github.com/TimmyMC/PlanBan/actions/workflows/mutants.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](LICENSE)

A **local command center** for agent-assisted software work: a dashboard that keeps
an overview of many concurrent work streams (multiple agents, terminals, git
worktrees, issues in flight), synced to your issue tracker, with a deterministic
workflow engine that guarantees the mandatory steps happen — while you stay in the
loop.

Clabby is **not** an autonomous agent runner. It enforces your workflow; you do the
thinking. See [`CONSTITUTION.md`](./docs/CONSTITUTION.md) for the principles that govern
every change.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="crates/cli/src/board/phone/snapshots/wide-dark.png">
  <img src="crates/cli/src/board/phone/snapshots/wide-light.png" alt="The terminal board: a column for each status, with each issue's agent and pull request">
</picture>

`clabby board` in a terminal, with demo data. Columns are tracker statuses, and `!` marks what
needs you.

<details>
<summary>On a phone</summary>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="crates/cli/src/board/phone/snapshots/dark.png">
  <img src="crates/cli/src/board/phone/snapshots/light.png" alt="The terminal board on a phone: issues in one list, grouped by what needs you" width="400">
</picture>

</details>

<details>
<summary>Desktop app (paused)</summary>

Work on the Tauri and React app is [paused](https://github.com/TimmyMC/PlanBan/issues/232). The
terminal board replaces it for now.

![The paused desktop app: columns of issue cards](docs/board.png)

</details>

## Status

Milestones 1–3 are complete: the headless command center, the workflow engine and the desktop app,
which is now paused. New interface work goes into the terminal board.

- **Terminal board** — `clabby board` shows every issue with its agent and pull request, and
  starts agents in [Rex](docs/examples/github-live/README.md#start-work-from-the-board) panes.

- **Tracker sync** — pull issues via a configurable command (your `acli`/`jira`/`gh`),
  with the tracker as the source of truth. If someone changes a status that Clabby set,
  the issue is flagged as **diverged** until its status changes again.
- **Sessions** — *managed* runs that Clabby spawns and streams, plus *external*
  interactive sessions you run yourself and attach for the overview.
- **Worktrees** — create per-issue git worktrees and surface their live git state.
- **Overview** — `clabby status` joins issues × sessions × git state into one view.
- **Cron** — keep the overview fresh on a schedule.
- **Deterministic transitions (M2)** — `clabby move <issue> <status>` runs that
  transition's configured steps in order under **gate-with-override**: a required step
  that fails blocks the move (the issue stays put, nothing downstream runs) until you
  fix it or `clabby override <issue> --reason "…"` — which records the reason (logged
  for debugging) and resumes. Steps are command templates or agent runs; `when` guards and
  best-effort hooks are supported.

Everything external is a **command template** — no tracker, VCS host, or agent is
hardcoded (Constitution §5, §11). The engine (`clabby-core`) has no UI dependency;
the CLI with its terminal board is a thin driver, and so is the desktop app.

## Install or update

Run the same command again for the latest release. No Rust, checkout or login is needed.

Windows x64 (PowerShell)

```powershell
Invoke-Expression (Invoke-RestMethod https://raw.githubusercontent.com/TimmyMC/PlanBan/trunk/scripts/install.ps1)
```

Apple Silicon macOS or x64 Linux

```sh
curl -fsSL https://raw.githubusercontent.com/TimmyMC/PlanBan/trunk/scripts/install.sh | sh
```

Open a new terminal and run `clabby --version`. The installer checks SHA-256 before
replacing Clabby. With a signed-in GitHub CLI it also verifies build provenance.
To check a download yourself, save `provenance.jsonl` from the same release beside
the binary and run this with its filename (no login needed).

```sh
gh attestation verify clabby-linux-x64 --bundle provenance.jsonl --repo TimmyMC/PlanBan --signer-workflow TimmyMC/PlanBan/.github/workflows/build-release.yml --source-ref refs/heads/trunk --deny-self-hosted-runners
```

An open board of an installed Clabby looks for a newer release once an hour. It installs only
builds whose GitHub attestation is valid, needs no login for that, and restarts itself once
nobody has touched it for a minute. Agents keep running. A new major version waits for you to run
the command above and reopen the board.

See [how releases are versioned](docs/releases.md).

## Quickstart (offline demo, no credentials)

Requires the Rust toolchain and Node.js (the demo's fake tracker is a node script).

```sh
cargo build
cd docs/examples/jira

# Pull issues from the (fake) tracker and show the board
../../../target/debug/clabby sync
../../../target/debug/clabby status

# Transition an issue from Clabby (pushes back to the tracker)
../../../target/debug/clabby issue set-status PROJ-12 "In Review"

# Run a managed agent for an issue, streaming its output
../../../target/debug/clabby session spawn PROJ-12 --agent echo

# Simulate someone else changing the tracker, then re-sync to see divergence
node ../tracker.mjs issues.json transition PROJ-12 "Done"
../../../target/debug/clabby sync
../../../target/debug/clabby status        # PROJ-12 shows "! diverged(->Done)"
```

`docs/examples/github/` is the **same engine** driven by a deliberately different tracker
shape (top-level array, flat `state`, label objects) — proof that adopting a new
workflow needs config changes only, never code (Constitution §11).

## Commands

See the [command reference](docs/cli/reference.md) for every command and its options.

Config is discovered as `clabby.toml` from the current directory upward, or passed
with `--config`. See the examples for a documented schema.

## Testing

Tests are **black-box first** (Constitution §9): they drive the compiled binary and
assert only on exit codes and stdout/stderr, so the engine can be rewritten without
touching them.

- `docs/cli/*.md` — **living documentation** via [`trycmd`]. The markdown transcripts
  (e.g. the [command reference](docs/cli/reference.md)) are executed and checked against
  real output; if the CLI changes, the docs fail the build. Regenerate after an
  intentional change: `TRYCMD=overwrite cargo test -p clabby --test cli_docs`.
- `crates/cli/tests/cli_blackbox.rs` — functional + failure-mode coverage with
  [`assert_cmd`] and [`assert_fs`] (sync, divergence, sessions, worktrees, cron, and the
  error paths), each in an isolated temp sandbox.
- `crates/core/tests/e2e.rs` + module unit tests — the engine directly, against temp
  SQLite and temp git repos.

```sh
cargo test                 # everything
cargo test -p clabby-core  # the fast engine inner loop
```

Black-box tests require `node` and `git` on PATH (the offline fake tracker is a node
script; worktree tests use git). On Linux they also need `tmux` 3.4 or newer.

[`trycmd`]: https://docs.rs/trycmd
[`assert_cmd`]: https://docs.rs/assert_cmd
[`assert_fs`]: https://docs.rs/assert_fs

## CI and local checks

CI (`.github/workflows/ci-complete.yml`) path-filters each PR and runs only what's relevant:

- **`Lint & test`** — `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, unused dependencies (`cargo machete`), and `cargo test --workspace`.
- **`Test (macOS)`** — `cargo test --workspace` on Apple Silicon.
- **`Coverage`** — `cargo llvm-cov` with a floor of 85% of Rust lines, set in [`coverage-thresholds.json`](.github/coverage-thresholds.json).
- **`Frontend`** — the frontend `tsc`/`vite` build, Biome lint, Vitest with coverage floors, and the Playwright board suite.
- **`Board on Linux`** — runs the terminal board in a real terminal (`tmux`), and tests the box for [trials](docs/agent-pipeline.md#trial).
- **`Desktop app`** — compiles, lints and tests the paused Tauri desktop shell (outside the Cargo workspace).
- **`Secret scanning`** — `gitleaks` over the PR's commits. Runs on every PR.
- **`Markdown links`** — local links and heading anchors in all Markdown. Runs on every PR.
- **`Gate integrity`** — blocks clear gate loosening (deleted tests, lowered thresholds, ignored checks).
- **`CI complete`** — aggregator; a required status check; passes when all upstream jobs succeeded or were skipped. `Gate integrity` runs apart from it, always from trunk.

On `trunk`, CI also publishes the coverage above, and a weekly run of
[`cargo-mutants`](docs/quality-roadmap.md#tier-2--test-depth-coverage--confidence) the mutation score:
the share of deliberate bugs in the engine that the tests notice.

Lints follow the default + `clippy::all` set with documentation/style nags allowed
(see the crate roots). Run the Rust gate locally before pushing:

```sh
./scripts/ci.ps1      # Windows / PowerShell
./scripts/ci.sh       # bash
just                  # if you `cargo install just`
```

Enable the auto-format pre-commit hook (runs `cargo fmt` + Biome on staged files so
formatting never breaks the build):

```sh
./scripts/install-hooks.ps1   # or ./scripts/install-hooks.sh
```

Development is **trunk-based**: branch, open a PR, and it auto-merges once CI is
green and any required approval is given — see [`docs/trunk-based-development.md`](./docs/trunk-based-development.md).
(For running the real GitHub workflow locally, [`act`](https://github.com/nektos/act)
executes it in Docker.)
