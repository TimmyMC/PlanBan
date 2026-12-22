# Proposed disposition of the existing backlog

Keep issue numbers, discussion and valid dependency links. Review with the
operator before edits or closures. No changes to the weekly quality digests.
All references are to [TimmyMC/PlanBan](https://github.com/TimmyMC/PlanBan/issues).

| Action | Issues | Reason or next step |
| --- | --- | --- |
| Shelved | #118, #83 | Tauri bindings. The desktop app is paused, and [#232](https://github.com/TimmyMC/PlanBan/issues/232) decides its future. |
| Retire separately | #62 | Disposable pipeline soak test. Keep blocked pending confirmation. |
| Shelved | #60, #115, #61, #116 | Releases are wanted later. On return, reconsider publishing Rust binaries for macOS and Windows. |
| Rescoped | #27 | Run the engine and terminal board tests on macOS in CI. |
| Rescope | #89 | Preserve headless session tests. Cover Rex disconnection and recovery separately in [#195](https://github.com/TimmyMC/PlanBan/issues/195) and [#199](https://github.com/TimmyMC/PlanBan/issues/199). |
| Rescope | #113 | Include local TUI and Rex diagnostics without recording terminal contents or secrets. |
| Keep | #87, #88, #90, #91, #92 | Protect database, overview, hooks, sync, events and audit behavior during the pivot. |
| Keep | #23, #28, #36, #106 | Mutation testing, query efficiency, Jira bootstrap and merge queue remain relevant. |
| Defer | #26, #34, #45 | Revisit caching, rebase automation and docs layout after the MVP. |

This covers 22 work items. Recheck current labels, dependencies and linked PRs
before applying changes. A deferral here is a planning choice. Never use
`status:deferred` to park these tickets because the reconciler can requeue it.
