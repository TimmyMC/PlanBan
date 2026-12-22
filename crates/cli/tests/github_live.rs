//! Offline black-box checks for the read-only GitHub example.
use assert_cmd::Command;
use assert_fs::prelude::*;
use predicates::prelude::*;
use serde_json::json;

fn project() -> assert_fs::TempDir {
    let tmp = assert_fs::TempDir::new().unwrap();
    let example = std::path::Path::new("../../docs/examples/github-live");
    tmp.copy_from(example, &["fetch.mjs"]).unwrap();
    let config = std::fs::read_to_string(example.join("clabby.toml")).unwrap();
    let offline = config.replace("node fetch.mjs", "node fetch.mjs --pages pages.json");
    assert_ne!(config, offline);
    tmp.child("clabby.toml").write_str(&offline).unwrap();
    tmp
}

fn cli(tmp: &assert_fs::TempDir) -> Command {
    let mut cmd = Command::cargo_bin("clabby").unwrap();
    cmd.current_dir(tmp.path());
    cmd
}

fn issue(number: u32, labels: &[&str]) -> serde_json::Value {
    json!({
        "number":number, "title":"Example", "url":format!("https://github.com/TimmyMC/PlanBan/issues/{number}"),
        "labels":{"nodes":labels.iter().map(|name| json!({"name":name})).collect::<Vec<_>>(),
            "pageInfo":{"hasNextPage":false}},
        "blockedBy":{"nodes":[], "pageInfo":{"hasNextPage":false}}
    })
}

fn page(nodes: Vec<serde_json::Value>, more: bool) -> serde_json::Value {
    json!({"data":{"repository":{"issues":{"nodes":nodes,"pageInfo":{"hasNextPage":more}}}}})
}

#[test]
fn github_fetch_reports_only_open_blockers_without_changing_status() {
    let tmp = project();
    let mut row = issue(118, &["status:needs-decision", "area:desktop"]);
    row["blockedBy"]["nodes"] = json!([
        {"state":"OPEN","url":"https://github.com/TimmyMC/PlanBan/issues/83"},
        {"state":"CLOSED","url":"https://github.com/TimmyMC/PlanBan/issues/81"}
    ]);
    tmp.child("pages.json")
        .write_str(&json!([page(vec![row], false)]).to_string())
        .unwrap();
    let output = Command::new("node")
        .current_dir(tmp.path())
        .args(["fetch.mjs", "--pages", "pages.json"])
        .assert()
        .success();
    let actual: serde_json::Value = serde_json::from_slice(&output.get_output().stdout).unwrap();
    assert_eq!(
        actual,
        json!([{
            "key":"GH-118","title":"Example","status":"needs-decision",
            "url":"https://github.com/TimmyMC/PlanBan/issues/118",
            "labels":["status:needs-decision","area:desktop","clabby:blocked-by:https://github.com/TimmyMC/PlanBan/issues/83"]
        }])
    );
}

#[test]
fn failed_or_incomplete_fetch_never_changes_the_cached_board() {
    let tmp = project();
    let fixture = tmp.child("pages.json");
    let valid = page(vec![issue(7, &["status:refined"])], false);
    fixture.write_str(&json!([valid]).to_string()).unwrap();
    cli(&tmp).arg("sync").assert().success();
    let mut partial = issue(8, &["status:ready"]);
    partial["blockedBy"]["pageInfo"]["hasNextPage"] = json!(true);
    for bad in [
        json!([page(
            vec![issue(7, &["status:ready", "status:blocked"])],
            false
        )]),
        json!([page(vec![partial], false)]),
        json!([page(vec![issue(8, &[])], true)]),
        json!([page(vec![issue(8, &[])],true), {"errors":[{"message":"unavailable"}]}]),
        json!([]),
    ] {
        fixture.write_str(&bad.to_string()).unwrap();
        cli(&tmp).arg("sync").assert().failure();
        cli(&tmp)
            .arg("status")
            .assert()
            .success()
            .stdout(predicate::str::contains("refined"))
            .stdout(predicate::str::contains("GH-8").not());
    }
    fixture
        .write_str(&json!([page(vec![], false)]).to_string())
        .unwrap();
    cli(&tmp)
        .arg("sync")
        .assert()
        .success()
        .stdout(predicate::str::contains("Synced 0 issue(s)"));
    cli(&tmp)
        .arg("status")
        .assert()
        .success()
        .stdout(predicate::str::contains("GH-7"));
}

#[test]
fn github_pages_preserve_work_and_exclude_tracking_only_issues() {
    let tmp = project();
    let pages = json!([
        page(
            vec![
                issue(1, &["roadmap"]),
                issue(2, &["roadmap", "status:refined"])
            ],
            true
        ),
        page(vec![issue(3, &["area:tests"])], false)
    ]);
    tmp.child("pages.json")
        .write_str(&pages.to_string())
        .unwrap();
    cli(&tmp)
        .arg("sync")
        .assert()
        .success()
        .stdout(predicate::str::contains("Synced 2 issue(s)"));
    cli(&tmp)
        .arg("status")
        .assert()
        .success()
        .stdout(predicate::str::contains("GH-1").not())
        .stdout(predicate::str::contains("GH-2"))
        .stdout(predicate::str::contains("refined"))
        .stdout(predicate::str::contains("GH-3"))
        .stdout(predicate::str::contains("unclassified"));
    cli(&tmp)
        .args(["issue", "set-status", "GH-2", "ready"])
        .assert()
        .failure();
}
