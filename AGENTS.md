# Repository Guidelines

## Project Structure & Module Organization

Read [the Clabby Constitution](docs/CONSTITUTION.md) before making changes. Keep mandatory workflow steps deterministic and leave decisions to the human operator.

- `crates/core/` contains the Rust workflow engine and database migrations. Keep `src/schema.rs` in sync with migrations in this crate.
- `crates/cli/` contains the command-line interface, black-box tests, and trycmd documentation tests.
- `ui/src/` contains the React and TypeScript frontend. Browser tests live in `ui/tests/`.
- `src-tauri/` contains the desktop shell and app icons in `icons/`. It builds separately from the root Cargo workspace.
- `docs/examples/` provides sample projects for local development.

The desktop app (`ui/`, `src-tauri/`) is paused ([#232](https://github.com/TimmyMC/PlanBan/issues/232)).
Only touch it to keep CI passing or fix a security problem. New interface work goes in the terminal board.

## Agent skills

### Issue tracker

For local planning with Matt Pocock's skills, read [GitHub conventions](docs/agents/issue-tracker.md)
before triage, specs or tickets. Draft locally by default. CI requires no plugin.

For authorized implementation, PR review follow-up, merge verification and
worktree cleanup, follow [the execution procedure](docs/agent-pipeline.md#execution).

### Triage labels

Use [Clabby's role mapping](docs/agents/triage-labels.md). A complete brief can reach
`status:refined` only after validation. Only a human authorizes new work, with `status:ready`
or an admin's 🚀 on a refined issue. Never add either yourself.

### Domain docs

Use the [single glossary](GLOSSARY.md) and [domain guidance](docs/agents/domain.md).

## Build, Test, and Development Commands

Run these commands from the repository root. CLI tests require Node.js and Git on your PATH.

- `cargo build` builds the core library and CLI.
- `just ci` checks Rust formatting, runs Clippy with warnings treated as errors, and runs workspace tests.
- `pnpm --dir ui install` installs frontend dependencies.
- `pnpm --dir ui build` type-checks TypeScript and builds the Vite bundle.
- On Windows, `just desktop` starts Tauri with hot reload and the offline Jira example. Use `just desktop docs/examples/github` to switch projects.

## Coding Style & Naming Conventions

Use four-space indentation in Rust, `snake_case` for functions and modules, and `PascalCase` for types. Run `cargo fmt --all`.

Use `PascalCase` for React components and `useCamelCase` for hooks such as `useBoard`. Biome uses two spaces, double quotes, semicolons, and a 100-column limit. Run `pnpm --dir ui format` to apply fixes and `pnpm --dir ui lint` to check them.

## Testing Guidelines

Run `cargo test -p clabby-core` for focused engine tests. Colocate Vitest tests as `*.test.ts` or `*.test.tsx`. Put Playwright specs in `ui/tests/*.spec.ts`. From `ui/`, run `pnpm test:cov` and `pnpm test:e2e`.

[Coverage thresholds](.github/coverage-thresholds.json) require 85% Rust line coverage. Frontend minimums are 90% for lines, statements, and functions and 85% for branches.

## Commit & Pull Request Guidelines

Branch from protected `trunk` and open a PR targeting it. Follow the `type(scope): summary` pattern seen in history, such as `fix(ci): handle reruns`. Describe the change, link related issues, list checks run, and include screenshots for visible UI changes. Changes to CI gates require owner review.
