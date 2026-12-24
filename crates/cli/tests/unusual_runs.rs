//! Offline black-box checks for the list of agent runs that need a closer look.
//!
//! Twelve normal runs, PRs #1 to #12, are followed by the run under test: PR #50 for issue #40.
use assert_cmd::Command;
use assert_fs::prelude::*;
use serde_json::{json, Value};
use std::path::PathBuf;

const SECRET: &str = "hunter2secret";

struct Project {
    tmp: assert_fs::TempDir,
    pulls: Vec<Value>,
    logs: PathBuf,
}

fn time(day: u32, minute: u32) -> String {
    format!("2026-03-{day:02}T{:02}:{:02}:00Z", minute / 60, minute % 60)
}

fn pull(number: u32, branch: &str, day: u32) -> Value {
    json!({
        "number": number, "title": format!("feat: change {number}"), "state": "MERGED",
        "headRefName": branch, "createdAt": time(day, 30), "updatedAt": time(day, 60),
        "mergedAt": time(day, 60), "closedAt": time(day, 60), "mergeCommit": null,
        "files": {"nodes": [{"path": "crates/core/src/a.rs", "additions": 10, "deletions": 0}]},
        "closingIssuesReferences": {"nodes": []},
        "reviews": {"nodes": []}, "dismissed": {"nodes": []}, "commits": {"nodes": []},
    })
}

/// A commit whose checks started at a minute of day 20.
fn commit(minute: u32, jobs: &[(&str, &str)]) -> Value {
    let runs = jobs
        .iter()
        .map(|(name, end)| json!({"name": name, "conclusion": end, "startedAt": time(20, minute)}));
    json!({"commit": {"checkSuites": {"nodes": [{"checkRuns": {"nodes": runs.collect::<Vec<_>>()}}]}}})
}

fn row(branch: &str, at: String, mut extra: Value) -> Value {
    extra["uuid"] = json!(format!("{branch}{at}{extra}"));
    extra["sessionId"] = json!(format!("session-{}", branch.replace('/', "-")));
    extra["gitBranch"] = json!(branch);
    extra["timestamp"] = json!(at);
    extra
}

fn human(branch: &str, at: String) -> Value {
    let message = json!({"role": "user", "content": format!("the password is {SECRET}")});
    row(
        branch,
        at,
        json!({"type": "user", "origin": {"kind": "human"}, "message": message}),
    )
}

/// The agent calls a tool.
fn call(branch: &str, at: String, tokens: u32, name: &str, input: Value) -> Value {
    let id = format!("{branch}{at}");
    let content = json!([{"type": "tool_use", "id": id, "name": name, "input": input}]);
    let usage =
        json!({"input_tokens": 0, "cache_read_input_tokens": 9_000_000, "output_tokens": tokens});
    let message = json!({"id": id, "content": content, "usage": usage});
    row(branch, at, json!({"type": "assistant", "message": message}))
}

fn result(branch: &str, called: String, at: String, error: Option<&str>) -> Value {
    let content = json!([{
        "type": "tool_result", "tool_use_id": format!("{branch}{called}"),
        "is_error": error.is_some(), "content": error.unwrap_or("fine"),
    }]);
    row(
        branch,
        at,
        json!({"type": "user", "message": {"content": content}}),
    )
}

/// A run that works for some minutes and runs one command.
fn session(branch: &str, day: u32, minutes: u32, tokens: u32) -> Vec<Value> {
    let command = json!({"command": "cargo test"});
    vec![
        human(branch, time(day, 0)),
        call(branch, time(day, 1), tokens, "Bash", command),
        result(branch, time(day, 1), time(day, minutes), None),
    ]
}

impl Project {
    fn new() -> Self {
        let tmp = assert_fs::TempDir::new().unwrap();
        let project = Self {
            pulls: vec![],
            logs: tmp.path().join("claude/projects"),
            tmp,
        };
        project.git(&["init", "-q"]);
        let list = project.git(&["worktree", "list", "--porcelain"]);
        let main = list.lines().next().unwrap().trim_start_matches("worktree ");
        let folder = main.replace(|c: char| !c.is_ascii_alphanumeric(), "-");
        let mut project = Self {
            logs: project.logs.join(folder),
            ..project
        };
        std::fs::create_dir_all(&project.logs).unwrap();
        for n in 1..=12 {
            let branch = format!("feat/{n}");
            project.pulls.push(pull(n, &branch, n));
            project.log(&branch, &session(&branch, n, 10, 1000));
        }
        let mut subject = pull(50, "clabby/GH-40", 20);
        subject["closingIssuesReferences"] =
            json!({"nodes": [{"number": 40, "labeled": {"nodes": []}}]});
        project.pulls.insert(0, subject);
        project.log("clabby/GH-40", &session("clabby/GH-40", 20, 10, 1000));
        project
    }

    fn git(&self, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .current_dir(self.tmp.path())
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(["-c", "commit.gpgsign=false", "-c", "core.hooksPath=none"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    fn log_file(&self, branch: &str) -> PathBuf {
        self.logs
            .join(format!("session-{}.jsonl", branch.replace('/', "-")))
    }

    fn log(&self, branch: &str, rows: &[Value]) {
        let lines = rows.iter().map(|row| format!("{row}\n"));
        std::fs::write(self.log_file(branch), lines.collect::<String>()).unwrap();
    }

    /// Runs Clabby has recorded: issue, agent, state and branch.
    fn database(&self, rows: &[(u32, &str, &str, &str)]) {
        let dir = self
            .tmp
            .child("docs/examples/github-live/.clabby/github.db");
        std::fs::create_dir_all(dir.path().parent().unwrap()).unwrap();
        let script = r#"const [file, rows] = process.argv.slice(1);
            const db = new (require("node:sqlite").DatabaseSync)(file);
            db.exec("CREATE TABLE runs (id INTEGER PRIMARY KEY, issue_key, agent, state, branch, created_at, updated_at)");
            const add = db.prepare("INSERT INTO runs VALUES (NULL, ?, ?, ?, ?, ?, ?)");
            for (const row of JSON.parse(rows)) add.run(...row);"#;
        let rows = rows.iter().map(|(issue, agent, state, branch)| {
            json!([
                format!("GH-{issue}"),
                agent,
                state,
                branch,
                time(20, 0),
                time(20, 60)
            ])
        });
        Command::new("node")
            .args(["-e", script])
            .arg(dir.path())
            .arg(json!(rows.collect::<Vec<_>>()).to_string())
            .assert()
            .success();
    }

    fn run(&self, args: &[&str]) -> assert_cmd::assert::Assert {
        let fixture = self.tmp.child("github.json");
        let data = json!({"now": time(21, 0), "pulls": self.pulls});
        fixture.write_str(&data.to_string()).unwrap();
        Command::new("node")
            .current_dir(self.tmp.path())
            .env("CLAUDE_CONFIG_DIR", self.tmp.path().join("claude"))
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../scripts/unusual-runs.mjs"
            ))
            .args(args)
            .args(["--fixture", "github.json"])
            .assert()
    }

    fn report(&self, args: &[&str]) -> Value {
        let output = self.run(&[args, &["--json"]].concat()).success();
        serde_json::from_slice(&output.get_output().stdout).unwrap()
    }

    /// The only reasons to look at PR #50.
    fn reasons(&self) -> Value {
        let report = self.report(&["50"]);
        assert_eq!(report["runs"][0]["pr"], 50, "{report}");
        assert_eq!(report["runs"][0]["issue"], 40, "{report}");
        report["runs"][0]["reasons"].clone()
    }
}

#[test]
fn a_normal_run_is_only_counted() {
    let project = Project::new();
    for args in [&["50"][..], &["40"], &["--days", "7"]] {
        let report = project.report(args);
        assert_eq!(report["runs"], json!([]), "{report}");
        assert_eq!(report["normal"], 1, "{report}");
    }
    assert_eq!(project.report(&["--days", "10"])["normal"], 3);
}

#[test]
fn a_command_that_keeps_failing_is_named_without_its_arguments() {
    let project = Project::new();
    let branch = "clabby/GH-40";
    let mut rows = session(branch, 20, 10, 1000);
    for n in 0..3 {
        let text = format!(
            "TOKEN={SECRET} git commit -F - <<'E'\n{SECRET}\nE\nFOO={SECRET} cargo test {SECRET} {n}"
        );
        let at = time(20, 11 + n);
        rows.push(call(
            branch,
            at.clone(),
            1,
            "Bash",
            json!({"command": text}),
        ));
        rows.push(result(branch, at.clone(), at, Some(SECRET)));
    }
    project.log(branch, &rows);
    assert_eq!(project.reasons(), json!(["cargo test failed 3 times"]));
    let period = project.report(&[]);
    assert_eq!(
        period["commands"],
        json!([{"name": "cargo test", "failures": 3}])
    );
    for args in [&["50"][..], &["--json"], &[]] {
        let output = project.run(args).success();
        let text = String::from_utf8(output.get_output().stdout.clone()).unwrap();
        assert!(!text.contains(SECRET), "{text}");
    }
}

#[test]
fn failed_jobs_count_but_a_missing_approval_does_not() {
    let mut project = Project::new();
    let gate = [("Gate integrity", "FAILURE"), ("CI complete", "FAILURE")];
    project.pulls[0]["commits"] = json!({"nodes": [commit(30, &gate)]});
    assert_eq!(project.report(&["50"])["normal"], 1);

    let failed = [("Coverage", "FAILURE"), ("Coverage", "FAILURE"), gate[1]];
    project.pulls[0]["commits"] = json!({"nodes": [commit(30, &failed)]});
    assert_eq!(project.reasons(), json!(["CI failed: Coverage ×2"]));
    let jobs = &project.report(&[])["jobs"];
    assert_eq!(*jobs, json!([{"name": "Coverage", "failures": 2}]));
}

#[test]
fn dismissed_requests_for_changes_are_still_review_rounds() {
    let mut project = Project::new();
    project.pulls[0]["reviews"] = json!({"nodes": [
        {"author": {"__typename": "Bot"}, "state": "CHANGES_REQUESTED", "submittedAt": time(20, 40)},
        {"author": {"__typename": "Bot"}, "state": "DISMISSED", "submittedAt": time(20, 45)},
    ]});
    project.pulls[0]["dismissed"] =
        json!({"nodes": [{"previousReviewState": "CHANGES_REQUESTED"}]});
    assert_eq!(project.reasons(), json!(["changes requested 2 times"]));
}

#[test]
fn waiting_for_the_operator_is_not_working_time() {
    let mut project = Project::new();
    let branch = "clabby/GH-40";
    let mut rows = session(branch, 20, 5, 1000);
    let ask = json!({"questions": []});
    rows.push(call(branch, time(20, 6), 1, "AskUserQuestion", ask));
    rows.push(result(branch, time(20, 6), time(20, 26), None));
    // A message after the merge is not about this run.
    rows.push(human(branch, time(20, 90)));
    project.log(branch, &rows);
    // The first push is replaced, the second waits until the owner approves it.
    let gate = [("Gate integrity", "FAILURE")];
    project.pulls[0]["commits"] = json!({"nodes": [commit(30, &gate), commit(35, &gate)]});
    project.pulls[0]["reviews"] = json!({"nodes": [
        {"author": {"__typename": "User"}, "state": "APPROVED", "submittedAt": time(20, 55)},
    ]});
    let report = project.report(&["50"]);
    let run = &report["runs"][0];
    assert_eq!(
        run["reasons"],
        json!(["the operator stepped in 1 time"]),
        "{run}"
    );
    assert_eq!(run["workingMinutes"], 6, "{run}");
    assert_eq!(run["approvalMinutes"], 20 + 5 + 20, "{run}");
}

#[test]
fn long_and_costly_runs_are_compared_with_earlier_ones() {
    let project = Project::new();
    let branch = "clabby/GH-40";
    project.log(branch, &session(branch, 20, 59, 2_500_000));
    let expected = json!(["worked 59m, usually 10m", "2.5M tokens, usually 1k"]);
    assert_eq!(project.reasons(), expected);
}

#[test]
fn large_and_scattered_pull_requests_are_flagged_without_generated_files() {
    let mut project = Project::new();
    let file = |path: &str, lines: u32| json!({"path": path, "additions": lines, "deletions": 0});
    let generated = [
        "Cargo.lock",
        "ui/pnpm-lock.yaml",
        "crates/cli/tests/cmd/status.md",
        "crates/cli/src/board/phone/snapshots/dark.txt",
    ];
    let mut files: Vec<_> = generated.iter().map(|path| file(path, 5000)).collect();
    project.pulls[0]["files"] = json!({"nodes": files});
    assert_eq!(project.report(&["50"])["normal"], 1);

    for part in ["crates/cli", "crates/core", "scripts"] {
        files.extend((0..3).map(|n| file(&format!("{part}/{n}.rs"), 100)));
    }
    project.pulls[0]["files"] = json!({"nodes": files});
    let expected = json!([
        "900 lines changed, usually 10",
        "9 files in 3 parts of the program, usually 1"
    ]);
    assert_eq!(project.reasons(), expected);
}

#[test]
fn a_fix_names_the_pull_request_that_wrote_the_code() {
    let mut project = Project::new();
    for (text, subject) in [
        ("one\ntwo\n", "feat: add it (#3)"),
        ("one\nwrong\n", "feat: change it (#7)"),
        ("one\nright\n", "fix: correct it (#50)"),
    ] {
        project.tmp.child("a.rs").write_str(text).unwrap();
        project.git(&["add", "a.rs"]);
        project.git(&["commit", "-q", "-m", subject]);
    }
    project.pulls[0]["title"] = json!("fix: correct it");
    project.pulls[0]["mergeCommit"] = json!({"oid": project.git(&["rev-parse", "HEAD"])});
    assert_eq!(project.reasons(), json!(["fixes code from #7"]));

    // Half of the replaced lines are no reason to blame a pull request.
    project
        .tmp
        .child("a.rs")
        .write_str("other\nlines\n")
        .unwrap();
    project.git(&["commit", "-q", "-a", "-m", "fix: correct both (#50)"]);
    project.pulls[0]["mergeCommit"] = json!({"oid": project.git(&["rev-parse", "HEAD"])});
    assert_eq!(project.report(&["50"])["normal"], 1);

    project.pulls[0]["mergeCommit"] = json!({"oid": "0".repeat(40)});
    let report = project.report(&["50"]);
    let unknown = &report["runs"][0]["unknown"];
    assert_eq!(*unknown, json!(["which PR it fixes: run git fetch"]));
}

#[test]
fn abandoned_and_repeated_starts_are_flagged() {
    let mut project = Project::new();
    project.pulls[0]["state"] = json!("CLOSED");
    let label =
        |name: &str, minute| json!({"createdAt": time(20, minute), "label": {"name": name}});
    project.pulls[0]["closingIssuesReferences"]["nodes"][0]["labeled"] = json!({"nodes": [
        label("status:in-progress", 0), label("status:deferred", 10), label("status:in-progress", 20),
    ]});
    let expected = json!([
        "started 2 times",
        "put back as deferred",
        "given up: PR closed without merging"
    ]);
    assert_eq!(project.reasons(), expected);

    project.database(&[(41, "claude", "released", "clabby/GH-41")]);
    let report = project.report(&["41"]);
    let run = &report["runs"][0];
    assert_eq!(
        run["reasons"],
        json!(["given up: released without a PR"]),
        "{run}"
    );
    assert_eq!(run["unknown"], json!(["no Claude log found"]), "{run}");
}

#[test]
fn a_run_without_a_readable_log_is_unknown_and_still_checked_on_github() {
    let mut project = Project::new();
    let branch = "clabby/GH-40";
    let unknown = |project: &Project| {
        let report = project.report(&["50"]);
        assert_eq!(report["normal"], 0, "{report}");
        report["runs"][0]["unknown"].clone()
    };
    let mut lines = std::fs::read_to_string(project.log_file(branch)).unwrap();
    lines.insert_str(0, "{broken\n");
    std::fs::write(project.log_file(branch), lines).unwrap();
    assert_eq!(unknown(&project), json!(["part of its log is unreadable"]));

    let link = json!({"type": "pr-link", "prNumber": 50});
    project.log(branch, &[row("trunk", time(20, 5), link)]);
    let expected = json!(["its session didn't record this branch"]);
    assert_eq!(unknown(&project), expected);

    std::fs::remove_file(project.log_file(branch)).unwrap();
    assert_eq!(unknown(&project), json!(["no Claude log found"]));

    project.database(&[(40, "codex", "released", branch)]);
    let expected = json!(["built by codex, whose log isn't read"]);
    assert_eq!(unknown(&project), expected);

    let failed = [("Coverage", "FAILURE")];
    project.pulls[0]["commits"] = json!({"nodes": [commit(30, &failed)]});
    assert_eq!(project.reasons(), json!(["CI failed: Coverage ×1"]));
}

#[test]
fn too_few_earlier_runs_are_not_compared() {
    let mut project = Project::new();
    project.pulls.truncate(5);
    project.pulls[0]["files"]["nodes"][0]["additions"] = json!(9000);
    let output = project.run(&["50"]).success();
    let text = String::from_utf8(output.get_output().stdout.clone()).unwrap();
    assert!(text.contains("0 flagged, 1 normal"), "{text}");
    assert!(
        text.contains("Too few earlier runs to compare the size"),
        "{text}"
    );
}

#[test]
fn the_list_fits_a_phone() {
    let mut project = Project::new();
    project.pulls[0]["title"] = json!(format!("feat: {} {}", "long ".repeat(30), "x".repeat(80)));
    project.pulls[0]["commits"] = json!({"nodes": [commit(30, &[("A job with quite a long name (one, two, three)", "FAILURE")])]});
    let output = project.run(&[]).success();
    let text = String::from_utf8(output.get_output().stdout.clone()).unwrap();
    for expected in [
        "1 run in 7 days: 1 flagged",
        "#50, issue #40",
        "worked 10m, waited 0m for approval",
        "session session-clabby-GH-40",
    ] {
        assert!(text.contains(expected), "{expected}: {text}");
    }
    assert!(
        text.lines().all(|line| line.chars().count() <= 57),
        "{text}"
    );
}

#[test]
fn a_wrong_call_explains_the_usage() {
    let project = Project::new();
    for args in [&["x"][..], &["--days", "0"], &["--days"], &["1", "2"]] {
        project
            .run(args)
            .failure()
            .stderr(predicates::str::contains("usage:"));
    }
    project
        .run(&["99"])
        .failure()
        .stderr("no run found for #99\n");
}
