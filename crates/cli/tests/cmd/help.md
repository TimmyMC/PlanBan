# Clabby: command reference

These transcripts are checked against the real `--help` output, so this reference
cannot drift from the binary (Constitution §9). Regenerate after an intentional CLI
change with `TRYCMD=overwrite cargo test -p clabby --test cli_docs`.

## Top level

```console
$ clabby --help
Local command center for agent work, synced to your issue tracker

Usage: clabby[EXE] [OPTIONS] <COMMAND>

Commands:
  sync      Pull issues from the tracker and reconcile them locally
  status    Show the overview dashboard
  board     Browse and start issues on a keyboard-driven board
  start     Start an agent on an issue in its own worktree and Rex pane, or reopen it there
  refine    Refine an issue with an agent in a Rex pane, or go back to that conversation. Without an issue, describe a new idea there
  focus     Focus an issue's agent in Rex, or the board when no issue is given
  release   Remove an issue's workspace if nothing would be lost. Without an issue, releases every workspace whose work has been delivered, and closes the panes of their finished agents
  issue     Issue operations
  session   Session operations
  worktree  Worktree operations
  logs      Session log inspection
  cron      Cron scheduler for configured [[cron]] jobs
  move      Move an issue to a new status, running the transition's steps (gated)
  override  Override the blocked step of an issue's transition (records a reason)
  help      Print this message or the help of the given subcommand(s)

Options:
      --config <CONFIG>  Path to clabby.toml (default: discovered from the current directory upward)
  -h, --help             Print help
  -V, --version          Print version

```

```console
$ clabby --version
clabby [..]

```

## Sessions

```console
$ clabby session --help
Session operations

Usage: clabby[EXE] session [OPTIONS] <COMMAND>

Commands:
  spawn   Spawn a managed agent run for an issue and stream its output
  attach  Register an externally-run interactive session for the overview
  list    List all known sessions
  help    Print this message or the help of the given subcommand(s)

Options:
      --config <CONFIG>  Path to clabby.toml (default: discovered from the current directory upward)
  -h, --help             Print help

```

## Cron

```console
$ clabby cron --help
Cron scheduler for configured [[cron]] jobs

Usage: clabby[EXE] cron [OPTIONS] <COMMAND>

Commands:
  run   Run configured jobs. By default starts a scheduler until interrupted; `--once` runs every configured action a single time and exits
  help  Print this message or the help of the given subcommand(s)

Options:
      --config <CONFIG>  Path to clabby.toml (default: discovered from the current directory upward)
  -h, --help             Print help

```
