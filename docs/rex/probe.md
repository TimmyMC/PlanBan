# Rex feasibility checks

Tested on Windows with Rex 1.1.0-preview.1 (API 57). The disposable Rust
observer used separate processes to save and then read a local association.
No live agent permissions were requested or answered.

| Check | Windows | Apple Silicon macOS |
| --- | --- | --- |
| Codex and Claude CLI launches in separate detached worktrees | Both version commands exited 0 | Pending |
| Recover a block after observer restart with duplicate labels | Correct active window verified | Pending |
| Detect a synthetic permission request | Reported blocked with permission kind | Pending |
| Read a quiet timer block | Empty records, activity unknown | Pending |
| Recover after the target exits and a namesake remains | Missing ID rejected before focus | Pending |
| Observe real permission requests and completion per harness | Pending | Pending |
| Reclaim the test resources | Clean worktrees and empty sessions removed | Pending |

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

## Remaining evidence

On each OS, launch each interactive harness in its own disposable worktree
and request a harmless operation requiring confirmation. While the operator
leaves the prompt unanswered, inspect only the target's program status.
Record the harness version, state, kind, transition after cancellation, and
process exit. Compare with a normal completion. Missing evidence stays
unknown. The presence of a Rex skill or startup hook does not prove that the
harness reports permissions. Keep the existing desktop UI until validated.
