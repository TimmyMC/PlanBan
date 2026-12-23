// The one rule for approving a refined issue with a rocket reaction instead of status:ready.
// It counts only from a repository admin, and only if it is newer than the last edit and the
// last time the issue was refined. Missing data means not approved.
export const APPROVAL_FIELDS = `lastEditedAt
  reactions(last: 100, content: ROCKET) { nodes { createdAt user { login } } }
  labeled: timelineItems(last: 100, itemTypes: LABELED_EVENT) {
    nodes { ... on LabeledEvent { createdAt label { name } } }
  }
  renamed: timelineItems(last: 1, itemTypes: RENAMED_TITLE_EVENT) {
    nodes { ... on RenamedTitleEvent { createdAt } }
  }`;

export const hasRocket = (issue) => Boolean(issue.reactions?.nodes.length);

export function approved(issue, admins) {
  const statuses = issue.labels.nodes.map((l) => l.name).filter((n) => n.startsWith("status:"));
  if (statuses.join() !== "status:refined" || !hasRocket(issue)) return false;
  const refined = (issue.labeled?.nodes ?? []).filter((e) => e.label?.name === "status:refined");
  if (!refined.length) return false;
  const changes = [...refined, ...(issue.renamed?.nodes ?? [])].map((e) => e.createdAt);
  const since = Math.max(...[...changes, issue.lastEditedAt ?? 0].map((t) => new Date(t).getTime()));
  const trusted = new Set(admins.map((login) => login.toLowerCase()));
  return issue.reactions.nodes.some(
    (r) => trusted.has(r.user?.login.toLowerCase()) && new Date(r.createdAt).getTime() > since,
  );
}
