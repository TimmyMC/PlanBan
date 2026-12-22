# Proposed disposition of the existing backlog

Keep issue numbers, discussion and valid dependency links. Review with the
operator before edits or closures. No changes to the weekly quality digests.
All references are to [TimmyMC/PlanBan](https://github.com/TimmyMC/PlanBan/issues).

| Action | Issues | Reason or next step |
| --- | --- | --- |
| Retire after the Rex decision | #118, #83 | Tauri bindings. Close in the listed order if the frontend retirement is approved. |
| Retire separately | #62 | Disposable pipeline soak test. Keep blocked pending confirmation. |
| Rescope together | #60, #115, #61 | Keep the tag gate, publish Rust binaries for macOS and Windows, then reassess signing. Preserve release blockers. |
| Rescope | #27 | Prioritize macOS and Windows checks. Preserve useful headless coverage. |
| Rescope | #89 | Preserve headless session tests. Cover Rex disconnection and recovery separately in [#195](https://github.com/TimmyMC/PlanBan/issues/195) and [#199](https://github.com/TimmyMC/PlanBan/issues/199). |
| Rescope | #113 | Include local TUI and Rex diagnostics without recording terminal contents or secrets. |
| Keep | #87, #88, #90, #91, #92 | Protect database, overview, hooks, sync, events and audit behavior during the pivot. |
| Keep | #23, #28, #36, #106 | Mutation testing, query efficiency, Jira bootstrap and merge queue remain relevant. |
| Defer | #26, #34, #45, #116 | Revisit caching, rebase automation, docs layout and workflow reuse after the MVP. |

This covers 22 work items. Recheck current labels, dependencies and linked PRs
before applying changes. A deferral here is a planning choice. Never use
`status:deferred` to park these tickets because the reconciler can requeue it.
