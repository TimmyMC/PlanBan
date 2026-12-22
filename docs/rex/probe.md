# Rex feasibility checks

Tested on Windows on 2026-12-22 with Rex 1.1.0-preview.1 (API 57), Codex CLI
0.179.0 and Claude Code 2.1.355. Results citing 2.1.223 come from an earlier run
that day. Neither the operator nor the test approved a permission request, but
Codex approved one itself, as described below. The Apple Silicon macOS run is pending: no host was available.

| Check | Windows | Apple Silicon macOS |
| --- | --- | --- |
| Launch Codex and Claude from Rust in separate worktrees | Passed on Claude Code 2.1.223; see the [issue evidence](https://github.com/TimmyMC/PlanBan/issues/195) | Pending |
| Read and focus the saved pane from a fresh process, all windows named `probe` | Correct window and block verified | Pending |
| Detect a synthetic permission request | Reported blocked with permission kind | Pending |
| Read a quiet timer block | Empty records, activity unknown | Pending |
| Focus a missing block while namesakes remain | Exit 3, not found, focus unchanged | Pending |
| Codex permission request | `codex`, blocked, permission | Pending |
| Claude tool permission request | `claude-code`, blocked, permission | Pending |
| Cancel the request | Both changed to idle, no kind | Pending |
| Quit after cancellation | Both exited 0, then the block was missing | Pending |
| Claude and Codex workspace trust prompts | Both blocked, permission | Pending |
| Cancel the trust prompt | Both exited 0, no trust saved. Claude Code 2.1.223 exited 1 | Pending |
| Complete an interactive Claude turn | Working, then done | Pending |
| Headless completion | Both printed `PROBE_OK` and exited 0, records empty | Pending |
| Reclaim the test resources | Clean worktrees and empty sessions removed | Pending |

## Signal sources

| Signal | Codex | Claude |
| --- | --- | --- |
| Tool permission, idle | Native | Native |
| Turn done | Native, `done` observed after the self-approved request | Native, `done` |
| Workspace trust prompt | Native | Native on 2.1.355. No record on 2.1.223, activity unknown |
| Process exit | `rex wait` | `rex wait` |

No adapter is needed for these signals. Rex offers no Codex hooks, and Claude
still reported the request with user settings, including the Rex hooks, excluded.

- **Exit 0 does not mean the work succeeded.** Quitting after a cancelled
  request also exits 0. Verify the resulting Git state separately.
- **A Codex request may never reach the operator.** With
  `approvals_reviewer = "auto_review"` in the user's Codex configuration, Codex
  approved its own request and wrote the file. Only `done` was observed afterwards.
  The file was deleted before removing the worktree.
- **Blocked does not always mean a permission request.** A Claude product notice
  opened after a finished turn and reported `blocked` with no kind, replacing
  `done` until it was closed. Treat a missing kind as needing attention only.
- **One Ctrl+C did not cancel the Claude request.** Escape did.

## Run the isolated smoke test

From the repository root on the same machine as the Rex server, run
`cargo run -p clabby --example rex_probe`. The [Rust example](../../crates/cli/examples/rex_probe.rs)
creates a new session with two self-exiting timers. In about 12 seconds it
checks the synthetic permission record, focus and disappearance of the target
while its namesake is still present. It removes the session after verifying
there are no blocks left. Leave the temporary session untouched during the run.
If interrupted, inspect the printed session ID before cleaning up.

The test uses the same executable for the timers and requires no agent
credentials. It passes the saved IDs to a fresh observer process before
focus and again after exit. Run `cargo test -p clabby --example rex_probe`
to check ID matching and record filtering without a Rex server.

## Observe a disposable test pane

Replace S, W and B with the full session, window and block IDs returned
by Rex. Repeat this command at each transition in the manual checks.

```sh
cargo run -p clabby --example rex_probe -- --observe S W B
```

This mode only lists blocks and reads program status. It never focuses a
pane or sends input. Standard output contains JSON with `present` and
`records`. Each record includes only app, state and kind. An empty list
means unknown activity. A missing target means the saved association no
longer matches. Neither proves successful completion. A failed Rex query
exits nonzero. Record process exit separately with `rex run --wait`.

## Reproduce the transport checks manually

1. Use a disposable session. Run `rex new clabby-probe --json --shell=none -- node -e "setTimeout(()=>{},120000)"`.
   Save the returned full session ID as `S`. Substitute the IDs below literally.
2. Create a quiet neighbor with `rex run -s S --focus=false --label probe --json --shell=none -- node -e "setTimeout(()=>{},90000)"`.
3. Run the following in a second window of that session. The timer sends
   a single [program status](https://www.superlogical.com/rex/docs/build/program-status.md)
   and exits after 45 seconds.

   ```sh
   rex run -s S --focus=false --label probe --json --shell=none -- node -e "process.stdout.write('\x1b]7501;state=blocked:kind=permission:app=clabby\x1b\x5c');setTimeout(()=>{},45000)"
   ```

4. Persist the issue key, `S`, `window_id` and `block_ids[0]` (called `B`).
   From a fresh process, match the saved IDs against `rex block ls -s S --json`.
   Stop if the IDs are absent or inconsistent. Never fall back to the label.
5. Inspect `rex block call -s S -b B program_status` on both blocks. Only the
   reporting block should have a permission record. Run `rex focus -s S B`
   for the verified target. Check `active_window_id` and `focused_block_id`
   in `rex window ls -s S --json`.
6. After the target exits, repeat the lookup. The remaining block with label
   `probe` must not receive focus or input. Once every timer exits, check that
   the session is empty and remove only the session created for this test.

## Reproduce the harness checks

1. Create two detached worktrees at the same commit, for example under
   `.claude/worktrees/`. Claude showed no trust prompt there because the
   operator already trusted this repository. Never accept trust for a test.
   To repeat the launch from Rust, pass the arguments below to
   `std::process::Command::new("rex")`.
2. In a disposable session, run each command with `CWD` set to its own worktree.
   `PROMPT` asks for one harmless file written through the approval dialog.
   The Codex override sends the request to the operator for this launch only.
   To check that Claude's signal does not depend on user hooks, repeat its
   command with `--setting-sources project` added.

   ```sh
   rex run -s S --focus=false --json --shell=none -c CWD -- claude "PROMPT" --permission-mode manual --tools Write
   rex run -s S --focus=false --json --shell=none -c CWD -- codex --sandbox read-only --ask-for-approval on-request -c 'approvals_reviewer="user"' "PROMPT"
   ```

3. Save the full IDs, name every window `probe` with `rex window rename -s S W probe`,
   then observe and focus each pane.
4. Start `rex wait -s S B --json`. Cancel with Escape in Claude or Ctrl+C in
   Codex, and observe again. Never choose an approval option. Quit with Ctrl+C,
   pressed twice in Claude. Record the exit code. Keep one other `probe`
   window open for the next step.
5. Run `rex focus -s S B` for the exited block and check that focus is unchanged.
6. Check normal completion. `--wait` returns the harness exit code directly.

   ```sh
   rex run -s S --focus=false --json --wait --keep-open --shell=none -c CWD -- claude -p "Reply with PROBE_OK. Do not execute commands or call tools." --permission-mode manual --tools Read
   rex run -s S --focus=false --json --wait --keep-open --shell=none -c CWD -- codex exec --sandbox read-only "Reply with PROBE_OK. Do not execute commands or call tools."
   ```

7. For trust prompts, launch both interactive commands in a new, empty Git
   repository outside any trusted folder. Observe, then cancel with Escape in
   Claude or Ctrl+C in Codex. Never accept.
8. For turn done, launch Claude in a trusted worktree with a prompt that needs
   no tools. Observe repeatedly until the state changes from working to done.
9. Close exited panes, delete any probe file, then remove the empty session and clean worktrees.

## Remaining evidence

Repeat every check on Apple Silicon macOS, including the synthetic smoke test
([#213](https://github.com/TimmyMC/PlanBan/issues/213)).
Missing evidence stays unknown. Keep the existing desktop UI until validated.
