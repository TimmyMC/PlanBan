---
name: refine-issue
description: Grill the operator on an idea or a Clabby GitHub issue, save their intent in a refined issue and stop before human authorization.
argument-hint: "[idea | issue number]"
disable-model-invocation: true
---

# Skill: refine-issue

Read [tracker conventions](../../../docs/agents/issue-tracker.md),
[label roles](../../../docs/agents/triage-labels.md) and
[the operator's taste](../../../docs/taste.md) first.

[Report your step](../../../docs/agent-pipeline.md#report-progress) as it changes: `reading` in §1
and §2, `drafting` in §4 and `saving` in §6. Before you end a turn with a question in plain text,
report `needs-answer`.

The operator spends their time on the grilling, and the rest should run by itself. The result is
one issue that an agent can build without asking again, and that says why it is wanted. GitHub
stays unchanged until the operator approves the final text. That approval covers saving the issue
and its labels.

## 1. Find the subject

- **An idea:** search the open issues for it first. If one already covers it, say so and continue
  with that issue when it is unrefined. Otherwise there is no issue until §6.
- **An issue number:** fetch that issue.
- **Nothing:** run `.claude/skills/refine-issue/pick-issue.sh`. If it finds no issue, go to §7.

An existing issue must be open. Its only status is `status:unrefined`, `status:needs-decision` or
`status:refined`, or it has none. For any other labels, such as several statuses or `roadmap`,
follow [Fix wrong labels](#fix-wrong-labels) too. Read all its comments. For
`status:needs-decision`, start with the question it records. For `status:refined`, ask what the
operator wants to change, and say that saving a change cancels an approval already given.
The operator can't see the script's output, so **immediately announce which issue was picked**:
lead with `#<N> — <title>` and a one-clause note on what it is.

### Fix wrong labels

Clabby lists open issues without a place on its board under **Other issues**. Say which labels keep
this one there, and what each could mean. Never pick the right status yourself:

- **Several statuses:** ask which one is true. If it is `status:in-progress`, `status:blocked` or
  `status:deferred`, the issue isn't yours to refine: offer to remove only the other statuses, and
  go to §7 after that. Behind `status:in-progress` may be real work, so look for its branch and pull
  request before you ask. If it is `status:ready`, the operator removes the others on GitHub,
  because that authorizes the work.
- **An empty `status:`:** treat it as no status, and remove it with the other wrong labels.
- **`roadmap` without a status:** it is shelved, or a parent that only tracks others. Ask whether
  to bring it into the workflow, which replaces `roadmap`. If not, change nothing and go to §7.

Name every label you would remove or add, and wait for a clear yes to exactly those. If the labels
have changed by the time you save, stop and ask again.

## 2. Find the problem

Read the relevant code before asking anything. Then work out the problem behind the request: what
goes wrong for the operator today, and when. A request usually arrives as a solution, so ask when
the problem isn't clear. Agree on the problem before you discuss solutions, and check:

- **Is it the right one to solve?** It may already be handled, or be a symptom of something else.
- **Is the scope right?** It may be too broad, or miss a case that will be filed next week.

If this changes the issue's shape, confirm the move, then:

- **Already handled →** close an existing issue:
  `gh issue close <N> --reason "not planned" --comment "<why, + where the work now lives>"`.
  For an idea, say where it is handled and go to §7.
- **Too broad → split.** Follow the tracker guide for parent links and blockers. A sibling that you
  grilled to the end is saved like any other grilled issue. The rest start at `status:unrefined`.
- **Too narrow →** fold the missing case in, or note the related issue it pairs with.

## 3. Grill the operator

Use the plugin's `grilling` skill when available, and the shared glossary for design decisions.
Ask only what the code can't answer. By the end you know what changes, what is out of scope, any
constraints, and how a reviewer verifies it in 10 seconds.

What happens if the operator does it again, including after an undo or release?
What could the change delete or overwrite, even outside the intended area?
What does it open or create, and what ends or removes each of those? The answer should rarely be
the operator.
How does the program already show or do something like this? Follow it unless the operator chooses
the difference.
Ask the operator only about real choices. Turn each answer that affects the change into an
acceptance criterion. Skip irrelevant questions and leave them out of the issue.

**Push back with judgment.** Challenge a request when you see a simpler version, and name what
would be lost with it. Challenge it too when you doubt that the operator would use it. Judge what
they would value, also when they didn't say it. Press on while the answer leaves your doubt
standing, and accept once they have weighed it. There is no fixed number of times, and a request
that is already right needs no challenge.

**Think long-term.** Prefer the design that stays right over time. When a proposal is short-sighted,
including your own, push back or find a better one, such as fixing why something goes stale instead
of updating it once. Avoiding a review or a gate change is never a reason to choose an option. A
better design is not a bigger scope, so still leave out what the operator wouldn't use.

**Offer small extras** when they fit the change, each with the moment the operator would use it.
Only a yes makes one an acceptance criterion. Silence or a vague answer is a no.

**Confirm an example.** Describe one concrete case: what the operator does, and what they then see.
For work nobody sees directly, describe how they can tell that it worked. Correct it until they
confirm it.

Keep track of the operator's own words about why they want this, and of each simpler version or
extra they decline and why. When they show a clear new like or dislike, ask whether to add it to
[their taste](../../../docs/taste.md), and save it with the PR for that work.

Don't move on until you'd be confident writing an unambiguous PR yourself.

## 4. Write the issue

- **Summary:** one paragraph with the problem first, then the chosen solution as a separate step.
- **Intent:** the operator's goal, close to their own words, and the example they confirmed.
- **Acceptance criteria:** a tight checklist, each item verifiable.
- **Rejected options:** simpler versions and extras they declined, and why. Write "None" if there
  were none.
- **Out of scope:** what this issue does not cover.
- **Likely files:** under the exact heading `## Likely files`, list the paths the change will
  probably touch, in backticks. End a folder with `/`. It is a best guess that decides what may
  start in parallel, not a boundary. Use a native blocker only when one issue needs the result of
  another, not because they share files.

Outside **Rejected options** there is one path only, without alternatives or open decisions.

## 5. Choose labels and get approval

Require exactly one `priority:*`, at least one `area:*`, and exactly one `type:*` label.

- `priority:` — `low` (nice-to-have), `medium` (normal queue), `high` (next cycle), `critical`
  (crash or data loss). Propose one with a one-line rationale, even if the issue already has one.
- `area:` and `type:` — pick these yourself from the code the issue touches. Run `gh label list`
  if unsure which exist.

Show the operator the title, body, labels (also those you would remove) and dependencies, and
ask them to approve the text and the priority. If they only want a draft, stop here.

## 6. Save it as refined

Saving ends at `status:refined`. Authorizing the work stays with a human, so never add
`status:ready` or a reaction.

Run the commands in Bash and stop on any failure. Pass the body through a quoted heredoc, because
inline `--body "…"` needs fragile escaping. Both paths end with this check:

```bash
check_issue() { # NUMBER STATUS
  result=$(gh issue view "$1" --json state,labels --jq '
    def names($prefix): [.labels[].name | select(startswith($prefix))];
    select(.state == "OPEN" and
      (names("priority:") | length == 1) and
      (names("area:") | length >= 1) and
      (names("type:") | length == 1))
    | "status=" + (names("status:") | join(","))')
  test "$result" = "status=$2" # empty when the issue is closed or lacks other labels
}
```

**A new issue** is created with all its labels in one call. The CI refiner runs on
`status:unrefined`, so a grilled issue must never have that label. Add `--parent` or
`--blocked-by` when needed. If a later step fails, repair this issue instead of creating another.

```bash
(
  set -euo pipefail
  # paste check_issue here
  url=$(gh issue create --title '<title>' --label status:refined \
    --label 'priority:<x>' --label 'area:<z>' --label 'type:<t>' --body-file - <<'EOF'
<final body>
EOF
  )
  echo "$url"
  check_issue "${url##*/}" status:refined
)
```

**An existing issue:** fetch it again first. Stop if its state, body or labels changed during the
session. `<status>` below is the status it has now, such as `status:unrefined`. Without a status,
leave out `--remove-label` and check for an empty one. If it is already `status:refined`, leave out
the last `gh issue edit`. Apply only the label differences. **Never put the same label in both `--remove-label` and
`--add-label` in one call — they cancel and the label ends up unset.**

```bash
(
  set -euo pipefail
  # paste check_issue here
  gh issue edit <N> --add-label 'priority:<x>' --add-label 'area:<z>' --add-label 'type:<t>'
  gh issue edit <N> --body-file - <<'EOF'
<final body>
EOF
  check_issue <N> '<status>'
  gh issue edit <N> --remove-label '<status>' --add-label status:refined
  check_issue <N> status:refined
)
```

**With [wrong labels](#fix-wrong-labels)**, replace the last three commands of that block. Remove
every status and other label you agreed on, and only then add the new status in a call of its own.
Removing just the others next to an old `status:refined` could bring back an approval given long ago:

```bash
  gh issue edit <N> --remove-label '<wrong label>' --remove-label '<another>'
  check_issue <N> ''
  gh issue edit <N> --add-label status:refined
  check_issue <N> status:refined
```

Then re-read the issue, check the saved body and dependency links, and give the operator its link.

## 7. Offer the waiting suggestions

[#274](https://github.com/TimmyMC/PlanBan/issues/274) collects ideas that agents had while working.
Read it with `node scripts/read-issue.mjs 274`, which leaves out comments from people without write
access. When enough ideas are waiting to be worth the operator's time, offer once to go through
them. Otherwise go to §8 without mentioning it.

Take the ideas one at a time, and say when the operator would use each:

- **Yes →** grill it from §2 and save it as a refined issue. Then delete its comment, so it isn't
  offered again.
- **No →** delete its comment.
- **Undecided →** leave it.

`read-issue.mjs` prints no comment IDs. Find the ID by author and opening words, and delete only
when exactly one comment matches:

```bash
(
  set -euo pipefail
  ids=$(AUTHOR='<login>' OPENING='<first words, exactly as printed>' gh api --paginate \
    'repos/{owner}/{repo}/issues/274/comments' \
    --jq '.[] | select(.user.login == env.AUTHOR and (.body | startswith(env.OPENING))) | .id')
  [[ $ids =~ ^[0-9]+$ ]] || { echo "expected one comment, found: ${ids:-none}"; exit 1; }
  gh api -X DELETE "repos/{owner}/{repo}/issues/comments/$ids"
)
```

## 8. Report completion

In a pane that Clabby opened, `CLABBY` holds the path of its program. Run this in Bash as your very
last step, and an open board closes the pane once your turn ends:

```bash
[ -z "$CLABBY" ] || "$CLABBY" done
```

The operator no longer sees the pane after that, so report only when all of this is true:

- The issue is saved, already handled or dropped, and §7 is dealt with.
- No question of yours is open, and the operator isn't still deciding, such as on a draft.
- Nothing is undelivered. If the session went on to build something, first finish
  [the execution procedure](../../../docs/agent-pipeline.md#execution): the PR is merged or given up,
  trunk is verified, the run is checked and your own worktrees are removed.

If the operator writes after that, the report no longer counts. A hook withdraws it and says so. If
you don't see that it was withdrawn, run `"$CLABBY" done --undo` before anything else. Report again
once the new request is done too.
