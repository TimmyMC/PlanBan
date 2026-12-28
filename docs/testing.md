# Testing taxonomy

How Clabby proves it works. This is the vocabulary every test slots into, and — more
importantly — **which gate catches what**, so a red CI run tells you exactly where the missing
test belongs. It exists because [Constitution §9](CONSTITUTION.md) ("regressions are guarded
by tests, not vigilance") demands that coverage be *machine-enforced*, not remembered. Prose
documents; CI enforces. Nothing below depends on someone reading this file — the gates run
whether or not anyone does.

## The layers

| Layer | Proves | Lives in | Tooling |
| --- | --- | --- | --- |
| **CLI use-case docs** | a command's real input → output, *as a usage example* | `docs/cli/*.md` | `trycmd` (snapshot) |
| **Terminal board layout** | which text is where, per screen size | `crates/cli/src/board/phone/snapshots/*.txt` | `snapbox` on Ratatui's `TestBackend` |
| **Terminal board looks** | what text can't show: colors, gaps, light and dark; keep these few | `crates/cli/src/board/phone/snapshots/*.png` | a small renderer that imitates Rex on an iPhone |
| **Board in a real terminal** | what only a real terminal shows, such as resizing it | `crates/cli/tests/board_terminal.rs` | `tmux`, only on Linux |
| **Box for trials** | that [a trial](agent-pipeline.md#trial) can use the board, but reaches no network or secret | `.github/ux-trial/trial.test.mjs` | `node:test` and Docker, only on Linux in CI |
| **CLI behavior tests** | flags, edge cases, failure exit codes, filesystem effects | `crates/cli/tests/cli_blackbox.rs` | `assert_cmd` / `assert_fs` |
| **Random sessions** | no combination of start, release and crashes loses work | `crates/cli/tests/random_sessions.rs` | own runner, [see below](#random-sessions) |
| **Engine unit tests** | pure module logic | `crates/core/src/*.rs` `#[cfg(test)]` | std test |
| **Engine pipeline tests** | the command-template pipeline against offline fakes | `crates/core/tests/e2e.rs` | std test + temp git/SQLite |
| **Frontend component tests** | components + the `api` seam, headless | `ui/src/**/*.test.ts(x)` | Vitest |
| **Frontend UX e2e tests** *(priority)* | real user flows in a browser | `ui/tests/*.spec.ts` | Playwright |
| **Fitness functions** | architectural invariants + use-case coverage | `crates/core/tests/architecture.rs`, the coverage gates | std test / Vitest |

Put a new test beside the tests of the same behavior. Tests added at the end of a file conflict
with every other open PR that does the same.

Two deliberate emphases, both from the Constitution:

- **Black-box first (§9).** A user-facing CLI use case is proven by driving the *compiled
  binary* — args/stdin in, exit code + stdout/stderr out — knowing nothing about the internals.
  Because these bind only to the CLI contract, the engine can be rewritten freely (§7) and the
  tests still hold.
- **Playwright UX e2e is the priority frontend layer (§10).** The GUI has shipped (M3), so "UX
  is a priority, not a polish phase" means the browser-level flow tests — not component
  rendering alone — are where frontend correctness is asserted.

## Which gate catches what

These run *inside* the existing `Lint & test` and `Frontend` CI jobs — no separate required
check, no ruleset dependency. Each turns a value into deterministic teeth. Only the board in a
real terminal and the box for trials have their own job, `Board on Linux`.

- **CLI command + flag coverage** — `crates/cli/tests/use_case_coverage.rs` walks the clap
  command tree (the single source of truth, exposed via `clabby::use_case_keys()`) and **fails
  the build** if any leaf command or flag is missing a row in
  [`docs/use-cases.md`](./use-cases.md), or if a row names a `cli_blackbox::<fn>` test that no
  longer exists. It also fails if any command or group lacks its `--help` transcript in the
  [command reference](./cli/reference.md). A command can't ship undocumented *or* untested.
- **UI api-method + flow coverage** — `ui/src/use-case-coverage.test.ts` parses the `Api`
  interface in `ui/src/api/index.ts` by brace-matching (not a fragile regex — a `}` inside a
  return type would otherwise truncate the parse and silently pass), and **fails** if any method
  lacks an `@usecase:api/<method>` tagged Playwright spec, or any registry flow lacks an
  `@usecase:flow/<id>` one.
- **Architectural invariants** — `crates/core/tests/architecture.rs` is a fitness function that
  fails the moment `clabby-core` gains a UI/desktop, network-client, or vendor-SDK dependency or
  `use` import (Constitution §7/§11). The engine shells out through rendered command templates;
  it never links a vendor.
- **Doc drift** — `trycmd` runs the `docs/cli/*.md` transcripts as snapshot tests,
  so the living docs fail the build when command output drifts. Regenerate intentionally with
  `TRYCMD=overwrite cargo test -p clabby --test cli_docs`.
- **Board drift** — the snapshots of the terminal board fail when its layout or looks change. After
  an intended change run `SNAPSHOTS=overwrite cargo test -p clabby snapshot` and look at the files.
- **Depth backstops** — line-coverage gates (Rust and frontend; floors centralized in
  `.github/coverage-thresholds.json`) keep the above from being satisfied by shallow tests,
  and each run posts a coverage table to `$GITHUB_STEP_SUMMARY` so the level is visible on the
  PR. Frontend coverage is tracked per test type: Vitest measures units, while Playwright e2e
  has a separate, report-only coverage track (`ui/coverage-e2e`).

### The meta-gate: don't loosen a gate to go green

The `Gate integrity` CI job (`scripts/gate-guard.sh`) sits above all of these. It fails a PR
that *weakens* the test/gate surface — deleting a test file, net-removing assertions, adding
skip / focus / ignore markers, lowering a coverage or strictness threshold, dropping
warnings-as-errors or frozen-lockfile enforcement, editing the gate machinery itself, changing
how many fixed [random sessions](#random-sessions) run or how long they are, or removing a
use-case row. The fix is to make the code pass, not to remove the check. A *deliberate* gate change is a human decision: an **owner approves the PR with a review**
(identity-bound — not a label an agent could self-apply). See the "Gate guard" section of
[`AGENTS.md`](../AGENTS.md) for the full rule set and the local run
(`scripts/gate-guard.sh origin/trunk`).

## The one honest residual

Everything enumerable from code is gated above. The single thing no CI can enumerate is **UX
flow completeness**: which user journeys *deserve* a test isn't derivable from the source. So
the registry ([`docs/use-cases.md`](./use-cases.md)) lists flows with stable ids, every spec is
tagged `@usecase:<id>`, and the UI gate asserts that every *listed* flow has a tagged test — but
the completeness of the *list itself* is the one human-judgment point in the whole scheme. This
is stated plainly rather than dressed up as full automation: when you add a genuinely new user
flow, you add its row; the gate then forces the test.

## Writing Playwright UX tests

The board specs live in `ui/tests/*.spec.ts`. Patterns worth reusing (the
[`ui-testing`](../.claude/skills/ui-testing/SKILL.md) skill has the operational details):

- **Tag every spec** with `{ tag: ["@usecase:api/<method>", "@usecase:flow/<id>"] }` — this is
  what the UI coverage gate reads. An untagged new flow or api method reddens CI.
- **Dragging:** use the `dragCardToColumn` helper (a real pointer drag past dnd-kit's activation
  distance, in steps). dnd-kit installs a one-shot capture-phase listener that swallows the
  *first* click after a drag, so a click immediately following a drag must be retried until it
  lands — wrap it in `expect(async () => { … }).toPass()` rather than a bare click.
- **Accessibility:** scan with axe across the *conditional* states, not just the resting board —
  the override banner is the only place the destructive/accent tokens actually render, so a
  resting-only scan would never see them. The board spec asserts zero violations at rest, with
  the banner shown, and after the override resolves.
- **Reliability:** the Playwright config sets one retry with `trace: on-first-retry`, and CI
  uploads the trace/report on failure — so a flake fails loudly and debuggably instead of
  silently.

## Random sessions

`crates/cli/tests/random_sessions.rs` looks for combinations that nobody thought to test. Each
session drives the real program with real Git repositories, a fake tracker and a fake Rex. It mixes
starting, reopening and releasing two issues with an agent's edits and commits, tracker changes,
delivered work, closed panes and the operator's own folders. Clabby is also killed, or told that a
command failed, right before or after any command it runs.

Folders can also be in use, which on Windows keeps them from being moved or deleted:

- `open` keeps a file in the workspace open, and `enter` runs a program in the workspace.
- `free` ends both for that issue.
- `release 1 locked` or `cleanup 1 locked` opens a file right after Git moves the folder, so that
  deleting it fails.

After every step, these rules must hold:

- **No work is lost:** every commit and uncommitted file is still there, except in `disposable` folders.
- **Nothing outside the workspace changes.**
- **An issue never has two agents.**
- **An issue never gets stuck:** at the end, once all work is committed and pushed, every issue can
  be released and started again, also while its folder is in use, unless deleting it has begun. Once
  nothing uses a released folder, the next cleanup removes it, unless it has new work.

`cargo test` runs a few fixed sessions, one with crashes and one for each way a folder can be in use
among them, so that the test itself keeps working. After every merge,
the `Random sessions` workflow runs new ones for 15 minutes. It shortens the first failure of each
rule and opens a `type:bug` issue with the steps and a command to replay them, unless one is
already open for that rule. It never blocks a merge.

```sh
cargo test -p clabby --test random_sessions -- --minutes 5
cargo test -p clabby --test random_sessions -- --replay "start 1, commit 1, release 1 killed after 5"
cargo test -p clabby --test random_sessions -- --replay "start 1, close 1, release 1 locked, free 1, cleanup 1"
```

When you fix a bug found this way, also add a normal test for it to `cli_blackbox.rs`. Random
sessions may not find it again. Bugs that break none of these rules go unnoticed here.

## Test changed engine lines

After committing, run this from the repository root in Bash. Use a **600-second
wall-clock limit** on the whole command in your command runner, including the
baseline. Stop the process tree at the limit. Cargo's test timeout applies to
each mutant separately.

```bash
set -e
out=$(mktemp -d)
echo "Mutation results in $out"
git diff --output="$out/core.diff" origin/trunk...HEAD -- ':(glob)crates/core/src/**/*.rs'
if test -s "$out/core.diff"; then
  cargo mutants -p clabby-core --in-diff "$out/core.diff" --output "$out"
fi
```

An empty diff skips the check. The default scratch copy keeps mutations out of
your checkout. Leave `--in-place` off. It also needs
[cargo-nextest](https://nexte.st/docs/installation/pre-built-binaries/). Cargo mutants reads `.cargo/mutants.toml`
automatically, so workspace tests (including CLI tests) can catch engine mistakes.

Read `$out/mutants.out/missed.txt`. For each survivor, test the observable
behavior a real mistake would break. Fix any bug you uncover and rerun the
affected tests. If the change has no observable effect, explain why in the PR.
Report caught and missed from the run, with explained as a subset of missed.
Distinguish follow-up fixes from the original results.

For a partial run, subtract the line counts of `caught.txt`, `missed.txt`,
`timeout.txt` and `unviable.txt` from the number of entries in `mutants.json`
to count unfinished mutants. Report those as untested, and list timeouts and
unviable mutants separately. If discovery never finished, report the count as
unknown. Mark an interrupted run or missing tool as blocked in the PR and
continue. This local check adds no CI gate.

## Check Markdown links

The `Markdown links` CI job and the pre-push hook check local links and heading anchors in all
Markdown, with the settings in [`lychee.toml`](../lychee.toml). Web links are not checked.
Install [Lychee](https://github.com/lycheeverse/lychee) once with
`winget install lycheeverse.lychee`, then run `lychee .` from the repository root.

## Running

```sh
cargo test                      # everything: core + e2e + CLI black-box + trycmd docs
cargo test -p clabby-core       # the fast inner loop (§8)
cargo test -p clabby            # black-box CLI (needs node + git on PATH)
pnpm --dir ui test:cov          # Vitest unit + coverage (includes the UI coverage gate)
pnpm --dir ui test:e2e          # Playwright UX e2e
lychee .                        # local Markdown links and heading anchors
scripts/gate-guard.sh origin/trunk   # the meta-gate, locally, before pushing
python -B -m unittest discover -s .github   # the meta-gate's own tests, and those of the CI scripts
```
