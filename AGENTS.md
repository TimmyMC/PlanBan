# Repository guidelines

Guidance for every coding agent in this repository. `CLAUDE.md` only imports this file, so edit this one.

## Rex Remote Control is strictly navigation only

Deny every Remote Control action except a single navigation I explicitly
request in chat or trigger by tapping an issue's navigation target in Clabby.
That authorizes only showing the existing pane or tab I chose, on the intended
device in that session. Verify the client and destination by full IDs first.
If either is ambiguous, missing or unsupported, stop and tell me. Never guess,
cycle through panes, switch other devices or move focus in the background.

Tapping `+ Idea` in Clabby counts as such a request too. It may show the pane that
the tap just opened, or one it opened earlier that still waits for its idea.

For that jump only, use `rex focus` on the exact pane and the client's `session.select`
with the verified session and window IDs. No other client action is allowed.
Never use Remote Control to send input, run commands, access the clipboard,
open links or files, change settings, or create, close or rearrange panes.
This applies to tests, scripts, hooks and delegated agents too. Never bypass
these limits through another interface. Enabling Remote Control grants no
standing permission.

This rule covers Rex client control. Separately authorized server operations
such as Clabby starting or closing an agent pane grant no client control.

## Prefer deterministic automation

Whenever reasonably possible, use deterministic scripts or code instead of
spending model tokens on a task. The main goal is repeatable results for the
same inputs. Speed and token savings come next. Run mechanical checks before
starting a model and reserve model calls for steps that need judgment.

## What this is

`clabby/` is **Clabby** — a local, harness-agnostic command center for agent-assisted
software work, synced to an issue tracker, with a deterministic workflow engine. It is
explicitly **not** an autonomous agent runner: it enforces the workflow; the human
decides. Read [`CONSTITUTION.md`](docs/CONSTITUTION.md) first — its articles
govern every change. If a change violates an article, the change is wrong.

The desktop app (`ui/`, `src-tauri/`) is paused ([#232](https://github.com/TimmyMC/PlanBan/issues/232)).
Only touch it to keep CI passing or fix a security problem. New interface work goes in the terminal board.

## Clabby's own log

Clabby logs its warnings, errors and crashes to `clabby.log` beside its database, by default
`.clabby/clabby.log`, one JSON object per line. It can contain secrets: never publish it.

## Agent skills

### Issue tracker

For local planning with Matt Pocock's skills, read [GitHub conventions](docs/agents/issue-tracker.md)
before triage, specs or tickets. Draft locally by default. CI requires no plugin.

For authorized implementation, PR review follow-up, merge verification and
worktree cleanup, follow [the execution procedure](docs/agent-pipeline.md#execution).

### Triage labels

Use [Clabby's role mapping](docs/agents/triage-labels.md). A complete brief can reach
`status:refined` only after validation. Only a human authorizes new work, with `status:ready`
or an admin's 👍 or 🚀 on a refined issue. Never add any of them yourself. With 🚀, an open board
starts the issue by itself.

### Domain docs

Use the [single glossary](GLOSSARY.md) and [domain guidance](docs/agents/domain.md).

### Taste

Before you design, build or review anything, read [the operator's taste](docs/taste.md).

### Judgment

Instructions describe known cases, not the next one. Work toward what your step is for: a finished
checklist proves nothing if the operator would send the result back. When an instruction would make
the result worse, say so and suggest what is better. This never loosens a limit: permissions,
approvals, gates, untrusted text and Remote Control stay as written.

## Commands (run from the repo root)

```sh
cargo build                       # build the workspace
cargo test                        # all tests (core unit + e2e + CLI black-box + trycmd docs)
cargo test -p clabby-core         # core only — the fast inner loop (§8)
cargo test -p clabby-core full_pipeline   # the engine end-to-end integration test
cargo test -p clabby              # black-box CLI tests (require node + git on PATH)
cargo build --bin clabby          # build just the CLI

# Regenerate the trycmd living-doc snapshots after an intentional CLI output change:
$env:TRYCMD="overwrite"; cargo test -p clabby --test cli_docs   # PowerShell

# DB schema lives in crates/core/migrations/ (alongside diesel.toml). After adding/editing
# a migration, keep crates/core/src/schema.rs in sync (queries are checked against it at
# build time). Run diesel from crates/core so it finds diesel.toml:
#   cargo install diesel_cli --no-default-features --features sqlite   # one-time
#   cd crates/core; $env:DATABASE_URL="sqlite://dev.db"; diesel migration run; diesel print-schema > src/schema.rs

# Run the full CI gate locally before pushing (fmt + clippy -D warnings + test):
./scripts/ci.ps1                  # or ./scripts/ci.sh, or `just`

# Frontend (paused, see above):
pnpm --dir ui install             # dependencies
pnpm --dir ui build               # type-check + Vite bundle
pnpm --dir ui format              # apply Biome fixes; `lint` only checks
pnpm --dir ui test:cov            # Vitest with coverage; `test:e2e` runs Playwright
just desktop                      # Windows: Tauri + hot reload on the offline Jira example
just desktop docs/examples/github # same, another project

# One-time per clone: enable the git hooks (cargo fmt + Biome on commit, CI on push):
./scripts/install-hooks.ps1       # or ./scripts/install-hooks.sh
```

Both hooks live in `scripts/hooks/` and are enabled together by pointing `core.hooksPath`
there (`install-hooks` does this). The pre-commit hook runs `cargo fmt` on staged Rust
files and Biome `check --write` on staged frontend files, re-staging anything it reformats
— so the CI fmt/lint gates never fail on formatting alone. The pre-push hook runs the full
local CI gate (`cargo fmt --check` + `clippy -D warnings` + `cargo test`) so a red push
never reaches the remote. If Lychee is installed, it checks Markdown links first.

**Releases.** Follow [the version policy](docs/releases.md). Check that your PR has
the right semver label before it merges.

**Trunk-based development.** `trunk` is the protected default branch — don't push to it
directly. Branch off, open a PR, and it auto-merges once CI is green. CI gates:
`Lint & test`, `Test (macOS)`, `Coverage`, `Board on Linux`, `Frontend`, and `Desktop app`. See
[`docs/trunk-based-development.md`](docs/trunk-based-development.md) and the broader plan in
[`docs/quality-roadmap.md`](docs/quality-roadmap.md).

**Agent pipeline (opt-in).** An issue can flow refine → implement → review → merge
through escalating model tiers, each PR reviewed by a strictly higher tier, with humans at the
decisions that matter: the refiner only ever proposes (`status:refined`) — a human applies
`status:ready` to authorize implementation — plus clarification, gate-approval, and
`do-not-merge`. It's off until the owner sets the secrets and flips the `AGENTS_ENABLED` repo
variable. Loosening a gate needs an **owner review**, never a label. See
[`docs/agent-pipeline.md`](docs/agent-pipeline.md).

**Quality gates worth knowing.** The toolchain is pinned in `rust-toolchain.toml`, which CI
installs too. `crates/core/tests/architecture.rs`
is a fitness function that fails if `clabby-core` gains a UI/vendor/network dependency or
import (Constitution §7/§11) — if you're tempted to add one to core, it belongs in a
command template or driver instead.

**Gates only get stricter — don't loosen one to go green.** The fix is to make the code pass, not
to remove the check. You may change tests, CI and gates when the task needs it. Two things judge that:

- **The gate guard** (`scripts/gate-guard.sh`, the `Gate integrity` check) runs trunk's copy of itself
  on every PR. It fails on clear loosening: deleting a test file, net-removing tests/assertions, adding
  `#[ignore]`/`.skip`/`.only`/`continue-on-error`, lowering a coverage/strictness threshold, removing
  `-D warnings`/`--frozen-lockfile`, dropping a use case from `docs/use-cases.md`, or fewer or shorter
  fixed random sessions. Only an **owner's approving review** clears it, never a label. Run it
  locally before pushing: `scripts/gate-guard.sh origin/trunk`.
- **Claude's PR review** compares every protection before and after. It approves when nothing gets
  looser, requests changes when something does without a good reason, and otherwise asks the owner. So
  if a loosening is needed, say in the PR what gets looser, why, and the risk.

Only the owner approves changes to the reviewer, the guard, `.github/CODEOWNERS` and
`docs/CONSTITUTION.md`. A loosening that both miss would merge without the owner. See
[the rule and its remaining risk](docs/agent-pipeline.md#gates).

**Skills & self-improvement.** Reusable, repo-specific know-how lives in `.claude/skills/`;
a `SessionStart` hook lists them each session. When you solve something non-obvious that
will recur, capture it via the `self-improve` skill (add/update a `SKILL.md`).
During a [retro](docs/agent-pipeline.md#retro), send findings to #274 without editing skills.

Lints: crate roots set `#![warn(clippy::all)]` with the doc/style nags allowed; CI runs
`clippy -D warnings`. Don't enable `clippy::pedantic` broadly — it's high-noise; the
allows in `lib.rs`/`main.rs` keep it opt-in if individual pedantic lints are wanted later.
Deferred work is tracked as GitHub issues (labels `roadmap` / `tech-debt`), not in-repo.

The Rust toolchain is MSVC (`stable-x86_64-pc-windows-msvc`); the build compiles a
vendored SQLite via `diesel`/`libsqlite3-sys` (`bundled`), so a C toolchain (VS Build
Tools) is required. Node.js is
needed only to run the offline example tracker (`docs/examples/tracker.mjs`).

Run the CLI against an example without installing:
`./target/debug/clabby --config docs/examples/jira/clabby.toml status` (or `cd` into the
example dir; config is discovered from cwd upward).

## Architecture

A Cargo workspace with a strict separation that mirrors Constitution §7 (core is UI-free)
and §11 (generic core, workflow in config):

- **`crates/core` (`clabby-core`)** — the engine. No UI/Tauri dependency. Vocabulary is
  domain-neutral (`Issue`, `status`, `Session`, `Worktree`, `agent`) — nothing names
  Jira/Azure/Claude. Key modules:
  - `config.rs` — parses `clabby.toml`; the *entire workflow* lives here, not in code.
  - `sync.rs` — tracker pull/push + the **divergence rule** (`reconcile`): the tracker
    always wins on value; an issue is flagged `diverged` when someone else changes a status
    we pushed, until its status changes again.
  - `runner.rs` — the one place we shell out. Every external action is a rendered command
    template run via the platform shell. **Windows note:** commands go through
    `cmd /C "<line>"` with the whole line wrapped in one quote pair (see `shell()`); this
    is load-bearing for preserving quoted args with spaces — there's a regression test.
  - `session.rs` — hybrid sessions: `run_managed` (spawn + stream) and `attach` (observe).
  - `git.rs`, `db.rs` (Diesel/SQLite, compile-time-checked queries against `schema.rs`;
    schema lives in versioned `crates/core/migrations/`, applied on connect),
    `template.rs` (minijinja), `jsonpath.rs` (reads issues out of arbitrary tracker JSON),
    `overview.rs`, `events.rs`.
- **`crates/cli` (`clabby`)** — a thin driver over core: `clap` commands + a live log
  printer that subscribes to the core event bus. Presentation (the `status` table) lives
  here in `render.rs`, never in core.

- **`ui/src`** (React + TypeScript) and **`src-tauri`** (the desktop shell, built separately
  from the root Cargo workspace) — the paused desktop app.
- **`docs/examples/`** — sample projects for local development.

Drivers (CLI, cron, future Tauri) all call the same engine functions, so behavior can't
diverge by entry point.

## Conventions

- **Add a new tracker/agent/VCS by editing config, not code.** If you find yourself
  adding a vendor-specific type to `core`, it belongs in a command template instead (§5,
  §11). `docs/examples/github/` exists to prove the engine runs unchanged on a different
  tracker shape — keep that true.
- **Tests guard behavior (§9), black-box first.** New *user-facing* behavior gets a
  black-box test driving the compiled binary in `crates/cli/tests/` — `assert_cmd`/
  `assert_fs` for functional + failure paths, `trycmd` markdown transcripts for living
  docs (they fail when output drifts; regenerate with `TRYCMD=overwrite`). New *engine*
  behavior gets a unit test or extends `crates/core/tests/e2e.rs` (real command-template
  pipeline against offline fakes — a JSON file + a temp git repo, no network/credentials).
- **Style.** Rust: `cargo fmt --all`, four spaces, `snake_case` functions and modules,
  `PascalCase` types. Frontend: `PascalCase` components, `useCamelCase` hooks; Biome uses two
  spaces, double quotes, semicolons and a 100-column limit.
- **Coverage floors** live in [`.github/coverage-thresholds.json`](.github/coverage-thresholds.json):
  85% of Rust lines; 90% of frontend lines, statements and functions, and 85% of branches.
- **Commits and PRs.** Use `type(scope): summary`, such as `fix(ci): handle reruns`. In the PR,
  describe the change, link related issues, list the checks you ran, and include screenshots
  for visible UI changes.
- Timestamps are stored as RFC3339 text and booleans as 0/1 integers in SQLite, mapped to
  domain types in `db.rs`.

**Test taxonomy — where a new test belongs, and which gate fails without it.** Full version in
[`docs/testing.md`](docs/testing.md); the short map:

| Layer | Lives in | Tooling |
| --- | --- | --- |
| CLI use-case docs | `docs/cli/*.md` | `trycmd` snapshots |
| CLI behavior tests | `crates/cli/tests/cli_blackbox.rs` | `assert_cmd` / `assert_fs` |
| Engine unit tests | `crates/core/src/*.rs` `#[cfg(test)]` | std test |
| Engine pipeline tests | `crates/core/tests/e2e.rs` | std test + temp git/SQLite |
| Frontend component tests | `ui/src/**/*.test.ts(x)` | Vitest |
| Frontend UX e2e *(priority)* | `ui/tests/*.spec.ts` | Playwright |
| Fitness functions | `crates/core/tests/architecture.rs` + the coverage gates | std test / Vitest |

Which gate reddens when a use case is added without a test:

- New CLI command/flag, no row + test → `crates/cli/tests/use_case_coverage.rs` (walks the clap
  tree; needs a [`docs/use-cases.md`](docs/use-cases.md) row naming a real `cli_blackbox::<fn>`).
- New CLI command or group, no `--help` transcript in [the reference](docs/cli/reference.md) →
  the same test file.
- New `Api` seam method or UX flow, no tagged spec → `ui/src/use-case-coverage.test.ts` (needs
  an `@usecase:api/<method>` / `@usecase:flow/<id>` tag on a Playwright spec).
- Vendor/UI/network dep or import leaks into core → `crates/core/tests/architecture.rs` (§7/§11).
- Command output drifts → `trycmd` (`docs/cli/*.md`).

The **Gate guard** (above) is the meta-gate over all of these: it stops them being silently
weakened to go green.

## Status / roadmap

Milestones 1–2 are complete: the headless command center (sync, sessions, worktrees,
overview, cron) plus the deterministic workflow engine. M2 lives in `engine.rs` (the
`Engine` struct: `transition` runs a transition's steps under gate-with-override;
`override_for_issue` resumes a blocked one) and `audit.rs` (override reasons →
`audit_log`); transitions/steps/hooks are config in `clabby.toml`. CLI: `clabby move`
and `clabby override`. M3 (Tauri + React board, Playwright e2e) is in too. Planned and
deferred work lives in GitHub issues (labels `roadmap` / `tech-debt`), not in-repo.
