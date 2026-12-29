# Trunk-based development

Clabby uses **trunk-based development**: `trunk` is the single long-lived branch
and the GitHub default. All work happens on short-lived branches that open a pull
request into `trunk`, and **a PR merges itself once every required check passes** —
build, lint, tests, and a code-coverage floor.

## The loop

```
git switch trunk && git pull
git switch -c fix/some-thing      # short-lived branch
# ...commit work (the pre-commit hook auto-formats)...
git push -u origin HEAD
gh pr create --fill               # or open the PR in the browser
```

From there it's hands-off: CI runs on the PR, and `.github/workflows/automerge.yml`
**waits for the whole CI workflow to succeed, then squash-merges the PR and deletes
the branch**. If any job fails, the PR just sits until you push a fix.

To **hold** a PR for human review, add the `do-not-merge` label — CI still runs, but
auto-merge skips it until you remove the label (the human-in-the-loop escape hatch, §1).

**A PR need not be up to date with trunk.** Only a conflict stops it. Updating every waiting PR
after each merge would repeat its CI and its review. Instead, CI runs on `trunk` after a merge.
It covers what changed since the last green run. A running test finishes, and then only the
newest `trunk` is tested, so merges in between share one run.

**When trunk is red**, auto-merge waits and [a fix is proposed](agent-pipeline.md#healing-trunk).
Only a PR that already contains the current `trunk` may merge, so branch the fix from there. Once
trunk is green, eligible PRs merge.

> **Why gate on the CI workflow, not GitHub "auto-merge"?** GitHub's native
> auto-merge only waits for checks that *branch protection* lists as required — so
> if protection isn't set up (or is set up after the fact), a PR can merge *before
> checks finish*. The auto-merge workflow instead triggers on `workflow_run` of CI
> finishing and then requires its `CI complete` job, which checks the CI jobs
> below. No dependency on settings being configured in the right order.

## What gates a merge

A PR merges only after **every** CI job that applies passes. The one exception is below the table.

| Check (CI job name) | What it enforces                                           |
| ------------------- | ---------------------------------------------------------- |
| `Lint & test`       | `cargo fmt --check`, `clippy -D warnings`, full test suite |
| `Test (macOS)`      | full Rust test suite on Apple Silicon                      |
| `Coverage`          | `cargo llvm-cov --fail-under-lines 80`                     |
| `Board on Linux`    | the terminal board in a real terminal (`tmux`)             |
| `Frontend`          | frontend `tsc`+`vite` build, Biome lint, Playwright e2e    |
| `Desktop app`       | compiles the Tauri desktop shell + `clippy -D warnings`    |
| `Secret scanning`   | gitleaks over the diff                                     |
| `Markdown links`    | local links and heading anchors in all Markdown (Lychee)   |
| `Gate integrity`    | no clear test/gate loosening (`scripts/gate-guard.sh`)     |

`Test (macOS)` doesn't block a merge if GitHub never had a Mac available for it, which takes GitHub
15 minutes to decide. `CI complete` then shows a warning. A test that fails always blocks.

The desktop shell lives outside the cargo workspace (WebView2 system deps), so the
workspace `cargo test --workspace` deliberately doesn't touch it — the `Desktop app`
job is what gates that crate so it can't silently stop compiling.

`Gate integrity` is a workflow of its own that always comes from trunk. It stays red until the owner
approves; see [who decides about gates](agent-pipeline.md#gates).

The coverage bar is **80% line coverage**, measured across the workspace by
`cargo-llvm-cov`. Measured coverage is ~82%; the 80% floor leaves a small buffer
for churn. Raise it as coverage improves — bump `--fail-under-lines` in
`.github/workflows/ci-complete.yml` and update the table above.

## One-time setup (recommended, but not required for the wait)

The auto-merge workflow above is self-contained — it needs no repo settings to
gate correctly. Branch protection is still worth adding as a **second layer** that
blocks direct pushes to `trunk` and requires the checks at the GitHub level. It's a
*setting*, not a file, so it isn't applied by cloning:

**Settings → Branches → Add rule** for `trunk` → require pull requests and require
the `CI complete` and `Gate integrity` status checks (not strict: leave "up to date" off). `enforce_admins` is left off, so you can
still push a direct hotfix to `trunk` in a pinch.

Do **not** also enable GitHub's native "Allow auto-merge" and click *Enable
auto-merge* on a PR before protection lists the required checks — that path merges
immediately. The workflow is the gate; let it do the merging.

## Dependabot

Dependabot PRs merge themselves once green and approved by Claude too, facing the exact same CI gates as
any other PR.
