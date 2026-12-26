//! Offline black-box checks for the read-only GitHub example.
use assert_cmd::Command;
use assert_fs::prelude::*;
use predicates::prelude::*;
use serde_json::json;

fn project() -> assert_fs::TempDir {
    let tmp = assert_fs::TempDir::new().unwrap();
    let example = std::path::Path::new("../../docs/examples/github-live");
    tmp.copy_from(example, &["fetch.mjs", "approved.mjs"])
        .unwrap();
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
        {"state":"OPEN","url":"https://github.com/other/repo/issues/4"},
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
            "labels":["status:needs-decision","area:desktop","blocked by GH-83","blocked by other/repo#4"]
        }])
    );
}

#[test]
fn label_colors_are_passed_on() {
    let tmp = project();
    let mut row = issue(5, &["status:refined"]);
    row["labels"]["nodes"][0]["color"] = json!("0e8a16");
    tmp.child("pages.json")
        .write_str(&json!([page(vec![row], false)]).to_string())
        .unwrap();
    let label = r#""labels":[{"name":"status:refined","color":"0e8a16"}]"#;
    Command::new("node")
        .current_dir(tmp.path())
        .args(["fetch.mjs", "--pages", "pages.json"])
        .assert()
        .success()
        .stdout(predicate::str::contains(label));
    cli(&tmp).arg("sync").assert().success();
}

#[test]
fn an_admin_reaction_shows_a_refined_issue_as_ready() {
    let tmp = project();
    for reaction in ["thumbs", "rockets"] {
        let mut row = issue(5, &["status:refined"]);
        row["labeled"] = json!({"nodes":[
        {"createdAt":"2026-01-01T00:00:00Z","label":{"name":"status:refined"}}]});
        row[reaction] = json!({"nodes":[
        {"createdAt":"2026-01-02T00:00:00Z","user":{"login":"Boss"}}]});
        tmp.child("pages.json")
            .write_str(&json!([page(vec![row], false)]).to_string())
            .unwrap();
        for (admin, status) in [("boss", "ready"), ("other", "refined")] {
            Command::new("node")
                .current_dir(tmp.path())
                .args(["fetch.mjs", "--pages", "pages.json", admin])
                .assert()
                .success()
                .stdout(predicate::str::contains(format!(r#""status":"{status}""#)));
        }
    }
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

#[test]
fn the_work_profile_only_adds_managed_starts() {
    let example = std::path::Path::new("../../docs/examples/github-live");
    let read_only = clabby_core::Config::load(example.join("clabby.toml")).unwrap();
    let work = clabby_core::Config::load(example.join("work.toml")).unwrap();
    assert!(read_only.start.is_none() && read_only.tracker.push.is_none());
    assert_eq!(work.db_file(), read_only.db_file());
    let start = work.start.unwrap();
    assert!(start.launch.contains_key(&start.agent));
    for (agent, argv) in &start.launch {
        let resumes = argv[1].contains("An earlier agent may have been interrupted here");
        assert!(resumes, "{agent}");
    }
    assert_eq!(start.review.unwrap(), "node review.mjs {{ branch }}");
}

/// What `review.mjs` prints for the branch, given these pull requests.
fn review(pulls: serde_json::Value, behind: u32) -> String {
    review_fixture(&json!({"pulls": pulls, "behind": behind}))
}

fn review_fixture(data: &serde_json::Value) -> String {
    let tmp = assert_fs::TempDir::new().unwrap();
    let fixture = tmp.child("fixture.json");
    fixture.write_str(&data.to_string()).unwrap();
    let output = Command::new("node")
        .arg("../../docs/examples/github-live/review.mjs")
        .args(["clabby/GH-1", "--fixture"])
        .arg(fixture.path())
        .assert()
        .success();
    String::from_utf8(output.get_output().stdout.clone()).unwrap()
}

/// An approved, passing pull request with some fields replaced.
fn pull(number: u32, changes: serde_json::Value) -> serde_json::Value {
    let mut pull = json!({
        "number": number, "state": "OPEN", "isCrossRepository": false,
        "mergeable": "MERGEABLE", "reviewDecision": "APPROVED",
        "statusCheckRollup": [check("Lint & test", "SUCCESS", 1), check("Docs", "SKIPPED", 1),
            {"context": "external", "state": "SUCCESS", "startedAt": "2026-01-01T00:00:00Z"}],
    });
    for (name, value) in changes.as_object().unwrap() {
        pull[name] = value.clone();
    }
    pull
}

/// A check that started on this day; without a conclusion it is still running.
fn check(name: &str, conclusion: &str, day: u32) -> serde_json::Value {
    let status = if conclusion.is_empty() {
        "IN_PROGRESS"
    } else {
        "COMPLETED"
    };
    json!({"name": name, "workflowName": "CI", "status": status, "conclusion": conclusion,
        "startedAt": format!("2026-01-{day:02}T00:00:00Z")})
}

#[test]
fn review_reports_the_first_state_that_applies() {
    let failed = check("Lint & test", "FAILURE", 1);
    let cancelled = check("Docs", "CANCELLED", 1);
    let running = check("Coverage", "", 1);
    // Each case also has the problems of those below it, so the order is tested too.
    let mut fields = json!({});
    let steps = [
        (json!({}), 0, "approved", false),
        (json!({}), 3, "behind trunk", false),
        (
            json!({"reviewDecision": "REVIEW_REQUIRED"}),
            3,
            "waiting for review",
            false,
        ),
        (
            json!({"statusCheckRollup": [running]}),
            3,
            "checks running",
            false,
        ),
        (
            json!({"statusCheckRollup": [failed, running, cancelled]}),
            3,
            "failed: Lint & test, Docs",
            true,
        ),
        (
            json!({"mergeable": "CONFLICTING"}),
            3,
            "has conflicts",
            true,
        ),
        (
            json!({"reviewDecision": "CHANGES_REQUESTED"}),
            3,
            "changes requested",
            true,
        ),
        (
            json!({"state": "CLOSED"}),
            3,
            "closed without merging",
            true,
        ),
        (json!({"state": "MERGED"}), 3, "merged", false),
    ];
    for (change, behind, text, attention) in steps {
        for (name, value) in change.as_object().unwrap() {
            fields[name] = value.clone();
        }
        let printed = review(json!([pull(231, fields.clone())]), behind);
        let printed: serde_json::Value = serde_json::from_str(&printed).unwrap();
        let color = match text {
            "merged" => "a371f7",
            "closed without merging" => "f85149",
            _ => "3fb950",
        };
        let text = format!("#231 {text}");
        let expected = json!({"text": text, "attention": attention, "color": color});
        assert_eq!(printed, expected);
    }
}

#[test]
fn review_uses_the_newest_pull_request_of_this_repository() {
    assert_eq!(review(json!([]), 0), "");
    let old = pull(5, json!({"state": "CLOSED"}));
    let new = pull(9, json!({"reviewDecision": ""}));
    let fork = pull(12, json!({"isCrossRepository": true}));
    assert_eq!(review(json!([fork]), 0), "");
    let printed = review(json!([old, fork, new]), 0);
    assert!(printed.contains("#9 waiting for review"), "{printed}");
}

#[test]
fn a_merge_that_lacks_local_commits_needs_attention() {
    let printed = |local: serde_json::Value| {
        let merged = pull(231, json!({"state": "MERGED", "headRefOid": "aaa"}));
        let fixture = json!({"pulls": [merged], "behind": 0, "local": local});
        serde_json::from_str::<serde_json::Value>(&review_fixture(&fixture)).unwrap()
    };
    let differ = json!({"text": "#231 merged, but local commits differ", "attention": true,
        "color": "a371f7"});
    assert_eq!(printed(json!("bbb")), differ);
    let merged = json!({"text": "#231 merged", "attention": false, "color": "a371f7"});
    assert_eq!(printed(json!("aaa")), merged);
    assert_eq!(printed(json!(null)), merged, "there is no local branch");
}

#[test]
fn review_ignores_check_results_that_a_rerun_replaced() {
    let failed = || check("Lint & test", "FAILURE", 1);
    let mut queued = check("Lint & test", "", 1);
    queued["status"] = json!("QUEUED");
    queued["startedAt"] = json!("0001-01-01T00:00:00Z");
    let passed = check("Lint & test", "SUCCESS", 2);
    for (rerun, text) in [(passed, "#1 approved"), (queued, "#1 checks running")] {
        for checks in [json!([rerun, failed()]), json!([failed(), rerun])] {
            let printed = review(json!([pull(1, json!({"statusCheckRollup": checks}))]), 0);
            assert!(printed.contains(text), "{printed}");
        }
    }
}

#[test]
fn a_gate_change_needs_the_operator_only_until_they_approve() {
    let gate = |conclusion, day| check("Gate integrity", conclusion, day);
    let ci = |conclusion, day| check("CI complete", conclusion, day);
    let lint = |conclusion| check("Lint & test", conclusion, 2);
    let by = |association: &str, state: &str, commit: &str, day: u32| {
        json!({"authorAssociation": association, "state": state, "commit": {"oid": commit},
            "submittedAt": format!("2026-01-{day:02}T00:00:00Z")})
    };
    let approved = || by("OWNER", "APPROVED", "head", 3);
    let just_approved = || {
        let mut review = approved();
        review["submittedAt"] = json!(chrono::Utc::now().to_rfc3339());
        review
    };
    let needed = ("needs your approval", true);
    let running = ("checks running", false);
    let blocked = json!([gate("FAILURE", 2), ci("FAILURE", 2)]);
    for (checks, reviews, (text, attention)) in [
        (blocked.clone(), json!([]), needed),
        (json!([gate("FAILURE", 2), lint("")]), json!([]), needed),
        // GitHub reruns the gate only after the other checks finish.
        (
            json!([gate("FAILURE", 2), lint("")]),
            json!([approved()]),
            running,
        ),
        (blocked.clone(), json!([just_approved()]), running),
        // The rerun never came.
        (
            blocked.clone(),
            json!([approved()]),
            ("failed: Gate integrity, CI complete", true),
        ),
        (
            json!([gate("", 4), ci("FAILURE", 2)]),
            json!([approved()]),
            running,
        ),
        // These don't count as the owner's approval of this commit.
        (
            blocked.clone(),
            json!([by("NONE", "APPROVED", "head", 3)]),
            needed,
        ),
        (
            blocked.clone(),
            json!([by("OWNER", "APPROVED", "old", 3)]),
            needed,
        ),
        (
            blocked,
            json!([approved(), by("OWNER", "DISMISSED", "head", 4)]),
            needed,
        ),
        // Approving again would not help.
        (
            json!([gate("FAILURE", 4)]),
            json!([approved()]),
            ("failed: Gate integrity", true),
        ),
        (
            json!([gate("FAILURE", 2), lint("FAILURE"), ci("FAILURE", 2)]),
            json!([approved()]),
            ("failed: Gate integrity, Lint & test, CI complete", true),
        ),
    ] {
        let fields = json!({"headRefOid": "head", "statusCheckRollup": checks, "reviews": reviews});
        let printed = review(json!([pull(1, fields.clone())]), 0);
        let printed: serde_json::Value = serde_json::from_str(&printed).unwrap();
        let expected =
            json!({"text": format!("#1 {text}"), "attention": attention, "color": "3fb950"});
        assert_eq!(printed, expected, "{fields}");
    }
}

#[test]
fn claiming_refuses_every_change_except_ready_to_in_progress() {
    // Refused from the arguments alone, before any GitHub call.
    for args in [
        ["GH-1", "ready"],
        ["GH-1", "refined"],
        ["1; x", "in-progress"],
    ] {
        Command::new("node")
            .arg("../../docs/examples/github-live/claim.mjs")
            .args(args)
            .assert()
            .code(1)
            .stderr(predicate::str::contains("refusing"));
    }
}
