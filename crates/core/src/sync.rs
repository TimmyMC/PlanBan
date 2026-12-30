//! Tracker synchronization — the §4 logic (the tracker is the source of truth).
//!
//! Pull: render the `fetch` command, run it, read issues out of its JSON via the
//! configured map, and reconcile each against local state. Push: render the
//! `push` command and record what we pushed so the next pull can tell "we changed
//! it" from "someone else changed it" and flag genuine divergence.

use std::collections::BTreeMap;
use std::time::Duration;

use chrono::Utc;
use serde_json::json;

use crate::config::{Config, TrackerMap};
use crate::db::Db;
use crate::events::{Event, EventBus};
use crate::model::Issue;
use crate::{jsonpath, runner, template, Error, Result};

/// Generous, but a fetch that hangs must not hold up every later one.
const FETCH_LIMIT: Duration = Duration::from_secs(300);

#[derive(Debug, Default, Clone)]
pub struct SyncOutcome {
    pub fetched: usize,
    /// Records rejected before reconciliation.
    pub skipped: usize,
    pub diverged: usize,
    pub diverged_keys: Vec<String>,
    /// Open issues that the tracker left out of the synced ones, in its order. Their status
    /// is empty.
    pub others: Vec<Issue>,
}

/// Pull all issues from the tracker and reconcile them into the local store.
pub async fn sync(db: &Db, config: &Config, bus: &EventBus) -> Result<SyncOutcome> {
    let fetch_cmd = template::render(&config.tracker.fetch, &json!({ "jql": config.tracker.jql }))?;
    let out = runner::run_capture_within(&fetch_cmd, Some(&config.repo_dir()), FETCH_LIMIT).await?;
    if !out.success() {
        return Err(Error::command(format!(
            "tracker fetch failed (exit {}): {}",
            out.status,
            out.detail()
        )));
    }

    let value: serde_json::Value = serde_json::from_str(out.stdout.trim())
        .map_err(|e| Error::other(format!("tracker fetch did not return valid JSON: {e}")))?;

    let map = &config.tracker.map;
    let array = |name: &str, path: &str| {
        jsonpath::get_array(&value, path).ok_or_else(|| {
            Error::other(format!(
                "tracker.map.{name} path '{path}' did not resolve to an array"
            ))
        })
    };
    let items = array("items", &map.items)?;
    let others = match &map.others {
        Some(path) => array("others", path)?.as_slice(),
        None => &[],
    };

    let mut outcome = SyncOutcome::default();
    let mut errors = Vec::new();
    for (index, record) in items.iter().chain(others).enumerate() {
        let item = index + 1;
        let other = index >= items.len();
        let status = if other { None } else { Some(&map.status) };
        let parsed = match parse_item(record, map, status) {
            Ok(parsed) => parsed,
            Err(reason) => {
                let issue = jsonpath::get_str(record, &map.key).filter(|key| !key.is_empty());
                let worktree = match &issue {
                    Some(key) => db.worktree_path(key).await,
                    None => None,
                };
                tracing::warn!(item, issue, worktree, "skipping tracker item: {reason}");
                errors.push(format!("item {item}: {reason}"));
                continue;
            }
        };
        tracing::debug!(recovered = true, issue = parsed.key);
        tracing::debug!(recovered = true, item); // it may have had no key before
        if other {
            outcome.others.push(parsed);
            continue;
        }
        let existing = db.get_issue(&parsed.key).await?;
        let issue = reconcile(existing, parsed);

        if issue.diverged {
            outcome.diverged += 1;
            outcome.diverged_keys.push(issue.key.clone());
        }
        db.upsert_issue(&issue).await?;
        bus.publish(Event::IssueSynced {
            key: issue.key,
            status: issue.tracker_status,
            diverged: issue.diverged,
        });
        outcome.fetched += 1;
    }

    outcome.skipped = errors.len();
    let detail = (!errors.is_empty()).then(|| errors.join("\n"));
    db.insert_sync_log(
        outcome.fetched as i64,
        outcome.diverged as i64,
        detail.as_deref(),
    )
    .await?;
    bus.publish(Event::SyncCompleted {
        fetched: outcome.fetched,
        diverged: outcome.diverged,
    });
    Ok(outcome)
}

/// Without a path for it, the status is empty.
fn parse_item(
    item: &serde_json::Value,
    map: &TrackerMap,
    status: Option<&String>,
) -> std::result::Result<Issue, String> {
    let scalar = |path: &str| {
        jsonpath::get_str(item, path).ok_or_else(|| format!("expected scalar at {path}"))
    };
    let optional = |path: &str| {
        jsonpath::get(item, path)
            .filter(|value| !value.is_null())
            .map(|_| scalar(path))
            .transpose()
    };
    let key = scalar(&map.key)?;
    if key.is_empty() {
        return Err(format!("empty {}", map.key));
    }
    let status = status.map(|path| scalar(path)).transpose()?;
    let mut issue = Issue::new(key, scalar(&map.summary)?, status.unwrap_or_default());
    if let Some(path) = &map.assignee {
        issue.assignee = optional(path)?;
    }
    if let Some(path) = &map.url {
        issue.url = optional(path)?;
    }
    if let Some(path) = &map.labels {
        if jsonpath::get(item, path).is_some_and(|v| !v.is_null() && !v.is_array()) {
            return Err(format!("expected array at {path}"));
        }
        issue.labels = jsonpath::get_str_array(item, path);
        issue.label_colors = label_colors(item, path);
    }
    Ok(issue)
}

/// Colors of the labels given as objects with a `name` and a `color`. Anything but
/// six hex digits, with or without `#`, counts as no color.
fn label_colors(item: &serde_json::Value, path: &str) -> BTreeMap<String, String> {
    let labels = jsonpath::get_array(item, path).into_iter().flatten();
    labels
        .filter_map(|label| {
            let color = jsonpath::get_str(label, "color")?;
            let hex = color.trim_start_matches('#');
            let valid = hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit());
            valid.then_some((jsonpath::get_str(label, "name")?, hex.to_owned()))
        })
        .collect()
}

/// Push a status change to the tracker, then record it locally so future pulls
/// recognize the change as ours (and don't flag it as divergence).
pub async fn push_status(db: &Db, config: &Config, key: &str, target: &str) -> Result<()> {
    let push_tmpl = config
        .tracker
        .push
        .as_deref()
        .ok_or_else(|| Error::config("tracker.push is not configured; cannot set status"))?;
    let cmd = template::render(push_tmpl, &json!({ "key": key, "status": target }))?;
    let out = runner::run_capture(&cmd, Some(&config.repo_dir())).await?;
    if !out.success() {
        return Err(Error::command(format!(
            "tracker push failed (exit {}): {}",
            out.status,
            out.detail()
        )));
    }
    db.mark_issue_pushed(key, target).await?;
    Ok(())
}

/// The reconciliation rule (§4). The tracker always wins on the *value*; the only
/// question is whether someone else changed a status that Clabby had set (diverged). That
/// stays marked until the status changes again. Other changes are normal tracker work.
fn reconcile(existing: Option<Issue>, mut incoming: Issue) -> Issue {
    incoming.last_synced = Some(Utc::now());
    if let Some(previous) = existing {
        incoming.last_pushed_status = previous.last_pushed_status;
        incoming.diverged = if incoming.tracker_status == previous.local_status {
            previous.diverged
        } else {
            incoming.last_pushed_status.as_ref() == Some(&previous.local_status)
        };
    }
    incoming
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(key: &str, status: &str) -> Issue {
        Issue::new(key, "s", status)
    }

    #[tokio::test]
    async fn label_colors_are_optional_and_survive_the_database() {
        let map: TrackerMap = serde_json::from_value(json!({
            "items": "$", "key": "key", "summary": "key", "status": "key", "labels": "labels"
        }))
        .unwrap();
        let item = json!({"key": "P-1", "labels": [
            "plain", {"name": "none"}, {"name": "bug", "color": "d73a4a"},
            {"name": "hash", "color": "#ABCDEF"}, {"name": "bad", "color": "red"},
            {"name": "long", "color": "d73a4a0"}, {"color": "ffffff"}
        ]});
        let issue = parse_item(&item, &map, Some(&map.status)).unwrap();
        assert_eq!(
            issue.labels,
            ["plain", "none", "bug", "hash", "bad", "long"]
        );
        let colors = [("bug", "d73a4a"), ("hash", "ABCDEF")];
        let colors = colors.map(|(n, c)| (n.to_owned(), c.to_owned())).into();
        assert_eq!(issue.label_colors, colors);

        let dir = tempfile::tempdir().unwrap();
        let db = Db::connect(dir.path().join("t.db")).await.unwrap();
        db.upsert_issue(&issue).await.unwrap();
        let mut stored = db.get_issue("P-1").await.unwrap().unwrap();
        assert_eq!(stored.label_colors, colors);
        // The tracker may drop a color later.
        stored.label_colors.clear();
        db.upsert_issue(&stored).await.unwrap();
        let again = db.get_issue("P-1").await.unwrap().unwrap();
        assert!(again.label_colors.is_empty());
    }

    #[test]
    fn new_issue_is_not_diverged() {
        let i = reconcile(None, seen("P-1", "To Do"));
        assert!(!i.diverged);
        assert_eq!(i.tracker_status, "To Do");
        assert_eq!(i.local_status, "To Do");
    }

    #[test]
    fn unchanged_status_is_not_diverged() {
        let existing = seen("P-1", "In Progress");
        let i = reconcile(Some(existing), seen("P-1", "In Progress"));
        assert!(!i.diverged);
    }

    #[test]
    fn our_own_push_reconciles_without_divergence() {
        let mut existing = seen("P-1", "In Progress");
        // We pushed "In Review"; locally we already reflect it.
        existing.local_status = "In Review".into();
        existing.last_pushed_status = Some("In Review".into());
        // Tracker now reports the value we pushed.
        let i = reconcile(Some(existing), seen("P-1", "In Review"));
        assert!(!i.diverged);
        assert_eq!(i.local_status, "In Review");
    }

    #[test]
    fn external_change_diverges_and_tracker_wins() {
        let mut existing = seen("P-1", "In Progress");
        existing.local_status = "In Progress".into();
        existing.last_pushed_status = Some("In Progress".into());
        // Someone else moved it to Done in the tracker.
        let i = reconcile(Some(existing), seen("P-1", "Done"));
        assert!(i.diverged);
        assert_eq!(i.local_status, "Done");
        assert_eq!(i.tracker_status, "Done");

        // It stays marked until the status changes again.
        let i = reconcile(Some(i), seen("P-1", "Done"));
        assert!(i.diverged);
        let i = reconcile(Some(i), seen("P-1", "Closed"));
        assert!(!i.diverged);
    }

    #[test]
    fn changing_it_back_to_what_we_pushed_ends_the_divergence() {
        let mut existing = seen("P-1", "In Progress");
        existing.last_pushed_status = Some("In Progress".into());
        let i = reconcile(Some(existing), seen("P-1", "Done"));
        let i = reconcile(Some(i), seen("P-1", "In Progress"));
        assert!(!i.diverged);
    }

    #[test]
    fn a_change_to_a_status_we_never_set_is_not_diverged() {
        let i = reconcile(Some(seen("P-1", "To Do")), seen("P-1", "Done"));
        assert!(!i.diverged);
        assert_eq!(i.local_status, "Done");
    }
}
