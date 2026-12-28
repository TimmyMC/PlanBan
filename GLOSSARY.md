# Clabby glossary

## Product

- **Tracker** — External source of truth for issues. Clabby keeps a local mirror.
- **Divergence** — Someone changed a status in the tracker that Clabby had set. Clabby
  takes over the new status and marks the issue until its status changes again.
- **Workflow** — Project configuration defining statuses, transitions and steps.
- **Transition** — A requested move between statuses that runs the configured steps.
- **Gate** — A required check that blocks progress when it fails.
- **Override** — An explicit operator decision to resume a blocked transition
  with a recorded reason. It has no effect on GitHub merge requirements.
- **Worktree** — A separate Git checkout for a work stream.

## Development of Clabby

- **Refined** — An issue with a proposed implementation brief awaiting approval.
- **Ready** — An issue authorized by a human for implementation.
- **Shelved** — An open issue kept for later. It has no place in the workflow until
  a human returns it.
- **Blocker** — A prerequisite that must be resolved before work can start.
  A parent issue groups work and does not imply execution order.
- **Gate integrity** — The check that requires owner review when a change clearly
  loosens a test or gate, or touches the reviewer or its rules.
