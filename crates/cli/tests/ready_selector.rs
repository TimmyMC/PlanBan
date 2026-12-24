//! Offline black-box checks for the trusted ready-issue selector.
use assert_cmd::Command;
use assert_fs::prelude::*;
use predicates::prelude::*;
use serde_json::{json, Value};

const SCRIPT: &str = "../../scripts/pick-ready-issue.mjs";

fn issue(number: u32, labels: &[&str]) -> Value {
    json!({
        "number": number, "state": "OPEN", "body": "", "author": {"login": "Dev"},
        "createdAt": format!("2026-01-{number:02}T00:00:00Z"),
        "labels": {"nodes": labels.iter().map(|n| json!({"name": n})).collect::<Vec<_>>(),
            "pageInfo": {"hasNextPage": false}},
        "blockedBy": {"nodes": [], "pageInfo": {"hasNextPage": false}}
    })
}

fn ready(number: u32) -> Value {
    issue(number, &["status:ready"])
}

fn with_body(mut issue: Value, body: &str) -> Value {
    issue["body"] = json!(body);
    issue
}

fn closed(number: u32) -> Value {
    let mut issue = issue(number, &[]);
    issue["state"] = json!("CLOSED");
    issue
}

fn select(issues: &[Value], args: &[&str]) -> assert_cmd::assert::Assert {
    let tmp = assert_fs::TempDir::new().unwrap();
    let fixture = tmp.child("github.json");
    let data =
        json!({"repo": "Org/Repo", "collaborators": ["dev"], "admins": ["boss"], "issues": issues});
    fixture.write_str(&data.to_string()).unwrap();
    Command::new("node")
        .arg(SCRIPT)
        .args(args)
        .arg("--fixture")
        .arg(fixture.path())
        .assert()
}

#[test]
fn picks_by_priority_then_age_among_eligible_issues() {
    let mut untrusted = ready(1);
    untrusted["author"] = json!({"login": "stranger"});
    let urgent = issue(9, &["status:ready", "priority:high"]);
    let claimed = issue(2, &["status:ready", "status:in-progress"]);
    let rest = [untrusted, claimed, ready(5), ready(4)];
    select(&rest, &[]).success().stdout("4\n");
    let mut all = rest.to_vec();
    all.push(urgent);
    select(&all, &[]).success().stdout("9\n");
    select(&[], &[]).success().stdout("");
}

/// Refined on January 2nd, then given a rocket by `login` at `at`.
fn rocketed(number: u32, login: &str, at: &str) -> Value {
    let mut issue = issue(number, &["status:refined"]);
    issue["labeled"] = json!({"nodes": [
        {"createdAt": "2026-01-02T00:00:00Z", "label": {"name": "status:refined"}}]});
    issue["rockets"] = json!({"nodes": [{"createdAt": at, "user": {"login": login}}]});
    issue
}

#[test]
fn only_a_current_admin_rocket_approves_a_refined_issue() {
    let good = rocketed(1, "Boss", "2026-01-03T00:00:00Z");
    select(std::slice::from_ref(&good), &[])
        .success()
        .stdout("1\n");
    select(std::slice::from_ref(&good), &["1"])
        .success()
        .stdout("1\n");

    let later = "2026-01-04T00:00:00Z";
    let mut edited = good.clone();
    edited["lastEditedAt"] = json!(later);
    let mut renamed = good.clone();
    renamed["renamed"] = json!({"nodes": [{"createdAt": later}]});
    let mut refined_again = good.clone();
    refined_again["labeled"]["nodes"]
        .as_array_mut()
        .unwrap()
        .push(json!({"createdAt": later, "label": {"name": "status:refined"}}));
    let mut unknown_history = good.clone();
    unknown_history["labeled"]["nodes"] = json!([]);
    let mut unrefined = good.clone();
    unrefined["labels"]["nodes"] = json!([{"name": "status:unrefined"}]);
    let mut deleted_user = good.clone();
    deleted_user["rockets"]["nodes"][0]["user"] = json!(null);
    for bad in [
        edited,
        renamed,
        refined_again,
        unknown_history,
        unrefined,
        deleted_user,
        rocketed(1, "dev", "2026-01-03T00:00:00Z"),
        rocketed(1, "boss", "2026-01-01T00:00:00Z"),
        rocketed(1, "boss", "2026-01-02T00:00:00Z"),
    ] {
        select(std::slice::from_ref(&bad), &[]).success().stdout("");
        select(&[bad], &["1"])
            .code(1)
            .stdout("")
            .stderr(predicate::str::contains("not status:ready"));
    }

    let mut blocked = good;
    blocked["blockedBy"]["nodes"] = json!([{"state": "OPEN", "number": 7}]);
    select(&[blocked], &["1"])
        .code(1)
        .stderr(predicate::str::contains("blocked by"));
}

#[test]
fn thumbs_up_approves_and_only_a_rocket_starts_by_itself() {
    let at = "2026-01-03T00:00:00Z";
    let mut thumbs = rocketed(1, "boss", at);
    thumbs["thumbs"] = thumbs["rockets"].take();
    let one = std::slice::from_ref(&thumbs);
    select(one, &[]).success().stdout("1\n");
    select(one, &["--auto"]).success().stdout("");

    let rocket = rocketed(2, "boss", at);
    let mut urgent = rocketed(3, "boss", at);
    urgent["labels"]["nodes"] = json!([{"name": "status:refined"}, {"name": "priority:high"}]);
    let labelled = ready(4);
    let all = [thumbs, rocket, urgent.clone(), labelled];
    select(&all, &["--auto"]).success().stdout("GH-3\n");
    select(&all[..2], &["--auto"]).success().stdout("GH-2\n");
    for bad in [
        rocketed(5, "dev", at),
        rocketed(5, "boss", "2026-01-01T00:00:00Z"),
        ready(5),
    ] {
        select(&[bad], &["--auto"]).success().stdout("");
    }
    urgent["blockedBy"]["nodes"] = json!([{"state": "OPEN", "number": 7}]);
    select(&[urgent], &["--auto"]).success().stdout("");
}

#[test]
fn native_blockers_skip_the_issue_until_they_close() {
    let mut blocked = ready(1);
    blocked["blockedBy"]["nodes"] =
        json!([{"state": "OPEN", "number": 7, "url": "https://github.com/Org/Repo/issues/7"}]);
    select(&[blocked.clone(), ready(2)], &[])
        .success()
        .stdout("2\n");
    select(&[blocked.clone()], &["1"])
        .code(1)
        .stdout("")
        .stderr(predicate::str::contains(
            "blocked by https://github.com/Org/Repo/issues/7",
        ));
    blocked["blockedBy"]["nodes"][0]["state"] = json!("CLOSED");
    select(&[blocked], &["1"]).success().stdout("1\n");
}

#[test]
fn text_blockers_are_resolved_in_every_documented_form() {
    for body in [
        "Blocked by: #7",
        "Part of #8\n**Blocked by:** #6, #7",
        "## Blocked by\n\n- #7\n\n## Notes",
        "Blocked by https://github.com/org/repo/issues/7",
        "Blocked by: Other/Repo#6",
        "Blocked by: #99",
    ] {
        let issues = [
            with_body(ready(1), body),
            closed(6),
            issue(7, &[]),
            issue(8, &[]),
        ];
        select(&issues, &["1"])
            .code(1)
            .stderr(predicate::str::contains("REJECTED #1: blocked by"));
    }
    for body in [
        "Blocked by: #6",
        "Blocked by: None",
        "Part of #7",
        "## Blocked by\n\nNone\n\n## Notes\n\nSee #7",
    ] {
        let issues = [with_body(ready(1), body), closed(6), issue(7, &[])];
        select(&issues, &["1"]).success().stdout("1\n");
    }
}

#[test]
fn incomplete_or_unreadable_data_never_selects_an_issue() {
    for field in ["labels", "blockedBy"] {
        let mut partial = ready(1);
        partial[field]["pageInfo"]["hasNextPage"] = json!(true);
        select(&[partial], &["1"])
            .code(1)
            .stderr(predicate::str::contains("incomplete"));
    }
    select(&[], &["1"]).code(1).stdout("");
    select(&[ready(1)], &["1; echo hi"]).code(1).stdout("");
    let refined = issue(1, &["status:refined"]);
    select(&[refined], &["1"])
        .code(1)
        .stderr(predicate::str::contains("not status:ready"));
}
