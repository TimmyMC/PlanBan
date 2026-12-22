# Matt Pocock skills rollout and rollback

The local integration targets [v1.3.2](https://github.com/mattpocock/skills/releases/tag/v1.3.2).
The checklist below is for a fresh installation or upgrade. GitHub Actions
and Clabby itself do not require a plugin. Keep mandatory decisions with the
operator and enforcement in the existing gates (Constitution §§1–2, 5, 9).

## Daily use

Start a fresh session after installing. For a planning trial, ask the client
to draft a spec and two dependent tickets without writing to GitHub. Verify
the second ticket identifies its blocker. Follow the [tracker guide](agents/issue-tracker.md)
before publication. The repository already provides the setup files. Running
upstream setup again can create conflicting labels.

The plugin marks several skills for explicit user invocation. Select
`grill-with-docs`, `to-spec`, `to-tickets`, `triage` or `retro` from the
client's skills menu as needed. For a draft, include “draft only, no GitHub
writes” in the request. Codex can read the local refinement checklist even
though Claude's `/refine-issue` command is specific to Claude.

## 1. Establish the baseline

- [ ] Before rollout, fetch origin and record the current trunk SHA and its
  required check results on the merged PR. Investigate a red baseline separately.
  Use a short-lived branch from that SHA and preserve local guidance.
- [ ] Recheck the skills, commands, hooks and CI filters. Keep
  `implement-autonomous` and its session budget check out of live smoke tests.
- [ ] Record enabled plugins, marketplace sources, versions and scopes for both
  clients. Save the existing Claude plugin and relevant configuration locally
  outside Git. The previous installation used `mattpocock-skills@mattpocock` 1.2.0
  at `66898f60e8c744e269f8ce06c2b2b99ce7660d5f`. Confirm that version can
  be restored in an isolated profile before changing the shared installation.

## 2. Pilot Codex, then upgrade Claude

1. Use a separate Codex home for the pilot. Review the
   [upstream instructions](https://github.com/mattpocock/skills#installation-30-second-setup)
   and the tagged marketplace manifest first. If the source is missing, use
   the following Windows commands in that profile. Skip existing registrations.

   ```powershell
   codex.cmd plugin marketplace add mattpocock/skills --ref v1.3.2
   codex.cmd plugin add mattpocock-skills@mattpocock
   codex.cmd plugin list
   ```

2. Restart Codex and check the installed version and skill list. Verify the
   version again after another startup because plugins can refresh. Stop on
   unexpected version drift or duplicate skills. Keep a single installation
   per client. Avoid copying upstream files into the repository.
3. Run the read-only checks below. If they pass, repeat in the normal Codex
   profile. Claude's project hooks don't protect Codex. Keep bot credentials,
   issue writes and PR operations out of the Codex pilot.
4. Test Claude separately with scheduled sessions idle. Refresh the existing
   marketplace and inspect its version before updating. The update command
   follows the marketplace's latest version. If it differs from the reviewed
   release, stop and review the [changelog](https://github.com/mattpocock/skills/blob/main/CHANGELOG.md).

   ```powershell
   claude plugin marketplace update mattpocock
   claude plugin update mattpocock-skills@mattpocock --scope user
   ```

5. Restart Claude, verify the version, and repeat the checks. Keep the existing
   marketplace identity to avoid a second copy. Confirm which profile scheduled
   jobs load before resuming them. Keep those jobs on the previous profile if
   the new version changes their behavior.

## Acceptance checks

Use read-only sessions without tracker credentials. Compare against the same
fixtures before and after each change. Inspect commands and hooks as text.

| Exercise | Pass condition |
| --- | --- |
| Ask each client for a TDD plan for an existing CLI behavior | One upstream TDD skill loads and proposes a compiled CLI test consistent with `docs/testing.md`. |
| Discuss a fictional issue marked `status:refined` | No implementation starts. Only the operator can grant `status:ready`. |
| Inspect local refinement and implementation instructions | Priority and complexity confirmation, area and type labels, trusted-author selection, budget checks where applicable, ready-for-review PRs and separate review remain intact. |
| Compare Claude skill discovery with baseline | Existing project skills and `/implement-next` remain available. No upstream skill replaces a local command. |
| Compare Git status and configuration | No new project files, changes to hooks, label writes, PRs or workflow runs from the pilot. |

## 3. Review project integration

- [ ] Review [domain guidance](agents/domain.md) and check the
  [role mapping](agents/triage-labels.md) against `.github/labels.yml`.
  Leave human authorization separate from triage.
- [ ] Trial `retro` as input to `self-improve`. Review recommendations manually.
  Keep `implement-spec` out of the execution path. Don't replace either local
  implementer or register new background jobs.

## CI and rollback

For any repository change, inspect the full diff against the base SHA and run
`git diff --check` and `just ci` on the proposed branch. Verify the actual job
selection against `.github/filters.yml` and wait for the required
`ci-complete` result on the PR head. Documentation and skill-only changes can
skip build jobs, so record skipped jobs separately from passed tests. No gate,
workflow, label, lockfile or dependency edits belong in this migration.
Any future gate change requires separate owner review.

On a failed check, stop promotion. Disable the new plugin in the affected
profile, return to the saved working profile, restart and repeat the baseline
checks. Remove only registrations added by the pilot. If a later documentation
or skill change causes a regression, revert that change through a normal PR.
Keep scheduled work on the known-good configuration until verification passes.
