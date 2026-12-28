# Clabby: command reference

Every command and its options. The tests compare this page with the real output, and fail if a
command is missing.

After changing a command, regenerate the output with
`TRYCMD=overwrite cargo test -p clabby --test cli_docs`. For a new command, first add its heading
and a `console` block containing only `$ clabby <command> --help`.

## `clabby`

```console
$ clabby --help
Local command center for agent work, synced to your issue tracker

Usage: clabby[EXE] [OPTIONS] <COMMAND>

Commands:
  sync      Pull issues from the tracker and reconcile them locally
  status    Show the overview dashboard
  board     Browse and start issues on a keyboard-driven board
  start     Start an agent on an issue in its own worktree and Rex pane, or reopen it there
  refine    Refine an issue with an agent in a Rex pane, or go back to that conversation
  report    For agents: report the current step, or why you wait, so that the board shows it. Each report replaces the last one, and a new prompt clears it
  done      For agents: report that all work in this idea or refining pane is complete. An open board then closes the pane once the turn ends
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

## `clabby sync`

```console
$ clabby sync --help
Pull issues from the tracker and reconcile them locally

Usage: clabby[EXE] sync [OPTIONS]

Options:
      --config <CONFIG>  Path to clabby.toml (default: discovered from the current directory upward)
  -h, --help             Print help

```

## `clabby status`

```console
$ clabby status --help
Show the overview dashboard

Usage: clabby[EXE] status [OPTIONS]

Options:
      --config <CONFIG>  Path to clabby.toml (default: discovered from the current directory upward)
      --watch            Re-render on a 2s interval until interrupted
  -h, --help             Print help

```

## `clabby board`

```console
$ clabby board --help
Browse and start issues on a keyboard-driven board

Usage: clabby[EXE] board [OPTIONS]

Options:
      --config <CONFIG>  Path to clabby.toml (default: discovered from the current directory upward)
  -h, --help             Print help

```

## `clabby start`

```console
$ clabby start --help
Start an agent on an issue in its own worktree and Rex pane, or reopen it there

Usage: clabby[EXE] start [OPTIONS] <KEY>

Arguments:
  <KEY>  

Options:
      --agent <AGENT>    Agent from [start.launch] (default: the configured one). A reopened issue keeps its own
      --config <CONFIG>  Path to clabby.toml (default: discovered from the current directory upward)
  -h, --help             Print help

```

## `clabby refine`

```console
$ clabby refine --help
Refine an issue with an agent in a Rex pane, or go back to that conversation

Usage: clabby[EXE] refine [OPTIONS] <KEY>

Arguments:
  <KEY>  

Options:
      --agent <AGENT>    Agent from [refine.launch] (default: the one in [start]). An open conversation keeps its own
      --config <CONFIG>  Path to clabby.toml (default: discovered from the current directory upward)
  -h, --help             Print help

```

## `clabby report`

```console
$ clabby report --help
For agents: report the current step, or why you wait, so that the board shows it. Each report replaces the last one, and a new prompt clears it

Usage: clabby[EXE] report [OPTIONS] <STEP>

Arguments:
  <STEP>
          Possible values:
          - reading:          Reading the request and the code
          - drafting:         Writing the text of an issue
          - saving:           Saving an issue in the tracker
          - building:         Changing code or docs
          - testing:          Running checks on this machine
          - reviewing:        Having the change reviewed before it is published
          - publishing:       Pushing and opening the pull request
          - fixing-checks:    Fixing checks that failed
          - fixing-review:    Fixing what a reviewer found
          - fixing-conflicts: Resolving conflicts with trunk
          - verifying:        The change is merged, and trunk is being verified
          - cleaning-up:      Removing what the work leaves behind, as the last step
          - waiting-checks:   Waiting for checks to finish. Nobody has to act
          - waiting-review:   Waiting for an automatic review. Nobody has to act
          - needs-answer:     The operator has to answer a question that is not in the question tool
          - needs-approval:   The operator has to approve something
          - needs-help:       Stuck: missing access, no attempts left or an unsafe cleanup

Options:
      --config <CONFIG>
          Path to clabby.toml (default: discovered from the current directory upward)

  -h, --help
          Print help (see a summary with '-h')

```

## `clabby done`

```console
$ clabby done --help
For agents: report that all work in this idea or refining pane is complete. An open board then closes the pane once the turn ends

Usage: clabby[EXE] done [OPTIONS]

Options:
      --config <CONFIG>  Path to clabby.toml (default: discovered from the current directory upward)
      --undo             Withdraw the report, because there is more to do
  -h, --help             Print help

```

## `clabby focus`

```console
$ clabby focus --help
Focus an issue's agent in Rex, or the board when no issue is given

Usage: clabby[EXE] focus [OPTIONS] [KEY]

Arguments:
  [KEY]  

Options:
      --config <CONFIG>  Path to clabby.toml (default: discovered from the current directory upward)
  -h, --help             Print help

```

## `clabby release`

```console
$ clabby release --help
Remove an issue's workspace if nothing would be lost. Without an issue, releases every workspace whose work has been delivered, and closes the panes of their finished agents

Usage: clabby[EXE] release [OPTIONS] [KEY]

Arguments:
  [KEY]  

Options:
      --config <CONFIG>  Path to clabby.toml (default: discovered from the current directory upward)
  -h, --help             Print help

```

## `clabby issue`

```console
$ clabby issue --help
Issue operations

Usage: clabby[EXE] issue [OPTIONS] <COMMAND>

Commands:
  set-status  Push a status change to the tracker (records it as ours, §4)
  help        Print this message or the help of the given subcommand(s)

Options:
      --config <CONFIG>  Path to clabby.toml (default: discovered from the current directory upward)
  -h, --help             Print help

```

### `clabby issue set-status`

```console
$ clabby issue set-status --help
Push a status change to the tracker (records it as ours, §4)

Usage: clabby[EXE] issue set-status [OPTIONS] <KEY> <STATUS>

Arguments:
  <KEY>     
  <STATUS>  

Options:
      --config <CONFIG>  Path to clabby.toml (default: discovered from the current directory upward)
  -h, --help             Print help

```

## `clabby session`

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

### `clabby session spawn`

```console
$ clabby session spawn --help
Spawn a managed agent run for an issue and stream its output

Usage: clabby[EXE] session spawn [OPTIONS] --agent <AGENT> <KEY>

Arguments:
  <KEY>  

Options:
      --agent <AGENT>    
      --config <CONFIG>  Path to clabby.toml (default: discovered from the current directory upward)
  -h, --help             Print help

```

### `clabby session attach`

```console
$ clabby session attach --help
Register an externally-run interactive session for the overview

Usage: clabby[EXE] session attach [OPTIONS] --worktree <WORKTREE> <KEY>

Arguments:
  <KEY>  

Options:
      --config <CONFIG>      Path to clabby.toml (default: discovered from the current directory upward)
      --worktree <WORKTREE>  
      --branch <BRANCH>      
      --log <LOG>            
  -h, --help                 Print help

```

### `clabby session list`

```console
$ clabby session list --help
List all known sessions

Usage: clabby[EXE] session list [OPTIONS]

Options:
      --config <CONFIG>  Path to clabby.toml (default: discovered from the current directory upward)
  -h, --help             Print help

```

## `clabby worktree`

```console
$ clabby worktree --help
Worktree operations

Usage: clabby[EXE] worktree [OPTIONS] <COMMAND>

Commands:
  add   Create a git worktree for an issue and bind it
  list  List recorded worktrees
  help  Print this message or the help of the given subcommand(s)

Options:
      --config <CONFIG>  Path to clabby.toml (default: discovered from the current directory upward)
  -h, --help             Print help

```

### `clabby worktree add`

```console
$ clabby worktree add --help
Create a git worktree for an issue and bind it

Usage: clabby[EXE] worktree add [OPTIONS] <KEY>

Arguments:
  <KEY>  

Options:
      --branch <BRANCH>  
      --config <CONFIG>  Path to clabby.toml (default: discovered from the current directory upward)
      --base <BASE>      Base commit/ref to branch from
      --path <PATH>      Explicit worktree path (default: <worktrees_dir>/<key>)
  -h, --help             Print help

```

### `clabby worktree list`

```console
$ clabby worktree list --help
List recorded worktrees

Usage: clabby[EXE] worktree list [OPTIONS]

Options:
      --config <CONFIG>  Path to clabby.toml (default: discovered from the current directory upward)
  -h, --help             Print help

```

## `clabby logs`

```console
$ clabby logs --help
Session log inspection

Usage: clabby[EXE] logs [OPTIONS] <COMMAND>

Commands:
  tail  Print the most recent log lines for a session
  help  Print this message or the help of the given subcommand(s)

Options:
      --config <CONFIG>  Path to clabby.toml (default: discovered from the current directory upward)
  -h, --help             Print help

```

### `clabby logs tail`

```console
$ clabby logs tail --help
Print the most recent log lines for a session

Usage: clabby[EXE] logs tail [OPTIONS] <SESSION_ID>

Arguments:
  <SESSION_ID>  

Options:
      --config <CONFIG>  Path to clabby.toml (default: discovered from the current directory upward)
      --lines <LINES>    [default: 50]
  -h, --help             Print help

```

## `clabby cron`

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

### `clabby cron run`

```console
$ clabby cron run --help
Run configured jobs. By default starts a scheduler until interrupted; `--once` runs every configured action a single time and exits

Usage: clabby[EXE] cron run [OPTIONS]

Options:
      --config <CONFIG>  Path to clabby.toml (default: discovered from the current directory upward)
      --once             
  -h, --help             Print help

```

## `clabby move`

```console
$ clabby move --help
Move an issue to a new status, running the transition's steps (gated)

Usage: clabby[EXE] move [OPTIONS] <KEY> <TO>

Arguments:
  <KEY>  
  <TO>   

Options:
      --config <CONFIG>  Path to clabby.toml (default: discovered from the current directory upward)
  -h, --help             Print help

```

## `clabby override`

```console
$ clabby override --help
Override the blocked step of an issue's transition (records a reason)

Usage: clabby[EXE] override [OPTIONS] --reason <REASON> <KEY>

Arguments:
  <KEY>  

Options:
      --config <CONFIG>  Path to clabby.toml (default: discovered from the current directory upward)
      --reason <REASON>  
  -h, --help             Print help

```
