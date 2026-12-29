//! Offline black-box checks for the issue text an implementer gets.
use assert_cmd::Command;
use assert_fs::prelude::*;
use predicates::prelude::*;
use serde_json::{json, Value};

fn read(author: Value, commenters: &[Value]) -> assert_cmd::assert::Assert {
    read_approved(author, commenters, json!({}))
}

fn read_approved(
    author: Value,
    commenters: &[Value],
    approval: Value,
) -> assert_cmd::assert::Assert {
    let comments = commenters.iter().enumerate().map(
        |(n, user)| json!({"user": user, "created_at": "2026-01-01T00:00:00Z", "body": format!("comment {n}")}),
    );
    let data = json!({
        "issue": {"user": author, "title": "Fix it", "body": "The body"},
        "comments": comments.collect::<Vec<_>>(),
        "collaborators": [{"login": "Dev"}, {"login": "boss"}],
        "admins": [{"login": "boss"}],
        "approval": approval,
    });
    let tmp = assert_fs::TempDir::new().unwrap();
    let fixture = tmp.child("github.json");
    fixture.write_str(&data.to_string()).unwrap();
    Command::new("node")
        .args(["../../scripts/read-issue.mjs", "7", "--fixture"])
        .arg(fixture.path())
        .assert()
}

fn user(login: &str) -> Value {
    json!({"login": login})
}

#[test]
fn only_comments_from_writers_and_the_refiner_are_printed() {
    let deleted = Value::Null;
    let people = [
        user("dev"),
        user("stranger"),
        user("github-actions[bot]"),
        user("github-actions"),
        user("other[bot]"),
        deleted,
    ];
    let output = read(user("boss"), &people).success();
    let text = String::from_utf8(output.get_output().stdout.clone()).unwrap();
    assert!(text.starts_with("# #7 Fix it\n\nThe body\n"), "{text}");
    for (n, shown) in [true, false, true, false, false, false].iter().enumerate() {
        assert_eq!(
            text.contains(&format!("comment {n}")),
            *shown,
            "{n}: {text}"
        );
    }
    assert!(text.contains("(4 left out"), "{text}");
}

#[test]
fn an_issue_from_someone_without_write_access_is_refused() {
    for login in ["stranger", "github-actions", "other[bot]"] {
        read(user(login), &[])
            .failure()
            .stdout("")
            .stderr(predicate::str::contains(format!(
                "author {login} lacks write access"
            )));
    }
}

#[test]
fn a_workflows_issue_is_printed_only_while_an_admins_approval_counts() {
    let reacted = |login: &str, edited: Value| {
        json!({
            "labeled": {"nodes": [
                {"createdAt": "2026-01-01T00:00:00Z", "label": {"name": "status:refined"}}]},
            "rockets": {"nodes": [{"createdAt": "2026-01-02T00:00:00Z", "user": {"login": login}}]},
            "lastEditedAt": edited,
        })
    };
    let workflow = || user("github-actions[bot]");
    read_approved(workflow(), &[], reacted("Boss", Value::Null))
        .success()
        .stdout(predicate::str::contains("The body"));
    for refused in [
        json!({}),
        reacted("dev", Value::Null),
        reacted("boss", json!("2026-01-03T00:00:00Z")),
    ] {
        // The reviewer and the UX trial recognize a refusal by these words.
        read_approved(workflow(), &[], refused)
            .failure()
            .stdout("")
            .stderr(predicate::str::contains("lacks write access"));
    }
}
