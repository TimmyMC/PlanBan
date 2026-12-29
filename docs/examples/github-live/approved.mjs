// The one rule for approving a refined issue with a reaction instead of status:ready.
// Thumbs up approves it. A rocket also has an open board start it. A reaction counts only from
// a repository admin, and only if it is newer than the last time the issue was refined and the
// last edit by anyone else. Missing data means not approved.
export const APPROVAL_FIELDS = `lastEditedAt
  edits: userContentEdits(first: 100) { nodes { createdAt: editedAt actor: editor { login } } }
  rockets: reactions(last: 100, content: ROCKET) { nodes { createdAt user { login } } }
  thumbs: reactions(last: 100, content: THUMBS_UP) { nodes { createdAt user { login } } }
  labeled: timelineItems(last: 100, itemTypes: LABELED_EVENT) {
    nodes { ... on LabeledEvent { createdAt label { name } } }
  }
  renamed: timelineItems(last: 100, itemTypes: RENAMED_TITLE_EVENT) {
    nodes { ... on RenamedTitleEvent { createdAt actor { login } } }
  }`;

const reactions = (issue) => [...(issue.rockets?.nodes ?? []), ...(issue.thumbs?.nodes ?? [])];

export const hasReaction = (issue) => reactions(issue).length > 0;

const sameLogin = (a, b) => Boolean(a && b) && a.toLowerCase() === b.toLowerCase();
const isAdmin = (who, admins) => admins.some((login) => sameLogin(login, who?.login));

/** Whether an admin reacted, also if that no longer counts. */
export const adminReacted = (issue, admins) => reactions(issue).some((r) => isAdmin(r.user, admins));

export function approved(issue, admins) {
  const statuses = issue.labels.nodes.map((l) => l.name).filter((n) => n.startsWith("status:"));
  return statuses.join() === "status:refined" && stillApproved(issue, admins);
}

/** Whether an admin's reaction still counts, also once work on the issue has started. */
export const stillApproved = (issue, admins) => current(issue, admins, reactions(issue));

/** Whether an admin wants an approved issue started without another word. */
export const autoStart = (issue, admins) => current(issue, admins, issue.rockets?.nodes ?? []);

function current(issue, admins, given) {
  const refined = (issue.labeled?.nodes ?? []).filter((e) => e.label?.name === "status:refined");
  if (!refined.length) return false;
  const time = (at) => new Date(at ?? NaN).getTime(); // NaN if missing, which no reaction is newer than
  const edited = time(issue.lastEditedAt ?? 0);
  const edits = issue.edits?.nodes ?? [];
  // An edit that the history doesn't show could be anyone's.
  const unknown = edits.some((e) => time(e.createdAt) >= edited) ? 0 : edited;
  // GitHub returns at most 100, so a full list may leave out someone else's change.
  const byOthers = (changes, approver) =>
    changes.filter((c) => changes.length >= 100 || !sameLogin(c.actor?.login, approver.login));
  const since = (approver) => {
    const changes = [...refined, ...byOthers(issue.renamed?.nodes ?? [], approver), ...byOthers(edits, approver)];
    return Math.max(unknown, ...changes.map((e) => time(e.createdAt)));
  };
  return given.some((r) => isAdmin(r.user, admins) && time(r.createdAt) > since(r.user));
}
