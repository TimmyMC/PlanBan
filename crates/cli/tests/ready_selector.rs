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
    let data = json!({"repo": "Org/Repo", "collaborators": ["dev"], "admins": ["boss", "chief"], "issues": issues});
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
    let unclear = issue(3, &["status:ready", "status:blocked"]);
    select(std::slice::from_ref(&unclear), &["3"])
        .code(1)
        .stderr(predicate::str::contains("conflicting statuses"));
    let rest = [untrusted, claimed, unclear, ready(5), ready(4)];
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
fn only_the_approvers_own_changes_keep_the_approval() {
    let changed = |edits: &[(&str, &str)], renames: &[(&str, &str)]| {
        let mut issue = rocketed(1, "boss", "2026-01-03T00:00:00Z");
        let edit = |(who, at): &(&str, &str)| json!({"createdAt": at, "actor": {"login": who}});
        let rename = |(who, at): &(&str, &str)| json!({"createdAt": at, "actor": {"login": who}});
        issue["edits"] = json!({"nodes": edits.iter().map(edit).collect::<Vec<_>>()});
        issue["renamed"] = json!({"nodes": renames.iter().map(rename).collect::<Vec<_>>()});
        issue["lastEditedAt"] = json!(edits.iter().map(|(_, at)| at).max());
        issue
    };
    let (before, later, last) = (
        "2026-01-02T12:00:00Z",
        "2026-01-04T00:00:00Z",
        "2026-01-05T00:00:00Z",
    );
    for kept in [
        changed(&[("Boss", later), ("dev", before)], &[]),
        changed(&[], &[("dev", before), ("boss", later)]),
    ] {
        select(&[kept], &["--auto"]).success().stdout("GH-1\n");
    }

    // An edit that the history doesn't show yet.
    let mut unknown = changed(&[("boss", later)], &[]);
    unknown["lastEditedAt"] = json!(last);
    let mut deleted_user = changed(&[("boss", later)], &[]);
    deleted_user["edits"]["nodes"][0]["actor"] = json!(null);
    let mut undated = changed(&[("boss", later), ("dev", before)], &[]);
    undated["edits"]["nodes"][1]["createdAt"] = json!(null);
    for canceled in [
        changed(&[("dev", later)], &[]),
        // Also by another admin.
        changed(&[("chief", later)], &[]),
        // The approver's later change doesn't approve what someone else wrote.
        changed(&[("boss", last), ("dev", later)], &[]),
        changed(&[], &[("dev", later), ("boss", last)]),
        // Older changes may be left out of a full list.
        changed(&[("boss", later); 100], &[]),
        unknown,
        deleted_user,
        undated,
    ] {
        select(&[canceled], &["1"])
            .code(1)
            .stderr(predicate::str::contains("an edit by someone else"));
    }
}

#[test]
fn an_issue_from_this_repositorys_workflows_needs_an_admins_reaction() {
    let from = |kind: &str, login: &str, mut issue: Value| {
        issue["author"] = json!({"__typename": kind, "login": login});
        issue
    };
    let approved = || rocketed(1, "boss", "2026-01-03T00:00:00Z");
    select(&[from("Bot", "github-actions", approved())], &["1"])
        .success()
        .stdout("1\n");
    for (kind, login) in [("User", "github-actions"), ("Bot", "other")] {
        select(&[from(kind, login, approved())], &["1"])
            .code(1)
            .stderr(predicate::str::contains("lacks write access"));
    }
    // A workflow could have added status:ready itself.
    for unapproved in [issue(1, &["status:refined"]), ready(1)] {
        select(&[from("Bot", "github-actions", unapproved)], &["1"])
            .code(1)
            .stderr(predicate::str::contains("opened by a workflow"));
    }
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

/// A repository whose work is ahead of `origin/trunk` by one committed and one untracked file.
fn worktree() -> assert_fs::TempDir {
    let tmp = assert_fs::TempDir::new().unwrap();
    let git = |args: &str| {
        Command::new("git")
            .current_dir(&tmp)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args.split(' '))
            .assert()
            .success();
    };
    git("init -q");
    git("commit -q --allow-empty -m base");
    git("update-ref refs/remotes/origin/trunk HEAD");
    tmp.child("src/committed.rs").touch().unwrap();
    git("add .");
    git("commit -q -m work");
    tmp.child("src/new.rs").touch().unwrap();
    tmp
}

const LISTED: &str = "## Likely files\n\n- `docs/a.md`, `lib/`\n\n## Notes\n\n`other.rs`";

#[test]
fn a_stalled_board_rechecks_predictions_after_the_reviewer_exits() {
    let tree = worktree();
    let state = assert_fs::TempDir::new().unwrap();
    let reviewer = state.child("review.mjs");
    reviewer
        .write_str(
            r#"
        import {readFileSync, appendFileSync} from "node:fs";
        const {running, changed, candidates} = JSON.parse(readFileSync(0, "utf8"));
        if (running.number !== 390 || !changed.includes("src/new.rs") ||
            candidates.map(c => c.number).sort().join() !== "394,395") process.exit(1);
        console.log(JSON.stringify({safe:[395,394]}));
        process.on("exit", () => appendFileSync(new URL("calls", import.meta.url), "x"));
    "#,
        )
        .unwrap();
    let config = state.child("review.json");
    config
        .write_str(&json!(["node", reviewer.path()]).to_string())
        .unwrap();
    let rocket = |n| with_body(rocketed(n, "boss", "2026-01-03T00:00:00Z"), LISTED);
    let mut urgent = rocket(395);
    urgent["labels"]["nodes"] = json!([{"name":"status:refined"},{"name":"priority:high"}]);
    let mut issues = vec![
        with_body(issue(390, &["status:in-progress"]), LISTED),
        rocket(394),
        urgent,
        with_body(rocket(396), "Blocked by #390\n## Likely files\n`lib/`"),
        with_body(ready(397), LISTED),
        with_body(rocket(398), "## Likely files\n`lib/` `src/new.rs`"),
    ];
    let poll = |issues: &[Value], mode: &str| {
        let out = select(
            issues,
            &[
                "--reassess",
                config.path().to_str().unwrap(),
                "--auto",
                mode,
                "--running",
                "GH-390",
                "work/390",
                tree.path().to_str().unwrap(),
            ],
        )
        .success();
        serde_json::from_slice::<Value>(&out.get_output().stdout).unwrap()
    };
    assert!(poll(&issues, "--full")["key"].is_null());
    state.child("calls").assert(predicate::path::missing());
    assert!(poll(&issues, "--report")["key"].is_null());
    state.child("calls").assert("x");
    let next = poll(&issues, "--report");
    assert_eq!(next["key"], "GH-395");
    assert!(next["waiting"]["GH-395"].is_null());
    assert_eq!(next["waiting"]["GH-396"]["detail"], "#390 (open)");
    issues[1]["labels"]["nodes"] = json!([{"name":"status:refined"},{"name":"priority:critical"}]);
    assert_eq!(poll(&issues, "--report")["key"], "GH-394");
    state.child("calls").assert("x");
    issues[2]["rockets"]["nodes"] = json!([]);
    assert!(poll(&issues, "--report")["key"].is_null());
}

#[test]
fn a_wait_explains_the_risk_and_only_changed_evidence_reopens_it() {
    let tree = worktree();
    let state = assert_fs::TempDir::new().unwrap();
    let reviewer = state.child("review.mjs");
    reviewer
        .write_str(
            r#"
        import {readFileSync, appendFileSync} from "node:fs";
        const {changed} = JSON.parse(readFileSync(0, "utf8"));
        appendFileSync(new URL("calls", import.meta.url), "x");
        if (changed.includes("fail.rs")) process.exit(1);
        console.log(JSON.stringify(changed.includes("more.rs") ? {safe:"395"} :
            {safe:[], reason:"Both still plan to edit the introduction."}));
    "#,
        )
        .unwrap();
    let config = state.child("review.json");
    config
        .write_str(&json!(["node", reviewer.path()]).to_string())
        .unwrap();
    let poll = || {
        let issues = [
            with_body(issue(390, &["status:in-progress"]), LISTED),
            with_body(rocketed(395, "boss", "2026-01-03T00:00:00Z"), LISTED),
        ];
        let out = select(
            &issues,
            &[
                "--reassess",
                config.path().to_str().unwrap(),
                "--auto",
                "--report",
                "--running",
                "GH-390",
                "work/390",
                tree.path().to_str().unwrap(),
            ],
        )
        .success();
        let report = serde_json::from_slice::<Value>(&out.get_output().stdout).unwrap();
        assert!(report["key"].is_null());
        report["waiting"]["GH-395"].clone()
    };
    let wait = poll();
    assert_eq!(wait["summary"], "Wait for #390?");
    assert!(wait["detail"].as_str().unwrap().contains("Both still plan"));
    assert_eq!(poll(), wait);
    state.child("calls").assert("x");
    tree.child("more.rs").touch().unwrap();
    assert_eq!(poll(), poll());
    state.child("calls").assert("xx");
    // Staging a path changes Git's output order, but the evidence is identical.
    Command::new("git")
        .current_dir(&tree)
        .args(["add", "more.rs"])
        .assert()
        .success();
    poll();
    state.child("calls").assert("xx");
    tree.child("fail.rs").touch().unwrap();
    let failed = poll();
    assert!(failed["detail"].as_str().unwrap().contains("failed to run"));
    assert_eq!(poll(), failed);
    state.child("calls").assert("xxx");
    tree.child("docs/a.md").touch().unwrap();
    assert_eq!(poll()["detail"], "docs/a.md");
    state.child("calls").assert("xxx");
}

/// Offer a rocketed issue #2 with `body` while GH-1 runs, listing `running`.
fn beside(running: &str, body: &str, open_pull: bool, path: &str) -> assert_cmd::assert::Assert {
    let at = "2026-01-03T00:00:00Z";
    let data = json!({
        "repo": "Org/Repo", "collaborators": ["dev"], "admins": ["boss"],
        "openPulls": if open_pull { vec!["work/1"] } else { vec![] },
        "issues": [
            with_body(issue(1, &["status:in-progress"]), running),
            with_body(rocketed(2, "boss", at), body),
        ],
    });
    let tmp = assert_fs::TempDir::new().unwrap();
    let fixture = tmp.child("github.json");
    fixture.write_str(&data.to_string()).unwrap();
    Command::new("node")
        .args([SCRIPT, "--auto", "--running", "GH-1", "work/1", path])
        .arg("--fixture")
        .arg(fixture.path())
        .assert()
        .success()
}

#[test]
fn an_issue_starts_beside_another_only_when_their_files_do_not_overlap() {
    let tree = worktree();
    let path = tree.path().to_str().unwrap();
    let waits = |running: &str, body: &str, open_pull, reason: &str| {
        beside(running, body, open_pull, path)
            .stdout("")
            .stderr(predicate::str::contains(format!("skipped #2: {reason}")));
    };
    let starts = |running: &str, body: &str, open_pull| {
        beside(running, body, open_pull, path).stdout("GH-2\n");
    };

    // Only paths in the section count, under either heading.
    starts(LISTED, "## Likely files\n- `docs/b.md`, `other.rs`", false);
    for heading in ["Likely files", "Files in scope"] {
        let body = format!("## {heading}\r\n\r\n- `x.rs`, `docs/a.md`: why\r\n");
        waits(LISTED, &body, false, "shares docs/a.md with running GH-1.");
        waits(&body, LISTED, false, "shares docs/a.md with running GH-1.");
    }

    // A folder covers what is below it, in both directions, but not its namesakes.
    let below = "## Likely files\n`lib/deep/x.rs`";
    waits(LISTED, below, false, "shares lib/deep/x.rs with");
    waits(below, LISTED, false, "shares lib/deep/x.rs with");
    starts(LISTED, "## Likely files\n`library/x.rs`", false);

    // Changed files count although nobody listed them, committed or not.
    for file in ["src/committed.rs", "src/new.rs"] {
        let body = format!("## Likely files\n`{file}`");
        for open_pull in [false, true] {
            waits(LISTED, &body, open_pull, &format!("shares {file} with"));
        }
    }

    // Once the pull request is open, a listed file it left alone is free.
    starts(LISTED, "## Likely files\n`docs/a.md`", true);

    // Without a list, an issue runs alone.
    waits(LISTED, "See `docs/b.md`", false, "lists no likely files");
    waits("", below, false, "running GH-1 lists no likely files");
}

#[test]
fn nothing_starts_beside_an_issue_whose_files_cannot_be_read() {
    // Inside this repository, which must not answer for the missing worktree.
    for path in ["no-such-worktree", "tests"] {
        for open_pull in [false, true] {
            beside(LISTED, "## Likely files\n`x.rs`", open_pull, path)
                .stdout("")
                .stderr(predicate::str::contains(
                    "cannot read the files of running GH-1",
                ));
        }
    }
}

#[test]
fn board_reports_rocket_waits_without_changing_the_pick() {
    let tree = worktree();
    let rocket = |n, body| with_body(rocketed(n, "boss", "2026-01-03T00:00:00Z"), body);
    let issues = [
        with_body(issue(390, &["status:in-progress"]), LISTED),
        rocket(395, "## Likely files\n`docs/a.md`"),
        rocket(396, "Blocked by #390"),
        ready(397),
        rocket(398, "## Likely files\n`x.rs`"),
        rocket(399, "Blocked by #390"),
    ];
    let report = |mode| {
        let work = clabby_core::Config::load("../../docs/examples/github-live/work.toml").unwrap();
        let start = work.start.unwrap();
        assert!(start.next_report);
        let line = clabby_core::template::render(
            start.next.as_deref().unwrap(),
            &json!({"full": mode == "--full", "running": [{"key":"GH-390", "branch":"work/390", "worktree_path":"my tree"}]}),
        ).unwrap();
        assert!(
            line.ends_with(&format!(
                "--auto {mode} --running GH-390 work/390 \"my tree\""
            )),
            "{line}"
        );
        let result = select(
            &issues,
            &[
                "--auto",
                mode,
                "--running",
                "GH-390",
                "work/390",
                tree.path().to_str().unwrap(),
            ],
        )
        .success();
        serde_json::from_slice::<Value>(&result.get_output().stdout).unwrap()
    };
    let pick = report("--report");
    assert_eq!(pick["key"], "GH-398");
    // Later blocker lookups must not delay an eligible start.
    assert!(pick["waiting"]["GH-399"].is_null());
    assert_eq!(
        pick["waiting"]["GH-395"],
        json!({"summary":"Waiting for #390 · overlapping files", "detail":"docs/a.md"})
    );
    assert_eq!(pick["waiting"]["GH-396"]["detail"], "#390 (open)");
    assert!(pick["waiting"]["GH-397"].is_null());
    let full = report("--full");
    assert!(full["key"].is_null());
    for (key, detail) in [("GH-395", "docs/a.md"), ("GH-396", "#390 (open)")] {
        assert_eq!(
            full["waiting"][key]["summary"],
            pick["waiting"][key]["summary"]
        );
        assert_eq!(
            full["waiting"][key]["detail"],
            format!("{detail}\nFull capacity · #390")
        );
    }
    assert_eq!(full["waiting"]["GH-398"]["detail"], "Running: #390");
    assert!(full["waiting"]["GH-397"].is_null());
    let disabled = select(&issues, &["--auto", "--full"]).success();
    let disabled: Value = serde_json::from_slice(&disabled.get_output().stdout).unwrap();
    assert!(disabled["key"].is_null());
    assert_eq!(
        disabled["waiting"]["GH-396"]["detail"],
        "#390 (open)\nAutomatic starts disabled"
    );
    assert_eq!(
        disabled["waiting"]["GH-398"]["summary"],
        "Automatic starts disabled"
    );
}

#[test]
fn an_overlapping_issue_does_not_hold_up_the_ones_after_it() {
    let tree = worktree();
    let at = "2026-01-03T00:00:00Z";
    let with_files = |mut issue: Value, files: &str, priority: &str| {
        issue["labels"]["nodes"] = json!([{"name": "status:refined"}, {"name": priority}]);
        with_body(issue, &format!("## Likely files\n{files}"))
    };
    let issues = [
        with_body(issue(1, &["status:in-progress"]), LISTED),
        with_files(rocketed(2, "boss", at), "`docs/a.md`", "priority:critical"),
        with_files(rocketed(3, "boss", at), "`x.rs`", "priority:low"),
        with_files(rocketed(4, "boss", at), "`x.rs`", "priority:high"),
    ];
    let path = tree.path().to_str().unwrap();
    let args = ["--auto", "--running", "GH-1", "work/1", path];
    select(&issues, &args).success().stdout("GH-4\n");
    select(&issues, &["--auto"]).success().stdout("GH-2\n");
}
