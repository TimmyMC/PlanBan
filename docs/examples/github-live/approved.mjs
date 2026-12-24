// The one rule for approving a refined issue with a reaction instead of status:ready.
// Thumbs up approves it. A rocket also has an open board start it. A reaction counts only from a repository admin, and only if it is newer than the last edit and the
// last time the issue was refined. Missing data means not approved.
export const APPROVAL_FIELDS = `lastEditedAt
  rockets: reactions(last: 100, content: ROCKET) { nodes { createdAt user { login } } }
  thumbs: reactions(last: 100, content: THUMBS_UP) { nodes { createdAt user { login } } }
  labeled: timelineItems(last: 100, itemTypes: LABELED_EVENT) {
    nodes { ... on LabeledEvent { createdAt label { name } } }
  }
  renamed: timelineItems(last: 1, itemTypes: RENAMED_TITLE_EVENT) {
    nodes { ... on RenamedTitleEvent { createdAt } }
  }`;

const reactions = (issue) => [...(issue.rockets?.nodes ?? []), ...(issue.thumbs?.nodes ?? [])];

export const hasReaction = (issue) => reactions(issue).length > 0;

export function approved(issue, admins) {
  const statuses = issue.labels.nodes.map((l) => l.name).filter((n) => n.startsWith("status:"));
  return statuses.join() === "status:refined" && current(issue, admins, reactions(issue));
}

/** Whether an admin wants an approved issue started without another word. */
export const autoStart = (issue, admins) => current(issue, admins, issue.rockets?.nodes ?? []);

function current(issue, admins, given) {
  const refined = (issue.labeled?.nodes ?? []).filter((e) => e.label?.name === "status:refined");
  if (!refined.length) return false;
  const changes = [...refined, ...(issue.renamed?.nodes ?? [])].map((e) => e.createdAt);
  const since = Math.max(...[...changes, issue.lastEditedAt ?? 0].map((t) => new Date(t).getTime()));
  const trusted = new Set(admins.map((login) => login.toLowerCase()));
  return given.some(
    (r) => trusted.has(r.user?.login.toLowerCase()) && new Date(r.createdAt).getTime() > since,
  );
}
