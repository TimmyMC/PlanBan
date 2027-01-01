//! Black-box functional tests (Constitution §7, §9).
//!
//! Each test spawns the compiled binary and inspects only the public contract —
//! exit code, stdout, stderr. No knowledge of the internals; the engine could be
//! rewritten and these would still hold. `assert_fs` gives every test an isolated
//! temp directory so they run in parallel without clobbering each other, and the
//! committed fixtures are never mutated.
//!
//! Requires `node` and `git` on PATH (the offline fake tracker is a node script).

use std::path::Path;

use assert_cmd::Command;
use assert_fs::prelude::*;
use predicates::prelude::*;

fn clabby() -> Command {
    Command::cargo_bin("clabby").unwrap()
}

#[test]
fn version_identifies_a_source_build() {
    clabby().arg("--version").assert().success().stdout(concat!(
        "clabby ",
        env!("CARGO_PKG_VERSION"),
        " (source)\n"
    ));
}

/// A sandbox seeded with the offline tracker fixtures (clabby.toml, tracker.mjs,
/// issues.json). The originals under tests/fixtures/ are copied, never touched.
fn project() -> assert_fs::TempDir {
    let tmp = assert_fs::TempDir::new().unwrap();
    tmp.copy_from("tests/fixtures", &["*"]).unwrap();
    tmp
}

// ---- error / edge cases -----------------------------------------------------

#[test]
fn missing_config_is_a_helpful_error() {
    let tmp = assert_fs::TempDir::new().unwrap();
    clabby()
        .current_dir(tmp.path())
        .arg("status")
        .assert()
        .failure()
        .stderr(predicate::str::contains("clabby.toml"));
}

#[test]
fn unknown_subcommand_exits_with_usage_error() {
    // clap uses exit code 2 for argument/usage errors.
    clabby().arg("frobnicate").assert().failure().code(2);
}

#[test]
fn set_status_without_push_is_rejected() {
    let tmp = project();
    tmp.child("clabby.toml").write_str(CONFIG_NO_PUSH).unwrap();
    clabby()
        .current_dir(tmp.path())
        .args(["issue", "set-status", "PROJ-12", "Done"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("tracker.push"));
}

#[test]
fn unknown_agent_is_rejected() {
    let tmp = project();
    clabby()
        .current_dir(tmp.path())
        .args(["session", "spawn", "PROJ-12", "--agent", "does-not-exist"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("does-not-exist"));
}

#[test]
fn board_without_a_terminal_is_a_helpful_error() {
    let tmp = project();
    clabby()
        .current_dir(tmp.path())
        .arg("board")
        .assert()
        .failure()
        .stderr(
            predicate::str::contains("interactive terminal")
                .and(predicate::str::contains("clabby status")),
        );
}

// ---- happy-path behaviors ---------------------------------------------------

#[test]
fn sync_then_status_succeeds() {
    let tmp = project();
    clabby()
        .current_dir(tmp.path())
        .arg("sync")
        .assert()
        .success()
        .stdout(predicate::str::contains("Synced 3 issue(s); 0 diverged"));
    clabby()
        .current_dir(tmp.path())
        .arg("status")
        .assert()
        .success()
        .stdout(
            predicate::str::contains("PROJ-12")
                .and(predicate::str::contains("PROJ-44"))
                .and(predicate::str::contains("0 diverged")),
        );
}

// Regression: `cmd` finds no programs at all when PATH is longer than 8,191 characters.
// Nested shells and tools often repeat the same folders until it is.
#[cfg(windows)]
#[test]
fn sync_works_when_path_repeats_folders() {
    let tmp = project();
    let path = std::env::var("PATH").unwrap();
    let long = format!("{path};").repeat(9000 / path.len() + 1);
    clabby()
        .current_dir(tmp.path())
        .env("PATH", long)
        .arg("sync")
        .assert()
        .success()
        .stdout(predicate::str::contains("Synced 3 issue(s)"));
}

#[test]
fn our_push_reconciles_but_external_change_diverges() {
    let tmp = project();
    let issues = tmp.path().join("issues.json");

    clabby()
        .current_dir(tmp.path())
        .arg("sync")
        .assert()
        .success();

    // Our own transition, via Clabby (pushes back to the tracker).
    clabby()
        .current_dir(tmp.path())
        .args(["issue", "set-status", "PROJ-12", "In Review"])
        .assert()
        .success();

    // Someone else edits an issue in the tracker directly.
    let change = |key: &str| {
        let mut data: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&issues).unwrap()).unwrap();
        let mut all = data.as_array_mut().unwrap().iter_mut();
        let issue = all.find(|issue| issue["key"] == key).unwrap();
        issue["fields"]["status"]["name"] = serde_json::json!("Done");
        std::fs::write(&issues, serde_json::to_string_pretty(&data).unwrap()).unwrap();
    };
    let sync = || {
        let sync = clabby().current_dir(tmp.path()).arg("sync").assert();
        sync.success()
    };

    // Clabby never set the status of PROJ-44, and its own push is no surprise either.
    change("PROJ-44");
    sync().stdout(predicate::str::contains("0 diverged"));

    // Changing what Clabby set is flagged (Constitution §4), also after another sync.
    change("PROJ-12");
    for _ in 0..2 {
        sync().stdout(
            predicate::str::contains("1 diverged").and(predicate::str::contains(
                "! PROJ-12 changed in the tracker since our last push",
            )),
        );
    }

    clabby()
        .current_dir(tmp.path())
        .arg("status")
        .assert()
        .success()
        .stdout(
            predicate::str::contains("diverged(->Done)")
                .and(predicate::str::contains("1 diverged")),
        );
}

#[test]
fn managed_session_runs_and_is_recorded() {
    let tmp = project();
    clabby()
        .current_dir(tmp.path())
        .arg("sync")
        .assert()
        .success();

    clabby()
        .current_dir(tmp.path())
        .args(["session", "spawn", "PROJ-12", "--agent", "echo"])
        .assert()
        .success()
        .stdout(
            predicate::str::contains("ran agent for PROJ-12")
                .and(predicate::str::contains("exited (exit 0)")),
        );

    clabby()
        .current_dir(tmp.path())
        .args(["session", "list"])
        .assert()
        .success()
        .stdout(predicate::str::contains("managed").and(predicate::str::contains("exited")));
}

#[test]
fn cron_run_once_executes_actions() {
    let tmp = project();
    clabby()
        .current_dir(tmp.path())
        .args(["cron", "run", "--once"])
        .assert()
        .success()
        .stdout(
            predicate::str::contains("Running 'sync' once")
                .and(predicate::str::contains("cron run(s) recorded")),
        );
}

#[test]
fn worktree_add_then_list() {
    let tmp = project();
    init_git(tmp.path());
    clabby()
        .current_dir(tmp.path())
        .args([
            "worktree",
            "add",
            "PROJ-12", //
            "--branch",
            "feature/PROJ-12", //
            "--base",
            "HEAD", //
            "--path",
            "wt-custom",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("feature/PROJ-12"));
    clabby()
        .current_dir(tmp.path())
        .args(["worktree", "list"])
        .assert()
        .success()
        .stdout(predicate::str::contains("PROJ-12"));
}

// ---- observe / inspect use cases (attach, logs tail, status --watch) --------

#[test]
fn external_session_attaches_and_lists() {
    let tmp = project();
    clabby()
        .current_dir(tmp.path())
        .arg("sync")
        .assert()
        .success();
    clabby()
        .current_dir(tmp.path())
        .args([
            "session",
            "attach",
            "PROJ-12", //
            "--worktree",
            "wt/PROJ-12", //
            "--branch",
            "feature/PROJ-12", //
            "--log",
            "session.log",
        ])
        .assert()
        .success()
        .stdout(
            predicate::str::contains("Attached external session")
                .and(predicate::str::contains("PROJ-12")),
        );
    clabby()
        .current_dir(tmp.path())
        .args(["session", "list"])
        .assert()
        .success()
        .stdout(predicate::str::contains("external").and(predicate::str::contains("PROJ-12")));
}

#[test]
fn logs_tail_shows_a_managed_sessions_output() {
    let tmp = project();
    clabby()
        .current_dir(tmp.path())
        .arg("sync")
        .assert()
        .success();
    clabby()
        .current_dir(tmp.path())
        .args(["session", "spawn", "PROJ-12", "--agent", "echo"])
        .assert()
        .success();
    // The first session in a fresh db has id 1; the echo agent logged a line.
    clabby()
        .current_dir(tmp.path())
        .args(["logs", "tail", "1", "--lines", "10"])
        .assert()
        .success()
        .stdout(predicate::str::contains("ran agent for PROJ-12"));
}

#[test]
fn status_watch_starts_and_keeps_running() {
    use std::process::{Command as PCommand, Stdio};
    use std::time::Duration;

    let tmp = project();
    clabby()
        .current_dir(tmp.path())
        .arg("sync")
        .assert()
        .success();

    // `--watch` loops until interrupted, so drive it directly: it must still be
    // running after a moment (proves the watch loop started and didn't crash).
    let mut child = PCommand::new(assert_cmd::cargo::cargo_bin("clabby"))
        .current_dir(tmp.path())
        .args(["status", "--watch"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(800));
    let still_running = child.try_wait().unwrap().is_none();
    let _ = child.kill();
    let _ = child.wait();
    assert!(
        still_running,
        "status --watch should keep running until interrupted"
    );
}

// ---- M2: transitions (gate-with-override) -----------------------------------

#[test]
fn transition_with_passing_steps_completes() {
    let tmp = project();
    clabby()
        .current_dir(tmp.path())
        .arg("sync")
        .assert()
        .success();
    clabby()
        .current_dir(tmp.path())
        .args(["move", "PROJ-12", "In Review"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Moved PROJ-12"));
}

#[test]
fn illegal_transition_is_rejected() {
    let tmp = project();
    clabby()
        .current_dir(tmp.path())
        .arg("sync")
        .assert()
        .success();
    // No "In Progress" -> "Done" transition is configured.
    clabby()
        .current_dir(tmp.path())
        .args(["move", "PROJ-12", "Done"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("no transition"));
}

#[test]
fn required_step_gates_then_override_resumes() {
    let tmp = project();
    clabby()
        .current_dir(tmp.path())
        .arg("sync")
        .assert()
        .success();

    // PROJ-31 starts "In Review"; the In Review -> Done transition has a failing
    // required step, so the move is gated (exit 1) and the issue stays put.
    clabby()
        .current_dir(tmp.path())
        .args(["move", "PROJ-31", "Done"])
        .assert()
        .failure()
        .stdout(predicate::str::contains("BLOCKED").and(predicate::str::contains("gate")));

    clabby()
        .current_dir(tmp.path())
        .arg("status")
        .assert()
        .success()
        .stdout(predicate::str::contains("PROJ-31").and(predicate::str::contains("In Review")));

    // Overriding with a reason records the audit entry and resumes to completion.
    clabby()
        .current_dir(tmp.path())
        .args([
            "override",
            "PROJ-31",
            "--reason",
            "tracker CLI offline; verified the move by hand",
        ])
        .assert()
        .success()
        .stdout(
            predicate::str::contains("Override recorded")
                .and(predicate::str::contains("Moved PROJ-31")),
        );

    clabby()
        .current_dir(tmp.path())
        .arg("status")
        .assert()
        .success()
        .stdout(predicate::str::contains("Done"));
}

// ---- the log ----------------------------------------------------------------

fn log_entries(project: &Path) -> Vec<serde_json::Value> {
    let text = std::fs::read_to_string(project.join(".clabby/clabby.log")).unwrap_or_default();
    text.lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn break_tracker(project: &Path) {
    let script =
        "console.log('from stdout'); console.error('denied\\nlogin expired'); process.exit(1)";
    std::fs::write(project.join("tracker.mjs"), script).unwrap();
}

#[test]
fn a_failed_command_is_logged_with_everything_that_explains_it() {
    let tmp = project();
    clabby()
        .current_dir(tmp.path())
        .arg("sync")
        .assert()
        .success();
    assert!(log_entries(tmp.path()).is_empty());
    clabby()
        .current_dir(tmp.path())
        .args(["session", "attach", "PROJ-12", "--worktree", "wt/PROJ-12"])
        .assert()
        .success();
    break_tracker(tmp.path());
    clabby()
        .current_dir(tmp.path())
        .arg("sync")
        .assert()
        .failure()
        .stderr(predicate::str::contains("login expired").count(1));

    let log = log_entries(tmp.path());
    assert_eq!(log.len(), 1, "{log:?}");
    let entry = &log[0];
    let cause = entry["causes"][0].as_str().unwrap();
    assert!(
        cause.contains("denied\nlogin expired from stdout"),
        "{cause}"
    );
    let time = entry["time"].as_str().unwrap();
    chrono::DateTime::parse_from_rfc3339(time).unwrap();
    assert_eq!(entry["severity"], "error");
    assert_eq!(entry["message"], "command failed");
    assert_eq!(entry["version"], clabby::VERSION);
    assert_eq!(entry["command"][1], "sync");
    for dir in ["cwd", "project"] {
        let dir = Path::new(entry[dir].as_str().unwrap());
        assert_eq!(
            dir.canonicalize().unwrap(),
            tmp.path().canonicalize().unwrap()
        );
    }
}

#[test]
fn a_failure_about_an_issue_names_it_and_its_worktree() {
    let tmp = project();
    init_git(tmp.path());
    let run = |args: &[&str]| clabby().current_dir(tmp.path()).args(args).assert();
    run(&["sync"]).success();
    run(&["worktree", "add", "PROJ-31", "--base", "HEAD"]).success();
    run(&["move", "PROJ-31", "Nowhere"]).failure();
    run(&["move", "PROJ-31", "Done"]).failure();
    run(&["worktree", "add", "PROJ-12", "--base", "missing"]).failure();

    let log = log_entries(tmp.path());
    assert_eq!(log.len(), 3, "{log:?}");
    let added = Path::new(log[2]["worktree"].as_str().unwrap());
    assert!(added.ends_with("wt/PROJ-12"), "{}", log[2]);
    for (entry, cause) in log
        .iter()
        .zip(["no transition", "required step 'gate' failed"])
    {
        assert!(
            entry["causes"][0].as_str().unwrap().contains(cause),
            "{entry}"
        );
        assert_eq!(entry["issue"], "PROJ-31");
        assert!(entry["worktree"].as_str().unwrap().ends_with("PROJ-31"));
    }
}

#[test]
fn warnings_are_logged_and_printed_to_stderr() {
    let tmp = project();
    let config = tmp.path().join("clabby.toml");
    let mut text = std::fs::read_to_string(&config).unwrap();
    text.push_str(
        "[hooks]\npost_transition = [\"echo fine\", \"node hook.mjs\", \"node missing.mjs\"]\n",
    );
    std::fs::write(&config, text).unwrap();
    let hook = "console.error('no\\nsound'); process.exit(1)";
    std::fs::write(tmp.path().join("hook.mjs"), hook).unwrap();
    let mut issues: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(tmp.path().join("issues.json")).unwrap())
            .unwrap();
    issues[0]["fields"]["summary"] = serde_json::Value::Null;
    std::fs::write(tmp.path().join("issues.json"), issues.to_string()).unwrap();

    let printed = predicate::str::contains("skipping tracker item");
    clabby()
        .current_dir(tmp.path())
        .arg("sync")
        .assert()
        .success()
        .stdout(printed.clone().not())
        .stderr(printed);
    clabby()
        .current_dir(tmp.path())
        .args(["move", "PROJ-44", "In Review"])
        .assert()
        .stderr(predicate::str::contains("hook exited non-zero"));

    let log = log_entries(tmp.path());
    assert_eq!(log.len(), 3, "{log:?}");
    assert!(log.iter().all(|entry| entry["severity"] == "warning"));
    assert_eq!(log[0]["issue"], "PROJ-12");
    assert_eq!(log[1]["issue"], "PROJ-44");
    assert_eq!(log[1]["hook"], "node hook.mjs");
    assert!(log[1]["message"].as_str().unwrap().contains("no\nsound"));
    assert_eq!(log[2]["hook"], "node missing.mjs");
}

#[test]
fn an_unwritable_log_changes_nothing() {
    let tmp = project();
    tmp.child(".clabby/clabby.log/in the way")
        .create_dir_all()
        .unwrap();
    clabby()
        .current_dir(tmp.path())
        .arg("sync")
        .assert()
        .success()
        .stdout(predicate::str::contains("Synced 3 issue(s)"));
    break_tracker(tmp.path());
    clabby()
        .current_dir(tmp.path())
        .arg("sync")
        .assert()
        .code(1)
        .stderr(predicate::str::starts_with("Error: ").and(predicate::str::contains("denied")));
}

/// Printing to a closed pipe is a crash that any command can have.
#[test]
fn a_crash_is_logged_also_in_a_background_task() {
    let tmp = project();
    let crash = |args: &[&str]| {
        let mut child = std::process::Command::new(assert_cmd::cargo::cargo_bin("clabby"))
            .current_dir(tmp.path())
            .args(args)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        drop(child.stdout.take());
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(101));
        String::from_utf8(out.stderr).unwrap()
    };
    let stderr = crash(&["sync"]);
    assert_eq!(stderr.lines().count(), 1, "{stderr}");
    assert!(stderr.contains("clabby.log"), "{stderr}");
    let log = log_entries(tmp.path());
    assert_eq!(log.len(), 1, "{log:?}");
    assert_eq!(log[0]["severity"], "crash");
    let text = |name: &str| log[0][name].as_str().unwrap().to_owned();
    assert!(text("message").contains("failed printing to stdout"));
    assert!(text("location").contains(".rs:"));
    let backtrace = text("backtrace");
    assert!(backtrace.contains("cmd_sync"), "{backtrace}");

    // The task that prints the agent's output crashes first, then the command itself.
    crash(&["session", "spawn", "PROJ-12", "--agent", "echo"]);
    let log = log_entries(tmp.path());
    assert_eq!(log.len(), 3, "{log:?}");
    let task = &log[1];
    assert!(task["backtrace"]
        .as_str()
        .unwrap()
        .contains("spawn_log_printer"));
    assert_eq!(task["issue"], "PROJ-12");
}

#[test]
fn cron_logs_a_repeated_failure_once() {
    let tmp = project();
    let config = tmp.path().join("clabby.toml");
    let text = std::fs::read_to_string(&config).unwrap();
    std::fs::write(&config, text.replace("0 0 * * * *", "* * * * * *")).unwrap();
    let script = "import { appendFileSync } from 'node:fs';
        appendFileSync('fetches', 'x'); console.error('offline'); process.exit(1)";
    std::fs::write(tmp.path().join("tracker.mjs"), script).unwrap();
    let mut child = std::process::Command::new(assert_cmd::cargo::cargo_bin("clabby"))
        .current_dir(tmp.path())
        .args(["cron", "run"])
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let fetches = || std::fs::read(tmp.path().join("fetches")).map_or(0, |f| f.len());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while fetches() < 4 && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(fetches() >= 4);
    let log = log_entries(tmp.path());
    assert_eq!(log.len(), 1, "{log:?}");
    assert_eq!(log[0]["message"], "cron action 'sync' failed");
}

// ---- helpers ----------------------------------------------------------------

fn init_git(dir: &Path) {
    let run = |args: &[&str]| {
        let ok = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .status()
            .unwrap()
            .success();
        assert!(ok, "git {args:?} failed");
    };
    run(&["init", "-b", "main"]);
    run(&["config", "user.email", "t@example.com"]);
    run(&["config", "user.name", "clabby-test"]);
    std::fs::write(dir.join("seed.txt"), "seed\n").unwrap();
    run(&["add", "-A"]);
    run(&["commit", "-m", "seed"]);
}

const CONFIG_NO_PUSH: &str = r#"
[project]
name = "t"
db_path = ".clabby/clabby.db"

[tracker]
fetch = "node tracker.mjs issues.json fetch"
jql = ""

[tracker.map]
items = "$"
key = "key"
summary = "fields.summary"
status = "fields.status.name"
"#;

/// Managed starts: `start`, `focus` and `release`.
///
/// Real Git repositories with a real (local) remote, the offline tracker and a fake
/// Rex, so an interruption can be placed at each step without a terminal.
mod managed_starts {
    use std::path::PathBuf;

    use assert_cmd::assert::Assert;
    use assert_cmd::Command;
    use assert_fs::prelude::*;
    use predicates::prelude::*;
    use predicates::str::contains;
    use serde_json::{json, Value};

    const CONFIG: &str = r#"
[project]
name = "Test"
db_path = ".clabby/clabby.db"
worktrees_dir = "../wt"

[tracker]
fetch = "node ../tracker.mjs ../issues.json fetch"
push  = "node ../tracker.mjs ../issues.json transition {{ key }} \"{{ status }}\""

[tracker.map]
items   = "$"
key     = "key"
summary = "fields.summary"
status  = "fields.status.name"

[start]
from = "Ready"
claim = "In Progress"
check = "node ../check.mjs {{ key }}"
refresh = "git fetch origin main"
base = "origin/main"
branch = "work/{{ key }}"
agent = "one"
delivered = "node ../delivered.mjs{% for run in runs %} {{ run.head }}{% endfor %}"
disposable = ["target/"]

[start.launch]
one = ["agent-one", "Do {{ key }} on {{ branch }}, \"quoted\" & safe"]
two = ["agent-two"]
"#;

    /// A `delivered` command that confirms every commit it is asked about.
    const ALL_DELIVERED: &str = "console.log(process.argv.slice(2).join(' '))";

    struct Project {
        tmp: assert_fs::TempDir,
    }

    impl Project {
        /// `repo/` (with clabby.toml) cloned from `origin.git`; PROJ-1 and PROJ-2 are ready.
        fn new() -> Self {
            let tmp = assert_fs::TempDir::new().unwrap();
            tmp.copy_from("tests/fixtures", &["tracker.mjs", "fake-rex.mjs"])
                .unwrap();
            let p = Project { tmp };
            let issue = |key: &str| json!({"key": key, "fields": {"summary": "$(evil) \"title\"", "status": {"name": "Ready"}}});
            p.write(
                "issues.json",
                &json!([issue("PROJ-1"), issue("PROJ-2")]).to_string(),
            );
            p.write("check.mjs", "");
            p.write("delivered.mjs", "");
            p.rex(json!({"blocks": []}));
            p.git(".", &["init", "-q", "--bare", "-b", "main", "origin.git"]);
            p.git(".", &["init", "-q", "-b", "main", "repo"]);
            p.write("repo/.gitignore", ".clabby/\ntarget/\nsecret.env\n");
            p.write("repo/clabby.toml", CONFIG);
            p.commit("repo", "seed");
            p.git(
                "repo",
                &[
                    "remote",
                    "add",
                    "origin",
                    p.path("origin.git").to_str().unwrap(),
                ],
            );
            p.git("repo", &["push", "-q", "-u", "origin", "main"]);
            p
        }

        fn path(&self, rel: &str) -> PathBuf {
            self.tmp.path().join(rel)
        }

        fn write(&self, rel: &str, text: &str) {
            self.tmp.child(rel).write_str(text).unwrap();
        }

        fn git(&self, dir: &str, args: &[&str]) -> String {
            let out = std::process::Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@example.test"])
                .args(args)
                .current_dir(self.path(dir))
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8(out.stdout).unwrap().trim().to_owned()
        }

        fn commit(&self, dir: &str, message: &str) {
            self.git(dir, &["add", "-A"]);
            self.git(dir, &["commit", "-q", "--allow-empty", "-m", message]);
        }

        fn json(&self, rel: &str) -> Value {
            serde_json::from_str(&std::fs::read_to_string(self.path(rel)).unwrap()).unwrap()
        }

        fn rex(&self, state: Value) {
            self.write("rex.json", &state.to_string());
        }

        /// Change one field of the fake Rex's state.
        fn set_rex(&self, field: &str, value: Value) {
            let mut state = self.json("rex.json");
            state[field] = value;
            self.rex(state);
        }

        /// Client actions act on the operator's device, which only a tap on the board may do.
        fn assert_no_device_command(&self) {
            let calls = std::fs::read_to_string(self.path("rex-calls.log")).unwrap();
            assert!(!calls.lines().any(|call| call.starts_with("-C")), "{calls}");
        }

        fn panes(&self) -> Vec<Value> {
            self.json("rex.json")["blocks"].as_array().unwrap().clone()
        }

        fn set_status(&self, index: usize, status: &str) {
            let mut issues = self.json("issues.json");
            issues[index]["fields"]["status"]["name"] = json!(status);
            self.write("issues.json", &issues.to_string());
        }

        fn status(&self, index: usize) -> String {
            let issues = self.json("issues.json");
            issues[index]["fields"]["status"]["name"]
                .as_str()
                .unwrap()
                .to_owned()
        }

        fn edit_config(&self, from: &str, to: &str) {
            let config = std::fs::read_to_string(self.path("repo/clabby.toml")).unwrap();
            assert!(config.contains(from));
            self.write("repo/clabby.toml", &config.replace(from, to));
        }

        fn command(&self, args: &[&str]) -> Command {
            let mut cmd = Command::cargo_bin("clabby").unwrap();
            cmd.current_dir(self.path("repo"))
                .env("CLABBY_REX", "node ../fake-rex.mjs")
                .env("REX_BLOCK", "block:board")
                .args(args);
            cmd
        }

        fn run(&self, args: &[&str]) -> Assert {
            self.command(args).assert()
        }

        fn worktree_exists(&self) -> bool {
            self.path("wt/PROJ-1").exists()
        }

        /// Nothing was claimed, created or launched.
        fn assert_untouched(&self, status: &str) {
            assert_eq!(self.status(0), status);
            assert!(!self.worktree_exists());
            assert!(self.panes().is_empty());
        }
    }

    // ---- start ------------------------------------------------------------------

    #[test]
    fn a_start_that_fails_before_it_has_a_worktree_logs_where_it_would_be() {
        let p = Project::new();
        p.git("repo", &["remote", "set-url", "origin", "missing.git"]);
        p.run(&["start", "PROJ-1"]).failure();
        let log = super::log_entries(&p.path("repo"));
        assert_eq!(log.len(), 1, "{log:?}");
        assert_eq!(log[0]["issue"], "PROJ-1");
        let worktree = PathBuf::from(log[0]["worktree"].as_str().unwrap());
        assert!(worktree.ends_with("wt/PROJ-1"), "{worktree:?}");
        assert!(!worktree.exists());
    }

    #[test]
    fn start_claims_creates_a_worktree_and_launches_the_agent() {
        let p = Project::new();
        // The base is fetched first, so a commit pushed by someone else is included.
        p.git(".", &["clone", "-q", "origin.git", "other"]);
        p.commit("other", "newer");
        p.git("other", &["push", "-q"]);

        p.run(&["start", "PROJ-1"])
            .success()
            .stdout(contains("Started one on PROJ-1"));

        assert_eq!(p.status(0), "In Progress");
        assert_eq!(
            p.git("wt/PROJ-1", &["branch", "--show-current"]),
            "work/PROJ-1"
        );
        assert_eq!(p.git("wt/PROJ-1", &["log", "-1", "--pretty=%s"]), "newer");
        let panes = p.panes();
        assert_eq!(panes.len(), 1);
        assert_eq!(
            panes[0]["argv"],
            json!(["agent-one", "Do PROJ-1 on work/PROJ-1, \"quoted\" & safe"])
        );
        let cwd = PathBuf::from(panes[0]["cwd"].as_str().unwrap());
        assert!(cwd.is_absolute());
        assert_eq!(
            cwd.canonicalize().unwrap(),
            p.path("wt/PROJ-1").canonicalize().unwrap()
        );
        p.run(&["status"])
            .success()
            .stdout(contains("running (mgd)"));
    }

    #[test]
    fn agents_open_beside_the_board_and_then_below_each_other() {
        let placed = |p: &Project, n: usize| {
            let pane = &p.panes()[n];
            [&pane["split"], &pane["beside"]].map(|v| v.as_str().unwrap().to_owned())
        };
        let p = Project::new();
        p.run(&["start", "PROJ-1"]).success();
        assert_eq!(placed(&p, 0), ["right", "block:board"]);
        p.run(&["start", "PROJ-2"]).success();
        assert_eq!(placed(&p, 1), ["below", "block:100"]);

        // An agent in another window is out of sight of the board.
        let p = Project::new();
        p.run(&["start", "PROJ-1"]).success();
        let mut panes = p.panes();
        panes[0]["window_id"] = json!("window:2");
        p.set_rex("blocks", json!(panes));
        p.run(&["start", "PROJ-2"]).success();
        assert_eq!(placed(&p, 1), ["right", "block:board"]);
    }

    #[test]
    fn refine_opens_one_conversation_and_returns_to_it() {
        let p = Project::new();
        p.run(&["sync"]).success();
        p.run(&["refine", "PROJ-1"])
            .failure()
            .stderr(contains("[refine] is not configured"));
        let config = std::fs::read_to_string(p.path("repo/clabby.toml")).unwrap();
        let refine = r#"
[refine]
from = ["Idea"]
cwd = ".."
launch.one = ["agent-one", "/refine {{ key }}"]
launch.two = ["agent-two", "Refine {{ key }}"]
"#;
        p.write("repo/clabby.toml", &(config + refine));
        p.run(&["refine", "PROJ-1"])
            .failure()
            .stderr(contains("PROJ-1 is 'Ready'; only 'Idea' issues"));
        p.assert_untouched("Ready");

        for index in [0, 1] {
            p.set_status(index, "Idea");
        }
        p.run(&["sync"]).success();
        p.command(&["refine", "PROJ-1"])
            .env_remove("REX_BLOCK")
            .assert()
            .failure()
            .stderr(contains("inside a Rex session"));
        p.run(&["refine", "PROJ-1"]).success();
        p.set_rex("focused", json!("elsewhere"));
        p.run(&["refine", "PROJ-1", "--agent", "two"]).success();
        let panes = p.panes();
        assert_eq!(panes.len(), 1, "the second call returns to the first pane");
        assert_eq!(p.json("rex.json")["focused"], panes[0]["block_id"]);
        assert_eq!(panes[0]["argv"], json!(["agent-one", "/refine PROJ-1"]));
        assert_eq!(panes[0]["split"], "right");
        let cwd = PathBuf::from(panes[0]["cwd"].as_str().unwrap());
        assert_eq!(
            cwd.canonicalize().unwrap(),
            p.path("").canonicalize().unwrap()
        );

        p.run(&["refine", "PROJ-2", "--agent", "nope"])
            .failure()
            .stderr(contains("[refine.launch] has no command for 'nope'"));
        assert_eq!(p.panes().len(), 1, "nothing opens");
        p.run(&["refine", "PROJ-2", "--agent", "two"]).success();
        assert_eq!(p.panes()[1]["argv"], json!(["agent-two", "Refine PROJ-2"]));
        assert_eq!(p.panes()[1]["split"], "below");
        // A conversation that ends at once is a failure, unlike a pane the operator closed.
        p.set_rex("blocks", json!([]));
        p.set_rex("fail", json!("vanish"));
        let before = super::log_entries(&p.path("repo")).len();
        p.run(&["refine", "PROJ-1"])
            .failure()
            .stderr(contains("no longer open"));
        assert_eq!(super::log_entries(&p.path("repo")).len(), before + 1);
        // Refining claims nothing and leaves no workspace.
        assert_eq!([p.status(0), p.status(1)], ["Idea", "Idea"]);
        assert!(!p.worktree_exists());
        p.assert_no_device_command();
    }

    #[test]
    fn an_agent_reports_completion_only_for_its_own_refining_pane() {
        let p = Project::new();
        let config = std::fs::read_to_string(p.path("repo/clabby.toml")).unwrap();
        let refine = "\n[refine]\nfrom = [\"Ready\"]\ncwd = \".\"\nlaunch.one = [\"agent-one\"]\n";
        p.write("repo/clabby.toml", &(config + refine));
        p.run(&["sync"]).success();
        p.run(&["refine", "PROJ-1"]).success();
        p.run(&["refine", "PROJ-2"]).success();
        p.run(&["start", "PROJ-1"]).success();
        let env = p.panes()[0]["env"].as_str().unwrap().to_owned();
        assert_eq!(p.panes()[2]["env"], json!(env), "both can report");
        let program = PathBuf::from(env.strip_prefix("CLABBY=").unwrap());
        assert!(program.is_file(), "the agent can run {program:?}");
        let labels = || {
            let panes = p.panes();
            let labels = panes
                .iter()
                .map(|b| b["label"].as_str().unwrap().to_owned());
            labels.collect::<Vec<_>>()
        };
        // Works outside the project's folder too.
        let done = |block: &str, args: &[&str]| {
            let mut cmd = p.command(&["done"]);
            cmd.args(args).env("CLABBY", &program);
            cmd.current_dir(p.path("origin.git"));
            cmd.env("REX_BLOCK", block).assert()
        };
        let before = labels();
        done("block:100", &["--undo"]).success().stdout("");
        for _ in 0..2 {
            let reported = done("block:100", &[]).success();
            reported.stdout(contains("closes this pane once your turn ends"));
            let complete = "Refine PROJ-1 (complete, closes by itself)";
            assert_eq!(labels(), [complete, &before[1], &before[2]]);
        }
        // The pane is still the one to return to, until it closes.
        p.run(&["refine", "PROJ-1"]).success();
        assert_eq!(p.panes().len(), 3);
        done("block:100", &["--undo"])
            .success()
            .stdout(contains("withdrawn"));
        assert_eq!(labels(), before);

        // The pane of a started issue, and one that Clabby did not open.
        let elsewhere = "Clabby did not open this pane for an idea or for refining";
        for block in ["block:102", "block:board"] {
            done(block, &[]).failure().stderr(contains(elsewhere));
        }
        let unset = |name: &str| {
            let mut cmd = p.command(&["done"]);
            cmd.env("REX_BLOCK", "block:100").env("CLABBY", &program);
            cmd.env_remove(name).assert().failure()
        };
        unset("REX_BLOCK").stderr(contains(elsewhere));
        // A pane that only has a similar label.
        unset("CLABBY").stderr(contains(elsewhere));
        assert_eq!(labels(), before);
    }

    #[test]
    fn an_agent_reports_its_step_until_the_next_report_or_prompt() {
        let p = Project::new();
        p.run(&["start", "PROJ-1"]).success();
        let own = || p.panes()[0]["label"].as_str().unwrap().to_owned();
        let label = own();
        let agent = |args: &[&str]| {
            let mut cmd = p.command(args);
            cmd.current_dir(p.path("origin.git")); // outside the project's folder
            cmd.env("CLABBY", "clabby").env("REX_BLOCK", "block:100");
            cmd
        };
        for (step, text) in [
            ("fixing-checks", "Fixing failed checks"),
            // Repeated, so that the board can tell it from an old one.
            ("fixing-checks", "Fixing failed checks…"),
            ("verifying", "Merged · Verifying trunk"),
        ] {
            agent(&["report", step]).assert().success().stdout("");
            assert_eq!(own(), format!("{label} ({text})"));
        }
        // The report does not hide the agent from a second start.
        p.run(&["start", "PROJ-1"])
            .success()
            .stdout(contains("already running"));
        // What the hook runs when the operator writes something.
        for _ in 0..2 {
            agent(&["done", "--undo"]).assert().success().stdout("");
            assert_eq!(own(), label);
        }

        for word in ["thinking hard", "complete"] {
            let refused = agent(&["report", word]).assert().failure();
            refused.stderr(contains("possible values"));
        }
        for name in ["CLABBY", "REX_BLOCK"] {
            let refused = agent(&["report", "building"]).env_remove(name).assert();
            refused.failure().stderr(contains("did not open this pane"));
        }
        assert_eq!(own(), label);
    }

    #[test]
    fn start_can_use_another_agent() {
        let p = Project::new();
        p.run(&["start", "PROJ-1", "--agent", "nope"])
            .failure()
            .stderr(contains("nope"));
        p.assert_untouched("Ready");
        p.run(&["start", "PROJ-1", "--agent", "two"]).success();
        assert_eq!(p.panes()[0]["argv"], json!(["agent-two"]));
    }

    #[test]
    fn ineligible_issues_are_refused_before_any_effect() {
        let p = Project::new();
        p.write(
            "check.mjs",
            "console.error('blocked by #7'); process.exit(1)",
        );
        p.run(&["start", "PROJ-1"])
            .failure()
            .stderr(contains("blocked by #7"));
        p.assert_untouched("Ready");

        p.write("check.mjs", "");
        p.set_status(0, "Refined");
        p.run(&["start", "PROJ-1"]).failure().stderr(
            contains("PROJ-1 was not started")
                .and(contains("it is 'Refined'; only 'Ready' issues")),
        );
        p.assert_untouched("Refined");

        for key in ["PROJ-9", "..\\PROJ-1", "PROJ-1&calc"] {
            p.run(&["start", key]).failure();
        }
        p.assert_untouched("Refined");
    }

    #[test]
    fn a_tracker_outage_or_missing_rex_stops_the_start() {
        let p = Project::new();
        p.run(&["sync"]).success(); // PROJ-1 is cached as Ready
        let issues = std::fs::read_to_string(p.path("issues.json")).unwrap();
        p.write("issues.json", "offline");
        p.run(&["start", "PROJ-1"]).failure();
        p.write("issues.json", &issues);
        p.assert_untouched("Ready");

        p.command(&["start", "PROJ-1"])
            .env_remove("REX_BLOCK")
            .assert()
            .failure()
            .stderr(contains("inside a Rex session"));
        p.set_rex("fail", json!("all"));
        p.run(&["start", "PROJ-1"]).failure();
        p.assert_untouched("Ready");
    }

    #[test]
    fn repeated_and_concurrent_starts_launch_one_agent() {
        let p = Project::new();
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| p.command(&["start", "PROJ-1"]).output().unwrap());
            }
        });
        assert_eq!(p.panes().len(), 1);
        p.run(&["start", "PROJ-1"])
            .success()
            .stdout(contains("already running"));
        p.set_rex("blocks", json!([]));
        p.run(&["release"]).success();
        assert!(p.panes().is_empty(), "nothing reopens by itself");
        p.run(&["start", "PROJ-1"])
            .success()
            .stdout(contains("Reopened one on PROJ-1"));
        assert_eq!(p.panes().len(), 1);
    }

    #[test]
    fn a_closed_agent_is_reopened_in_its_workspace() {
        let p = Project::new();
        p.run(&["start", "PROJ-1"]).success();
        let first = p.panes()[0].clone();
        p.commit("wt/PROJ-1", "half done");
        p.write("wt/PROJ-1/notes.txt", "draft");
        let head = p.git("wt/PROJ-1", &["rev-parse", "HEAD"]);
        // A pane of another program, so the new pane gets another ID.
        p.set_rex("blocks", json!([{"block_id": "block:7", "label": "other"}]));
        // Neither the eligibility check nor the base is needed again.
        p.write("check.mjs", "process.exit(1)");
        p.edit_config("git fetch origin main", "git fetch origin missing");

        p.run(&["start", "PROJ-1", "--agent", "two"])
            .success()
            .stdout(contains("Reopened one on PROJ-1"));
        let pane = p.panes()[1].clone();
        assert_eq!(
            [&pane["argv"], &pane["cwd"]],
            [&first["argv"], &first["cwd"]]
        );
        p.run(&["focus", "PROJ-1"]).success();
        assert_eq!(p.json("rex.json")["focused"], pane["block_id"]);
        assert_eq!(p.git("wt/PROJ-1", &["rev-parse", "HEAD"]), head);
        assert!(p.path("wt/PROJ-1/notes.txt").exists());
        assert_eq!(p.status(0), "In Progress");
        p.run(&["session", "list"]).success().stdout(
            contains("exited")
                .count(1)
                .and(contains("running").count(1)),
        );
    }

    #[test]
    fn a_requeued_run_must_pass_the_start_checks_before_reopening_in_place() {
        let p = Project::new();
        p.run(&["start", "PROJ-1"]).success();
        p.set_status(0, "Ready");
        p.run(&["start", "PROJ-1"]).success();
        assert_eq!(p.status(0), "Ready", "an open pane must not reclaim");
        p.rex(json!({"blocks": []}));
        p.write("wt/PROJ-1/notes.txt", "unfinished");
        p.write("check.mjs", "process.exit(1)");
        p.run(&["start", "PROJ-1"])
            .failure()
            .stderr(contains("not eligible"));
        assert!(p.panes().is_empty());
        assert_eq!(p.status(0), "Ready");
        p.write("check.mjs", "process.exit(0)");
        p.run(&["start", "PROJ-1"])
            .success()
            .stdout(contains("Reopened"));
        assert_eq!(p.status(0), "In Progress");
        assert_eq!(p.panes().len(), 1);
        assert_eq!(
            p.git("wt/PROJ-1", &["branch", "--show-current"]),
            "work/PROJ-1"
        );
        assert!(p.path("wt/PROJ-1/notes.txt").exists());
        p.assert_no_device_command();
    }

    #[test]
    fn a_requeued_workspace_keeps_its_release_protections() {
        let p = Project::new();
        p.run(&["start", "PROJ-1"]).success();
        p.rex(json!({"blocks": []}));
        p.set_status(0, "Ready");
        p.write("check.mjs", "process.exit(1)");
        p.run(&["start", "PROJ-1"]).failure();
        p.write("wt/PROJ-1/notes.txt", "unfinished");
        p.run(&["release", "PROJ-1"])
            .failure()
            .stderr(contains("notes.txt"));
        assert!(p.path("wt/PROJ-1/notes.txt").exists());
    }

    #[test]
    fn an_unconfirmed_reclaim_never_launches_an_agent() {
        let p = Project::new();
        p.run(&["start", "PROJ-1"]).success();
        p.rex(json!({"blocks": []}));
        p.set_status(0, "Ready");
        let push = "{{ key }} \\\"{{ status }}\\\"";
        p.edit_config(push, &format!("{push} && exit 1"));
        p.run(&["start", "PROJ-1"]).failure();
        assert_eq!(p.status(0), "In Progress");
        p.run(&["start", "PROJ-1"])
            .failure()
            .stderr(contains("never confirmed"));
        assert!(p.worktree_exists() && p.panes().is_empty());
        p.set_status(0, "Ready");
        p.edit_config(&format!("{push} && exit 1"), push);
        // Even after a failed claim we must find the original workspace before retrying.
        std::fs::rename(p.path("wt/PROJ-1"), p.path("moved")).unwrap();
        p.run(&["start", "PROJ-1"])
            .failure()
            .stderr(contains("its folder is missing"));
        assert_eq!(p.status(0), "Ready");
        assert!(p.panes().is_empty());
        std::fs::rename(p.path("moved"), p.path("wt/PROJ-1")).unwrap();
        p.run(&["start", "PROJ-1"]).success();
        assert_eq!(p.panes().len(), 1);
        assert_eq!(p.status(0), "In Progress");
    }

    #[test]
    fn an_interrupted_reopen_is_continued_with_one_agent() {
        for (fail, opened) in [("before-run", 0), ("after-run", 1)] {
            let p = Project::new();
            p.run(&["start", "PROJ-1"]).success();
            p.rex(json!({"blocks": [], "fail": fail}));
            p.run(&["start", "PROJ-1"]).failure();
            assert_eq!(p.panes().len(), opened);
            p.set_rex("fail", Value::Null);
            std::thread::scope(|scope| {
                for _ in 0..3 {
                    scope.spawn(|| p.command(&["start", "PROJ-1"]).output().unwrap());
                }
            });
            assert_eq!(p.panes().len(), 1, "{fail}");
            p.run(&["focus", "PROJ-1"]).success();
        }
    }

    #[test]
    fn an_agent_is_not_reopened_without_its_workspace_or_claim() {
        let p = Project::new();
        p.run(&["start", "PROJ-1"]).success();
        p.rex(json!({"blocks": []}));
        let refused = |reason: &str| {
            p.run(&["start", "PROJ-1"])
                .failure()
                .stderr(contains("PROJ-1 was not reopened").and(contains(reason)));
            assert!(p.panes().is_empty());
        };
        p.set_status(0, "Done");
        refused("it moved to 'Done'");
        p.set_status(0, "In Progress");
        let issues = std::fs::read_to_string(p.path("issues.json")).unwrap();
        p.write("issues.json", "offline");
        refused("");
        p.write("issues.json", &issues);

        std::fs::rename(p.path("wt/PROJ-1"), p.path("moved")).unwrap();
        refused("its folder is missing");
        p.write("wt/PROJ-1/file", "not a worktree");
        refused("its folder is not a worktree of this repository");
        std::fs::remove_dir_all(p.path("wt/PROJ-1")).unwrap();
        std::fs::rename(p.path("moved"), p.path("wt/PROJ-1")).unwrap();
        p.run(&["start", "PROJ-1"]).success();
    }

    #[test]
    fn an_interrupted_launch_is_continued_without_a_second_agent() {
        let p = Project::new();
        p.set_rex("fail", json!("before-run"));
        p.run(&["start", "PROJ-1"])
            .failure()
            .stderr(contains("launch refused"));
        assert!(p.worktree_exists() && p.panes().is_empty());

        // The pane opens, but Clabby never hears back.
        p.set_rex("fail", json!("after-run"));
        p.run(&["start", "PROJ-1"])
            .failure()
            .stderr(contains("connection lost"));
        assert_eq!(p.panes().len(), 1);

        p.set_rex("fail", Value::Null);
        p.run(&["start", "PROJ-1"])
            .success()
            .stdout(contains("Reopened"));
        assert_eq!(p.panes().len(), 1, "the unrecorded pane is adopted");
        p.run(&["focus", "PROJ-1"]).success();
    }

    #[test]
    fn an_interrupted_workspace_is_continued() {
        let p = Project::new();
        p.edit_config("git fetch origin main", "git fetch origin missing");
        p.run(&["start", "PROJ-1"])
            .failure()
            .stderr(contains("updating the base failed"));
        assert_eq!(p.status(0), "In Progress");
        p.edit_config("git fetch origin missing", "git fetch origin main");
        p.run(&["start", "PROJ-1"]).success();
        assert_eq!(p.panes().len(), 1);
    }

    #[test]
    fn an_unconfirmed_claim_is_never_assumed_to_be_ours() {
        let p = Project::new();
        let push = "{{ key }} \\\"{{ status }}\\\"";
        // The tracker changes, but the command reports failure.
        p.edit_config(push, &format!("{push} && exit 1"));
        p.run(&["start", "PROJ-1"]).failure();
        assert_eq!(p.status(0), "In Progress");
        p.run(&["start", "PROJ-1"])
            .failure()
            .stderr(contains("never confirmed"));
        assert!(!p.worktree_exists() && p.panes().is_empty());

        // Discarding it lets a person make the issue ready again, whatever is in its folder.
        p.write("wt/PROJ-1/mine.txt", "mine");
        p.run(&["release", "PROJ-1"]).success();
        assert!(p.path("wt/PROJ-1/mine.txt").exists());
        p.edit_config(&format!("{push} && exit 1"), push);
        p.set_status(0, "Ready");
        p.run(&["start", "PROJ-1"]).success();
    }

    #[test]
    fn a_claimed_issue_that_moved_in_the_tracker_stops_the_start() {
        let p = Project::new();
        p.set_rex("fail", json!("before-run"));
        p.run(&["start", "PROJ-1"]).failure();
        p.set_rex("fail", Value::Null);
        p.set_status(0, "Done");
        p.run(&["start", "PROJ-1"])
            .failure()
            .stderr(contains("moved to 'Done'"));
        assert!(p.panes().is_empty());
    }

    // ---- focus ------------------------------------------------------------------

    #[test]
    fn focus_targets_the_exact_pane_or_reports_it_missing() {
        let p = Project::new();
        p.run(&["focus", "PROJ-1"])
            .failure()
            .stderr(contains("not been started"));
        p.run(&["focus"])
            .failure()
            .stderr(contains("not been opened"));
        p.run(&["start", "PROJ-1"]).success();
        p.run(&["focus", "PROJ-1"]).success();
        assert_eq!(p.json("rex.json")["focused"], "block:100");

        // A namesake must not receive focus in place of the missing pane.
        let label = p.panes()[0]["label"].clone();
        p.set_rex("blocks", json!([{"block_id": "block:7", "label": label}]));
        p.set_rex("focused", json!("elsewhere"));
        p.run(&["focus", "PROJ-1"])
            .failure()
            .stderr(contains("no longer open"));
        assert_eq!(p.json("rex.json")["focused"], "elsewhere");
        let logged = super::log_entries(&p.path("repo"));
        assert!(logged.is_empty(), "nothing is broken: {logged:?}");

        let saved = r#"{"selected":null,"pane":{"session":"session:1","block":"block:board"}}"#;
        p.write("repo/.clabby/clabby.board.json", saved);
        p.run(&["focus"]).success();
        assert_eq!(p.json("rex.json")["focused"], "block:board");
        p.assert_no_device_command();
    }

    // ---- release ----------------------------------------------------------------

    #[test]
    fn release_keeps_anything_that_could_be_lost() {
        let p = Project::new();
        p.run(&["release", "PROJ-1"])
            .failure()
            .stderr(contains("no workspace"));
        p.run(&["start", "PROJ-1"]).success();
        let refused = |reason: &str| {
            p.run(&["release", "PROJ-1"])
                .failure()
                .stderr(contains(reason));
            assert!(p.worktree_exists());
        };
        refused("still open");
        p.set_rex("fail", json!("all"));
        refused("server unavailable");
        p.rex(json!({"blocks": []}));

        p.write("wt/PROJ-1/notes.txt", "draft");
        refused("notes.txt");
        p.commit("wt/PROJ-1", "work");
        refused("not on the remote");
        p.write("wt/PROJ-1/secret.env", "ignored, but not disposable");
        p.git("wt/PROJ-1", &["push", "-q", "origin", "work/PROJ-1"]);
        refused("secret.env");
        std::fs::remove_file(p.path("wt/PROJ-1/secret.env")).unwrap();

        p.write("wt/PROJ-1/target/debug/app", "build output");
        p.run(&["release", "PROJ-1"])
            .success()
            .stdout(contains("work/PROJ-1 is kept"));
        assert!(!p.worktree_exists());
        assert_eq!(
            p.git("repo", &["log", "-1", "--pretty=%s", "work/PROJ-1"]),
            "work"
        );
        p.run(&["worktree", "list"])
            .success()
            .stdout(contains("no worktrees"));
        p.run(&["status"])
            .success()
            .stdout(contains("exited (mgd)"));
    }

    #[test]
    fn release_keeps_changes_that_git_was_told_to_hide() {
        for flag in ["--skip-worktree", "--assume-unchanged"] {
            let p = finished();
            let file = p.path("wt/PROJ-1/clabby.toml");
            let original = std::fs::read(&file).unwrap();
            p.git("wt/PROJ-1", &["update-index", flag, "clabby.toml"]);
            p.write("wt/PROJ-1/clabby.toml", "edited");
            p.refuse("clabby.toml (hidden from git status)");
            assert!(p.worktree_exists());
            // The mark alone loses nothing.
            std::fs::write(&file, original).unwrap();
            p.run(&["release", "PROJ-1"]).success();
        }
    }

    #[test]
    fn a_hidden_file_with_windows_line_endings_is_not_a_change() {
        let p = Project::new();
        p.write("repo/dos.txt", "one\r\ntwo\r\n");
        p.git("repo", &["config", "core.autocrlf", "false"]);
        p.commit("repo", "dos");
        p.git("repo", &["push", "-q"]);
        p.git("repo", &["config", "core.autocrlf", "true"]);
        p.run(&["start", "PROJ-1"]).success();
        p.rex(json!({"blocks": []}));
        let hide = ["update-index", "--skip-worktree", "dos.txt"];
        p.git("wt/PROJ-1", &hide);
        p.run(&["release", "PROJ-1"]).success();
    }

    #[test]
    fn checking_for_hidden_changes_keeps_the_marks() {
        let p = finished();
        p.write("wt/PROJ-1/new.txt", "keeps the workspace");
        let hide = ["update-index", "--skip-worktree", "clabby.toml"];
        p.git("wt/PROJ-1", &hide);
        p.refuse("1 file(s) would be lost, including new.txt");
        let marks = p.git("wt/PROJ-1", &["ls-files", "-v"]);
        assert!(marks.contains("S clabby.toml"), "{marks}");
    }

    #[test]
    fn an_interrupted_check_for_hidden_changes_can_be_repeated() {
        let p = finished();
        let hide = ["update-index", "--skip-worktree", "clabby.toml"];
        p.git("wt/PROJ-1", &hide);
        // What a crash leaves behind while git writes the second index.
        let index = p.git("wt/PROJ-1", &["rev-parse", "--git-path", "index"]);
        std::fs::write(format!("{index}.clabby.lock"), "").unwrap();
        p.run(&["release", "PROJ-1"]).success();
    }

    #[test]
    fn a_missing_file_that_git_was_told_to_hide_loses_nothing() {
        let p = finished();
        let flag = ["update-index", "--skip-worktree", "clabby.toml"];
        p.git("wt/PROJ-1", &flag);
        std::fs::remove_file(p.path("wt/PROJ-1/clabby.toml")).unwrap();
        p.run(&["release", "PROJ-1"]).success();
    }

    #[test]
    fn automatic_cleanup_rechecks_the_commit_before_close_and_release() {
        for event in ["program_status", "close"] {
            let p = Project::new();
            p.run(&["start", "PROJ-1"]).success();
            p.commit("wt/PROJ-1", "delivered");
            let mut panes = p.panes();
            panes[0]["records"] = json!([{"state": "done"}]);
            p.set_rex("blocks", json!(panes));
            p.write("delivered.mjs", ALL_DELIVERED);
            // Switch to a clean, pushed commit during the activity check or pane close.
            p.write(
                "change-head.mjs",
                r#"import { execFileSync, spawnSync } from 'node:child_process';
                   import { existsSync, writeFileSync } from 'node:fs';
                   if (process.argv.includes(process.env.CHANGE_AT))
                       execFileSync('git', ['-C', '../wt/PROJ-1', 'reset', '--soft', 'origin/main']);
                   // Try the first step of replacing the run once its pane has closed.
                   if (existsSync('../closing') && !existsSync('../contender')) {
                       writeFileSync('../contender', '');
                       const result = spawnSync(process.env.TEST_CLABBY, ['release', 'PROJ-1']);
                       writeFileSync('../contender', result.stderr);
                   }
                   if (process.argv.includes('close')) writeFileSync('../closing', '');
                   await import('./fake-rex.mjs');"#,
            );
            p.command(&["release"])
                .env("CLABBY_REX", "node ../change-head.mjs")
                .env("CHANGE_AT", event)
                .env("TEST_CLABBY", env!("CARGO_BIN_EXE_clabby"))
                .assert()
                .success();
            assert!(p.worktree_exists(), "{event}");
            assert_eq!(p.panes().len(), usize::from(event == "program_status"));
            if event == "close" {
                let error = std::fs::read_to_string(p.path("contender")).unwrap();
                assert!(
                    error.contains("another start or release is in progress"),
                    "{error}"
                );
            }
            assert_eq!(p.git("wt/PROJ-1", &["log", "-1", "--pretty=%s"]), "seed");
        }
    }

    #[test]
    fn automatic_cleanup_keeps_a_replacement_even_at_a_delivered_commit() {
        let p = Project::new();
        p.run(&["start", "PROJ-1"]).success();
        p.commit("wt/PROJ-1", "first attempt");
        p.git("wt/PROJ-1", &["push", "-q", "origin", "HEAD"]);
        // The second issue puts the replacement's base commit in the same delivery batch.
        p.run(&["start", "PROJ-2"]).success();
        p.rex(json!({"blocks": []}));
        p.set_status(0, "Ready");
        p.write(
            "delivered.mjs",
            r#"import { execFileSync } from 'node:child_process';
               import { writeFileSync } from 'node:fs';
               for (const action of ['release', 'start'])
                   execFileSync(process.env.TEST_CLABBY, [action, 'PROJ-1']);
               writeFileSync('../rex.json', '{"blocks":[]}');
               console.log(process.argv.slice(2).join(' '));"#,
        );
        p.command(&["release"])
            .env("TEST_CLABBY", env!("CARGO_BIN_EXE_clabby"))
            .assert()
            .success()
            .stdout(contains("Released PROJ-2"));
        assert!(p.worktree_exists());
        assert_eq!(
            p.git("wt/PROJ-1", &["branch", "--show-current"]),
            "work/PROJ-1-2"
        );
        p.run(&["release", "PROJ-1"]).success();
    }

    #[test]
    fn delivered_work_is_released_but_later_commits_are_kept() {
        let p = Project::new();
        p.run(&["start", "PROJ-1"]).success();
        p.run(&["start", "PROJ-2"]).success();
        p.rex(json!({"blocks": []}));
        p.commit("wt/PROJ-1", "delivered");
        p.commit("wt/PROJ-2", "delivered too");
        let delivered = |dir: &str| p.git(dir, &["rev-parse", "HEAD"]);
        let heads = json!([delivered("wt/PROJ-1"), delivered("wt/PROJ-2")]);
        p.write(
            "delivered.mjs",
            &format!(
                "import {{ appendFileSync }} from 'node:fs';
                const heads = process.argv.slice(2);
                appendFileSync('../delivered.log', heads.length + '\\n');
                console.log(heads.filter((head) => {heads}.includes(head)).join(' '));"
            ),
        );
        // PROJ-2 gained a commit after its merge, which a squash merge would not contain.
        p.commit("wt/PROJ-2", "after the merge");

        p.run(&["release"])
            .success()
            .stdout(contains("Released PROJ-1"));
        assert!(!p.worktree_exists());
        assert!(p.path("wt/PROJ-2").exists());
        let asked = std::fs::read_to_string(p.path("delivered.log")).unwrap();
        assert_eq!(asked, "2\n", "one question about both");
        p.run(&["release"]).success().stdout("");

        // A profile without [start] can share the database and leaves runs alone.
        let config = std::fs::read_to_string(p.path("repo/clabby.toml")).unwrap();
        p.write("repo/clabby.toml", config.split("[start]").next().unwrap());
        p.run(&["release"]).success().stdout("");
    }

    /// A started issue whose agent pane is closed and whose work can be released.
    fn finished() -> Project {
        let p = Project::new();
        p.run(&["start", "PROJ-1"]).success();
        p.rex(json!({"blocks": []}));
        p
    }

    #[test]
    fn a_released_issue_can_be_started_again_on_a_fresh_branch() {
        let p = Project::new();
        let restart = || {
            p.rex(json!({"blocks": []}));
            p.run(&["release", "PROJ-1"]).success();
            p.set_status(0, "Ready");
        };
        p.run(&["start", "PROJ-1"]).success();
        p.commit("wt/PROJ-1", "first attempt");
        p.git("wt/PROJ-1", &["push", "-q", "origin", "work/PROJ-1"]);
        restart();

        // The new name is saved, so an interrupted start keeps it.
        p.set_rex("fail", json!("before-run"));
        p.run(&["start", "PROJ-1"]).failure();
        p.set_rex("fail", Value::Null);
        p.run(&["start", "PROJ-1"]).success();
        let current = || p.git("wt/PROJ-1", &["branch", "--show-current"]);
        assert_eq!(current(), "work/PROJ-1-2");
        let prompt = p.panes()[0]["argv"][1].clone();
        assert!(prompt.as_str().unwrap().contains("on work/PROJ-1-2,"));
        let subject = |rev: &str| p.git("repo", &["log", "-1", "--pretty=%s", rev]);
        assert_eq!(subject("work/PROJ-1-2"), "seed");
        assert_eq!(subject("work/PROJ-1"), "first attempt");

        restart();
        p.run(&["start", "PROJ-1"]).success();
        assert_eq!(current(), "work/PROJ-1-3");
    }

    #[test]
    fn a_start_leaves_an_occupied_folder_alone_and_uses_the_next_one() {
        // Someone's own folder, and one that git still lists after it disappeared.
        let p = Project::new();
        p.write("wt/PROJ-1/mine.txt", "mine");
        let gone = p.path("wt/PROJ-1-2");
        let gone = gone.to_str().unwrap();
        p.git("repo", &["worktree", "add", "-q", "-b", "gone", gone]);
        std::fs::remove_dir_all(gone).unwrap();

        p.run(&["start", "PROJ-1"])
            .success()
            .stdout(contains("PROJ-1-3"));
        let cwd = PathBuf::from(p.panes()[0]["cwd"].as_str().unwrap());
        assert!(cwd.ends_with("wt/PROJ-1-3"), "{cwd:?}");
        p.rex(json!({"blocks": []}));
        p.run(&["release", "PROJ-1"]).success();
        assert!(!p.path("wt/PROJ-1-3").exists());
        assert!(p.path("wt/PROJ-1/mine.txt").exists());
    }

    #[test]
    fn an_issue_whose_folder_disappeared_can_be_released_and_started_again() {
        let p = finished();
        p.commit("wt/PROJ-1", "work");
        std::fs::remove_dir_all(p.path("wt/PROJ-1")).unwrap();
        p.run(&["release", "PROJ-1"]).success();
        p.set_status(0, "Ready");
        p.run(&["start", "PROJ-1"]).success();
        let new = "wt/PROJ-1-2";
        assert_eq!(p.git(new, &["branch", "--show-current"]), "work/PROJ-1-2");
        assert_eq!(
            p.git("repo", &["log", "-1", "--pretty=%s", "work/PROJ-1"]),
            "work"
        );
    }

    #[test]
    fn releasing_a_start_without_a_workspace_leaves_a_folder_in_its_place_alone() {
        let p = Project::new();
        p.edit_config("git fetch origin main", "git fetch origin missing");
        p.run(&["start", "PROJ-1"]).failure();
        // The operator's own worktree, clean and on the remote.
        let own = p.path("wt/PROJ-1");
        let own = own.to_str().unwrap();
        p.git("repo", &["worktree", "add", "-q", "-b", "own", own]);
        p.run(&["release", "PROJ-1"]).success();
        assert_eq!(p.git("wt/PROJ-1", &["branch", "--show-current"]), "own");
    }

    #[test]
    fn a_retried_start_leaves_the_operators_worktree_on_its_branch_alone() {
        for args in [&["start", "PROJ-1"], &["release", "PROJ-1"]] {
            let p = Project::new();
            p.edit_config("git fetch origin main", "git fetch origin missing");
            p.run(&["start", "PROJ-1"]).failure();
            p.edit_config("git fetch origin missing", "git fetch origin main");
            // The operator makes exactly what the start would have made.
            let own = p.path("wt/PROJ-1");
            let own = own.to_str().unwrap();
            p.git("repo", &["worktree", "add", "-q", "-b", "work/PROJ-1", own]);

            p.run(args).success();
            assert!(!p.mark().exists(), "{args:?}");
            let branch = p.git("wt/PROJ-1", &["branch", "--show-current"]);
            assert_eq!(branch, "work/PROJ-1", "{args:?}");
            if args[0] == "start" {
                let cwd = PathBuf::from(p.panes()[0]["cwd"].as_str().unwrap());
                assert!(cwd.ends_with("wt/PROJ-1-2"), "{cwd:?}");
                // Releasing the start later does not touch it either.
                p.rex(json!({"blocks": []}));
                p.run(&["release", "PROJ-1"]).success();
                assert!(!p.path("wt/PROJ-1-2").exists() && p.worktree_exists());
            }
        }
    }

    #[test]
    fn a_start_interrupted_before_the_mark_is_recovered() {
        for args in [&["start", "PROJ-1"], &["release", "PROJ-1"]] {
            let p = Project::new();
            // Git runs this at the end of `worktree add`. It makes writing the mark fail.
            let hook = "#!/bin/sh\nmkdir \"$(git rev-parse --git-path clabby-run)\"\n";
            p.write("repo/.git/hooks/post-checkout", hook);
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let hook = p.path("repo/.git/hooks/post-checkout");
                std::fs::set_permissions(hook, PermissionsExt::from_mode(0o755)).unwrap();
            }
            p.run(&["start", "PROJ-1"]).failure();
            assert!(p.worktree_exists() && p.panes().is_empty());
            std::fs::remove_dir(p.mark()).unwrap();
            std::fs::remove_file(p.path("repo/.git/hooks/post-checkout")).unwrap();

            p.run(args).success();
            if args[0] == "start" {
                assert_eq!(p.panes().len(), 1);
                assert!(p.mark().is_file() && !p.path("wt/PROJ-1-2").exists());
                assert!(!p.worktrees().contains("locked"));
                p.rex(json!({"blocks": []}));
                p.run(&["release", "PROJ-1"]).success();
            }
            p.assert_released();
        }
    }

    #[test]
    fn a_start_continues_when_its_names_were_taken_meanwhile() {
        let p = Project::new();
        p.edit_config("git fetch origin main", "git fetch origin missing");
        p.run(&["start", "PROJ-1"]).failure();
        p.edit_config("git fetch origin missing", "git fetch origin main");
        // As after a crash between creating the branch and the folder.
        p.git("repo", &["branch", "work/PROJ-1"]);
        p.write("wt/PROJ-1/mine.txt", "mine");
        p.run(&["start", "PROJ-1"]).success();
        let new = "wt/PROJ-1-2";
        assert_eq!(p.git(new, &["branch", "--show-current"]), "work/PROJ-1-2");
        // The new names are saved, so a release finds the right folder.
        p.rex(json!({"blocks": []}));
        p.run(&["release", "PROJ-1"])
            .success()
            .stdout(contains("work/PROJ-1-2 is kept"));
        assert!(!p.path(new).exists() && p.path("wt/PROJ-1/mine.txt").exists());
    }

    const ASIDE: &str = "wt/PROJ-1~releasing";

    impl Project {
        fn worktrees(&self) -> String {
            self.git("repo", &["worktree", "list", "--porcelain"])
        }

        fn releases(&self) -> i64 {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                let file = self.path("repo/.clabby/clabby.db");
                let db = clabby_core::db::Db::connect(file).await.unwrap();
                db.count_audit("release").await.unwrap()
            })
        }

        fn assert_released(&self) {
            assert!(!self.worktree_exists() && !self.path(ASIDE).exists());
            assert!(!self.worktrees().contains("PROJ-1"));
            assert_eq!(self.releases(), 1);
            self.run(&["release", "PROJ-1"])
                .failure()
                .stderr(contains("no workspace"));
        }

        fn refuse(&self, reason: &str) {
            self.run(&["release", "PROJ-1"])
                .failure()
                .stderr(contains(reason));
            assert_eq!(self.releases(), 0);
        }
    }

    #[test]
    fn release_never_follows_a_link_out_of_the_workspace() {
        let p = finished();
        p.write("outside/keep.txt", "precious");
        p.write("wt/PROJ-1/target/app", "build output");
        let link = p.path("wt").join("PROJ-1").join("target").join("link");
        #[cfg(windows)]
        assert!(std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(p.path("outside"))
            .output()
            .unwrap()
            .status
            .success());
        #[cfg(unix)]
        std::os::unix::fs::symlink(p.path("outside"), &link).unwrap();
        assert!(link.join("keep.txt").exists());

        p.run(&["release", "PROJ-1"]).success();
        p.assert_released();
        assert!(p.path("outside/keep.txt").exists());
    }

    #[cfg(windows)]
    #[test]
    fn a_workspace_with_an_open_file_is_released_but_kept_whole_until_it_closes() {
        use std::os::windows::fs::OpenOptionsExt;
        let p = finished();
        p.write("wt/PROJ-1/target/a", "a");
        p.write("wt/PROJ-1/target/log", "log");
        let mut options = std::fs::OpenOptions::new();
        let open = options.read(true).share_mode(3); // others may read and write
        let open = open.open(p.path("wt/PROJ-1/target/log")).unwrap();
        let released = p.run(&["release", "PROJ-1"]).success();
        released.stdout(contains("still uses its folder"));
        for file in [".git", ".gitignore", "target/a", "target/log"] {
            assert!(p.path("wt/PROJ-1").join(file).exists(), "{file} is gone");
        }
        assert!(p.worktrees().contains("wt/PROJ-1\n"));
        assert_eq!(p.git("wt/PROJ-1", &["status", "--porcelain"]), "");
        drop(open);
        p.run(&["release"]).success().stdout("");
        p.assert_released();
    }

    /// Release while a program runs in `folder` of the workspace, then end that program.
    #[cfg(windows)]
    fn released_in_use(folder: &str, meanwhile: impl Fn(&Project)) -> Project {
        let p = finished();
        p.write("wt/PROJ-1/target/a", "a");
        let mut shell = std::process::Command::new("node")
            .args(["-e", "console.log('ready'); setTimeout(() => {}, 60_000)"])
            .current_dir(p.path(folder))
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut ready = [0; 5];
        std::io::Read::read_exact(shell.stdout.as_mut().unwrap(), &mut ready).unwrap();
        p.run(&["release", "PROJ-1"]).success();
        p.set_status(0, "Ready");
        meanwhile(&p);
        shell.kill().unwrap();
        shell.wait().unwrap();
        p
    }

    /// GH-291: a shell left open in a merged workspace kept the issue on the board for hours.
    #[cfg(windows)]
    #[test]
    fn a_shell_in_a_workspace_does_not_block_its_release() {
        for folder in ["wt/PROJ-1", "wt/PROJ-1/target"] {
            let p = released_in_use(folder, |p| {
                // It stays, quietly and whole, and the issue can be started again beside it.
                p.run(&["release"]).success().stdout("");
                assert!(p.path("wt/PROJ-1/target/a").exists());
                p.run(&["status"]).success().stdout(contains("clean").not());
                p.run(&["start", "PROJ-1"]).success();
                p.write("wt/PROJ-1/notes.txt", "new work");
            });

            let kept = p.run(&["release"]).success();
            kept.stdout(contains("is kept: 1 file(s) would be lost"));
            std::fs::remove_file(p.path("wt/PROJ-1/notes.txt")).unwrap();
            p.run(&["release"]).success().stdout("");
            assert!(!p.worktree_exists() && !p.path(ASIDE).exists(), "{folder}");
            assert!(!p.worktrees().contains("wt/PROJ-1\n"));
            assert!(p.path("wt/PROJ-1-2/.git").exists(), "the new workspace");
            assert_eq!(p.releases(), 1);
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_leftover_never_costs_a_new_workspace_its_place() {
        let path = |p: &Project, at| p.path(at).to_str().unwrap().to_owned();
        // Its removal stopped halfway: a new start stays out of the way.
        let p = released_in_use("wt/PROJ-1", |_| ());
        let (from, to) = (path(&p, "wt/PROJ-1"), path(&p, ASIDE));
        p.git("repo", &["worktree", "move", &from, &to]);
        p.run(&["start", "PROJ-1"]).success();
        assert!(!p.worktree_exists() && p.path("wt/PROJ-1-2").exists());
        p.run(&["release"]).success().stdout("");
        assert!(!p.path(ASIDE).exists() && p.path("wt/PROJ-1-2").exists());

        // Its removal finished, but that was not saved. Even the branch name is free again.
        let p = released_in_use("wt/PROJ-1", |_| ());
        let own = path(&p, "wt/PROJ-1");
        p.git("repo", &["worktree", "remove", "--force", &own]);
        p.git("repo", &["branch", "-D", "work/PROJ-1"]);
        p.run(&["start", "PROJ-1"]).success();
        p.run(&["release"]).success().stdout("");
        assert!(p.path("wt/PROJ-1-2").exists());

        // The operator made their own workspace there, clean and on the remote.
        let p = released_in_use("wt/PROJ-1", |_| ());
        let own = path(&p, "wt/PROJ-1");
        p.git("repo", &["worktree", "remove", "--force", &own]);
        p.git("repo", &["worktree", "add", "-q", "-b", "own", &own]);
        p.run(&["release"]).success().stdout("");
        assert_eq!(p.git("wt/PROJ-1", &["branch", "--show-current"]), "own");
    }

    #[cfg(windows)]
    #[test]
    fn an_undelivered_leftover_is_kept_without_asking_twice() {
        let p = released_in_use("wt/PROJ-1", |p| {
            p.commit("wt/PROJ-1", "more work");
        });
        p.write(
            "delivered.mjs",
            "import { appendFileSync } from 'node:fs'; appendFileSync('../asked.log', 'x');",
        );
        let kept = p.run(&["release"]).success();
        kept.stdout(contains("latest commit is not on the remote"));
        assert!(p.worktree_exists());
        let asked = std::fs::read_to_string(p.path("asked.log")).unwrap();
        assert_eq!(asked, "x");
    }

    #[test]
    fn interrupted_cleanup_keeps_a_workspace_restored_during_the_pane_check() {
        let p = Project::new();
        p.run(&["start", "PROJ-1"]).success();
        let mut panes = p.panes();
        panes[0]["records"] = json!([{"state": "done"}]);
        p.set_rex("blocks", json!(panes));
        std::fs::rename(p.path("wt/PROJ-1"), p.path(ASIDE)).unwrap();
        p.write(
            "restore.mjs",
            r#"import { existsSync, renameSync } from 'node:fs';
               const aside = '../wt/PROJ-1~releasing';
               if (process.argv.includes('program_status') && existsSync(aside))
                   renameSync(aside, '../wt/PROJ-1');
               await import('./fake-rex.mjs');"#,
        );
        p.command(&["release"])
            .env("CLABBY_REX", "node ../restore.mjs")
            .assert()
            .success();
        assert!(p.worktree_exists());
        assert_eq!(p.panes().len(), 1);
        assert_eq!(p.releases(), 0);
    }

    #[test]
    fn an_interrupted_release_is_finished() {
        let rename = |p: &Project| std::fs::rename(p.path("wt/PROJ-1"), p.path(ASIDE)).unwrap();
        let set_aside = |p: &Project| {
            let (from, to) = (p.path("wt/PROJ-1"), p.path(ASIDE));
            let paths = [from.to_str().unwrap(), to.to_str().unwrap()];
            p.git("repo", &["worktree", "move", paths[0], paths[1]]);
        };
        let delete = |p: &Project| std::fs::remove_dir_all(p.path(ASIDE)).unwrap();
        type Interrupt<'a> = &'a (dyn Fn(&Project) + Sync);
        let states: [(&str, Interrupt); 5] = [
            ("moved, but listed under the old path", &rename),
            ("moved", &set_aside),
            ("partly deleted", &|p| {
                set_aside(p);
                std::fs::remove_file(p.path(ASIDE).join(".git")).unwrap();
            }),
            ("deleted, but listed", &|p| {
                set_aside(p);
                delete(p);
            }),
            ("deleted", &|p| {
                set_aside(p);
                delete(p);
                p.git("repo", &["worktree", "prune"]);
            }),
        ];
        std::thread::scope(|scope| {
            for (state, interrupt) in states {
                scope.spawn(move || {
                    for args in [&["release"][..], &["release", "PROJ-1"]] {
                        let p = finished();
                        interrupt(&p);
                        let released = p.run(args).success();
                        released.stdout(contains("Released PROJ-1"));
                        println!("{state}: released with {args:?}");
                        p.assert_released();
                    }
                });
            }
        });
    }

    #[test]
    fn a_folder_someone_else_removed_is_not_taken_for_released_work() {
        let p = finished();
        std::fs::remove_dir_all(p.path("wt/PROJ-1")).unwrap();
        p.run(&["release"]).success().stdout(contains(
            "its folder is missing; `clabby release PROJ-1` discards this start",
        ));
        assert_eq!(p.releases(), 0);
        // The same if the whole drive is gone.
        std::fs::rename(p.path("wt"), p.path("elsewhere")).unwrap();
        p.run(&["release"])
            .success()
            .stdout(contains("folder is missing"));
        p.run(&["release", "PROJ-1"]).success();
        assert_eq!(p.releases(), 1);
        assert!(p.worktrees().contains("PROJ-1"), "left for the operator");
    }

    impl Project {
        /// Change the open run of PROJ-1 and remove the mark of its workspace, if it has one.
        fn unmark(&self, change: impl Fn(&mut clabby_core::model::Run)) {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                let file = self.path("repo/.clabby/clabby.db");
                let db = clabby_core::db::Db::connect(file).await.unwrap();
                let mut run = db.open_run("PROJ-1").await.unwrap().unwrap();
                assert!(run.marked);
                run.marked = false;
                change(&mut run);
                db.update_run(&run).await.unwrap();
            });
            std::fs::remove_file(self.mark()).unwrap();
        }

        /// As if the start stopped after git created the workspace.
        fn stop_before_mark(&self) {
            let label = std::cell::RefCell::new(String::new());
            self.unmark(|run| {
                run.state = clabby_core::model::RunState::Claimed;
                *label.borrow_mut() = run.label();
            });
            let (path, label) = (self.path("wt/PROJ-1"), label.into_inner());
            let lock = ["worktree", "lock", "--reason", &label];
            self.git("repo", &[&lock[..], &[path.to_str().unwrap()]].concat());
        }

        fn mark(&self) -> PathBuf {
            let file = self.git("wt/PROJ-1", &["rev-parse", "--git-path", "clabby-run"]);
            self.path("wt/PROJ-1").join(file)
        }
    }

    #[test]
    fn the_operators_own_worktree_in_the_place_of_a_workspace_is_never_touched() {
        let git = |p: &Project, args: &[&str], paths: &[&str]| {
            let paths = paths.iter().map(|path| p.path(path));
            let paths: Vec<_> = paths.map(|p| p.to_str().unwrap().to_owned()).collect();
            let paths = paths.iter().map(String::as_str);
            p.git(
                "repo",
                &args.iter().copied().chain(paths).collect::<Vec<_>>(),
            );
        };
        let set_aside = |p: &Project| git(p, &["worktree", "move"], &["wt/PROJ-1", ASIDE]);
        type Gone<'a> = &'a (dyn Fn(&Project) + Sync);
        let gone: [(&str, &str, Gone); 4] = [
            ("removed", "own", &|p| {
                git(p, &["worktree", "remove"], &["wt/PROJ-1"]);
            }),
            // Even on the issue's branch it is not the one that Clabby made.
            ("removed", "work/PROJ-1", &|p| {
                git(p, &["worktree", "remove"], &["wt/PROJ-1"]);
            }),
            ("set aside by an interrupted release", "own", &set_aside),
            ("deleted by it, but listed", "own", &|p| {
                set_aside(p);
                std::fs::remove_dir_all(p.path(ASIDE)).unwrap();
            }),
        ];
        std::thread::scope(|scope| {
            for (state, branch, remove) in gone {
                scope.spawn(move || {
                    for args in [&["release", "PROJ-1"][..], &["release"]] {
                        println!("{state}, {branch}, {args:?}");
                        let p = finished();
                        p.commit("wt/PROJ-1", "work");
                        p.write("delivered.mjs", ALL_DELIVERED);
                        remove(&p);
                        p.git("repo", &["branch", "own", "origin/main"]);
                        let own = p.path("wt/PROJ-1");
                        let own = own.to_str().unwrap();
                        p.git("repo", &["worktree", "add", "-q", own, branch]);
                        p.write("wt/PROJ-1/mine.txt", "mine");

                        p.run(&["start", "PROJ-1"]).failure().stderr(
                            contains("another worktree is in its folder")
                                .and(contains("`clabby release PROJ-1` ends this start"))
                                .and(contains("leaves that folder alone")),
                        );
                        assert!(p.panes().is_empty());
                        let released = p.run(args).success();
                        released
                            .stdout(contains("Released PROJ-1").and(contains("was left alone")));
                        assert_eq!(p.releases(), 1);
                        assert_eq!(p.git("wt/PROJ-1", &["branch", "--show-current"]), branch);
                        let changes = p.git("wt/PROJ-1", &["status", "--porcelain"]);
                        assert_eq!(changes, "?? mine.txt");
                        assert!(!p.path(ASIDE).exists());
                        assert!(!p.worktrees().contains("~releasing"));

                        p.set_status(0, "Ready");
                        p.run(&["start", "PROJ-1"]).success();
                        assert!(p.path("wt/PROJ-1-2/.git").exists());
                    }
                });
            }
        });
    }

    /// The operator needs a moment between removing the workspace and adding their own.
    #[test]
    fn a_worktree_added_while_a_sync_releases_the_issue_is_kept() {
        let p = Project::new();
        p.run(&["start", "PROJ-1"]).success();
        let mut panes = p.panes();
        panes[0]["records"] = json!([{"state": "done"}]);
        p.set_rex("blocks", json!(panes));
        let own = p.path("wt/PROJ-1");
        let own = own.to_str().unwrap();
        p.git("repo", &["worktree", "remove", own]);
        // It appears while Clabby closes the pane, after its last check.
        p.write(
            "add.mjs",
            r#"import { execFileSync } from 'node:child_process';
               import { writeFileSync } from 'node:fs';
               if (process.argv.includes('close')) {
                   execFileSync('git', ['worktree', 'add', '-q', '-b', 'own', '../wt/PROJ-1']);
                   writeFileSync('../wt/PROJ-1/mine.txt', 'mine');
               }
               await import('./fake-rex.mjs');"#,
        );
        p.command(&["release"])
            .env("CLABBY_REX", "node ../add.mjs")
            .assert()
            .success()
            .stdout(contains("Released PROJ-1").and(contains("was left alone")));
        assert!(p.panes().is_empty());
        assert!(p.path("wt/PROJ-1/mine.txt").exists());
        assert_eq!(p.git("wt/PROJ-1", &["branch", "--show-current"]), "own");
    }

    #[test]
    fn a_workspace_is_recognized_after_its_agent_switched_branches_or_stopped_a_rebase() {
        let p = finished();
        p.commit("wt/PROJ-1", "work");
        let editor = "sequence.editor=echo break >";
        p.git("wt/PROJ-1", &["-c", editor, "rebase", "-q", "-i", "HEAD~1"]);
        assert_eq!(p.git("wt/PROJ-1", &["branch", "--show-current"]), "");
        p.run(&["start", "PROJ-1"]).success();
        assert_eq!(p.panes().len(), 1);

        p.rex(json!({"blocks": []}));
        p.git("wt/PROJ-1", &["rebase", "--abort"]);
        p.git("wt/PROJ-1", &["switch", "-q", "-c", "other", "origin/main"]);
        p.run(&["start", "PROJ-1"]).success();
        p.rex(json!({"blocks": []}));
        p.run(&["release", "PROJ-1"]).success();
        p.assert_released();
    }

    #[test]
    fn a_workspace_without_a_mark_is_recognized_only_by_its_branch() {
        let p = finished();
        p.unmark(|_| ());
        p.git("wt/PROJ-1", &["switch", "-q", "-c", "other"]);
        p.write("delivered.mjs", ALL_DELIVERED);
        let reason = "is not on branch work/PROJ-1, so it may not be Clabby's";
        p.run(&["start", "PROJ-1"])
            .failure()
            .stderr(contains(reason));
        p.refuse(reason);
        p.run(&["release"]).success().stdout(contains(reason));
        assert!(p.panes().is_empty() && p.worktree_exists());
        assert_eq!(p.releases(), 0);

        p.git("wt/PROJ-1", &["switch", "-q", "work/PROJ-1"]);
        // A mark that can't be read is not the same as none.
        std::fs::create_dir(p.mark()).unwrap();
        p.refuse("PROJ-1 was not released");
        std::fs::remove_dir(p.mark()).unwrap();
        p.run(&["start", "PROJ-1"]).success();
        p.rex(json!({"blocks": []}));
        p.run(&["release", "PROJ-1"]).success();
        p.assert_released();
    }

    #[test]
    fn a_leftover_without_a_mark_on_another_branch_is_kept() {
        let p = finished();
        p.unmark(|run| run.state = clabby_core::model::RunState::Leftover);
        p.git("wt/PROJ-1", &["switch", "-q", "-c", "other"]);
        let kept = p.run(&["release"]).success();
        // There is no open run to release by name.
        kept.stdout(contains("if it is yours, move it away\n"));
        assert!(p.worktree_exists());
        p.git("wt/PROJ-1", &["switch", "-q", "work/PROJ-1"]);
        p.run(&["release"]).success().stdout("");
        assert!(!p.worktree_exists());
    }

    #[test]
    fn a_start_that_stopped_before_the_mark_continues_in_its_workspace() {
        let p = finished();
        p.stop_before_mark();
        p.run(&["start", "PROJ-1"]).success();
        assert_eq!(p.panes().len(), 1);
        assert!(!p.path("wt/PROJ-1-2").exists());
        assert!(p.mark().exists());
    }

    #[test]
    fn a_release_interrupted_after_an_interrupted_start_is_finished() {
        let p = finished();
        p.stop_before_mark();
        p.write("wt/PROJ-1/notes.txt", "unsaved");
        // As if Clabby stopped while it wrote the mark.
        std::fs::write(p.mark(), "").unwrap();
        p.refuse("notes.txt");
        std::fs::remove_file(p.path("wt/PROJ-1/notes.txt")).unwrap();
        // The next release stops after moving the folder.
        let (from, to) = (p.path("wt/PROJ-1"), p.path(ASIDE));
        let paths = [from.to_str().unwrap(), to.to_str().unwrap()];
        p.git("repo", &["worktree", "move", paths[0], paths[1]]);
        p.run(&["start", "PROJ-1"])
            .failure()
            .stderr(contains("is missing; `clabby release PROJ-1`"));
        assert!(!p.path("wt/PROJ-1-2").exists());
        p.run(&["release", "PROJ-1"]).success();
        p.assert_released();
    }

    #[test]
    fn a_workspace_that_was_never_created_can_be_released() {
        let p = Project::new();
        p.edit_config("git fetch origin main", "git fetch origin missing");
        p.run(&["start", "PROJ-1"]).failure();
        p.run(&["release", "PROJ-1"]).success();
        p.assert_released();
    }

    #[test]
    fn release_keeps_what_it_cannot_identify_or_git_protects() {
        let p = finished();
        p.write("wt/PROJ-1~releasing/file", "unknown");
        p.refuse("PROJ-1~releasing exist");
        assert!(p.worktree_exists() && p.path(ASIDE).join("file").exists());
        std::fs::remove_dir_all(p.path(ASIDE)).unwrap();

        let path = p.path("wt/PROJ-1");
        let path = path.to_str().unwrap();
        p.git("repo", &["worktree", "lock", path]);
        p.refuse("locked");
        p.git("repo", &["worktree", "unlock", path]);

        p.git(".", &["clone", "-q", "origin.git", "module"]);
        let add = ["-c", "protocol.file.allow=always", "submodule", "add", "-q"];
        let module = p.path("module");
        let add = [&add[..], &[module.to_str().unwrap(), "module"]].concat();
        p.git("wt/PROJ-1", &add);
        p.commit("wt/PROJ-1", "submodule");
        p.git("wt/PROJ-1", &["push", "-q", "origin", "work/PROJ-1"]);
        p.refuse("submodules");
        assert!(p.worktree_exists());
    }

    #[test]
    fn an_interrupted_launch_without_its_folder_is_not_continued() {
        let p = Project::new();
        p.set_rex("fail", json!("before-run"));
        p.run(&["start", "PROJ-1"]).failure();
        p.set_rex("fail", Value::Null);
        std::fs::remove_dir_all(p.path("wt/PROJ-1")).unwrap();
        p.run(&["start", "PROJ-1"])
            .failure()
            .stderr(contains("clabby release PROJ-1"));
        assert!(p.panes().is_empty());
    }

    #[test]
    fn only_delivered_work_is_reported_as_blocked() {
        let p = Project::new();
        p.run(&["start", "PROJ-1"]).success();
        let blocked = "PROJ-1 was not released";
        p.set_rex("fail", json!("all"));
        let out = p.run(&["release"]).success();
        let out = String::from_utf8(out.get_output().stdout.clone()).unwrap();
        assert!(!out.contains(blocked), "{out}");

        p.set_rex("fail", Value::Null);
        p.write("delivered.mjs", ALL_DELIVERED);
        p.run(&["release"])
            .success()
            .stdout(contains(blocked).and(contains("pane is still open")));
        assert!(p.worktree_exists());
    }

    #[test]
    fn a_failed_question_about_delivered_work_removes_nothing_and_says_so() {
        let p = finished();
        p.write(
            "delivered.mjs",
            "console.log(process.argv[2]); console.error('offline'); process.exit(1)",
        );
        p.run(&["release"])
            .failure()
            .stderr(contains("could not check what was delivered").and(contains("offline")));
        assert!(p.worktree_exists());
    }

    #[test]
    fn delivered_work_closes_the_pane_of_a_finished_agent_only() {
        let p = Project::new();
        p.run(&["start", "PROJ-1"]).success();
        let report = |records: Value| {
            let mut panes = p.panes();
            panes[0]["records"] = records;
            p.set_rex("blocks", json!(panes));
        };
        let kept = |reason: &str| {
            p.run(&["release"]).success().stdout(contains(reason));
            assert_eq!(p.panes().len(), 1, "{reason}");
            assert!(p.worktree_exists());
        };
        let done = json!([{"state": "done"}]);
        report(done.clone());
        p.run(&["release"]).success();
        assert_eq!(p.panes().len(), 1, "not delivered yet");

        p.write("delivered.mjs", ALL_DELIVERED);
        for records in [
            json!([]),
            json!([{"state": "idle"}]),
            json!([{"state": "blocked", "kind": "question"}]),
            json!([{"state": "working"}]),
            json!([{"state": "blocked", "kind": "permission"}]),
            json!([{"state": "done"}, {"id": "sub", "state": "working"}]),
        ] {
            report(records);
            kept("pane is still open");
        }
        report(done);
        p.write("wt/PROJ-1/notes.txt", "unsaved");
        kept("notes.txt");
        // Naming an issue may abandon work, so its pane stays the operator's to close.
        p.refuse("pane is still open");

        std::fs::remove_file(p.path("wt/PROJ-1/notes.txt")).unwrap();
        p.run(&["release"])
            .success()
            .stdout(contains("Released PROJ-1"));
        assert!(p.panes().is_empty());
        p.assert_released();
    }
}
