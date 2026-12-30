# Triage labels

These roles describe GitHub issues only. Use existing names from
[the label registry](../../.github/labels.yml). Label sync deletes extra labels.
Never create labels during setup or use a role name literally.

| Label in mattpocock/skills | Label in our tracker | When to use it |
| --- | --- | --- |
| `needs-triage` | `status:unrefined` | New issue that was not grilled, or a brief awaiting validation |
| `needs-info` | `status:needs-decision` | Record the unanswered question |
| `ready-for-agent` | `status:refined` | Validated proposal awaiting human approval, including a new issue saved by `refine-issue` |
| `ready-for-human` | `status:needs-decision` | Explain what the human needs to do |
| `wontfix` | No label | After explicit confirmation, explain and close as not planned |

For local refinement, use the [refinement checklist](../../.claude/skills/refine-issue/SKILL.md)
as a reference for each ticket. Only the operator invokes the Claude command.
Confirm exactly one priority with the operator. Require one type and at least one area. Verify the saved
body, labels and dependencies before proposing `status:refined`. An issue grilled with
`refine-issue` is instead created with that status once the operator approves its final text,
and checked right after. If metadata
is missing or conflicting, stop and report it. Never overwrite another
actor's status change or touch an already authorized or claimed ticket. The one exception is an issue
with several statuses: [while refining it](../../.claude/skills/refine-issue/SKILL.md#fix-wrong-labels),
remove the statuses other than the one that the operator names as true, once they approve that. If that is
`status:ready`, only the operator removes the others, on GitHub.

Only a human can authorize new work, with `status:ready` or an admin's 👍 or 🚀 reaction on a
`status:refined` issue. Neither a completed
brief nor zero blockers grants authorization. Keep deferred, blocked and
in-progress transitions in the [existing pipeline](../agent-pipeline.md).
