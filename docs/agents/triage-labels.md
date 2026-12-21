# Triage labels

These roles describe GitHub issues only. Use existing names from
[the label registry](../../.github/labels.yml). Label sync deletes extra labels.
Never create labels during setup or use a role name literally.

| Label in mattpocock/skills | Label in our tracker | When to use it |
| --- | --- | --- |
| `needs-triage` | `status:unrefined` | New issue or a brief awaiting validation |
| `needs-info` | `status:needs-decision` | Record the unanswered question |
| `ready-for-agent` | `status:refined` | Validated proposal awaiting human approval |
| `ready-for-human` | `status:needs-decision` | Explain the handoff. For external manual work confirm `complexity:manual-only` |
| `wontfix` | No label | After explicit confirmation, explain and close as not planned |

For local refinement, use the [refinement checklist](../../.claude/skills/refine-issue/SKILL.md)
as a reference for each ticket. Only the operator invokes the Claude command.
Confirm exactly one priority and one complexity
with the operator. Require one type and at least one area. Verify the saved
body, labels and dependencies before proposing `status:refined`. If metadata
is missing or conflicting, stop and report it. Never overwrite another
actor's status change or touch an already authorized or claimed ticket.

Only a human can authorize new work with `status:ready`. Neither a completed
brief nor zero blockers grants authorization. Keep deferred, blocked and
in-progress transitions in the [existing pipeline](../agent-pipeline.md).
